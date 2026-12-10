// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Rust Session and keyboard adapter. Calls are serialized on the input core.
void m31_engine_init(void);
void m31_engine_reset(void);
void m31_engine_set_stroke_delay(uint8_t depth);
void m31_engine_set_release_symbols(uint8_t mask);
void m31_engine_process(const uint8_t *stroke, size_t length);
void m31_engine_record(uint16_t page, uint16_t usage, uint8_t mods, uint8_t kind);
void m31_engine_flush(void);

// Implemented by the input bridge. These outputs bypass recording callbacks.
bool m31_steno_jis(void);
void m31_steno_tap(uint16_t code);
void m31_steno_ascii_tap(uint16_t code);
void m31_steno_jis_tap(uint16_t code);
void m31_engine_set_output(bool eager_sokuon, bool jis_kana);
void m31_replay_begin(void);
void m31_replay_hid(uint16_t page, uint16_t usage, uint8_t mods, uint8_t kind);
void m31_replay_end(void);
