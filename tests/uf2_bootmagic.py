#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["rp2040py==1.0.0b2"]
# ///
"""Observe the RP2040 ROM USB boot call made by the release UF2."""
import asyncio
import sys
from pathlib import Path
from uf2_smoke import BOOTROM_B1, Matrix, Simulator, load_uf2


async def check(path):
    sim = Simulator()
    chip = sim.rp2040
    chip.set_core1_enabled(True)
    chip.load_bootrom(BOOTROM_B1)
    load_uf2(path, chip)
    # Put a Thumb breakpoint on the B1 ROM's published USB boot entry point.
    # The flash and the GPIO sampling in the application remain unchanged.
    table = chip.read_uint16(0x14)
    while chip.read_uint16(table) != int.from_bytes(b"UB", "little"):
        assert chip.read_uint16(table), "USB boot routine missing from ROM"
        table += 4
    addr = chip.read_uint16(table + 2) & ~1
    shift = (addr & 2) * 8
    word = chip.bootrom[addr // 4]
    chip.bootrom[addr // 4] = (word & ~(0xffff << shift)) | (0xbe31 << shift)
    calls = []
    def hit(code):
        calls.append((code, *chip.core.registers[:2]))
        sim.stop()

    chip.on_break = hit
    flash = bytes(chip.flash)
    chip.core.pc = 0x10000000
    Matrix(chip).set(0, True)
    sim.bind_loop()
    await asyncio.wait_for(sim.execute(), timeout=10)
    assert calls == [(0x31, 0, 0)], calls
    assert flash == bytes(chip.flash)
    print(f"PASS {path}: held top-left enters ROM USB boot with MSC enabled; flash preserved")


async def main():
    for filename in sys.argv[1:]:
        await check(Path(filename))


if __name__ == "__main__":
    asyncio.run(main())
