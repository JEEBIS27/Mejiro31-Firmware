// SPDX-License-Identifier: GPL-2.0-or-later
#include "bridge.h"
#include "steno.h"
#include "engine.h"
#include "mejiro_input.h"
#include "keycodes.h"
#include "layouts/default.h"
#include "layouts/web.h"
#include "pairs.h"
#include <string.h>

enum layer { BASE, SHIFTED, NUMBER, NUMBER_SHIFTED, FUNCTION, STENO };
enum special { MJI_00 = 0x7e00, MJI_000, MJI_MODE, MJI_JIS, MJI_ALT, MJI_MEJIRO };
#define MJI_FUNCTION FUNCTION
#define MJI_NUMBER NUMBER
#define MO(layer) (0x5220 | (layer))
#define LCA(key) (0x0500 | (key))
#include "bindings.h"

typedef struct { uint16_t tap, hold; } key_binding_t;
#define KEY(tap, hold) { tap, hold }
static const key_binding_t bindings[][4][12] = {
    [BASE] = MJI_DEFAULT_KEYBOARD(KEY),
    [SHIFTED] = MJI_DEFAULT_KEYBOARD_SHIFT(KEY),
    [NUMBER] = MJI_DEFAULT_NUMBER(KEY),
    [NUMBER_SHIFTED] = MJI_DEFAULT_NUMBER_SHIFT(KEY),
    [FUNCTION] = MJI_DEFAULT_FUNCTION(KEY),
};
#undef KEY

static mji_engine_t engine;
static m31_emit_fn sink;
static void *sink_context;
static uint8_t held[MJI_TOKEN_COUNT], owners[256];
static bool mac_host, internal_steno, steno_sent_ime_on;
static bool auto_ime = true;
static bool conversion_keys;
static uint8_t shortcut_home;
static uint8_t modifier_rank;
static uint8_t modifier_map[4];
static uint8_t steno_gap;
static const uint8_t steno_gaps[] = {0, 2, 5, 10};
static uint8_t keyboard_language, last_mods, replay_saved_mods;
static uint64_t steno_held, plover_state;
static bool replay_down[256];
static bool shortcut_active;
static uint16_t user_map[12][58];
static uint8_t steno_owners[31];

static void send(uint8_t kind, uint64_t value, bool down) {
    if (sink) sink(sink_context, kind, value, down);
}

static void save_flags(void) {
    uint8_t flags = engine.layout.jis_host | (engine.layout.alt_enabled << 1) | (internal_steno << 2);
    send(M31_SAVE_FLAGS, flags, false);
}

static void reset_steno_input(void) {
    if (plover_state) {
        plover_state = 0;
        send(M31_PLOVER, 0, false);
    }
    // Held keys cannot start a second stroke after a mode or shortcut boundary.
    engine.ignored |= steno_held;
    steno_held = 0;
    memset(steno_owners, 0, sizeof(steno_owners));
    m31_chord_reset();
    m31_engine_reset();
}

static void sync_shortcut(void) {
    bool active = false;
    if (engine.base_layer == STENO) {
        for (uint8_t i = 0; i < MJI_TOKEN_COUNT; ++i) {
            const mji_token_t *t = &engine.tokens[i];
            if ((t->state == MJI_ACTIVE || t->state == MJI_PREPARED) &&
                (t->binding.hold_mods & ~MJI_SHIFT_MASK)) {
                active = true;
                break;
            }
        }
    }
    if (active && !shortcut_active) reset_steno_input();
    if (!active && shortcut_active) m31_engine_flush();
    shortcut_active = active;
}

static void set_modifier_order(uint8_t rank) {
    modifier_rank = rank;
    if (!rank) return;
    uint8_t remaining[] = {0, 1, 2, 3};
    const uint8_t factorial[] = {6, 2, 1, 1};
    --rank;
    for (unsigned i = 0; i < 4; ++i) {
        uint8_t index = rank / factorial[i];
        rank %= factorial[i];
        modifier_map[i] = remaining[index];
        for (unsigned j = index; j + 1 < 4 - i; ++j) remaining[j] = remaining[j + 1];
    }
}

static uint8_t remap_mods(uint8_t mods, bool inverse) {
    if (!modifier_rank) {
        // Swap Ctrl and GUI on each side for the macOS profile.
        return mac_host ? (mods & 0x66) | ((mods & 0x11) << 3) | ((mods & 0x88) >> 3) : mods;
    }
    uint8_t mapped = 0;
    for (unsigned i = 0; i < 4; ++i) {
        uint8_t from = inverse ? modifier_map[i] : i;
        uint8_t to = inverse ? i : modifier_map[i];
        mapped |= ((mods >> from) & 0x11) << to;
    }
    return mapped;
}

