#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["rp2040py==1.0.0b2"]
# ///
"""Boot the release UF2 on two virtual RP2040 cores and press physical switches.

Run with: uv run --script tests/uf2_smoke.py mejiro31-rmk.uf2
The default image is the normal (non-Mac), JP factory build.
"""
import argparse
import asyncio
from pathlib import Path
import struct

from rp2040_fixture import fix_emulated_core1_irq
from rp2040py.device.bootrom import BOOTROM_B1
from rp2040py.device.load_flash import load_uf2
from rp2040py.gpio_pin import GPIOPinState
from rp2040py.simulator import Simulator
from rp2040py.utils.logging import ConsoleLogger, LogLevel

# Test fixture wires are from QMK's keyboard.json, independent of the UF2.
ROWS = [9, 10, 11, 12]
COLS = [25, 24, 23, 22, 21, 20, 8, 7, 6, 5, 4, 0]
# QMK jp_default, English Graphite and US host, observed as (mods, usage).
TOP = [53, 5, 15, 7, 26, 29, 52, 9, 18, 24, 13, 51]
BOTTOM = [None, 20, 27, 16, 6, 25, 14, 19, 55, 45, 56, 49]
SINGLES = {p: (0, usage) for p, usage in enumerate(TOP + BOTTOM) if usage is not None}
SINGLES.update({12: (8, 0), 28: (0, 44), 29: (0, 144), 30: (0, 40),
                40: (4, 0), 41: (1, 0), 42: (0, 145), 43: (0, 144)})
ALL_UP = (0, ())


class Matrix:
    def __init__(self, chip):
        self.gpio = chip.gpio
        self.closed = set()
        self.scanned = set()
        for r, pin in enumerate(ROWS):
            def update(new, old, row=r):
                if new == GPIOPinState.LOW:
                    self.scanned.add(row)
                self.update_lines()
            self.gpio[pin].add_listener(update)

    def update_lines(self):
        # A closed switch with its row sinking current pulls its column low.
        for r, c in self.closed:
            if self.gpio[ROWS[r]].value == GPIOPinState.LOW:
                self.gpio[COLS[c]].set_input_value(False)
            elif not any(other_c == c and self.gpio[ROWS[other_r]].value == GPIOPinState.LOW
                         for other_r, other_c in self.closed):
                self.gpio[COLS[c]].release_input()

    def set(self, pos, down):
        r, c = divmod(pos, 12)
        if down:
            self.closed.add((r, c))
        else:
            self.closed.remove((r, c))
            self.gpio[COLS[c]].release_input()
        self.update_lines()


