// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdbool.h>
#include <stdint.h>

// The scanner owns the single engine. All callbacks run synchronously, in order.
enum m31_output { M31_KEY, M31_MODS, M31_CONSUMER, M31_SYSTEM, M31_CLEAR, M31_BOOTLOADER, M31_PLOVER, M31_SAVE_FLAGS, M31_STENO_GAP };
typedef void (*m31_emit_fn)(void *context, uint8_t kind, uint64_t value, bool pressed);

void m31_init(void);
void m31_event(uint8_t row, uint8_t col, bool pressed, uint32_t ms, m31_emit_fn emit, void *context);
void m31_tick(uint32_t ms, m31_emit_fn emit, void *context);
void m31_factory_map(uint8_t *bytes);
void m31_configure(const uint8_t *image, m31_emit_fn emit, void *context);
void m31_set_mac(bool mac);
void m31_pause(m31_emit_fn emit, void *context);
