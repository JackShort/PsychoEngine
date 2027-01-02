"""What an exported game leaves behind when it crashes on Windows or macOS.

The game fails on purpose with --crash-test: with a panic, an access violation and a stack overflow.
Each has to leave a report that a person can read, on Windows a dump for the native ones, and nothing
about who plays or where. The function names come back with scripts/crash_symbols.py. These runs open
no window and no graphics card. The locked allocator checks cover both Windows heap types. On Windows CRASH_WINDOW=vulkan,dx12 adds three for each of these backends,
on the graphics card and a desktop nobody sees, and reads the message box: one fails with an access
violation, one ends by a fast fail that only the second process can report, and one loses its graphics
device each time it has one. PSYCHOENGINE_SOFTWARE_GPU=1 takes
Windows' own renderer in the card's place, for dx12.

On a Mac it builds the player with its symbols first. On Windows it needs one built by scripts/native.sh. DESKTOP_PROOF names a file for the report.
"""
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
sys.dont_write_bytecode = True
sys.path[:0] = [str(Path(__file__).resolve().parents[1] / "plugins"), str(Path(__file__).resolve().parents[2] / "scripts")]
from engine_fixture import ROOT, bell_yard, fixture
from desktop_player import PLAYER
import crash_symbols
WINDOWS = os.name == "nt"
if WINDOWS:
    import win32

# The exit codes, and what the report says.
KINDS = dict(panic=([101], "--crash-test asked for this panic"), fault=([0xC0000005], "access violation writing address 0x8 (code 0xc0000005) in "),
             overflow=([0xC00000FD], "stack overflow (code 0xc00000fd) in ")) if WINDOWS else dict(
             panic=([-signal.SIGABRT], "--crash-test asked for this panic"), fault=([-signal.SIGSEGV], "access violation writing address 0x8 (signal 11, SIGSEGV) in "),
             overflow=([-signal.SIGSEGV, -signal.SIGBUS], "stack overflow (signal "))
PROGRAM = "bell-yard.exe" if WINDOWS else "bell-yard"
SYSTEM = r"Windows 1\d\.0\.\d+" if WINDOWS else r"macOS \d+(\.\d+)+"


def private(data, where):
    """Neither the player's name nor a folder of theirs, in either of Windows' encodings."""
    low = data.lower()
    for secret in (os.environ["USERPROFILE" if WINDOWS else "HOME"], str(where), "Spieler Zoë"):
        for encoding in ("utf-8", "utf-16-le"):
            assert secret.lower().encode(encoding) not in low, (secret, encoding)


def reports(data):
    return sorted((data/"crash-reports").iterdir())


def check(text, kind, name, build):
    code, what = KINDS[kind]
    assert text.startswith(name+" stopped because of an error.\n") and what in text, text
    assert re.search(r"^Game: +bell-yard, build "+build+"$", text, re.M) and re.search(rf"^System: +{SYSTEM}, ", text, re.M), text
    assert not re.search(r"[A-Za-z]:\\|/Users/", text), text
    calls = re.findall(r"^ +\d+  (\S+)\+0x[0-9a-f]+", text, re.M)
    assert len(calls) > 3 and PROGRAM in calls, text
    named = crash_symbols.explain(text, SYMBOLS)
    # The calls end at a hundred, which an overflow has filled with one function.
    assert ("deeper" if kind == "overflow" else "crash::Trial::run") in named, named
    return named


def headless(exe, folder, name, build):
    route, out = folder/"route.json", {}
    route.write_text("{}")
    data = folder/"Spieler Zoë"/"saves"
    for kind, (codes, _) in [*KINDS.items()]*2:
        before = set(reports(data)) if data.exists() else set()
        got = subprocess.run([str(exe), "--route", str(route), "--report", str(folder/"no.json"), "--data", str(data), "--crash-test", kind],
                             capture_output=True, text=True, encoding="utf-8", timeout=60, stdin=subprocess.DEVNULL)
        assert (got.returncode & 0xFFFFFFFF if WINDOWS else got.returncode) in codes, (kind, got)
        fresh = {f.suffix: f for f in reports(data) if f not in before}
        assert set(fresh) == ({".txt"} if kind == "panic" or not WINDOWS else {".txt", ".dmp"}), (kind, fresh)
        assert str(fresh[".txt"]) in got.stderr, got.stderr
        for file in fresh.values():
            private(file.read_bytes(), folder)
        text = fresh[".txt"].read_text(encoding="utf-8")
        assert "Graphics card: none opened" in text
        out[kind] = dict(text=check(text, kind, name, build), dump=fresh[".dmp"].stat().st_size if ".dmp" in fresh else 0)
    # Six failures, and the first one's report has made way.
    kept = {f.stem for f in reports(data)}
    assert len(kept) == 5, kept
    return out