static uint8_t platform_mods(uint8_t mods) { return remap_mods(mods, false); }
static uint8_t logical_mods(uint8_t mods) { return remap_mods(mods, true); }

static void mods_output(void *context, uint8_t mods) {
    (void)context;
    uint8_t native = platform_mods(mods);
    if (native != last_mods) {
        m31_engine_record(7, 0, native, 0);
        last_mods = native;
        send(M31_MODS, native, false);
    }
}

static void capture(uint8_t code, bool down);

static void clear(void *context) {
    (void)context;
    for (unsigned code = 1; code < 256; ++code) {
        if (owners[code]) capture(code, false);
    }
    if (last_mods) m31_engine_record(7, 0, 0, 0);
    reset_steno_input();
    shortcut_active = false;
    memset(held, 0, sizeof(held));
    memset(owners, 0, sizeof(owners));
    last_mods = 0;
    send(M31_CLEAR, 0, false);
}

static mji_binding_t lookup(void *context, uint16_t pos, const mji_context_t *keys) {
    (void)context;
    mji_binding_t empty = {.hold_layer = MJI_NO_LAYER};
    if (pos >= 58) return empty;
    for (uint8_t i = 0; i < keys->layer_count; ++i) {
        uint8_t layer = keys->layers[i];
        if (layer == STENO && (keys->mods & ~MJI_SHIFT_MASK)) layer = BASE;
        if (keys->mods & MJI_SHIFT_MASK) {
            if (layer == BASE) layer = SHIFTED;
            else if (layer == NUMBER) layer = NUMBER_SHIFTED;
        }
        if (layer > STENO) continue;
        if (layer == STENO) {
            for (unsigned j = 0; j < sizeof physical_pairs / sizeof *physical_pairs; ++j)
                if (physical_pairs[j].logical == pos) return empty;
        }
        uint16_t tap = user_map[layer][pos];
        uint16_t hold = user_map[layer + 6][pos];
        if (tap == KC_TRNS && hold == KC_TRNS) continue;
        if (!hold && ((tap >= 0xe0 && tap <= 0xe7) || (tap & 0xffe0) == MO(0))) {
            hold = tap;
            tap = KC_NO;
        }
        if (tap == 0x52a2 || tap == 0x7e06) tap = MJI_STICKY_SHIFT;
        mji_binding_t b = {.tap = tap == KC_TRNS ? KC_NO : tap, .hold_layer = MJI_NO_LAYER, .layer = layer};
        if (hold >= 0xe0 && hold <= 0xe7) b.hold_mods = 1u << (hold - 0xe0);
        else if (hold && hold < 0x2000 && !(hold & 0xff))
            b.hold_mods = (hold & 0x1000) ? ((hold >> 4) & 0xf0) : (hold >> 8);
        else if ((hold & 0xffe0) == MO(0)) b.hold_layer = hold & 31;
        else if (hold != KC_TRNS) b.hold_code = hold;
        b.skip_alt = (pos >= 28 && pos <= 30) || (pos >= 40 && pos <= 43) || pos == 46;
        return b;
    }
    return empty;
}

static bool decode(void *context, uint16_t code, mji_key_t *key) {
    (void)context;
    if (code >= 0x2000) return false;
    uint8_t mods = code >> 8;
    *key = (mji_key_t){.code = code & 0xff, .mods = mods & 16 ? (mods & 15) << 4 : mods};
    return true;
}

static mji_stroke_t encode(void *context, mji_stroke_t stroke, uint8_t mods) {
    (void)context;
    bool apple_home = shortcut_home == 2 || (!shortcut_home && mac_host);
    if (apple_home && (stroke.code == KC_HOME || stroke.code == KC_END)) {
        uint8_t effective = (mods & ~stroke.clear_mods) | stroke.mods;
        bool doc = modifier_rank || shortcut_home ? (effective & logical_mods(0x88)) != 0 : (platform_mods(effective) & 0x88) != 0;
        stroke.code = stroke.code == KC_HOME ? (doc ? KC_UP : KC_LEFT) : (doc ? KC_DOWN : KC_RIGHT);
        uint8_t gui = logical_mods(0x08);
        if (doc && !modifier_rank && !shortcut_home) {
            stroke.mods &= ~0x88;
            stroke.clear_mods |= 0x88;
        } else if (doc) {
            stroke.mods &= ~logical_mods(0x88);
            stroke.clear_mods |= logical_mods(0x88);
        }
        stroke.mods |= gui;
    }
    return stroke;
}