class Host:
    def __init__(self, usb):
        self.usb = usb
        self.device = self.config = self.hid = b""
        self.reports = []
        self.plover = []
        self.hid_lengths = {}
        self.pages = set()
        self.control = "device"
        usb.on_usb_enabled = usb.reset_device
        usb.on_reset_received = lambda: self.setup(0x80, 6, 0x0100, 18)
        usb.on_endpoint_read = self.out_ready
        self.studio_replies = []
        self.studio_ready = False
        usb.on_endpoint_write = self.receive

    def out_ready(self, ep, size):
        if ep == 0:
            self.usb.endpoint_read_done(0, b"")
        elif ep == 1:
            # rp2040py claims an armed OUT buffer even with no host token.
            # Keep AVAIL set until endpoint_read_done actually delivers data.
            # Embassy checks AVAIL to decide whether there is a received report.
            ctrl = 0x80 + 8 * ep + 4
            ram = self.usb.rp2040.usb_dpram
            ram[ctrl + 1] |= 4
            self.studio_ready = True

    def setup(self, flags, request, value, length, interface=0):
        self.usb.send_setup_packet(struct.pack("<BBHHH", flags, request, value, interface, length))

    def receive(self, ep, data):
        data = bytes(data)
        if ep == 3:
            self.studio_replies.append(data)
            return
        if ep == 2:
            assert len(data) == 9 and data[0] == 0x50, data
            self.plover.append(data[1:])
            return
        if ep == 1:
            self.pages.add(data[0])
            if data[0] == 1:
                assert len(data) == 34
                bits = int.from_bytes(data[2:], "little")
                self.reports.append((data[1], tuple(i for i in range(256) if bits & (1 << i))))
            return
        if ep != 0 or not data:
            return
        if self.control == "device":
            assert len(data) == 18 and data[1] == 1
            assert struct.unpack_from("<HH", data, 8) == (0x2784, 0x0001)
            self.device = data
            self.control = "config"
            self.setup(0x80, 6, 0x0200, 255)
        elif self.control == "config":
            self.config += data
            if len(self.config) == int.from_bytes(self.config[2:4], "little"):
                endpoints = {}
                interface = None
                offset = 0
                while offset < len(self.config):
                    size, kind = self.config[offset:offset + 2]
                    assert size >= 2 and offset + size <= len(self.config)
                    desc = self.config[offset:offset + size]
                    if kind == 4:
                        interface = desc[2]
                        assert desc[5] == 3  # USB HID class
                    elif kind == 0x21:
                        self.hid_lengths[interface] = int.from_bytes(desc[7:9], "little")
                    elif kind == 5:
                        endpoints.setdefault(interface, set()).add(tuple(desc[2:]))
                    offset += size
                assert endpoints == {0: {(0x81, 3, 64, 0, 1)}, 1: {(0x82, 3, 9, 0, 1)},
                                     2: {(0x83, 3, 32, 0, 1), (0x01, 3, 32, 0, 1)}}, endpoints
                self.control = "hid"
                self.setup(0x81, 6, 0x2200, self.hid_lengths[0])
        elif self.control in ("hid", "plover_hid", "studio_hid"):
            interface = {"hid": 0, "plover_hid": 1, "studio_hid": 2}[self.control]
            self.hid += data
            if len(self.hid) == self.hid_lengths[interface]:
                if interface == 0:
                    assert all(bytes([0x85, report_id]) in self.hid for report_id in (1, 2, 3))
                    self.hid = b""
                    self.control = "plover_hid"
                    self.setup(0x81, 6, 0x2200, self.hid_lengths[1], 1)
                elif interface == 1:
                    # Plover vendor page, application usage, report ID, 64 one-bit fields.
                    assert self.hid == bytes.fromhex(
                        "0650ff0a564ca10185501500250175019540050a1900293f8102c0")
                    self.control = "studio_hid"
                    self.hid = b""
                    self.setup(0x81, 6, 0x2200, self.hid_lengths[2], 2)
                else:
                    assert self.hid.startswith(bytes.fromhex("0660ff0961a101"))
                    self.control = "ready"
                    self.setup(0, 9, 1, 0)



