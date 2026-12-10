#!/usr/bin/env python3
"""Compare timestamped keyboard reports from the real QMK and RMK normal-input paths."""
import argparse
import ast
import io
import itertools
import json
import os
from pathlib import Path
import random
import shlex
import subprocess
import shutil
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TESTS = ROOT / "tests"


def compile_drivers(qmk_root, kb, build):
    # The shipping QMK build pins a commit, independently of local edits to
    # the neighbouring engine checkout. Keep its relative C and Cargo paths.
    build_settings = ast.parse((kb / "build_vial.py").read_text())
    rev = next(ast.literal_eval(node.value) for node in build_settings.body
               if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
               and node.targets[0].id == "ENGINE_REF")
    archive = subprocess.check_output(["git", "-C", qmk_root.parent / "Mejiro_Engine",
                                       "archive", rev])
    with tarfile.open(fileobj=io.BytesIO(archive)) as sources:
        sources.extractall(build / "Mejiro_Engine", filter="data")
    shadow = build / "qmk-reference" / kb.relative_to(qmk_root)
    shutil.copytree(kb, shadow, ignore=shutil.ignore_patterns("target", "__pycache__"))
    kb = shadow
    cc = shlex.split(os.environ.get("CC", "cc"))
    includes = [
        TESTS / "qmk_host", kb / "tests/qmk_stubs", kb, kb / "keymaps/vial",
        qmk_root / "quantum", qmk_root / "platforms", qmk_root / "quantum/sequencer",
        qmk_root / "quantum/keymap_extras",
    ]
    rust_host = next(line.split()[1] for line in subprocess.check_output(
        ["rustc", "-vV"], text=True).splitlines() if line.startswith("host:"))
    target = ROOT / "target" / "host-tests" / "cargo"
    cargo = ["cargo", "build", "--locked", "--release", "--target", rust_host,
             "--target-dir", str(target)]
    subprocess.run([*cargo, "--manifest-path", kb / "steno/rust/Cargo.toml"], check=True)
    release_dir = target / rust_host / "release"
    subprocess.run([
        *cc, "-std=c11", "-O2", "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections",
        '-DQMK_KEYBOARD_H="qmk_hardware.h"', "-DMJI_WEB_VIAL",
        *[f"-I{directory}" for directory in includes], TESTS / "qmk_host/reference.c",
        kb / "mejiro_input.c", kb / "mejiro_layout.c", kb / "steno/engine.c",
        kb / "steno/chord.c", kb / "steno/plover.c", qmk_root / "quantum/plover_hid.c",
        release_dir / "libmejiro_qmk.a", "-o", build / "qmk",
    ], check=True)
    subprocess.run([*cargo, "--manifest-path", ROOT / "Cargo.toml", "--example", "rmk_trace"],
                   check=True)
    (build / "rmk").symlink_to(release_dir / "examples/rmk_trace")


def press(time, key):
    return time, key, 1


def release(time, key):
    return time, key, 0


def tick(time):
    return time, 48, 0


