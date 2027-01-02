// SPDX-License-Identifier: GPL-3.0-or-later
//! Host adapter for the shared Mejiro engine. Only the input core calls these
//! entry points. The C output hooks emit HID directly and do not reenter them.
use core::{cell::UnsafeCell, mem::MaybeUninit, slice, str};
use mejiro_engine::{
    DelayDisposition, EXTERNAL_CAPACITY, Error, EventKind, HidEvent, Key, Mode, Output,
    RecordedEvent, Request, Session, StrokeDelay, delay_disposition, translate_with_rules,
};

unsafe extern "C" {
    fn m31_steno_tap(code: u16);
    fn m31_steno_ascii_tap(code: u16);
    fn m31_steno_jis_tap(code: u16);
    fn m31_steno_jis() -> bool;
    fn m31_replay_begin();
    fn m31_replay_hid(page: u16, usage: u16, mods: u8, kind: u8);
    fn m31_replay_end();
}

const HISTORY: usize = 20;
const SLOTS: usize = 7;
const EMPTY_EVENT: HidEvent = HidEvent {
    usage: 0,
    page: 0,
    mods: 0,
    kind: 0,
    reserved: 0,
};

struct Adapter {
    session: Session<HISTORY>,
    mode: Mode,
    delay: StrokeDelay,
    release_symbols: u8,
    history_units: [u32; HISTORY],
    history_len: usize,
    macro_units: [u32; SLOTS],
    pending: [HidEvent; EXTERNAL_CAPACITY],
    pending_len: usize,
    aborted_slots: u8,
}

impl Adapter {
    const fn new() -> Self {
        Self {
            session: Session::new(),
            mode: Mode::Romaji,
            delay: StrokeDelay::new(),
            release_symbols: 0,
            history_units: [0; HISTORY],
            history_len: 0,
            macro_units: [0; SLOTS],
            pending: [EMPTY_EVENT; EXTERNAL_CAPACITY],
            pending_len: 0,
            aborted_slots: 0,
        }
    }

    fn reset(&mut self) {
        self.session.reset();
        self.delay.clear();
        self.history_len = 0;
    }

    fn is_recording(&self, slot: usize) -> bool {
        self.session.recording(slot).unwrap_or(false)
    }

    fn abort_recordings(&mut self) {
        for i in 0..SLOTS {
            if self.is_recording(i) {
                self.aborted_slots |= 1 << i;
            }
        }
        self.session.abort_recordings();
        self.pending_len = 0;
    }

    fn record(&mut self, event: HidEvent) {
        if !(0..SLOTS).any(|i| self.is_recording(i)) {
            return;
        }
        if self.pending_len == EXTERNAL_CAPACITY {
            self.abort_recordings();
        } else {
            self.pending[self.pending_len] = event;
            self.pending_len += 1;
        }
    }

    fn flush(&mut self) {
        if self.pending_len > 0 {
            if self
                .session
                .record_external(&self.pending[..self.pending_len])
                .is_err()
            {
                self.abort_recordings();
            }
            self.pending_len = 0;
        }
    }

    fn remember(&mut self, units: u32) {
        if self.history_len == HISTORY {
            self.history_units.copy_within(1.., 0);
            self.history_len -= 1;
        }
        self.history_units[self.history_len] = units;
        self.history_len += 1;
    }

    fn kana_units(&self, stroke: &str, defers_sokuon: bool) -> u32 {
        let mut state = self.session.state();
        state.mode = Mode::Kana;
        let Ok(kana) = translate_with_rules(stroke, state, true, self.session.rules()) else {
            return 0;
        };
        let operations = kana
            .output
            .operations()
            .iter()
            .filter(|op| matches!(op.key, Key::Return | Key::Space | Key::Tab))
            .count() as u32;
        let units = kana.output.text.as_str().chars().count() as u32
            + operations
            + u32::from(self.session.state().pending_sokuon());
        units.saturating_sub(u32::from(defers_sokuon))
    }

    fn process(&mut self, stroke: &str) {
        if self.releases_held_strokes(stroke) {
            for pending in self.delay.flush().iter() {
                self.emit_stroke(pending);
            }
            self.emit_stroke(stroke);
            return;
        }
        let Ok(ready) = self
            .delay
            .accept(stroke, self.session.state(), |raw, state| {
                translate_with_rules(raw, state, true, self.session.rules())
            })
        else {
            return;
        };
        for stroke in ready.iter() {
            self.emit_stroke(stroke);
        }
        if ready.flushed_by_enter() {
            self.session.break_postfix();
        }
    }

