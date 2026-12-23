"""What an exported game leaves behind when it crashes on Windows or macOS.

The game fails on purpose with --crash-test: with a panic, an access violation and a stack overflow.
Each has to leave a report that a person can read, on Windows a dump for the native ones, and nothing
about who plays or where. The function names come back with scripts/crash_symbols.py. These runs open
no window and no graphics card. On Windows CRASH_WINDOW=1 adds one on the graphics card, on a desktop
nobody sees, and reads its message box.

Needs a player built by scripts/native.sh. DESKTOP_PROOF names a file for the report.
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
from engine_fixture import bell_yard, fixture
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
    assert "crash::Trial::run" in named, named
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


def window(exe, folder, name, build):
    data = folder/"played"
    said = win32.apart("crash", 120, exe, "--audio", "null", "--data", data, "--crash-test", "fault", timeout=150)
    text = next(f for f in reports(data) if f.suffix == ".txt").read_text(encoding="utf-8")
    assert [said["code"]] == KINDS["fault"][0] and len(said["buttons"]) == 1, said
    shown = "\n".join(said["text"])
    assert shown.startswith("The game stopped because of an error: access violation") and str(reports(data)[-1]) in shown and "not been sent" in shown, shown
    assert re.search(r"^Graphics card: .+, (Vulkan|Dx12), driver .*\d", text, re.M), text
    for file in reports(data):
        private(file.read_bytes(), folder)
    return dict(box=shown, text=check(text, "fault", name, build))


if __name__ == "__main__":
    if not WINDOWS and sys.platform != "darwin":
        sys.exit("this checks crash reports on Windows and macOS. Run it there")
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
        if WINDOWS and os.environ.get("CRASH_WINDOW") == "1":
            report["window"] = window(exe, p.temp, name, exported["build"])
    if "DESKTOP_PROOF" in os.environ:
        Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n", encoding="utf-8")
    print(json.dumps({k: v["text"].splitlines()[3] for k, v in report.items()}, ensure_ascii=False))