def scenarios(positions, pairs):
    for key in positions:
        yield f"single-{key}", [press(0, key), release(20, key)]
    for a, b in pairs:
        for first, second in ((a, b), (b, a)):
            yield f"pair-{first}-{second}", [
                press(0, first), press(12, second), tick(150),
                release(180, first), release(190, second),
            ]
    yield "interleaved-E-X-C", [
        press(0, 43), release(20, 43),  # LANG1 selects the Japanese QWERTY map.
        press(50, 3), press(55, 14), press(60, 15), tick(200),
        release(220, 3), release(221, 15), release(222, 14),
    ]
    for order in itertools.permutations((4, 5, 16, 17)):
        yield f"competing-pairs-{order}", [
            *[press(5*i, key) for i, key in enumerate(order)], tick(150),
            *[release(200+i, key) for i, key in enumerate(order)],
        ]
    for delta in (99, 100, 101):
        yield f"combo-deadline-{delta}", [press(0, 3), tick(delta), press(delta, 15),
                                            release(200, 3), release(205, 15)]
    for delta in (49, 50, 51):
        yield f"repress-residual-{delta}", [press(0, 3), press(5, 15), release(20, 3),
                                               tick(20+delta), press(20+delta, 3),
                                               release(150, 15), release(160, 3)]
    for key in (28, 30, 42, 43, 29):
        for delta in (99, 100, 101, 499, 500, 501):
            yield f"tap-hold-{key}-{delta}", [
                press(0, key), tick(delta), release(delta, key), tick(400),
            ]
        yield f"hold-shapes-later-key-{key}", [press(0, key), press(7, 2), tick(160),
                                                 release(170, key), release(171, 2)]
    yield "mode-key-round-trip", [press(0, 29), release(20, 29), press(80, 29),
                                    release(100, 29), press(140, 1), release(150, 1)]
    yield "language-switch-round-trip", [press(0, 43), release(10, 43),
                                            press(20, 1), release(40, 1),
                                            press(60, 42), release(70, 42),
                                            press(90, 1), release(100, 1)]
    for key in (7, 8, 9):  # Mute, volume down and up on the Function layer.
        yield f"number-function-consumer-{key}", [
            press(0, 29), press(5, 23), press(10, key), tick(200),
            release(201, key), release(202, 23), release(203, 29),
        ]
    yield "two-shift-owners", [press(0, 28), press(5, 30), press(15, 3), tick(170),
                                 release(173, 28), release(175, 3), release(180, 30)]
    yield "number-layer-and-pulsed-zeros", [press(0, 29), press(10, 1), tick(170),
                                               release(181, 1), release(185, 29)]
    yield "nested-number-and-function", [press(0, 29), press(10, 23), press(20, 1),
                                            tick(180), release(182, 1), release(183, 23),
                                            release(184, 29)]
    yield "NKRO", [*[press(i, key) for i, key in enumerate((1, 2, 3, 7, 8, 9, 10))],
                   tick(200), *[release(220+i, key) for i, key in enumerate((1, 2, 3, 7, 8, 9, 10))]]
    yield "clock-wrap", [press(0xffffff70, 28), tick(5), tick(6), press(9, 3),
                          tick(170), release(195, 3), release(215, 28)]
    # Exercise asynchronous rollover and re-press while staying in typing mode.
    for seed in range(32):
        rng = random.Random(seed)
        keys = [key for key in positions if key not in (29, 42, 43)]
        held = set()
        time = 0
        events = []
        for _ in range(40):
            time += rng.choice([1, 7, 49, 50, 51, 99, 100, 101, 499, 500, 501])
            if held and (len(held) >= 7 or rng.random() < 0.45):
                key = rng.choice(sorted(held))
                held.remove(key)
                events.append(release(time, key))
            else:
                key = rng.choice([k for k in keys if k not in held])
                held.add(key)
                events.append(press(time, key))
            events.append(tick(time))
        events.extend(release(time+i+1, key) for i, key in enumerate(sorted(held)))
        yield f"rollover-seed-{seed}", events


class StenoTrace:
    """Script the factory physical bindings. Times are after QMK debounce."""
    def __init__(self):
        self.time = 0
        self.events = []

    def edge(self, pos, down):
        self.time += 11
        self.events.append((self.time, pos, int(down)))

    def chord(self, *keys):
        for key in keys:
            self.edge(key, True)
        for key in keys:
            self.edge(key, False)

    def mode(self):
        self.chord(29)

    def backend(self):
        self.edge(29, True)
        self.time += 305
        self.events.append(tick(self.time))
        self.chord(0)
        self.edge(29, False)