static uint16_t consumer_usage(uint8_t code) {
    switch (code) {
        case KC_BRIU: return 0x6f;
        case KC_BRID: return 0x70;
        case KC_MUTE: return 0xe2;
        case KC_VOLU: return 0xe9;
        case KC_VOLD: return 0xea;
        case KC_MNXT: return 0xb5;
        case KC_MPRV: return 0xb6;
        case KC_MPLY: return 0xcd;
        default: return 0;
    }
}

static void capture(uint8_t code, bool down) {
    uint16_t consumer = consumer_usage(code);
    if (code) m31_engine_record(consumer ? 12 : 7, consumer ? consumer : code, last_mods, down ? 1 : 2);
}

static void raw_usage(uint8_t code, bool down) {
    uint16_t consumer = consumer_usage(code);
    if (consumer) send(M31_CONSUMER, down ? consumer : 0, down);
    else send(M31_KEY, code, down);
}

static void usage(uint8_t code, bool down) {
    capture(code, down);
    raw_usage(code, down);
}

static void tap(uint8_t code) {
    usage(code, true);
    usage(code, false);
}

static void key_output(void *context, uint8_t source, uint16_t code, bool down, uint8_t mods) {
    (void)context;
    mji_layout_config_t config = engine.layout;
    switch (code) {
        case 0x7c00:
            if (down) send(M31_BOOTLOADER, 0, false);
            return;
        case MJI_JIS:
            if (down) { config.jis_host = !config.jis_host; mji_set_layout(&engine, &config); save_flags(); }
            return;
        case MJI_ALT:
            if (down) { config.alt_enabled = !config.alt_enabled; mji_set_layout(&engine, &config); save_flags(); }
            return;
        case MJI_MEJIRO:
            if (down) {
                internal_steno = !internal_steno;
                mji_reset(&engine, engine.base_layer);
                save_flags();
            }
            return;
        case MJI_MODE:
            if (down) {
                bool entering = engine.base_layer == BASE;
                bool jp_mejiro = internal_steno && !MJI_EN_PROFILE;
                bool send_language = auto_ime && jp_mejiro && (entering || steno_sent_ime_on);
                steno_sent_ime_on = entering && send_language;
                if (entering) keyboard_language = config.language;
                if (entering && jp_mejiro) config.language = MJI_JAPANESE;
                if (!entering) config.language = keyboard_language;
                mji_reset(&engine, entering ? STENO : BASE);
                if (config.language != engine.layout.language) mji_set_layout(&engine, &config);
                if (send_language) tap(config.language == MJI_JAPANESE ? KC_LNG1 : KC_LNG2);
                if (entering) m31_engine_flush();
            }
            return;
        case KC_LNG1: case KC_LNG2:
            if (down) {
                config.language = code == KC_LNG1 ? MJI_JAPANESE : MJI_ENGLISH;
                mji_set_layout(&engine, &config);
                tap(conversion_keys ? (code == KC_LNG1 ? KC_INT4 : KC_INT5) : code);
            }
            return;
    }

    bool zeros = code == MJI_00 || code == MJI_000;
    if (code > 255 && !zeros) return;
    if (down) {
        if (zeros) {
            if (owners[KC_0]) usage(KC_0, false);
            mods_output(NULL, mods);
            tap(KC_0);
            if (code == MJI_000) tap(KC_0);
            code = KC_0;
        }
        held[source] = code;
        mods_output(NULL, mods);
        if (!owners[code]++ || zeros) usage(code, true);
    } else {
        code = held[source];
        if (!code) return;
        if (owners[code] && !--owners[code]) usage(code, false);
        held[source] = 0;
    }
    mods_output(NULL, mods);
}

bool m31_steno_jis(void) {
    return engine.layout.jis_host;
}

static void raw_mods(uint8_t mods) {
    last_mods = mods;
    send(M31_MODS, mods, false);
}

static void raw_tap(uint8_t code) {
    raw_usage(code, true);
    raw_usage(code, false);
}