    fn releases_held_strokes(&self, stroke: &str) -> bool {
        if self.release_symbols == 0 || self.delay.depth() == 0 {
            return false;
        }
        let translate =
            |raw: &str, state| translate_with_rules(raw, state, true, self.session.rules());
        let state = self
            .delay
            .pending()
            .try_fold(self.session.state(), |state, pending| {
                translate(pending, state).map(|translation| translation.next)
            });
        state.is_ok_and(|state| {
            translate(stroke, state).is_ok_and(|translation| {
                delay_disposition(stroke, state, &translation) == DelayDisposition::Text
                    && punctuation(&translation, self.release_symbols)
            })
        })
    }

    fn emit_stroke(&mut self, stroke: &str) {
        self.flush();
        let Ok(preview) = self.session.preview(stroke, true) else {
            return;
        };
        let request = preview.request;
        if let Request::ToggleRecording(i) = request {
            let bit = 1 << i;
            if self.aborted_slots & bit != 0 {
                self.aborted_slots &= !bit;
                return;
            }
        }
        if request == Request::StopRecording {
            self.aborted_slots = 0;
        }
        let units = match request {
            Request::Output => {
                if !can_send(&preview.output, self.mode) {
                    return;
                }
                self.kana_units(stroke, preview.next.pending_sokuon())
            }
            Request::Repeat if self.history_len > 0 => {
                // Repeat emits a pending っ before the saved output.
                self.history_units[self.history_len - 1]
                    + u32::from(self.session.state().pending_sokuon())
            }
            Request::Replay(i) => self.macro_units[usize::from(i)],
            _ => 0,
        };
        let mut result = self.session.process(stroke);
        if matches!(result, Err(Error::Capacity)) && (0..SLOTS).any(|i| self.is_recording(i)) {
            self.abort_recordings();
            result = self.session.process(stroke);
        }
        let Ok(event) = result else { return };
        if self.session.state().mode != self.mode {
            self.session
                .process("#-*")
                .expect("restore configured typing mode");
        }
        match event.kind {
            EventKind::Control => {
                if let Request::ToggleRecording(i) = request {
                    if self.is_recording(i.into()) {
                        self.macro_units[usize::from(i)] = 0;
                        self.aborted_slots = 0;
                    }
                }
            }
            EventKind::Undo | EventKind::UndoRewrite => {
                if event.kind == EventKind::UndoRewrite && !can_send(&event.output, self.mode) {
                    self.reset();
                    return;
                }
                erase(event.erase_units);
                if event.kind == EventKind::UndoRewrite {
                    send_output(&event.output, &[], self.mode);
                }
                self.history_len = self.history_len.saturating_sub(1);
            }
            EventKind::Emit => {
                if !can_send(&event.output, self.mode) {
                    self.reset();
                    return;
                }
                let units = event.inserted_units.map_or(units, u32::from);
                let external = self.session.replayed_external();
                erase(event.erase_units);
                send_output(&event.output, external, self.mode);
                if let Some(ticket) = event.ticket {
                    if !event.output.is_empty() && self.session.acknowledge(ticket, units).is_err()
                    {
                        self.reset();
                        return;
                    }
                    self.remember(units);
                } else if !event.output.is_empty() || !external.is_empty() {
                    self.history_len = 0;
                }
                for i in 0..SLOTS {
                    if self.is_recording(i) {
                        self.macro_units[i] =
                            self.macro_units[i].saturating_sub(event.erase_units) + units;
                    }
                }
            }
        }
    }
}

fn punctuation(translation: &mejiro_engine::Translation, mask: u8) -> bool {
    let mut chars = translation.output.text.as_str().chars().rev();
    let bit = match chars.next() {
        Some(',' | '、' | '，' | '､') => 1,
        Some('.' | '。' | '．' | '｡') => 2,
        Some('!' | '！') => 4,
        Some('?' | '？') => 8,
        _ => return false,
    };
    mask & bit != 0 && (bit > 2 || !chars.next().is_some_and(char::is_numeric))
}

fn erase(units: u32) {
    for _ in 0..units {
        unsafe { m31_steno_tap(0x2a) }; // Backspace
    }
}

fn ime_sequence(c: char) -> Option<&'static str> {
    Some(match c {
        '、' => ",",
        '。' => ".",
        '・' => "z/",
        '※' => "z*",
        '「' => "[",
        '」' => "]",
        '『' => "z[",
        '』' => "z]",
        '（' => "(",
        '）' => ")",
        '【' => "z(",
        '】' => "z)",
        '〈' => "<",
        '〉' => ">",
        '《' => "z<",
        '》' => "z>",
        '‖' => "z|",
        '…' => "z.",
        '←' => "zh",
        '↓' => "zj",
        '↑' => "zk",
        '→' => "zl",
        '～' => "~",
        '＊' => "*",
        '？' => "?",
        '！' => "!",
        '　' => " ",
        _ => return None,
    })
}