def legacy_heap_copy(exe, folder):
    """Use a temporary copy so the exported player retains its segment heap manifest."""
    import ctypes
    from ctypes import wintypes as win
    import shutil
    from windows_export import Program

    target = folder / "legacy heap"
    shutil.copytree(exe.parent, target)
    player = target / exe.name
    manifests = {key: data for key, data in Program(player.read_bytes()).resources().items() if key[:2] == (24, 1)}
    assert len(manifests) == 1 and b">SegmentHeap<" in next(iter(manifests.values())), list(manifests)
    [(kind, name, language)] = manifests
    library = ctypes.WinDLL("kernel32", use_last_error=True)
    begin = library.BeginUpdateResourceW
    begin.argtypes, begin.restype = [win.LPCWSTR, win.BOOL], win.HANDLE
    update = library.UpdateResourceW
    update.argtypes = [win.HANDLE, ctypes.c_void_p, ctypes.c_void_p, win.WORD, ctypes.c_void_p, win.DWORD]
    update.restype = win.BOOL
    end = library.EndUpdateResourceW
    end.argtypes, end.restype = [win.HANDLE, win.BOOL], win.BOOL
    handle = begin(str(player), False)
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    if not update(handle, kind, name, language, None, 0):
        error = ctypes.get_last_error()
        end(handle, True)
        raise ctypes.WinError(error)
    if not end(handle, False):
        raise ctypes.WinError(ctypes.get_last_error())
    assert not any(key[:2] == (24, 1) for key in Program(player.read_bytes()).resources())
    return player


def locked_heap(exe, folder, name, build, mode):
    """Fault while holding the allocator lock in the failing child, never in the harness."""
    import time

    data = folder / "Spieler Zoë" / mode
    route = folder / "route.json"
    route.write_text("{}")
    started = time.monotonic()
    got = subprocess.run([str(exe), "--route", str(route), "--report", str(folder / "unwritten.json"),
                          "--data", str(data), "--crash-test", mode], stdin=subprocess.DEVNULL,
                         capture_output=True, text=True, encoding="utf-8", timeout=60)
    elapsed = time.monotonic() - started
    assert elapsed < 60 and (got.returncode & 0xFFFFFFFF if WINDOWS else got.returncode) in KINDS["fault"][0], got
    fresh = reports(data)
    [saved] = [file for file in fresh if file.suffix == ".txt"]
    assert str(saved) in got.stderr, got.stderr
    assert "The game stopped because of an error: access violation" in got.stderr, got.stderr
    for file in fresh:
        private(file.read_bytes(), folder)
    text = saved.read_text(encoding="utf-8")
    assert "--crash-test: Heap" in text and "Graphics card: none opened" in text, text
    if WINDOWS:
        assert text.count("+0x") > 5, text
    return dict(text=check(text, "fault", name, build), elapsed=elapsed)


def stacks(dump):
    """How many threads of a dump have a stack in it."""
    word = lambda at: int.from_bytes(dump[at:at+4], "little")
    assert dump[:4] == b"MDMP"
    streams = {word(at): word(at+8) for at in range(word(12), word(12)+12*word(8), 12)}
    threads = streams[3]
    assert word(streams[6]) in [word(threads+4+48*i) for i in range(word(threads))], "the failed thread is missing"
    return sum(word(threads+4+48*i+32) > 0 for i in range(word(threads)))