def steno_cases(positions):
    keys = sorted(set(positions) - {29})
    for external in (False, True):
        t = StenoTrace()
        if external:
            t.backend()
        t.mode()
        for key in keys:
            t.chord(key)
        t.mode()
        t.chord(1)
        yield ("all-plover-switches" if external else "all-mejiro-switches"), t.events
        # Try the same release/repress rolls with both backends. The Plover
        # trace must always expose every transition, independent of First Up.
        for seed in range(12):
            rng = random.Random(seed)
            t = StenoTrace()
            if external:
                t.backend()
            t.mode()
            held = set()
            for _ in range(50):
                if held and (len(held) >= 7 or rng.randrange(3) == 0):
                    key = rng.choice(sorted(held))
                    held.remove(key)
                    t.edge(key, False)
                else:
                    key = rng.choice(sorted(set(keys) - held))
                    held.add(key)
                    t.edge(key, True)
            for key in sorted(held):
                t.edge(key, False)
            yield f"steno-roll-{external}-{seed}", t.events
    # K/A chord, followed by the re-press while A is still held.
    t = StenoTrace()
    t.mode()
    for key, down in ((14,1),(16,1),(14,0),(14,1),(16,0),(14,0)):
        t.edge(key, down)
    yield "KA-roll", t.events
    # Cancel pending internal stroke on exit; externally flush the sent bitmap.
    for external in (False, True):
        t = StenoTrace()
        if external:
            t.backend()
        t.mode()
        t.edge(14, True)
        t.mode()
        t.edge(14, False)
        t.chord(1)
        t.mode()
        t.chord(14, 16)
        yield f"held-mode-boundary-{external}", t.events
    # An active Number layer can supply GUI while steno keys are down.
    for external in (False, True):
        t = StenoTrace()
        if external:
            t.backend()
        t.mode()
        t.edge(14, True)
        t.edge(29, True)
        t.time += 310
        t.events.append(tick(t.time))
        t.edge(12, True)
        t.time += 200
        t.events.append(tick(t.time))
        t.edge(29, False)
        t.chord(1)
        t.edge(12, False)
        t.edge(14, False)
        t.chord(14,16)
        t.mode()
        yield f"steno-shortcut-boundary-{external}", t.events
    t = StenoTrace()
    t.mode()
    for chord in ((14,16), (0,), (6,), (6,), (6,), (0,28,11), (14,16)):
        t.chord(*chord)
    t.mode()
    t.chord(1)  # record an ordinary key between steno strokes
    t.mode()
    for chord in ((0,11), (0,28), (6,)):
        t.chord(*chord)
    yield "repeat-undo-mixed-macro", t.events
    t = StenoTrace()
    t.mode()
    for chord in ((0,1,2,14,15,3,4,16,5,28,40,41), (14,4), (14,4,16),
                  (0,5), (22,9,21,20,8,7,19,6,30,43,42,11), (21,7)):
        t.chord(*chord)
    yield "one-hand-switch", t.events
    t = StenoTrace()
    t.mode()
    t.chord(2, 14, 16, 20, 19, 11)  # TKA-NA*  はなす
    t.chord(16, 5, 11)              # AU-*     おもう
    t.chord(6)                      # -U       Undo rewrite
    yield "postfix-rewrite", t.events
    t = StenoTrace()
    t.mode()
    t.backend()
    t.chord(14,16)
    t.backend()
    t.chord(14,16)
    yield "switch-backend-in-steno", t.events


