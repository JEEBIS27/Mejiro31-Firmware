// SPDX-License-Identifier: GPL-2.0-or-later
// Exercise the firmware's Rust FFI adapter and the actual report packer.
#[path = "../src/input.rs"]
mod input;
#[allow(dead_code)]
#[path = "../src/profile.rs"]
mod profile;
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

fn check_studio_options() {
    use input::Output::{self, Key, Mods, StenoGap};
    use std::ffi::c_void;

    unsafe extern "C" {
        fn m31_engine_set_output(eager_sokuon: bool, jis_kana: bool);
        fn m31_configure(
            image: *const u8,
            emit: unsafe extern "C" fn(*mut c_void, u8, u64, bool),
            context: *mut c_void,
        );
    }
    unsafe extern "C" fn ignore(_: *mut c_void, _: u8, _: u64, _: bool) {}

    let exercise = |options, chords: &[&[u8]]| {
        let mut image = [0; profile::MAX];
        profile::factory(&mut image, true);
        assert_eq!(
            [
                profile::word(&image, 4),
                profile::word(&image, 6),
                profile::word(&image, 8)
            ],
            [100, 50, 500]
        );
        image[10] = options;
        let mut rules = mejiro_engine::RuleStore::new();
        assert!(profile::valid(&image[..profile::RULES], &mut rules));
        let mut input = unsafe { input::Input::new() };
        unsafe { m31_configure(image.as_ptr(), ignore, std::ptr::null_mut()) };
        let mut events = Vec::new();
        let mut time = 0;
        for chord in chords {
            for down in [true, false] {
                for &pos in *chord {
                    time += 11;
                    input.event(pos / 12, pos % 12, down, time, &mut |out| events.push(out));
                }
            }
        }
        events
    };
    let keys = |events: &[Output]| {
        events
            .iter()
            .filter_map(|event| match event {
                Key {
                    usage,
                    pressed: true,
                } => Some(*usage),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let eager = exercise(8 | 16 | (2 << 6), &[&[29], &[14, 16, 40, 41]]);
    assert_eq!(keys(&eager), [14, 4, 15, 23, 22, 24]); // kaltsu, no automatic LANG1
    assert_eq!(
        eager.iter().filter(|event| **event == StenoGap(5)).count(),
        6
    );
    let kana = exercise(32 | 16, &[&[29], &[14, 16]]);
    assert_eq!(keys(&kana), [23]); // か is T on a JIS kana keyboard.
    let default = exercise(0, &[&[29], &[14, 16, 40, 41]]);
    assert_eq!(keys(&default), [144, 14, 4]); // LANG1 and ka; the っ stays pending.
    assert!(!default.iter().any(|event| matches!(event, StenoGap(_))));
    // Exercise both the complete Studio configuration and the output setter
    // itself. The latter must also be safe with a deferred っ in the session.
    for via_studio in [true, false] {
        let mut input = unsafe { input::Input::new() };
        let mut image = [0; profile::MAX];
        profile::factory(&mut image, true);
        image[10] = 0;
        unsafe { m31_configure(image.as_ptr(), ignore, std::ptr::null_mut()) };
        let mut time = 0;
        let mut stroke = |positions: &[u8]| {
            let mut events = Vec::new();
            for down in [true, false] {
                for &pos in positions {
                    time += 11;
                    input.event(pos / 12, pos % 12, down, time, &mut |out| events.push(out));
                }
            }
            keys(&events)
        };
        assert_eq!(stroke(&[29]), [144]);
        assert_eq!(stroke(&[14, 16, 40, 41]), [14, 4]); // かっ with the っ pending
        for jis in [true, false] {
            if via_studio {
                image[10] = if jis { 32 } else { 0 };
                unsafe { m31_configure(image.as_ptr(), ignore, std::ptr::null_mut()) };
            } else {
                unsafe { m31_engine_set_output(false, jis) };
            }
            assert_eq!(stroke(&[14, 16]), if jis { vec![23] } else { vec![14, 4] });
        }
    }
    let mut image = [0; profile::MAX];
    profile::factory(&mut image, true);
    image[1] |= 2 << 5; // Rank 2 swaps Alt and GUI only.
    image[3] |= 2 << 5; // Mac-style Home and End, even with the standard OS profile.
    image[16..18].copy_from_slice(&0x00e2u16.to_le_bytes());
    image[22..24].copy_from_slice(&0x004au16.to_le_bytes());
    let mut rules = mejiro_engine::RuleStore::new();
    assert!(profile::valid(&image[..profile::RULES], &mut rules));
    let mut input = unsafe { input::Input::new() };
    unsafe { m31_configure(image.as_ptr(), ignore, std::ptr::null_mut()) };
    let mut events = Vec::new();
    for (time, pos, down) in [(0, 0, true), (5, 0, false), (15, 3, true), (20, 3, false)] {
        input.event(0, pos, down, time, &mut |out| events.push(out));
    }
    assert!(events.contains(&Mods(8)));
    assert_eq!(keys(&events), [80]); // Home becomes GUI+Left.
    image[16..18].copy_from_slice(&0x0091u16.to_le_bytes());
    image[22..24].copy_from_slice(&0x0090u16.to_le_bytes());
    for (flag, expected) in [(0, [0x91, 0x90]), (0x80, [0x8b, 0x8a]), (0, [0x91, 0x90])] {
        image[3] = (image[3] & 0x7f) | flag;
        assert!(profile::valid(&image[..profile::RULES], &mut rules));
        unsafe { m31_configure(image.as_ptr(), ignore, std::ptr::null_mut()) };
        events.clear();
        for (time, pos, down) in [(50, 0, true), (55, 0, false), (65, 3, true), (70, 3, false)] {
            input.event(0, pos, down, time, &mut |out| events.push(out));
        }
        assert_eq!(keys(&events), expected);
    }
    println!("PASS: Studio output options, gap events, shortcuts and legacy defaults");
}

fn main() {
    if std::env::args().any(|arg| arg == "--studio-check") {
        check_studio_options();
        return;
    }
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
