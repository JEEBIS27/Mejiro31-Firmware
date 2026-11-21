#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["rp2040py==1.0.0b2"]
# ///
"""Power-cycle the actual UF2 with only emulated flash preserved.

Run with uv run --script tests/uf2_persistence.py mejiro31-rmk.uf2.
"""

import argparse
import asyncio
from pathlib import Path

from rp2040_fixture import fix_emulated_core1_irq
from uf2_smoke import ALL_UP, BOOTROM_B1, ConsoleLogger, Host, LogLevel, Matrix, Simulator, load_uf2


async def cycle(path, saved_flash, internal, toggle):
    sim = Simulator()
    chip = sim.rp2040
    chip.set_core1_enabled(True)
    chip.logger = ConsoleLogger(LogLevel.ERROR)
    chip.load_bootrom(BOOTROM_B1)
    if saved_flash is None:
        load_uf2(path, chip)
    else:
        chip.flash[:] = saved_flash
    chip.core.pc = 0x10000000
    matrix = Matrix(chip)
    host = Host(chip.usb_ctrl)
    sim.bind_loop()
    runner = asyncio.create_task(sim.execute())

    async def wait(ms):
        deadline = sim.clock.nanos + ms * 1_000_000
        while sim.clock.nanos < deadline:
            if runner.done():
                await runner
                raise RuntimeError("emulator stopped before USB input completed")
            await asyncio.sleep(0)

    async def edge(key, down, ms=25):
        matrix.set(key, down)
        await wait(ms)

    async def tap(key):
        await edge(key, True)
        await edge(key, False)

    try:
        for _ in range(500):
            if host.control == "ready" and {1, 2, 3}.issubset(host.pages):
                break
            await wait(4)
        assert chip.core1_running and {1, 2, 3}.issubset(host.pages), "USB failed to enumerate"
        fix_emulated_core1_irq(chip)
        host.reports.clear()
        await tap(29)  # Enter steno; only the internal backend turns on the IME.
        assert host.reports == ([(0, (144,)), ALL_UP] if internal else []), host.reports
        host.plover.clear()
        host.reports.clear()
        if internal:
            await edge(14, True)
            await edge(16, True)
            await edge(14, False)
            await edge(16, False)
            assert host.reports == [(0, (14,)), ALL_UP, (0, (4,)), ALL_UP], host.reports
            assert not host.plover
        else:
            await tap(1)  # Plover's S1
            assert host.plover == [b"\x80" + bytes(7), bytes(8)], host.plover
            assert not host.reports
        await tap(29)  # Return to ordinary typing.
        if toggle:
            # Select the other backend using NUMBER + top left, as on QMK.
            await edge(29, True, 340)
            await tap(0)
            await edge(29, False)
            await wait(100)
        return bytes(chip.flash)
    finally:
        sim.stop()
        await runner


async def check(path):
    external = await cycle(path, None, internal=True, toggle=True)
    restored = await cycle(path, external, internal=False, toggle=True)
    await cycle(path, restored, internal=True, toggle=False)
    print("PASS: two UF2 cold reboots; external Plover selection and restored internal selection persisted")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("uf2", type=Path)
    asyncio.run(asyncio.wait_for(check(args.parse_args().uf2), timeout=150))
