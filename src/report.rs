// SPDX-License-Identifier: GPL-3.0-or-later
use crate::input::Output;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet {
    Keyboard([u8; 33]),
    Consumer([u8; 2]),
    System(u8),
    Plover([u8; 8]),
}

impl Packet {
    pub fn encode(self, bytes: &mut [u8; 34]) -> &[u8] {
        match self {
            Packet::Keyboard(keys) => {
                bytes[0] = 1;
                bytes[1..].copy_from_slice(&keys);
                bytes
            }
            Packet::Consumer(usage) => {
                bytes[0] = 2;
                bytes[1..3].copy_from_slice(&usage);
                &bytes[..3]
            }
            Packet::Plover(keys) => {
                bytes[0] = PLOVER_REPORT_ID;
                bytes[1..9].copy_from_slice(&keys);
                &bytes[..9]
            }
            Packet::System(usage) => {
                bytes[0] = 3;
                bytes[1] = usage;
                &bytes[..2]
            }
        }
    }
}

pub struct HidState {
    keyboard: [u8; 33],
    consumer: u16,
    system: u8,
    plover: [u8; 8],
}

impl HidState {
    pub const fn new() -> Self {
        Self {
            keyboard: [0; 33],
            consumer: 0,
            system: 0,
            plover: [0; 8],
        }
    }

    pub fn snapshot(&self) -> [Packet; 4] {
        [
            Packet::Keyboard(self.keyboard),
            Packet::Consumer(self.consumer.to_le_bytes()),
            Packet::System(self.system),
            Packet::Plover(self.plover),
        ]
    }

    pub fn apply(&mut self, output: Output, emit: &mut impl FnMut(Packet)) {
        match output {
            Output::Key { usage, pressed } => {
                let mask = 1 << (usage % 8);
                let byte = &mut self.keyboard[1 + usize::from(usage / 8)];
                let next = if pressed { *byte | mask } else { *byte & !mask };
                if next != *byte {
                    *byte = next;
                    emit(Packet::Keyboard(self.keyboard));
                }
            }
            Output::Mods(mods) if self.keyboard[0] != mods => {
                self.keyboard[0] = mods;
                emit(Packet::Keyboard(self.keyboard));
            }
            Output::Consumer(usage) if self.consumer != usage => {
                self.consumer = usage;
                emit(Packet::Consumer(usage.to_le_bytes()));
            }
            Output::System(usage) if self.system != usage as u8 => {
                self.system = usage as u8;
                emit(Packet::System(self.system));
            }
            Output::Plover(keys) if self.plover != keys => {
                self.plover = keys;
                emit(Packet::Plover(keys));
            }
            Output::Clear => {
                if self.keyboard != [0; 33] {
                    self.keyboard = [0; 33];
                    emit(Packet::Keyboard(self.keyboard));
                }
                self.apply(Output::Consumer(0), emit);
                self.apply(Output::System(0), emit);
            }
            _ => {}
        }
    }
}

// Keyboard modifiers plus a separate 256-bit usage bitmap. Consumer and
// system controls share the IN endpoint and each have their own report ID.
pub const DESCRIPTOR: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00,
    0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x19, 0x00, 0x2a, 0xdf, 0x00, 0x95, 0xe0, 0x81,
    0x02, 0x95, 0x20, 0x81, 0x01, 0xc0, 0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x02, 0x15, 0x00,
    0x26, 0xff, 0x03, 0x19, 0x00, 0x2a, 0xff, 0x03, 0x75, 0x10, 0x95, 0x01, 0x81, 0x00, 0xc0, 0x05,
    0x01, 0x09, 0x80, 0xa1, 0x01, 0x85, 0x03, 0x15, 0x00, 0x26, 0x83, 0x00, 0x19, 0x00, 0x2a, 0x83,
    0x00, 0x75, 0x08, 0x95, 0x01, 0x81, 0x00, 0xc0,
];

pub const PLOVER_REPORT_ID: u8 = 0x50;

// Dedicated Plover Machine HID application collection. Each change sends the
// complete 64-button bitmap in the protocol's MSB-first order.
pub const PLOVER_DESCRIPTOR: &[u8] = &[
    0x06,
    0x50,
    0xff,
    0x0a,
    0x56,
    0x4c,
    0xa1,
    0x01,
    0x85,
    PLOVER_REPORT_ID,
    0x15,
    0x00,
    0x25,
    0x01,
    0x75,
    0x01,
    0x95,
    0x40,
    0x05,
    0x0a,
    0x19,
    0x00,
    0x29,
    0x3f,
    0x81,
    0x02,
    0xc0,
];