fn glyph_keys(c: char, mode: Mode) -> Option<&'static str> {
    if mode != Mode::Jis {
        return ime_sequence(c);
    }
    match c {
        '・' => Some("?"),
        '「' => Some("{"),
        '」' => Some("}"),
        '　' => Some(" "),
        _ => None,
    }
}

fn can_send(output: &Output, mode: Mode) -> bool {
    output
        .text
        .as_str()
        .chars()
        .all(|c| c != '\0' && (c.is_ascii() || glyph_keys(c, mode).is_some()))
        && output.operations().iter().all(|op| op.key != Key::None)
}

const SHIFT: u16 = 0x0200;
const CTRL: u16 = 0x0100;

// The punctuation subset routed to the JIS resolver matches QMK steno/engine.c.
fn ascii_code(c: u8) -> Option<u16> {
    let letter = |byte: u8| u16::from(byte - b'a') + 4;
    let code = match c {
        b'a'..=b'z' => letter(c),
        b'A'..=b'Z' => SHIFT | letter(c.to_ascii_lowercase()),
        b'1'..=b'9' => 0x1e + u16::from(c - b'1'),
        b'0' => 0x27,
        b' ' => 0x2c,
        b'-' => 0x2d,
        b'=' => 0x2e,
        b'[' => 0x2f,
        b']' => 0x30,
        b'\\' => 0x31,
        b';' => 0x33,
        b'\'' => 0x34,
        b'`' => 0x35,
        b',' => 0x36,
        b'.' => 0x37,
        b'/' => 0x38,
        b'!' => SHIFT | 0x1e,
        b'@' => SHIFT | 0x1f,
        b'#' => SHIFT | 0x20,
        b'$' => SHIFT | 0x21,
        b'%' => SHIFT | 0x22,
        b'^' => SHIFT | 0x23,
        b'&' => SHIFT | 0x24,
        b'*' => SHIFT | 0x25,
        b'(' => SHIFT | 0x26,
        b')' => SHIFT | 0x27,
        b'_' => SHIFT | 0x2d,
        b'+' => SHIFT | 0x2e,
        b'{' => SHIFT | 0x2f,
        b'}' => SHIFT | 0x30,
        b'|' => SHIFT | 0x31,
        b':' => SHIFT | 0x33,
        b'"' => SHIFT | 0x34,
        b'~' => SHIFT | 0x35,
        b'<' => SHIFT | 0x36,
        b'>' => SHIFT | 0x37,
        b'?' => SHIFT | 0x38,
        8 => 0x2a,
        9 => 0x2b,
        10 => 0x28,
        27 => 0x29,
        127 => 0x4c,
        _ => return None,
    };
    Some(code)
}

fn send_ascii(c: u8) {
    if let Some(code) = ascii_code(c) {
        if unsafe { m31_steno_jis() } && b"\"'|:/*~^()[]{}<>.,?!@# ".contains(&c) {
            unsafe { m31_steno_tap(code) };
        } else {
            unsafe { m31_steno_ascii_tap(code) };
        }
    }
}

fn send_text(text: &str, mode: Mode) {
    let send = |byte| {
        if mode == Mode::Jis {
            if let Some(code) = ascii_code(byte) {
                unsafe { m31_steno_jis_tap(code) };
            }
        } else {
            send_ascii(byte);
        }
    };
    for c in text.chars() {
        if c.is_ascii() {
            send(c as u8);
        } else if let Some(keys) = glyph_keys(c, mode) {
            for byte in keys.bytes() {
                send(byte);
            }
        }
    }
}

fn send_operation(key: Key, mode: Mode) {
    let code = match key {
        Key::Return => 0x28,
        Key::Space => 0x2c,
        Key::Tab => 0x2b,
        Key::Backspace => 0x2a,
        Key::Delete => 0x4c,
        Key::Left => 0x50,
        Key::Down => 0x51,
        Key::Right => 0x4f,
        Key::Up => 0x52,
        Key::Home => 0x4a,
        Key::End => 0x4d,
        Key::ShiftLeft => SHIFT | 0x50,
        Key::ShiftDown => SHIFT | 0x51,
        Key::ShiftRight => SHIFT | 0x4f,
        Key::ShiftUp => SHIFT | 0x52,
        Key::ShiftHome => SHIFT | 0x4a,
        Key::ShiftEnd => SHIFT | 0x4d,
        Key::ShiftReturn => SHIFT | 0x28,
        Key::CtrlReturn => CTRL | 0x28,
        Key::F6 => 0x3f,
        Key::F7 => 0x40,
        Key::F8 => 0x41,
        Key::F13 => 0x68,
        Key::F14 => 0x69,
        Key::Shift0 => SHIFT | 0x27,
        Key::ImeOn => 0x90,
        Key::ImeOff => 0x91,
        Key::SelectAlternateSystem | Key::None => return,
    };
    unsafe {
        if mode == Mode::Jis && key == Key::Shift0 {
            m31_steno_jis_tap(code);
        } else {
            m31_steno_tap(code);
        }
    }
}