static void steno_tap(uint16_t code, bool force_jis) {
    mji_key_t key;
    if (!decode(NULL, code, &key)) return;
    mji_layout_config_t layout = engine.layout;
    layout.alt_enabled = false;
    if (force_jis) layout.jis_host = true;
    mji_stroke_t stroke = mji_layout_resolve(&layout, key, STENO, 0);
    if (force_jis) {
        // Shift+0 is the physical kana を key on a JIS host.
        if (code == 0x0227) stroke = (mji_stroke_t){KC_0, 2, 0};
        stroke.clear_mods = UINT8_MAX;
    }
    uint8_t saved = last_mods;
    stroke.mods = logical_mods(stroke.mods);
    stroke.clear_mods = logical_mods(stroke.clear_mods);
    uint8_t logical_saved = logical_mods(saved);
    stroke = encode(NULL, stroke, logical_saved);
    raw_mods(platform_mods((logical_saved & ~stroke.clear_mods) | stroke.mods));
    raw_tap((uint8_t)stroke.code);
    raw_mods(saved);
    if (steno_gap) send(M31_STENO_GAP, steno_gap, false);
}

void m31_steno_tap(uint16_t code) { steno_tap(code, false); }
void m31_steno_jis_tap(uint16_t code) { steno_tap(code, true); }

void m31_steno_ascii_tap(uint16_t code) {
    uint8_t mods = code >> 8;
    uint8_t saved = last_mods;
    if (mods) raw_mods(saved | mods);
    raw_tap((uint8_t)code);
    if (mods) raw_mods(saved);
    if (steno_gap) send(M31_STENO_GAP, steno_gap, false);
}

void m31_replay_begin(void) {
    replay_saved_mods = last_mods;
    memset(replay_down, 0, sizeof(replay_down));
    last_mods = 0;
    send(M31_CLEAR, 0, false);
}

void m31_replay_hid(uint16_t page, uint16_t usage_code, uint8_t mods, uint8_t kind) {
    raw_mods(mods);
    if (kind == 0) return;
    bool down = kind == 1;
    if (page == 7 && usage_code < 256) {
        send(M31_KEY, usage_code, down);
        replay_down[usage_code] = down;
    } else if (page == 12) send(M31_CONSUMER, down ? usage_code : 0, down);
    else if (page == 1) send(M31_SYSTEM, down ? usage_code : 0, down);
}

void m31_replay_end(void) {
    for (unsigned code = 1; code < 256; ++code) {
        if (replay_down[code]) send(M31_KEY, code, false);
    }
    send(M31_CONSUMER, 0, false);
    send(M31_SYSTEM, 0, false);
    send(M31_CLEAR, 0, false);
    raw_mods(replay_saved_mods);
    for (unsigned code = 1; code < 256; ++code) {
        if (owners[code]) raw_usage(code, true);
    }
}

// The factory image and live input share the Studio's logical key coordinates.
void m31_factory_map(uint8_t *bytes) {
    for (uint8_t layer = 0; layer < 12; ++layer) {
        for (uint8_t pos = 0; pos < 58; ++pos) {
            uint16_t code = KC_NO;
            if (pos < 48 && layer % 6 != STENO) {
                key_binding_t pair = bindings[layer % 6][pos / 12][pos % 12];
                code = layer < 6 ? pair.tap : pair.hold;
            } else if (pos == 29) {
                code = layer == STENO ? MJI_MODE : MO(NUMBER);
            } else if (layer == STENO) {
                code = m31_factory_steno_code(pos);
            }
            *bytes++ = (uint8_t)code;
            *bytes++ = (uint8_t)(code >> 8);
        }
    }
}

void m31_init(void) {
    m31_factory_map((uint8_t *)user_map);
    m31_set_repeat(false, 200, 30);
    auto_ime = true;
    steno_gap = 0;
    conversion_keys = false;
    shortcut_home = 0;
    set_modifier_order(0);
    m31_engine_init();
    m31_set_first_up(true);
    mji_callbacks_t cb = {.lookup = lookup, .key = key_output, .mods = mods_output, .clear = clear, .decode = decode, .encode = encode};
    // Factory timing in milliseconds, from the production Mejiro31 config.h.
    mji_timing_t timing = {.combo_ms = 100, .continuation_ms = 50, .long_hold_ms = 500};
    mji_init(&engine, physical_pairs, sizeof physical_pairs / sizeof *physical_pairs, timing, BASE, cb, NULL);
    mji_layout_config_t layout = {
        .maps = {MJI_LAYOUT_MAP(mji_layout_graphite), MJI_LAYOUT_MAP(mji_layout_qwerty)},
        .alt_layers = (1u << BASE) | (1u << SHIFTED),
        .literal_symbol_layers = (1u << SHIFTED) | (1u << NUMBER_SHIFTED),
        .language = MJI_ENGLISH, .alt_enabled = true, .jis_host = false,
    };
    internal_steno = true;
    steno_sent_ime_on = false;
    keyboard_language = MJI_ENGLISH;
    mac_host = false;
    mji_set_layout(&engine, &layout);
}

