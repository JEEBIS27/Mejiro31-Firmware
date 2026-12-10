// SPDX-License-Identifier: GPL-2.0-or-later
use core::{ffi::c_void, marker::PhantomData};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Key { usage: u8, pressed: bool },
    Mods(u8),
    Consumer(u16),
    System(u16),
    Clear,
    Bootloader,
    Plover([u8; 8]),
    SaveFlags(u8),
    StenoGap(u8),
}

type Sink = unsafe extern "C" fn(*mut c_void, u8, u64, bool);

unsafe extern "C" {
    fn m31_init();
    fn m31_event(row: u8, col: u8, pressed: bool, ms: u32, emit: Sink, context: *mut c_void);
    fn m31_tick(ms: u32, emit: Sink, context: *mut c_void);
    fn m31_set_first_up(enabled: bool);
    fn m31_set_mac(mac: bool);
}

// The C bridge invokes this synchronously, then drops the context before returning.
unsafe extern "C" fn dispatch<F: FnMut(Output)>(
    context: *mut c_void,
    kind: u8,
    value: u64,
    pressed: bool,
) {
    let output = match kind {
        0 => Output::Key {
            usage: value as u8,
            pressed,
        },
        1 => Output::Mods(value as u8),
        2 => Output::Consumer(value as u16),
        3 => Output::System(value as u16),
        4 => Output::Clear,
        5 => Output::Bootloader,
        6 => Output::Plover(value.to_be_bytes()),
        7 => Output::SaveFlags(value as u8),
        8 => Output::StenoGap(value as u8),
        _ => unreachable!(),
    };
    unsafe { (&mut *context.cast::<F>())(output) };
}

pub struct Input(PhantomData<*mut ()>);

impl Input {
    /// # Safety
    /// The caller must exclusively own the C engine for the lifetime of this
    /// instance. Construct it once in the scanner task; no interrupt may use it.
    pub unsafe fn new() -> Self {
        unsafe { m31_init() };
        let mut input = Self(PhantomData);
        input.set_first_up(!cfg!(feature = "all-up"));
        input
    }

    /// Selects when the internal Mejiro engine commits the current chord.
    pub fn set_first_up(&mut self, enabled: bool) {
        unsafe { m31_set_first_up(enabled) };
    }

    pub fn event<F: FnMut(Output)>(
        &mut self,
        row: u8,
        col: u8,
        pressed: bool,
        ms: u32,
        emit: &mut F,
    ) {
        unsafe {
            m31_event(
                row,
                col,
                pressed,
                ms,
                dispatch::<F>,
                (emit as *mut F).cast(),
            )
        };
    }

    pub fn tick<F: FnMut(Output)>(&mut self, ms: u32, emit: &mut F) {
        unsafe { m31_tick(ms, dispatch::<F>, (emit as *mut F).cast()) };
    }

    /// Applies a host change at the next idle call so held keys use one mapping.
    #[allow(dead_code)]
    pub fn set_mac(&mut self, mac: bool) {
        unsafe { m31_set_mac(mac) };
    }
}

#[cfg(target_os = "none")]
impl Input {
    pub fn pause<F: FnMut(Output)>(&mut self, emit: &mut F) {
        unsafe extern "C" {
            fn m31_pause(sink: Sink, ctx: *mut c_void);
        }
        unsafe { m31_pause(dispatch::<F>, (emit as *mut F).cast()) };
    }

    pub fn configure<F: FnMut(Output)>(&mut self, image: &[u8], emit: &mut F) {
        unsafe extern "C" {
            fn m31_configure(image: *const u8, sink: Sink, ctx: *mut c_void);
        }
        unsafe { m31_configure(image.as_ptr(), dispatch::<F>, (emit as *mut F).cast()) };
        crate::steno::load_dictionary(&image[crate::profile::RULES..]);
    }
}
