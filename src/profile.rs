// SPDX-License-Identifier: GPL-3.0-or-later
use core::str;
use mejiro_engine::{Context, RULE_CAPACITY, RuleKind, RuleStore};

// Studio v1: settings, twelve logical 58-key layers (little endian), then
// the same 144-byte dictionary records used by the QMK studio.
pub const RULES: usize = 16 + 12 * 58 * 2;
pub const RECORD: usize = 144;
pub const MAX: usize = RULES + RULE_CAPACITY * RECORD;
pub type Image = [u8; MAX];

pub fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

pub fn factory(out: &mut Image, internal: bool) {
    out[..16].copy_from_slice(&[
        2 | (u8::from(internal) << 2),
        u8::from(!cfg!(feature = "en-profile")),
        0,
        u8::from(!cfg!(feature = "all-up")),
        100,
        0,
        50,
        0,
        244,
        1,
        0,
        0,
        200,
        0,
        30,
        0,
    ]);
    unsafe extern "C" {
        fn m31_factory_map(map: *mut u8);
    }
    unsafe { m31_factory_map(out[16..RULES].as_mut_ptr()) };
}

pub struct Rule<'a> {
    pub kind: RuleKind,
    pub context: Context,
    pub hidden: bool,
    pub key: &'a str,
    pub value: &'a str,
    pub row: &'a str,
}
impl<'a> Rule<'a> {
    pub fn parse(b: &'a [u8]) -> Option<Self> {
        use Context::*;
        let contexts = [
            Unknown,
            Nominalizable,
            Incomplete,
            AttributiveNa,
            QuestionPredicate,
            Noun,
            Place,
            IndefiniteNoun,
            QuestionParticle,
        ];
        if b.len() != RECORD || b[2] > 1 || b[3] > 32 || b[4] > 96 || b[5] > 8 {
            return None;
        }
        let field =
            |start: usize, len: u8| str::from_utf8(&b[start..start + usize::from(len)]).ok();
        Some(Self {
            kind: RuleKind::try_from(b[0]).ok()?,
            context: *contexts.get(usize::from(b[1]))?,
            hidden: b[2] == 1,
            key: field(8, b[3])?,
            value: field(40, b[4])?,
            row: field(136, b[5])?,
        })
    }
}

pub fn valid(b: &[u8], rules: &mut RuleStore) -> bool {
    if !(RULES..=MAX).contains(&b.len())
        || b.len() != RULES + usize::from(b[11]) * RECORD
        || b[0] >> 3 > mejiro_engine::MAX_STROKE_DELAY
        || (b[1] & 31) >= 18
        || (b[2] & 31) >= 18
        || (b[2] & 0x80) != 0
        || ((b[1] >> 5) | ((b[2] >> 5) << 3)) > 24
        || ((b[3] >> 5) & 3) > 2
        || (b[10] & 7) > 5
        || !(1..=1000).contains(&word(b, 4))
        || !(1..=1000).contains(&word(b, 6))
        || !(word(b, 6) + 1..=2000).contains(&word(b, 8))
        || !(1..=5000).contains(&word(b, 12))
        || !(1..=1000).contains(&word(b, 14))
    {
        return false;
    }
    if !b[16..RULES].chunks_exact(2).all(|c| {
        matches!(word(c,0),
        0..=0x1fff | 0x5220..=0x5225 | 0x52a2 | 0x74c0..=0x74e9 | 0x7c00 | 0x7e00..=0x7e06)
    }) {
        return false;
    }
    rules.clear_all();
    for record in b[RULES..].chunks_exact(RECORD) {
        let Some(r) = Rule::parse(record) else {
            return false;
        };
        if rules.find(r.kind, r.key).is_some() {
            return false;
        }
        let result = if r.hidden {
            rules.hide(r.kind, r.key)
        } else {
            rules.set(r.kind, r.key, r.value, r.row, r.context)
        };
        if result.is_err() {
            return false;
        }
    }
    true
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}