void m31_set_mac(bool mac) {
    if (!engine.physical && !engine.event_count) mac_host = mac;
}

// Returns true when the dedicated steno path consumed this physical edge.
static bool route_steno(uint8_t pos, bool pressed, uint32_t ms) {
    uint64_t mask = UINT64_C(1) << pos;
    if (engine.base_layer != STENO || (engine.ignored & mask)) return false;
    uint8_t key = m31_steno_usage(user_map[STENO][pos]);
    if (!key) return false;
    if (pressed) {
        if (shortcut_active || (engine.physical & mask)) return false;
        for (uint8_t i = 0; i < MJI_TOKEN_COUNT; ++i) {
            const mji_token_t *t = &engine.tokens[i];
            if ((t->state == MJI_ACTIVE || t->state == MJI_PREPARED) &&
                t->binding.hold_layer != MJI_NO_LAYER) return false;
        }
        steno_held |= mask;
        engine.physical |= mask;
    } else {
        if (!(steno_held & mask) || engine.owner[pos]) return false;
        steno_held &= ~mask;
        engine.physical &= ~mask;
    }
    if (pressed ? steno_owners[key]++ != 0 : --steno_owners[key] != 0) return true;
    if (internal_steno) {
        m31_chord_key(key, pressed, ms);
    } else {
        uint64_t plover_bit = UINT64_C(1) << (64 - key);
        if (pressed) plover_state |= plover_bit;
        else plover_state &= ~plover_bit;
        send(M31_PLOVER, plover_state, false);
    }
    return true;
}

void m31_event(uint8_t row, uint8_t col, bool pressed, uint32_t ms, m31_emit_fn emit, void *context) {
    static const uint16_t wired[] = {0xfff, 0xfff, 0x70, 0xf0};
    if (row >= 4 || col >= 12 || !(wired[row] & (1u << col))) return;
    sink = emit;
    sink_context = context;
    uint8_t pos = row * 12 + col;
    sync_shortcut();
    if (!route_steno(pos, pressed, ms)) {
        if (engine.base_layer == STENO && internal_steno && pressed) { m31_repeat_interrupt(); m31_engine_reset(); }
        mji_event(&engine, pos, pressed, ms);
        sync_shortcut();
    }
    sink = NULL;
    sink_context = NULL;
}

void m31_tick(uint32_t ms, m31_emit_fn emit, void *context) {
    sink = emit;
    sink_context = context;
    m31_chord_tick(ms);
    mji_tick(&engine, ms);
    sync_shortcut();
    sink = NULL;
    sink_context = NULL;
}

// Invoked only on the input core, between two samples.
void m31_configure(const uint8_t *image, m31_emit_fn emit, void *context) {
    sink = emit;
    sink_context = context;
    memcpy(user_map, image + 16, sizeof user_map);
    internal_steno = (image[0] & 4) != 0;
    m31_engine_set_stroke_delay(image[0] >> 3);
    m31_engine_set_release_symbols((image[3] >> 1) & 15);
    shortcut_home = (image[3] >> 5) & 3;
    conversion_keys = (image[3] & 0x80) != 0;
    set_modifier_order((image[1] >> 5) | ((image[2] >> 5) << 3));
    mji_layout_config_t layout = engine.layout;
    layout.jis_host = (image[0] & 1) != 0;
    layout.alt_enabled = (image[0] & 2) != 0;
    layout.maps[0] = web_layouts[image[1] & 31];
    layout.maps[1] = web_layouts[image[2] & 31];
    mji_set_layout(&engine, &layout);
    engine.timing = (mji_timing_t){image[4] | image[5] << 8, image[6] | image[7] << 8,
                                   image[8] | image[9] << 8};
    m31_set_first_up((image[3] & 1) != 0);
    uint8_t options = image[10];
    uint8_t host = (options >> 1) & 3;
    mac_host = host == 0 ? MJI_MAC_DEFAULT : host == 2;
    auto_ime = (options & 0x10) == 0;
    steno_gap = steno_gaps[options >> 6];
    m31_engine_set_output((options & 8) != 0, (options & 0x20) != 0);
    m31_set_repeat((image[10] & 1) != 0, image[12] | image[13] << 8, image[14] | image[15] << 8);
    sink = NULL;
    sink_context = NULL;
}

void m31_pause(m31_emit_fn emit, void *context) {
    sink = emit;
    sink_context = context;
    mji_reset(&engine, engine.base_layer);
    sink = NULL;
    sink_context = NULL;
}