async def check(path, all_up):
    sim = Simulator()
    chip = sim.rp2040
    chip.set_core1_enabled(True)
    chip.logger = ConsoleLogger(LogLevel.ERROR)
    chip.load_bootrom(BOOTROM_B1)
    load_uf2(path, chip)
    chip.core.pc = 0x10000000
    matrix = Matrix(chip)
    host = Host(chip.usb_ctrl)
    sim.bind_loop()
    runner = asyncio.create_task(sim.execute())

    async def wait_ms(duration):
        deadline = sim.clock.nanos + duration * 1_000_000
        while sim.clock.nanos < deadline:
            if runner.done():
                await runner
                raise RuntimeError("simulation stopped")
            await asyncio.sleep(0)

    async def edge(pos, down):
        matrix.set(pos, down)
        await wait_ms(18)

    async def tap(pos, mods, usage):
        start = len(host.reports)
        await edge(pos, True)
        await edge(pos, False)
        expected = [(mods, (usage,) if usage else ()), ALL_UP]
        assert host.reports[start:] == expected, (pos, expected, host.reports[start:])

    try:
        for _ in range(250):
            if host.pages == {1, 2, 3} and host.plover:
                break
            await wait_ms(2)
        assert chip.core1_running and host.control == "ready" and host.pages == {1, 2, 3}
        fix_emulated_core1_irq(chip)
        assert host.reports == [ALL_UP], host.reports
        for pos, (mods, usage) in sorted(SINGLES.items()):
            await tap(pos, mods, usage)
            if pos == 29:  # Return immediately from the steno entry mode.
                await tap(pos, 0, 145)
        assert matrix.scanned == {0, 1, 2, 3}
        # LANG1 on the last thumb selected Japanese QWERTY. E+C resolves to D.
        for shifted in (False, True):
            start = len(host.reports)
            if shifted:
                await edge(28, True)  # Space held as Shift
            await edge(3, True)
            await edge(15, True)
            await edge(3, False)
            await edge(15, False)
            if shifted:
                await edge(28, False)
            expected = ([(2, ())] if shifted else []) + [(2 if shifted else 0, (7,))]
            expected += ([(2, ())] if shifted else []) + [ALL_UP]
            assert host.reports[start:] == expected, (shifted, expected, host.reports[start:])
        # JP layout is active. Physical K+A should type "ka" on the first release.
        await tap(29, 0, 144)
        start = len(host.reports)
        await edge(14, True)
        await edge(16, True)
        assert host.reports[start:] == []
        await edge(14, False)
        ka = [(0, (14,)), ALL_UP, (0, (4,)), ALL_UP]
        assert host.reports[start:] == ([] if all_up else ka)
        await edge(16, False)
        assert host.reports[start:] == ka

        async def chord(positions, expected):
            start = len(host.reports)
            for pos in positions:
                await edge(pos, True)
            for pos in positions:
                await edge(pos, False)
            assert host.reports[start:] == expected, (positions, host.reports[start:])

        # QMK issue #6: exercise registered-verb resolution on the RP2040,
        # including the adapter's preview and the resulting Undo.
        await chord((14, 15, 16, 40, 42, 11), [
            report for letter in "ganbattekudasai"
            for report in ((0, (ord(letter) - ord("a") + 4,)), ALL_UP)
        ])
        await chord((6,), [(0, (42,)), ALL_UP] * 9)
        await chord((14, 16), ka)
        def pressed(romaji):
            return [report for letter in romaji
                    for report in ((0, (ord(letter) - ord("a") + 4,)), ALL_UP)]

        # Physical # and thumb chords now select conversion functions.
        for keys, usage in [((0, 30), 63), ((0, 28), 64), ((0, 28, 30), 65)]:
            await chord(keys, [(0, (usage,)), ALL_UP])
        await chord((28, 41, 43), pressed("he"))
        await chord((28, 41, 30, 42), pressed("ka"))
        backspace = [(0, (42,)), ALL_UP]
        await chord((2, 14, 16, 20, 19, 11), pressed("hanasu"))
        await chord((16, 5, 11), backspace + pressed("shiteomou"))
        await chord((6,), backspace * 5 + pressed("su"))
        await tap(29, 0, 144)
        # Start a fresh phrase. Explicit 引き継ぎ must survive できる without
        # any Backspace or replacement reports, under either release policy.
        await tap(29, 0, 144)
        await chord((2, 14, 4, 28, 40, 41, 21), pressed("hiki"))  # TKIntk-K
        await chord((2, 5, 28, 40, 41, 21, 20), pressed("tsugi"))  # TUntk-KN
        await chord((2, 15, 4, 16, 11), pressed("dekiru"))  # TNIA-*
        await tap(29, 0, 144)
        # KAtk- defers っ. The first Repeat flushes it, and the next Repeat
        # copies the whole two-kana result without counting っ a second time.
        await tap(29, 0, 144)
        await chord((14, 16, 40, 41), pressed("ka"))
        await chord((0,), pressed("ltsuka"))
        await chord((6,), backspace * 2)
        # Undo restores the pending っ, so the next Repeat must flush it again.
        await chord((0,), pressed("ltsuka"))
        await chord((0,), pressed("ltsuka"))
        await chord((6,), backspace * 2)
        await chord((6,), backspace * 2)
        await chord((6,), backspace)
        await tap(29, 0, 144)
        # Select the external backend using the factory Number-layer binding.
        await edge(29, True)
        await wait_ms(310)
        await edge(0, True)
        await edge(0, False)
        await edge(29, False)
        await edge(29, True)
        await edge(29, False)
        start = len(host.reports)
        assert host.plover == [bytes(8)]
        for pos, down in [(14, True), (16, True), (14, False), (16, False)]:
            await edge(pos, down)
        assert host.plover[1:] == [bytes([b]) + bytes(7) for b in (0x20, 0x22, 2, 0)]
        assert len(host.reports) == start
        # Exit with a Plover key held. QMK sends an all-up before normal typing.
        await edge(14, True)
        await edge(29, True)
        await edge(29, False)
        await edge(14, False)
        assert host.plover[-2:] == [b"\x20" + bytes(7), bytes(8)]
        await tap(3, 0, 8)  # Japanese QWERTY E.
        print("PASS: UF2 USB enumeration, 31 keys, normal combos/Tap-Hold, "
              "internal KA, postfix rewrite/Undo, explicit hikitsugidekiru, sokuon Repeat/Undo, "
              "external Plover HID and held-key mode exit")

    finally:
        sim.stop()
        await runner


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("uf2", type=Path)
    args.add_argument("--all-up", action="store_true")
    options = args.parse_args()
    asyncio.run(asyncio.wait_for(check(options.uf2, options.all_up), timeout=90))
