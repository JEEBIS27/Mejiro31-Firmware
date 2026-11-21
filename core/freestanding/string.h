// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stddef.h>

// Provided by Rust compiler-builtins on the bare-metal Cortex-M target.
void *memset(void *dest, int value, size_t count);
void *memmove(void *dest, const void *src, size_t count);
void *memcpy(void *dest, const void *src, size_t count);
