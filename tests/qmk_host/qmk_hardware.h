// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include "qmk_stub.h"
// The upstream fixture deliberately uses short timeouts. Exercise the ones
// actually compiled into the keyboard by including its production config.
#undef MJI_COMBO_MS
#undef MJI_CONTINUATION_MS
#undef MJI_LONG_HOLD_MS
#include "config.h"
