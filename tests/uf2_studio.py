#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["rp2040py==1.0.0b2"]
# ///
"""Run the actual Studio page in Chromium (Electron) against a cold-bootable UF2."""
import argparse
import asyncio
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import struct
import zlib
from pathlib import Path
import tempfile
import threading

from rp2040_fixture import fix_emulated_core1_irq
from uf2_smoke import ALL_UP, BOOTROM_B1, ConsoleLogger, Host, LogLevel, Matrix, Simulator, load_uf2


class Board:
    def __init__(self, uf2):
        self.uf2 = uf2
        self.sim = None
        self.cut = False

    async def wait(self, ms):
        end = self.sim.clock.nanos + ms * 1_000_000
        while self.sim.clock.nanos < end:
            if self.runner.done():
                await self.runner
                raise RuntimeError("UF2 stopped")
            await asyncio.sleep(0)

    async def boot(self, flash=None):
        if self.sim:
            self.sim.stop()
            await self.runner
        self.sim = Simulator()
        chip = self.sim.rp2040
        chip.set_core1_enabled(True)
        chip.logger = ConsoleLogger(LogLevel.ERROR)
        chip.load_bootrom(BOOTROM_B1)
        if flash is None:
            load_uf2(self.uf2, chip)
        else:
            chip.flash[:] = flash
        chip.core.pc = 0x10000000
        self.matrix, self.host = Matrix(chip), Host(chip.usb_ctrl)
        self.sim.bind_loop()
        self.runner = asyncio.create_task(self.sim.execute())
        for _ in range(500):
            if self.host.control == "ready" and self.host.studio_ready and self.host.plover:
                break
            await self.wait(3)
        assert self.host.studio_ready and self.host.control == "ready"
        fix_emulated_core1_irq(chip)

    async def request(self, packet):
        assert len(packet) == 32 and self.host.studio_ready, packet
        self.host.studio_ready = False
        self.host.usb.endpoint_read_done(1, bytes(packet))
        for _ in range(300):
            if self.host.studio_replies:
                break
            await self.wait(2)
        assert self.host.studio_replies, ("no HID reply", packet)
        return list(self.host.studio_replies.pop(0))

    async def edge(self, pos, down, ms=20):
        self.matrix.set(pos, down)
        await self.wait(ms)

    async def outputs(self, first, repeat):
        reports = self.host.reports
        reports.clear()
        await self.edge(1, True)
        await self.edge(1, False)
        assert reports == [(0,(63,)), ALL_UP], ("custom tap F6",reports)
        reports.clear()
        await self.edge(1, True, 260)
        assert reports == [((1 if first else 8),())], ("host-specific Ctrl/GUI",reports)
        await self.edge(1, False)
        assert reports[-1] == ALL_UP
        await self.edge(29, True)
        await self.edge(29, False)
        reports.clear()
        await self.edge(14, True)
        await self.edge(16, True)
        await self.edge(14, False)
        z = [(0,(29,)), ALL_UP]
        assert reports == (z if first else []), ("first-release",reports)
        await self.edge(16, False)
        assert reports == z, ("all-released",reports)
        reports.clear()
        await self.wait(550)
        await self.edge(14, True)
        await self.edge(16, True, 55)
        assert reports == [], ("before-delay",reports)
        await self.wait(50)
        assert reports == (z if repeat else []), ("first repeat",reports)
        await self.wait(80)
        count = len(reports)//2
        assert (3 <= count <= 4) if repeat else count == 0, reports
        assert reports == z*count
        await self.edge(14, False)
        await self.edge(16, False)
        await self.wait(120)
        assert reports == z*(count if repeat else 1), ("release",reports)
        await self.edge(29, True)
        await self.edge(29, False)

    async def report(self, op, offset=0, count=0, tag=0, payload=b"", status=0):
        packet = bytearray(32)
        struct.pack_into("<BBBBHBB", packet, 0, 250, 3, op, 0, offset, count, tag)
        packet[8:8+len(payload)] = payload
        reply = bytes(await self.request(packet))
        assert reply[3] == status, (op, offset, reply[3], status)
        return reply

    async def read_image(self):
        meta = await self.report(0)
        length, crc = struct.unpack_from("<HI", meta, 8)
        image = bytearray()
        for i in range(0, length, 24):
            size = min(length - i, 24)
            image += (await self.report(1, i, size))[8:8+size]
        assert zlib.crc32(image) == crc
        return image

    async def upload(self, image, before, status=0):
        header = struct.pack("<II", zlib.crc32(image), zlib.crc32(before))
        tag = (await self.report(2, len(image), payload=header))[7]
        for i in range(0,len(image),24):
            chunk=image[i:i+24]
            await self.report(3, i, len(chunk), tag, chunk)
        await self.report(4, tag=tag, status=status)

    async def capacity(self):
        before = await self.read_image()
        await self.report(2, len(before), status=1)
        await self.request([254,6] + [0]*30)
        await self.command(["unlock"])
        # Keep the existing dictionary entry. Exercise the other end of the
        # flash bank with 95 distinct General entries, including UTF-8 values.
        image = bytearray(before)
        assert image[11] == 1
        image[11] = 96
        for n in range(1,96):
            key = ("".join(k for i,k in enumerate("STKNYIAU") if n & (1<<i)) + "-").encode()
            value = "かな".encode()
            row = bytearray(144)
            row[:6] = bytes([1, 0, 0, len(key), len(value), 0])
            row[8:8+len(key)] = key
            row[40:40+len(value)] = value
            image += row
        invalid = bytearray(image)
        invalid[-144:] = invalid[-288:-144]
        await self.upload(invalid,before,status=2)
        assert await self.read_image() == before
        await self.upload(image,before)
        await self.boot(bytes(self.sim.rp2040.flash))
        assert await self.read_image() == image
        print("PASS: locked writes, rejected duplicate without state change, 96 dictionary entries across cold boot",flush=True)

    async def command(self, cmd):
        name, *args = cmd
        if name != "hid": print("Board:", name, flush=True)
        if name == "hid":
            packet = args[0]
            if self.cut and packet[:3] == [250,3,3] and packet[5] >= 1:
                self.cut = False
                await self.boot(bytes(self.sim.rp2040.flash))
                raise RuntimeError("simulated power cut during upload")
            return await self.request(packet)
        if name == "factory":
            image = await self.read_image()
            assert list(struct.unpack_from("<696H", image, 16)) == args[0], "factory mappings differ from Studio"
            en = args[1] == "en"
            assert list(image[:4]) == ([2,0,0,1] if en else [6,1,0,1])
            if en:
                for pos, usage in [(42,30), (43,56)]:
                    self.host.reports.clear()
                    await self.edge(pos, True)
                    await self.edge(pos, False)
                    assert (2,(usage,)) in self.host.reports, ("EN thumb",pos,self.host.reports)
                self.host.reports.clear()
                await self.edge(29, True)
                await self.edge(29, False)
                assert self.host.reports == [], ("IME on EN entry",self.host.reports)
                self.host.plover.clear()
                await self.edge(14, True)
                await self.edge(14, False)
                assert len(self.host.plover) == 2 and any(self.host.plover[0]) and not any(self.host.plover[1])
                await self.edge(29, True)
                await self.edge(29, False)
                assert (0,(145,)) in self.host.reports, ("EN exit",self.host.reports)
        elif name == "capacity":
            await self.capacity()
        elif name == "unlock":
            await self.edge(0, True)
            await self.edge(11, True, 5050)
            await self.edge(0, False)
            await self.edge(11, False)
        elif name == "cycle":
            await self.boot(bytes(self.sim.rp2040.flash))
        elif name == "cut-next":
            self.cut = True
        elif name == "outputs":
            await self.outputs(*args)
        elif name == "torn":
            # Model loss during programming of the last (commit) page of bank B.
            f = bytearray(self.sim.rp2040.flash)
            bank = 0x1d8000 if self.profile == "en" else 0x1e2000
            assert f[bank:bank+4] == f[bank+0x4000:bank+0x4004] == b"M31S"
            f[bank+0x4009:bank+0x4100] = bytes([255]) * (256-9)
            await self.boot(f)
        else:
            raise ValueError(name)


