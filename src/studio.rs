// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    profile::{self, Image, MAX, RULES},
    settings::Store,
};
use core::cell::RefCell;
use embassy_rp::{peripherals::USB, usb::Driver};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_usb::class::hid::HidReaderWriter;
use mejiro_engine::RuleStore;
use portable_atomic::{AtomicU8, AtomicU32, Ordering::SeqCst};

pub const DESCRIPTOR: &[u8] = &[
    0x06, 0x60, 0xff, 0x09, 0x61, 0xa1, 1, 0x15, 0, 0x26, 0xff, 0, 0x75, 8, 0x95, 32, 0x09, 0x62,
    0x81, 2, 0x09, 0x63, 0x91, 2, 0xc0,
];
pub static PUBLISH: Signal<CriticalSectionRawMutex, (&'static mut Image, usize, u32)> =
    Signal::new();
pub static APPLIED: Signal<CriticalSectionRawMutex, &'static mut Image> = Signal::new();
static LOCK: AtomicU8 = AtomicU8::new(0); // 0 locked, 1 waiting, 2 unlocked
static PROGRESS: AtomicU8 = AtomicU8::new(0);
static SESSION: AtomicU32 = AtomicU32::new(0);
pub fn disconnect() {
    LOCK.store(0, SeqCst);
    PROGRESS.store(0, SeqCst);
    SESSION.fetch_add(1, SeqCst);
}

#[derive(Default)]
pub struct Unlock {
    captured: [u16; 4],
    endpoints: u16,
    started: Option<u32>,
    session: u32,
}
impl Unlock {
    // Releases of keys held before the dialog go back to the engine to
    // clear its reset barrier. Newly pressed keys stay captured until release.
    pub fn edge(&mut self, row: u8, col: u8, down: bool) -> bool {
        let bit = 1 << col;
        let captured = &mut self.captured[usize::from(row)];
        if down && LOCK.load(SeqCst) == 1 {
            *captured |= bit;
            if row == 0 {
                self.endpoints |= bit;
            }
            return true;
        }
        if !down && *captured & bit != 0 {
            *captured &= !bit;
            if row == 0 {
                self.endpoints &= !bit;
            }
            return true;
        }
        false
    }
    pub fn starting(&mut self) -> bool {
        let session = SESSION.load(SeqCst);
        if self.session == session {
            return false;
        }
        self.started = None;
        self.endpoints = 0;
        self.session = session;
        LOCK.load(SeqCst) == 1
    }
    pub fn tick(&mut self, ms: u32) {
        if LOCK.load(SeqCst) != 1 || self.endpoints & 0x801 != 0x801 {
            self.started = None;
            PROGRESS.store(0, SeqCst);
            return;
        }
        let elapsed = ms.wrapping_sub(*self.started.get_or_insert(ms));
        PROGRESS.store((elapsed / 100).min(50) as u8, SeqCst);
        if elapsed >= 5000 {
            let _ = LOCK.compare_exchange(1, 2, SeqCst, SeqCst);
        }
    }
}

pub async fn serve<'a>(
    mut hid: HidReaderWriter<'a, Driver<'a, USB>, 32, 32>,
    store: &RefCell<Store>,
    mut stage: &'static mut Image,
    rules: &mut RuleStore,
    epoch: &core::cell::Cell<u32>,
) {
    let mut expected = None;
    let mut received = 0;
    let mut tag = 0u8;
    let mut session = SESSION.load(SeqCst);
    loop {
        hid.ready().await;
        let mut p = [0u8; 32];
        if !matches!(hid.read(&mut p).await, Ok(32)) {
            expected = None;
            continue;
        }
        if session != SESSION.load(SeqCst) {
            session = SESSION.load(SeqCst);
            expected = None;
        }
        if p[0] == 0xfe {
            let op = p[1];
            p.fill(0);
            match op {
                0 => {
                    p[..4].copy_from_slice(b"RMK2");
                    p[4..12].copy_from_slice(b"M31WEB01");
                    p[12] = u8::from(cfg!(feature = "en-profile"));
                    p[13] = u8::from(cfg!(feature = "mac-host"));
                    p[14] = mejiro_engine::MAX_STROKE_DELAY;
                    p[15] = 0x0f; // Supported stroke-delay punctuation bits.
                    p[16] = 0x3f; // Eager sokuon, auto IME, JIS kana, output gap, shortcuts, conversion keys.
                }
                5..=8 => {
                    if op == 6 {
                        expected = None;
                        LOCK.store(1, SeqCst);
                        SESSION.fetch_add(1, SeqCst);
                    }
                    if op == 8 {
                        disconnect();
                        expected = None;
                    }
                    let lock = LOCK.load(SeqCst);
                    p[0] = u8::from(lock == 2);
                    p[1] = u8::from(lock == 1);
                    p[2] = 50 - PROGRESS.load(SeqCst).min(50);
                }
                _ => p[0] = 0xff,
            }
        } else if p[..2] == [0xfa, 3] {
            let offset = usize::from(profile::word(&p, 4));
            let count = usize::from(p[6]);
            let u32at = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
            let status = match p[2] {
                0 => {
                    let s = store.borrow();
                    p[8..10].copy_from_slice(&(s.image().len() as u16).to_le_bytes());
                    p[10..14].copy_from_slice(&s.revision.to_le_bytes());
                    0
                }
                1 if count <= 24 && offset + count <= store.borrow().image().len() => {
                    p[8..8 + count]
                        .copy_from_slice(&store.borrow().image()[offset..offset + count]);
                    0
                }
                2..=4 if LOCK.load(SeqCst) != 2 => 1,
                2 if (RULES..=MAX).contains(&offset) && u32at(12) == store.borrow().revision => {
                    expected = Some((offset, u32at(8), u32at(12)));
                    received = 0;
                    tag = tag.wrapping_add(1);
                    p[7] = tag;
                    0
                }
                3 if expected.is_some_and(|(len, _, _)| offset + count <= len)
                    && count > 0
                    && count <= 24
                    && offset == received
                    && p[7] == tag =>
                {
                    stage[offset..offset + count].copy_from_slice(&p[8..8 + count]);
                    received += count;
                    0
                }
                4 if p[7] == tag
                    && expected.take().is_some_and(|(len, crc, old)| {
                        received == len
                            && store.borrow().revision == old
                            && profile::crc32(&stage[..len]) == crc
                            && profile::valid(&stage[..len], rules)
                    }) =>
                {
                    if store.borrow_mut().commit(&stage[..received]).is_ok() {
                        let revision = store.borrow().revision;
                        epoch.set(revision);
                        PUBLISH.signal((stage, received, revision));
                        cortex_m::asm::sev();
                        stage = APPLIED.wait().await;
                        0
                    } else {
                        3
                    }
                }
                _ => 2,
            };
            p[3] = status;
        } else {
            p[0] = 0xff
        }
        if hid.write(&p).await.is_err() {
            expected = None;
        }
    }
}