// Engine-owned replay anchors are UTF-8 boundaries between semantic operations.
fn send_output(output: &Output, external: &[RecordedEvent], mode: Mode) {
    let mut from = 0;
    let mut events = external.iter().peekable();
    let text = output.text.as_str();
    if !external.is_empty() {
        unsafe { m31_replay_begin() };
    }
    for index in 0..=output.operations().len() {
        while let Some(record) = events.next_if(|e| usize::from(e.operation_index) == index) {
            let offset = usize::from(record.byte_offset);
            send_text(&text[from..offset], mode);
            from = offset;
            let e = record.event;
            unsafe { m31_replay_hid(e.page.into(), e.usage, e.mods, e.kind) };
        }
        if let Some(op) = output.operations().get(index) {
            send_text(&text[from..op.byte_offset], mode);
            from = op.byte_offset;
            send_operation(op.key, mode);
        }
    }
    send_text(&text[from..], mode);
    if !external.is_empty() {
        unsafe { m31_replay_end() };
    }
}

// The C bridge and the following callbacks have one owner on core 1.
// Output hooks never invoke the input engine recursively.
struct InputCoreState(UnsafeCell<MaybeUninit<Adapter>>);
impl InputCoreState {
    fn as_ptr(&self) -> *mut Adapter {
        self.0.get().cast::<Adapter>()
    }
}
unsafe impl Sync for InputCoreState {}
static ENGINE: InputCoreState = InputCoreState(UnsafeCell::new(MaybeUninit::uninit()));
static INITIAL: Adapter = Adapter::new();

#[unsafe(no_mangle)]
extern "C" fn m31_engine_init() {
    // A Session is larger than the embedded task's stack. Reset from a
    // read-only template in flash, including when a host test starts over.
    unsafe {
        let engine = ENGINE.as_ptr();
        core::ptr::copy_nonoverlapping(&INITIAL, engine, 1);
        (*engine)
            .session
            .process("#-*")
            .expect("initial romaji mode");
        (*engine).session.set_postfix(true);
    }
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_set_stroke_delay(depth: u8) {
    let adapter = unsafe { &mut *ENGINE.as_ptr() };
    if depth != adapter.delay.depth() && adapter.delay.set_depth(depth).is_ok() {
        adapter.session.break_postfix();
    }
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_set_release_symbols(mask: u8) {
    unsafe { &mut *ENGINE.as_ptr() }.release_symbols = mask;
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_set_output(eager_sokuon: bool, jis_kana: bool) {
    let adapter = unsafe { &mut *ENGINE.as_ptr() };
    adapter.session.set_eager_romaji_sokuon(eager_sokuon);
    let mode = if jis_kana { Mode::Jis } else { Mode::Romaji };
    if mode != adapter.mode {
        // A mode change is a history boundary. Clear any deferred っ before
        // asking the engine to leave Romaji, even outside Studio's full reset.
        adapter.reset();
        if adapter.session.set_typing_mode(mode).is_ok() {
            adapter.mode = mode;
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_reset() {
    unsafe { (&mut *ENGINE.as_ptr()).reset() };
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_flush() {
    unsafe { (&mut *ENGINE.as_ptr()).flush() };
}

#[unsafe(no_mangle)]
extern "C" fn m31_engine_record(page: u16, usage: u16, mods: u8, kind: u8) {
    let event = HidEvent {
        usage,
        page: page as u8,
        mods,
        kind,
        reserved: 0,
    };
    unsafe { (&mut *ENGINE.as_ptr()).record(event) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn m31_engine_process(stroke: *const u8, length: usize) {
    if length == 0 {
        return;
    }
    let bytes = unsafe { slice::from_raw_parts(stroke, length) };
    if let Ok(stroke) = str::from_utf8(bytes) {
        unsafe { (&mut *ENGINE.as_ptr()).process(stroke) };
    }
}

#[cfg(target_os = "none")]
pub(crate) fn load_dictionary(bytes: &[u8]) {
    use crate::profile::{RECORD, Rule};
    // The USB task validated the complete image before publishing it.
    let a = unsafe { &mut *ENGINE.as_ptr() };
    a.delay.clear();
    a.session.clear_rules();
    a.history_len = 0;
    for record in bytes.chunks_exact(RECORD) {
        let r = Rule::parse(record).unwrap();
        if r.hidden {
            a.session.hide_rule(r.kind, r.key)
        } else {
            a.session.set_rule(r.kind, r.key, r.value, r.row, r.context)
        }
        .unwrap();
    }
}
