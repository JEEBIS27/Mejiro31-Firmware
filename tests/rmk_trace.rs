// SPDX-License-Identifier: GPL-2.0-or-later
// Exercise the firmware's Rust FFI adapter and the actual report packer.
#[path = "../src/input.rs"]
mod input;
#[allow(dead_code)] // The USB descriptor and reconnect snapshot are used on the board.
#[path = "../src/report.rs"]
mod report;
#[path = "../src/steno.rs"]
mod steno;

use report::{HidState, Packet};
use std::io::{self, BufRead};

fn print_packet(time: u32, packet: Packet) {
    // Decode the same bytes the USB writer submits to its interrupt endpoint.
    let mut storage = [0; 34];
    match packet.encode(&mut storage) {
        [1, mods, bitmap @ ..] if bitmap.len() == 32 => {
            print!("{time} K {mods}");
            for usage in 0..256 {
                if bitmap[usage / 8] & (1 << (usage % 8)) != 0 {
                    print!(" {usage}");
                }
            }
            println!();
        }
        [2, low, high] => println!("{time} C {}", u16::from_le_bytes([*low, *high])),
        [3, usage] => println!("{time} S {usage}"),
        [0x50, keys @ ..] if keys.len() == 8 => {
            print!("{time} P ");
            for byte in keys {
                print!("{byte:02x}");
            }
            println!();
        }
        bytes => panic!("invalid USB report: {bytes:?}"),
    }
}

fn main() {
    // This single-threaded executable owns the only engine instance.
    let mut input = unsafe { input::Input::new() };
    input.set_mac(std::env::args().any(|arg| arg == "--mac"));
    input.set_first_up(!std::env::args().any(|arg| arg == "--all-up"));
    let mut state = HidState::new();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let fields: Vec<u32> = line
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let [time, row, col, pressed] = fields[..] else {
            panic!("invalid trace")
        };
        let mut emit = |output| state.apply(output, &mut |packet| print_packet(time, packet));
        if row == 4 {
            input.tick(time, &mut emit);
        } else {
            input.event(row as u8, col as u8, pressed != 0, time, &mut emit);
        }
    }
}
