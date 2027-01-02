"""Remove the work folder of a test run as soon as the run has ended, however it ended.

  work_folder.py PID FOLDER    wait until the program PID has ended, then remove FOLDER

`own_work_folder` in `work_folder.sh` makes the folders and starts this beside the run, and so does `own` here for
Python. Each is named after the program it belongs to. Where this was ended as well, such as when the computer went
off, a later run removes what is left. It also removes the compiled scripts of compilers that no run has used lately.
"""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

import disk_room

# How many seconds the compiled scripts of a compiler stay without a run that uses them
KEPT = 14 * 24 * 3600


def own(env):
    """`env` for what this program starts, with a folder for its temporary files. See `own_work_folder`."""
    if env.get("_PE_WORK_FOLDER"):
        return env
    home = Path(env.get("HOME") or env.get("USERPROFILE") or Path.home()) / ".blood"
    folder = home / "tmp" / str(os.getpid())
    while folder.exists():
        folder = folder.with_name(folder.name + "_")
    folder.mkdir(parents=True, mode=0o700)
    # What ends this program together with all in its group leaves the watch alone.
    apart = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}
    subprocess.Popen([sys.executable, "-B", __file__, str(os.getpid()), str(folder)], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **apart)
    pin = dict(line.split("=", 1) for line in Path(__file__).with_name("venom.pin").read_text().splitlines() if "=" in line)
    scripts = home / "scripts" / pin["name"]
    scripts.mkdir(parents=True, exist_ok=True)
    os.utime(scripts)
    return {**dict.fromkeys(("PE_SCRIPT_CACHE", "PE_SCRIPT_TEST_CACHE"), str(scripts)), **env,
            **dict.fromkeys(("_PE_WORK_FOLDER", "TMPDIR", "TEMP", "TMP"), str(folder))}


def owner(folder):
    """The number of the program that `folder` belongs to, else None."""
    number = folder.name.rstrip("_")
    return int(number) if number.isdecimal() else None


def unlock(function, path, _):
    """Once more, for a file or folder that a test has locked."""
    for locked in (os.path.dirname(path), path):
        if not os.path.islink(locked):
            os.chmod(locked, 0o700)
    function(path)


def remove(folder, patience=10.0):
    """Remove `folder`. A program that is about to end may still hold something in it for a moment."""
    last = time.monotonic() + patience
    if os.name == "nt":
        # Without this Windows finds no path of more than 260 characters.
        folder = Path("\\\\?\\" + os.path.abspath(folder))
    while folder.exists():
        try:
            shutil.rmtree(folder, **{"onexc" if sys.version_info >= (3, 12) else "onerror": unlock})
        except OSError:
            if time.monotonic() > last:
                return
            time.sleep(.2)


def run_over(folder):
    """Whether the run that `folder` belongs to has ended."""
    pid = owner(folder)
    return bool(pid) and disk_room.ending(pid)(0)


def unused(folder):
    """Whether no run has used `folder` for a while. Each run marks its own."""
    return time.time() - folder.stat().st_mtime > KEPT


def sweep(folders, done):
    """Remove the folders in `folders` that `done` says nobody needs."""
    try:
        found = list(folders.iterdir())
    except FileNotFoundError:
        # No run has made one yet.
        return
    for folder in found:
        try:
            if done(folder):
                remove(folder, 0)
        except OSError:
            # Another run that sweeps at the same time may have removed it. Any other is left for a later run.
            continue


def main(pid, folder):
    # Ctrl+C and a closed terminal end the run, and this has to outlive it.
    for name in ("SIGINT", "SIGHUP", "SIGTERM", "SIGBREAK"):
        if hasattr(signal, name):
            signal.signal(getattr(signal, name), signal.SIG_IGN)
    ended = disk_room.ending(pid)
    try:
        sweep(folder.parent, run_over)
        sweep(folder.parent.parent / "scripts", unused)
    finally:
        # Whatever goes wrong with the folders of others, this one goes only after its own run.
        while not ended(60):
            pass
        remove(folder)


if __name__ == "__main__":
    main(int(sys.argv[1]), Path(sys.argv[2]))