def window(exe, folder, name, build, backend, kind):
    data = folder/f"{kind} on {backend}"
    os.environ["WGPU_BACKEND"] = backend
    # Windows' own renderer compiles the shaders on the processor, for each device again.
    limit = 600 if "PSYCHOENGINE_SOFTWARE_GPU" in os.environ else 120
    said = win32.apart("crash", limit, exe, "--audio", "null", "--data", data, "--crash-test", kind, timeout=limit+30)
    text = next(f for f in reports(data) if f.suffix == ".txt").read_text(encoding="utf-8")
    assert said["text"] and len(said["buttons"]) == 1, (said, text)
    shown = "\n".join(said["text"])
    assert str(reports(data)[-1]) in shown and "not been sent" in shown, shown
    card = dict(vulkan="Vulkan", dx12="Dx12")[backend]
    assert re.search(rf"^Graphics card: .+, {card}, driver .*\d", text, re.M), text
    for file in reports(data):
        private(file.read_bytes(), folder)
    if kind == "fault":
        # Written among the threads of a graphics driver, and with their stacks.
        dump = next(f for f in reports(data) if f.suffix == ".dmp")
        assert "Memory dump: "+dump.name in text and stacks(dump.read_bytes()) > 10, (text, dump.stat().st_size)
        assert [said["code"]] == KINDS["fault"][0] and shown.startswith("The game stopped because of an error: access violation"), (said, shown)
        return dict(box=shown, text=check(text, "fault", name, build))
    if kind == "abort":
        # The second process wrote this after the end, and has gone.
        what = "the game stopped itself at once, because it found its memory damaged, got no more of it, or a library gave up (code 0xc0000409)"
        assert [said["code"]] == [0xC0000409] and "The game stopped because of an error: "+what in shown and f"What happened: {what}\n" in text, (said, text)
        assert "--crash-test: Abort" in text and "Stack: none." in text and len(reports(data)) == 1, text
        assert not said["left"], "the second process stayed"
        return dict(box=shown, text=text)
    # It got a new device twice, and the third loss ended it in order and without a wait.
    assert said["code"] == 1 and "lost the graphics device three times" in shown and "stopped because of an error" in text, (said, text)
    losses = [float(at) for at in re.findall(r"^ +([\d.]+)  The graphics device is lost: ", text, re.M)]
    end = float(re.search(r"^Time: .*, ([\d.]+) s after the start$", text, re.M)[1])
    # Only losses within a minute of each other count. Windows' own renderer can take longer to open.
    assert (len(losses) >= 3 if "PSYCHOENGINE_SOFTWARE_GPU" in os.environ else len(losses) == 3) and end-losses[-1] < 5, text
    if backend == "dx12":
        assert text.count("Direct3D 12 gives the reason removed (0x887a0005)") == len(losses)+1 and "gives the reason removed" in shown, text
    return dict(box=shown, text=text)


if __name__ == "__main__":
    if not WINDOWS and sys.platform != "darwin":
        sys.exit("this checks crash reports on Windows and macOS. Run it there")
    if not WINDOWS and "DESKTOP_PLAYER" not in os.environ:
        # An ordinary build leaves the names out. The one with names gets a folder of its own, because other
        # tests may be exporting the ordinary one right now. This does nothing when it is there already.
        own = ROOT/"target/native-symbols"
        subprocess.run(["scripts/native.sh", "--symbols", "--game-only"], cwd=ROOT, check=True, stdout=subprocess.DEVNULL,
                       env={**os.environ, "PE_PLAYER_OUT": str(own)})
        PLAYER = own/PLAYER.name
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    SYMBOLS = crash_symbols.Pdb(PLAYER.with_name("psychoengine_player.pdb").resolve()) if WINDOWS else crash_symbols.Mach(PLAYER.with_name("psychoengine-player.symbols"))
    with fixture("desktop-crash") as (p, _):
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        project = bell_yard(p.temp/"bell-yard")
        name = json.loads((project/"game.json").read_text(encoding="utf-8"))["name"]
        proc = subprocess.run([str(p.binary), "export", str(project), "--target", "native", "--output", "dist/native"], capture_output=True, text=True, encoding="utf-8", env=p.env, timeout=600)
        assert not proc.returncode, (proc.stdout, proc.stderr)
        exported = json.loads(proc.stdout)
        exe = Path(exported["executable"])
        report = headless(exe, p.temp, name, exported["build"])
        report["heap"] = locked_heap(exe, p.temp, name, exported["build"], "heap")
        if WINDOWS:
            old = legacy_heap_copy(exe, p.temp)
            report["old heap"] = locked_heap(old, p.temp, name, exported["build"], "old heap")
        for backend in filter(None, os.environ.get("CRASH_WINDOW", "").split(",") if WINDOWS else []):
            for kind in ("fault", "abort", "device"):
                report[f"{kind} on {backend}"] = window(exe, p.temp, name, exported["build"], backend, kind)
    if "DESKTOP_PROOF" in os.environ:
        Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n", encoding="utf-8")
    print(json.dumps({k: v["text"].splitlines()[3] for k, v in report.items()}, ensure_ascii=False))
