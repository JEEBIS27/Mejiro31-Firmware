// SPDX-License-Identifier: GPL-3.0-or-later
#include "steno.h"
#include "engine.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static unsigned count;
static char last[26];
void m31_engine_process(const uint8_t *text, size_t length) {
    assert(length < sizeof last);
    memcpy(last, text, length);
    last[length] = 0;
    ++count;
}

static void tap(uint8_t key, uint32_t ms) {
    m31_chord_key(key, true, ms);
    m31_chord_key(key, false, ms + 1);
}

static void check(bool first_up) {
    const uint8_t s1 = m31_steno_usage(0x74c7), s2 = m31_steno_usage(0x74c8);
    const uint8_t t = m31_steno_usage(0x74c9);
    count = 0;
    m31_chord_reset();
    m31_set_first_up(first_up);
    m31_set_repeat(true, 200, 30);
    m31_chord_key(s1, true, 1);
    m31_chord_tick(10000);
    assert(count == 0); // The first long hold is ordinary.
    m31_chord_key(s1, false, 10001);
    assert(count == 1 && !strcmp(last, "S-"));
    // Same spelling on the other physical S. Deadline straddles timer wrap.
    m31_chord_key(s2, true, UINT32_MAX - 99);
    m31_chord_tick(99);
    assert(count == 1);
    m31_chord_tick(100);
    m31_chord_tick(129);
    assert(count == 2);
    m31_chord_tick(480);
    m31_chord_tick(480);
    assert(count == 3); // A late tick never produces a burst.
    m31_chord_key(s2, false, 490);
    m31_chord_tick(1000);
    assert(count == 3);

    // Extending a matched chord before the deadline cancels that repeat.
    m31_chord_key(s1, true, 1010);
    m31_chord_key(t, true, 1020);
    m31_chord_tick(2020);
    assert(count == 3);
    m31_chord_key(s1, false, 2021);
    m31_chord_key(t, false, 2022);
    assert(count == 4 && !strcmp(last, "ST-"));
    // A partial second chord can grow into the saved chord, in reverse order.
    m31_chord_key(t, true, 2100);
    m31_chord_key(s2, true, 2300);
    m31_chord_tick(2499);
    assert(count == 4);
    m31_chord_tick(2500);
    assert(count == 5 && !strcmp(last, "ST-"));
    m31_chord_key(t, false, 2501);
    m31_chord_key(s2, false, 2502);
    assert(count == 5);
    tap(t, 2600);
    m31_chord_key(s2, true, 3000);
    m31_chord_tick(6000);
    assert(count == 6); // An intervening different stroke replaced the target.
    m31_chord_key(s2, false, 6001);
    m31_chord_reset();
    m31_chord_key(s1, true, 7000);
    m31_chord_tick(7300);
    assert(count == 7); // A mode boundary clears tap memory.
    m31_chord_key(s1, false, 7400);
    m31_set_repeat(false, 200, 30);
    m31_chord_key(s1, true, 7500);
    m31_chord_tick(8800);
    m31_chord_key(s1, false, 8801);
    assert(count == 9);
    m31_set_repeat(true, 200, 30);
    tap(t, 9000);
    m31_chord_key(t, true, 9100);
    m31_chord_tick(9300);
    m31_repeat_interrupt(); // A non-steno key interrupts the capture.
    m31_chord_tick(9400);
    m31_chord_key(t, false, 9500);
    assert(count == 11);

}
int main(void) {
    check(true);
    check(false);
    puts("PASS: Mejiro IME repeat timing, aliases, chord changes, cancel and timer wrap in both trigger modes");
}
