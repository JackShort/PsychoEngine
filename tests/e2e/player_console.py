"""The built Windows player opens no console, and its text still reaches the shell that started it.

It asks for a mistake that the player answers before it touches a window, a sound or the graphics card.
Needs Windows, and a player built by scripts/native.sh.
"""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/plugins"), str(ROOT / "scripts")]
import release_env
import win32

PLAYER = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "target/native/psychoengine-player.exe"
WRONG = "--crash-test nothing"
SAID = "FAIL: player-desktop: --crash-test is panic, fault, overflow, abort or device"


def main():
    release_env.windowed(PLAYER)
    pwsh, old, bash = shutil.which("pwsh"), shutil.which("powershell"), Path("C:/Program Files/Git/bin/bash.exe")
    before = win32.consoles()
    with tempfile.TemporaryDirectory(prefix="player console ") as folder:
        work = Path(folder)
        exe = shutil.copy2(PLAYER, work / "a game.exe")
        dll = PLAYER.with_name("SDL3.dll")
        if dll.is_file():
            shutil.copy2(dll, work)

        # Nothing redirected: the text is on the console that started the player.
        lines = {"cmd": f'cmd /d /v:on /c "start "" /b /wait "{exe}" {WRONG} & exit !errorlevel!"'}
        for name, shell in (("PowerShell 7", pwsh), ("Windows PowerShell", old)):
            if shell:
                lines[name] = (f"\"{shell}\" -NoProfile -Command \"exit (Start-Process -Wait -PassThru -NoNewWindow "
                               f"'{exe}' '{WRONG}').ExitCode\"")
        if bash.is_file():
            lines["Git Bash"] = f"\"{bash}\" -c \"'{exe.as_posix()}' {WRONG}\""
        for name, line in lines.items():
            code, text = win32.on_console(line, work)
            assert code == 1 and SAID in " ".join(text.split()), (name, code, text)
            print(f"ok {name}: on its console")

        # Captured, and in files.
        got = subprocess.run([str(exe), *WRONG.split()], capture_output=True, text=True, encoding="utf-8", timeout=60)
        assert (got.returncode, got.stdout, got.stderr.strip()) == (1, "", SAID), got
        print("ok captured")
        batch = work / "run.cmd"
        batch.write_text(f'@"%~1" {WRONG} > out.txt 2> error.txt\r\n@exit %errorlevel%\r\n', newline="")
        got = subprocess.run(["cmd", "/d", "/c", ".\\run.cmd", str(exe)], cwd=work, timeout=60)
        said = [(work / name).read_text(encoding="utf-8").strip() for name in ("out.txt", "error.txt")]
        assert got.returncode == 1 and said == ["", SAID], (got, said)
        print("ok in files")
    assert win32.consoles() <= before, "a console window opened"


if __name__ == "__main__":
    main()
