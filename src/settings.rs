// SPDX-License-Identifier: GPL-3.0-or-later
use crate::profile::{self, Image, MAX, RULES, crc32};
use embassy_rp::{
    Peri,
    flash::{Blocking, Flash},
    peripherals::FLASH,
};
use mejiro_engine::RuleStore;

// Each edition has its own two configuration banks and flag journal.
const JOURNAL: u32 = if cfg!(feature = "en-profile") {
    0x1d6000
} else {
    0x1e0000
};
const BANKS: [u32; 2] = [JOURNAL + 0x2000, JOURNAL + 0x6000];
const BANK: u32 = 16384;
const PAGE: u32 = 256;
const SECTOR: u32 = 4096;
type Storage = Flash<'static, FLASH, Blocking, { 2 * 1024 * 1024 }>;

pub struct Store {
    flash: Storage,
    active: &'static mut Image,
    len: usize,
    bank: Option<usize>,
    generation: u32,
    journal: Option<(u32, u32)>,
    pub revision: u32,
}

fn num(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

impl Store {
    pub fn new(
        flash: Peri<'static, FLASH>,
        active: &'static mut Image,
        rules: &mut RuleStore,
    ) -> Self {
        let mut s = Self {
            flash: Flash::new_blocking(flash),
            active,
            len: RULES,
            bank: None,
            generation: 0,
            journal: None,
            revision: 0,
        };
        let mut headers = [None; 2];
        for (i, base) in BANKS.into_iter().enumerate() {
            let mut h = [0; 20];
            if s.flash.blocking_read(base, &mut h).is_ok()
                && &h[..4] == b"M31S"
                && crc32(&h[..16]) == num(&h, 16)
            {
                let len = num(&h, 8) as usize;
                if (RULES..=MAX).contains(&len) {
                    headers[i] = Some((num(&h, 4), len, num(&h, 12)));
                }
            }
        }
        let first =
            usize::from(headers[1].is_some_and(|b| headers[0].is_none_or(|a| newer(b.0, a.0))));
        for i in [first, 1 - first] {
            if let Some((generation, len, crc)) = headers[i] {
                let image = &mut s.active[..len];
                if s.flash.blocking_read(BANKS[i] + PAGE, image).is_ok()
                    && crc32(image) == crc
                    && profile::valid(image, rules)
                {
                    s.bank = Some(i);
                    s.generation = generation;
                    s.len = len;
                    break;
                }
            }
        }
        if s.bank.is_none() {
            profile::factory(s.active, !cfg!(feature = "en-profile"));
        }
        // Flags changed with physical shortcuts use the wear-levelled journal.
        // v1 records from earlier RMK builds apply to the original factory image.
        let mut flags = s.active[0];
        let mut selected = None;
        for slot in 0..32 {
            let mut h = [0; 20];
            if s.flash
                .blocking_read(JOURNAL + slot * PAGE, &mut h)
                .is_err()
            {
                continue;
            }
            let seq = num(&h, 4);
            let entry = if &h[..4] == b"M31F" && crc32(&h[..16]) == num(&h, 16) && h[12] < 64 {
                Some((num(&h, 8), h[12]))
            } else if &h[..4] == b"M31B" && seq == !num(&h, 8) {
                match &h[12..16] {
                    b"INT!" => Some((0, 6)),
                    b"EXT!" => Some((0, 2)),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((generation, value)) = entry {
                if s.journal.is_none_or(|(_, old)| newer(seq, old)) {
                    s.journal = Some((slot, seq));
                }
                if generation == s.generation && selected.is_none_or(|old| newer(seq, old)) {
                    flags = (flags & !7) | (value & 7);
                    selected = Some(seq);
                }
            }
        }
        s.active[0] = flags;
        s.revision = crc32(s.image());
        s
    }
    pub fn image(&self) -> &[u8] {
        &self.active[..self.len]
    }
    pub fn save_flags(&mut self, flags: u8) {
        let flags = (flags & 7) | (self.active[0] & !7);
        if flags == self.active[0] {
            return;
        }
        let (mut slot, seq) = self
            .journal
            .map_or((0, 1), |(i, n)| ((i + 1) % 32, n.wrapping_add(1)));
        // Skip an interrupted append rather than programming over torn bits.
        loop {
            let addr = JOURNAL + slot * PAGE;
            if slot % 16 == 0 {
                if self.flash.blocking_erase(addr, addr + SECTOR).is_err() {
                    return;
                }
                break;
            }
            let mut probe = [0; 20];
            if self.flash.blocking_read(addr, &mut probe).is_err() {
                return;
            }
            if probe == [0xff; 20] {
                break;
            }
            slot = (slot + 1) % 32;
        }
        let mut h = [0; 20];
        h[..4].copy_from_slice(b"M31F");
        h[4..8].copy_from_slice(&seq.to_le_bytes());
        h[8..12].copy_from_slice(&self.generation.to_le_bytes());
        h[12] = flags;
        let crc = crc32(&h[..16]);
        h[16..].copy_from_slice(&crc.to_le_bytes());
        let addr = JOURNAL + slot * PAGE;
        let mut check = [0; 20];
        if self.flash.blocking_write(addr, &h).is_ok()
            && self.flash.blocking_read(addr, &mut check).is_ok()
            && check == h
        {
            self.active[0] = flags;
            self.journal = Some((slot, seq));
            self.revision = crc32(self.image());
        }
    }
    pub fn commit(&mut self, image: &[u8]) -> Result<(), ()> {
        if self.image() == image {
            return Ok(());
        }
        let i = self.bank.map_or(0, |i| 1 - i);
        let base = BANKS[i];
        let addr = base + PAGE;
        let generation = self.generation.wrapping_add(1);
        self.flash
            .blocking_erase(base, base + BANK)
            .map_err(|_| ())?;
        self.flash.blocking_write(addr, image).map_err(|_| ())?;
        let mut page = [0; 256];
        for (index, chunk) in image.chunks(256).enumerate() {
            let dst = &mut page[..chunk.len()];
            self.flash
                .blocking_read(addr + index as u32 * PAGE, dst)
                .map_err(|_| ())?;
            if dst != chunk {
                return Err(());
            }
        }
        let mut h = [0; 20];
        h[..4].copy_from_slice(b"M31S");
        h[4..8].copy_from_slice(&generation.to_le_bytes());
        h[8..12].copy_from_slice(&(image.len() as u32).to_le_bytes());
        let crc = crc32(image);
        h[12..16].copy_from_slice(&crc.to_le_bytes());
        let check = crc32(&h[..16]);
        h[16..].copy_from_slice(&check.to_le_bytes());
        self.flash.blocking_write(base, &h).map_err(|_| ())?;
        self.flash
            .blocking_read(base, &mut page[..20])
            .map_err(|_| ())?;
        if page[..20] != h {
            return Err(());
        }
        self.active[..image.len()].copy_from_slice(image);
        self.len = image.len();
        self.bank = Some(i);
        self.generation = generation;
        self.revision = crc;
        Ok(())
    }
}
