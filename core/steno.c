// SPDX-License-Identifier: GPL-3.0-or-later
// Factory Mejiro31 steno layout and chord policy from QMK's steno/chord.c.
#include "steno.h"
#include "engine.h"

// Plover HID chart order. Starting at one leaves zero for unwired cells and
// ordinary keys. Physically separate number bars and stars have separate IDs.
enum {
    S1 = 1, TL, KL, PL, WL, HL, RL, A, O, ST1, E, U, FR, RR, PR, BR, LR,
    GR, TR, SR, DR, ZR, N1, S2, ST2, ST3, ST4, N2, N3, N4
};

uint16_t m31_factory_steno_code(uint8_t pos) {
    static const uint16_t codes[48] = {
        0x74c1, 0x74c7, 0x74c9, 0x74cb, 0x74cd, 0x74d1, 0x74d6, 0x74da, 0x74dc, 0x74de, 0x74e0, 0x74e2,
        0x74c2, 0x74c8, 0x74ca, 0x74cc, 0x74ce, 0x74d2, 0x74d7, 0x74db, 0x74dd, 0x74df, 0x74e1, 0x74e9,
        0, 0, 0, 0, 0x74c3, 0, 0x74c4, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0x74cf, 0x74d0, 0x74d8, 0x74d9, 0, 0, 0, 0,
    };
    return pos < 48 ? codes[pos] : 0;
}

// Each entry is a set of physical switches for a single logical bit. The
// character order (including both halves' duplicate letters) is significant.
#define KEY_BIT(key) (UINT32_C(1) << ((key) - 1))
static const uint32_t stroke_keys[] = {
    KEY_BIT(N1) | KEY_BIT(N2), KEY_BIT(S1) | KEY_BIT(S2), KEY_BIT(TL),
    KEY_BIT(KL), KEY_BIT(WL), KEY_BIT(PL), KEY_BIT(HL), KEY_BIT(RL),
    KEY_BIT(ST1) | KEY_BIT(ST2), KEY_BIT(N3), KEY_BIT(A), KEY_BIT(O),
    KEY_BIT(SR) | KEY_BIT(TR), KEY_BIT(LR), KEY_BIT(GR), KEY_BIT(BR),
    KEY_BIT(PR), KEY_BIT(FR), KEY_BIT(RR), KEY_BIT(ST3) | KEY_BIT(ST4),
    KEY_BIT(N4), KEY_BIT(U), KEY_BIT(E), KEY_BIT(DR) | KEY_BIT(ZR),
};

static uint32_t held, stroke;
static bool first_up = true, new_press;

// Compare logical strokes so e.g. either physical S can repeat the other.
static uint32_t logical(uint32_t switches) {
    uint32_t result = 0;
    for (unsigned i = 0; i < sizeof stroke_keys / sizeof *stroke_keys; ++i)
        if (switches & stroke_keys[i]) result |= UINT32_C(1) << i;
    return result;
}

uint8_t m31_steno_usage(uint16_t code) {
    static const uint8_t ids[] = {0,N1,N2,N3,N4,0,0,S1,S2,TL,KL,PL,WL,HL,RL,A,O,ST1,ST2,
                                  0,0,0,ST3,ST4,E,U,FR,RR,PR,BR,LR,GR,TR,SR,DR,0,0,0,0,0,0,ZR};
    return code >= 0x74c0 && code - 0x74c0 < (int)sizeof ids ? ids[code - 0x74c0] : 0;
}

static bool repeat_enabled, armed, fired, draining;
static uint16_t delay_ms, interval_ms;
static uint32_t previous, target, last_emitted, due;

static void clear_repeat(void) {
    armed = fired = false;
    previous = target = last_emitted = 0;
}
void m31_repeat_interrupt(void) {
    if (repeat_enabled) {
        clear_repeat();
        draining = held != 0;
        stroke = 0;
        new_press = false;
    }
}

void m31_set_repeat(bool enabled, uint16_t delay, uint16_t interval) {
    clear_repeat();
    repeat_enabled = enabled;
    delay_ms = delay;
    interval_ms = interval;
}

static void commit(uint32_t switches) {
    static const uint8_t symbols[] = "#STKNYIAUntkSTKNYIAUntk*";
    uint8_t text[25];
    size_t length = 0;
    for (unsigned i = 0; i < sizeof symbols - 1; ++i) {
        if (i == 12) text[length++] = '-';
        if (switches & stroke_keys[i]) text[length++] = symbols[i];
    }
    // Replay slots are spelled #n, #t, #k and combinations, without a dash.
    uint32_t numbers = stroke_keys[0];
    uint32_t slots = stroke_keys[9] | stroke_keys[10] | stroke_keys[11];
    if ((switches & numbers) && (switches & slots) && !(switches & ~(numbers | slots))) --length;
    m31_engine_process(text, length);
}

void m31_chord_reset(void) {
    clear_repeat();
    draining = false;
    held = stroke = 0;
    new_press = false;
}

void m31_set_first_up(bool enabled) {
    first_up = enabled;
}

void m31_chord_tick(uint32_t ms) {
    if (armed && (int32_t)(ms - due) >= 0) {
        commit(held);
        last_emitted = target;
        fired = true;
        due = ms + interval_ms;
    }
}

void m31_chord_key(uint8_t key, bool pressed, uint32_t ms) {
    uint32_t bit = KEY_BIT(key);
    if (draining) {
        if (pressed) held |= bit;
        else held &= ~bit;
        draining = held != 0;
        return;
    }
    if (pressed) {
        if (!held) target = previous;
        held |= bit;
        if (repeat_enabled && target) {
            if (logical(held) == target) {
                if (!armed && !fired) { armed = true; due = ms + delay_ms; }
            } else if (armed || fired) {
                armed = false;
                target = 0;
            }
        }
        stroke |= bit;
        new_press = true;
        return;
    }

    armed = false;
    target = 0;
    held &= ~bit;
    if (first_up || !held) {
        if (new_press && !fired) {
            commit(stroke);
            if (repeat_enabled) last_emitted = logical(stroke);
        }
        // First Up carries the keys still held into the next stroke. A release
        // without an intervening press never commits another stroke.
        stroke = held;
        new_press = false;
    }
    if (!held) {
        previous = last_emitted;
        last_emitted = 0;
        fired = false;
    }
}
