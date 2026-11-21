// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <stdbool.h>
#include <stdint.h>

uint16_t m31_factory_steno_code(uint8_t position);
// A nonzero ID is the Plover HID bit index plus one.
uint8_t m31_steno_usage(uint16_t code);
void m31_chord_key(uint8_t key, bool pressed, uint32_t ms);
void m31_chord_tick(uint32_t ms);
void m31_repeat_interrupt(void);
void m31_set_repeat(bool enabled, uint16_t delay_ms, uint16_t interval_ms);
void m31_chord_reset(void);
void m31_set_first_up(bool first_up);