def run_trace(executable, events, *flags):
    wire = "".join(f"{t} {key//12} {key%12} {down}\n" for t, key, down in events)
    return subprocess.check_output([executable, *flags], input=wire, text=True).splitlines()


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--qmk-root", type=Path, default=ROOT.parent / "qmk_firmware")
    qmk_root = args.parse_args().qmk_root.resolve()
    kb = qmk_root / "keyboards/jeebis/mejiro31"
    positions = [r*12+c for r,c in (k["matrix"] for k in
                 json.loads((kb / "keyboard.json").read_text())["layouts"]["LAYOUT"]["layout"])]
    assert len(set(positions)) == len(positions) == 31
    with tempfile.TemporaryDirectory(prefix="mejiro-rmk-diff-") as tmp:
        build = Path(tmp)
        compile_drivers(qmk_root, kb, build)
        subprocess.run([build / "rmk", "--studio-check"], check=True)
        pairs = [tuple(map(int, line.split())) for line in subprocess.check_output(
            [build / "qmk", "--pairs"], text=True).splitlines()]
        assert len(set(pairs)) == len(pairs) == 26
        total = reports = 0
        for name, events in scenarios(positions, pairs):
            expected, actual = (run_trace(build / driver, events) for driver in ("qmk", "rmk"))
            if expected != actual:
                raise AssertionError(f"{name}\nEvents: {events}\nQMK: {expected}\nRMK: {actual}")
            for page, released in (("K", ["0"]), ("S", ["0"]), ("C", ["0"])):
                states = [line.split()[2:] for line in actual if line.split()[1] == page]
                if states and states[-1] != released:
                    raise AssertionError(f"{name}: stuck output on {page}: {states[-1]}")
            if name == "interleaved-E-X-C":
                assert actual == ["20 K 0 144", "20 K 0", "60 K 0 7", "200 K 0 7 27",
                                  "220 K 0 27", "222 K 0"]
            if name.startswith("number-function-consumer-"):
                assert any(" C " in line for line in actual), name
            if name == "mode-key-round-trip":
                assert "150 K 0 5" in actual, "English Graphite B not restored"
            if name == "NKRO":
                assert max(len(line.split()) - 3 for line in actual) >= 7
            if name.startswith("single-"):
                assert actual, f"{name}: no HID output"
            total += 1
            reports += len(actual)
        # Unwired matrix positions contain virtual key assignments in QMK storage.
        # Injecting their coordinates into the new scanner adapter must be silent.
        holes = sorted(set(range(48)) - set(positions))
        for key in holes:
            assert not run_trace(build / "rmk", [press(0, key), tick(500), release(502, key)])
        mac_cases = {
            "ctrl-as-command": [press(0, 41), press(5, 3), tick(160), release(165, 3),
                                release(170, 41)],
            "gui-as-control": [press(0, 12), press(5, 3), tick(160), release(165, 3),
                               release(170, 12)],
        }
        for pos in (7, 9):
            for ctrl in (False, True):
                mac_cases[f"home-end-{pos}-{ctrl}"] = [
                    press(0, 29), *([press(2, 41)] if ctrl else []), press(10, pos), tick(200),
                    release(201, pos), *([release(202, 41)] if ctrl else []), release(210, 29),
                ]
        for name, events in mac_cases.items():
            expected, actual = (run_trace(build / driver, events, "--mac")
                                for driver in ("qmk", "rmk"))
            assert actual and expected == actual, (name, expected, actual)
            assert actual[-1].endswith(" K 0"), (name, actual)
            assert actual != run_trace(build / "qmk", events), name
            total += 1
            reports += len(actual)
        steno_count = steno_reports = 0
        for name, events in steno_cases(positions):
            first_result = None
            for policy in ((), ("--all-up",)):
                expected, actual = (run_trace(build / driver, events, *policy) for driver in ("qmk", "rmk"))
                if name in ("all-plover-switches", "held-mode-boundary-True", "steno-shortcut-boundary-True"):
                    # RMK restores the layout after Plover without sending a host IME key.
                    exits = {t for t, pos, down in events if pos == 29 and not down}
                    [off] = [i for i, report in enumerate(expected)
                             if report.endswith(" K 0 145") and int(report.split()[0]) in exits]
                    exit_time = expected[off].split()[0]
                    assert expected[off + 1] == f"{exit_time} K 0"
                    expected = expected[:off] + expected[off + 2:]
                assert expected == actual, (name, policy, expected, actual)
                plover = [line.split()[-1] for line in actual if " P " in line]
                if plover:
                    assert plover[-1] == "00"*8, (name, policy, plover)
                if name == "all-plover-switches":
                    assert len(plover) == 60
                    assert len(set(plover[::2])) == 30
                if name == "postfix-rewrite":
                    presses = [int(fields[3]) for line in actual if (fields := line.split())[1:3] == ["K", "0"] and len(fields) == 4]
                    # hanasu, one BS, shiteomou, five BS, su.
                    suffix = [11, 4, 17, 4, 22, 24, 42, 22, 11, 12, 23, 8,
                              18, 16, 18, 24, *([42] * 5), 22, 24]
                    assert presses[-len(suffix):] == suffix, (name, policy, presses)
                if name == "KA-roll" and policy:
                    assert first_result != actual, (name, "both release policies looked identical")
                if name == "all-plover-switches" and policy:
                    assert first_result == actual
                if name == "switch-backend-in-steno":
                    assert plover and any(" K 0 14" in line for line in actual), name
                if not policy:
                    first_result = actual
                steno_count += 1
                steno_reports += len(actual)
        print(f"PASS: {steno_count} steno traces, {steno_reports} identical HID changes "
              "(First Up, All Up and Plover).")
        print(f"PASS: {total} differential traces, {reports} identical timestamped HID changes; "
              f"{len(mac_cases)} Mac traces included, {len(positions)} keys, {len(pairs)} pairs in both orders, {len(holes)} unwired positions rejected.")


if __name__ == "__main__":
    main()