async def main(args):
    board = Board(args.uf2)
    board.profile = args.profile
    await board.boot()
    loop = asyncio.get_running_loop()

    class Handler(SimpleHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            if self.path != "/__sim" or self.headers.get("Origin") != origin:
                self.send_error(403)
                return
            try:
                cmd = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                result = asyncio.run_coroutine_threadsafe(board.command(cmd),loop).result(60)
                body, status = json.dumps(result).encode(), 200
            except Exception as exc:
                body, status = repr(exc).encode(), 400
            self.send_response(status)
            self.send_header("Content-Length",str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = ThreadingHTTPServer(("127.0.0.1",0),partial(Handler,directory=str(args.site.resolve())))
    origin = f"http://127.0.0.1:{server.server_port}"
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory() as user_data:
            env=os.environ.copy()
            env.pop("ELECTRON_RUN_AS_NODE", None)
            process = await asyncio.create_subprocess_exec(args.electron,
                "--disable-gpu",f"--user-data-dir={user_data}",str(Path(__file__).with_name("studio_browser.cjs").resolve()),
                origin, args.profile, env=env)
            try:
                code = await asyncio.wait_for(process.wait(), timeout=240)
            finally:
                if process.returncode is None:
                    process.terminate()
                    await process.wait()
            assert code == 0, f"Studio browser test exited with {code}"
    finally:
        board.sim.stop()
        await board.runner
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("uf2",type=Path)
    parser.add_argument("--site",type=Path,default=Path("../Mejiro31/site"))
    parser.add_argument("--profile", choices=["jp", "en"], default="jp")
    parser.add_argument("--electron",default="electron")
    asyncio.run(main(parser.parse_args()))
