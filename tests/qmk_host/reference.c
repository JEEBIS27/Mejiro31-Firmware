// SPDX-License-Identifier: GPL-2.0-or-later
// Unmodified QMK production keymap and input adapter. Fake the clock, matrix
// edges, EEPROM and host only. Emit each changed host state, even multiple
// changes in the same scan (a tap cannot disappear between snapshots).
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include "report.h"
#include "keymaps/jp_default/keymap.c"

struct stub_keymap_config keymap_config;
int vial_unlocked, vial_unlock_in_progress;

static uint32_t clock_ms, settings = UINT32_MAX, timing;
static uint8_t mods, sent_mods;
static bool mac_profile;
static bool keys[256];
static uint16_t consumer, system_control;

static void keyboard_report(void) {
    printf("%" PRIu32 " K %u", clock_ms, mods);
    for (unsigned i = 0; i < 256; ++i)
        if (keys[i]) printf(" %u", i);
    puts("");
    sent_mods = mods;
}

void send_keyboard_report(void) {
    if (mods != sent_mods) keyboard_report();
}
void host_consumer_send(uint16_t value) {
    if (value != consumer) printf("%" PRIu32 " C %u\n", clock_ms, value);
    consumer = value;
}
void host_system_send(uint16_t value) {
    if (value != system_control) printf("%" PRIu32 " S %u\n", clock_ms, value);
    system_control = value;
}
static void key(uint8_t code, bool down) {
    if (IS_CONSUMER_KEYCODE(code))
        host_consumer_send(down ? KEYCODE2CONSUMER(code) : 0);
    else if (IS_SYSTEM_KEYCODE(code))
        host_system_send(down ? KEYCODE2SYSTEM(code) : 0);
    else if (keys[code] != down) {
        keys[code] = down;
        keyboard_report();
    }
}
void register_code(uint8_t code) { key(code, true); }
void unregister_code(uint8_t code) { key(code, false); }
void tap_code16(uint16_t code) {
    assert(code <= 255);
    register_code(code);
    unregister_code(code);
}
void clear_keyboard(void) {
    bool changed = sent_mods != 0;
    for (unsigned i = 0; i < 256; ++i) changed |= keys[i];
    memset(keys, 0, sizeof(keys));
    mods = 0;
    if (changed) keyboard_report();
    host_consumer_send(0);
    host_system_send(0);
}
void set_mods(uint8_t value) { mods = value; }
uint8_t get_mods(void) { return mods; }
void set_weak_mods(uint8_t value) { (void)value; }
void set_oneshot_mods(uint8_t value) { (void)value; }
void clear_oneshot_mods(void) {}
void layer_clear(void) {}
void default_layer_set(layer_state_t layer) { (void)layer; }
void reset_keyboard(void) { puts("bootloader"); }
uint32_t timer_read32(void) { return clock_ms; }
os_variant_t detected_host_os(void) { return mac_profile ? OS_MACOS : OS_LINUX; }
uint32_t eeconfig_read_user(void) { return settings; }
void eeconfig_update_user(uint32_t value) { settings = value; }
uint32_t eeconfig_read_kb(void) { return timing; }
void eeconfig_update_kb(uint32_t value) { timing = value; }
bool via_eeprom_is_valid(void) { return false; }
void eeprom_read_block(void *dest, const void *addr, size_t len) {
    (void)addr;
    memset(dest, 0xff, len);
}
uint16_t keycode_at_keymap_location(uint8_t layer, uint8_t row, uint8_t col) {
    assert(layer < 16 && row < 4 && col < 12);
    return keymaps[layer][row][col];
}
// Model the default US send-string host output. The QMK stroke, ROMAJI,
// IME glyph and JIS conversion paths themselves are linked unmodified.
void send_char(char c) {
    const char *plain   = "1234567890-=[]\\;'`,./ ";
    const char *shifted = "!@#$%^&*()_+{}|:\"~<>?";
    const uint8_t usages[] = {
        KC_1, KC_2, KC_3, KC_4, KC_5, KC_6, KC_7, KC_8, KC_9, KC_0,
        KC_MINS, KC_EQL, KC_LBRC, KC_RBRC, KC_BSLS, KC_SCLN, KC_QUOT,
        KC_GRV, KC_COMM, KC_DOT, KC_SLSH, KC_SPC
    };
    uint8_t usage;
    bool shift = false;
    if (c >= 'a' && c <= 'z') usage = KC_A + (c - 'a');
    else if (c >= 'A' && c <= 'Z') { usage = KC_A + (c - 'A'); shift = true; }
    else {
        const char *match = strchr(plain, c);
        if (match) usage = usages[match - plain];
        else {
            match = strchr(shifted, c);
            assert(match);
            usage = usages[match - shifted];
            shift = true;
        }
    }
    if (shift) { set_mods(get_mods() | MOD_BIT(KC_LSFT)); send_keyboard_report(); }
    tap_code16(usage);
    if (shift) { set_mods(get_mods() & ~MOD_BIT(KC_LSFT)); send_keyboard_report(); }
}

void host_plover_hid_send(report_plover_hid_t *report) {
    assert(report->report_id == 0x50);
    printf("%" PRIu32 " P ", clock_ms);
    for (unsigned i = 0; i < sizeof(report->data); ++i) printf("%02x", report->data[i]);
    puts("");
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--pairs") == 0) {
        for (size_t i = 0; i < sizeof physical_pairs / sizeof physical_pairs[0]; ++i)
            printf("%u %u\n", physical_pairs[i].a, physical_pairs[i].b);
        return 0;
    }
    mac_profile = argc == 2 && strcmp(argv[1], "--mac") == 0;
    keyboard_post_init_user();
    for (int i = 1; i < argc; ++i)
        if (!strcmp(argv[i], "--all-up")) mejiro_first_up_chord_send = false;
    assert(ready && input.timing.combo_ms == 100 && input.timing.continuation_ms == 50 &&
           input.timing.long_hold_ms == 500);
    unsigned row, col, down;
    while (scanf("%" SCNu32 " %u %u %u", &clock_ms, &row, &col, &down) == 4) {
        if (row == 4) {
            matrix_scan_user();
        } else {
            keyrecord_t record = {.event = {.key = {.row = row, .col = col}, .pressed = down}};
            pre_process_record_user(0, &record);
        }
    }
    return 0;
}
