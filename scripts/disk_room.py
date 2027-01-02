"""Run a build or a test run, and stop it with a plain message when the disk is nearly full.

  disk_room.py COMMAND [ARGUMENT...]    ends with the exit code of COMMAND, or with 1 after a stop

Without room a compiler or a test fails at whatever it writes next, and its message speaks of a folder or a file
that has no fault. One full disk made 72 tests fail that way.
"""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import release_env

ROOT = Path(__file__).resolve().parents[1]
# A linker writes a test program of over a gigabyte in a few seconds.
LEAST = 2 << 30
LOOK_SECONDS = 1.0


def places(env):
    """One folder for each disk that builds and tests write to: the checkout, the compiler's cache and temporary files."""
    found = {}
    for folder in (ROOT, release_env.blood_cache_dir(env, create=False), Path(tempfile.gettempdir())):
        while not folder.exists() and folder != folder.parent:
            folder = folder.parent
        found.setdefault(folder.stat().st_dev, folder)
    return list(found.values())


def shortage(folders, least=LEAST):
    """What to tell when a disk has less than `least` bytes left, else None."""
    for folder in folders:
        left = shutil.disk_usage(folder).free
        if left < least:
            return (f"error: stopped, because the disk is nearly full: {left / (1 << 30):.1f} GB left at {folder}. "
                    "What failed just before this may have failed for that reason alone. Make room, then run it again.")
    return None


def started_by(pid):
    """Every program that `pid` started, and those that they started."""
    listed = subprocess.run(["ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True, check=True).stdout
    children = {}
    for line in listed.splitlines():
        child, parent = map(int, line.split())
        children.setdefault(parent, []).append(child)
    found, next_up = [], [pid]
    while next_up:
        below = children.get(next_up.pop(), [])
        found += below
        next_up += below
    return found


def stop(child):
    """End `child` and every program under it."""
    if os.name == "nt":
        import windows_build
        windows_build.stop({os.getpid()})
        child.wait()
        return
    running = [child.pid, *started_by(child.pid)]
    for number in (signal.SIGTERM, signal.SIGKILL):
        for pid in running:
            try:
                os.kill(pid, number)
            except ProcessLookupError:
                pass
        try:
            child.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass


def run(command, folders, least=LEAST):
    """The exit code of `command`, or 1 after a plain message when a disk ran low."""
    short = shortage(folders, least)
    if short is None:
        if os.name == "nt":
            # Windows then ends all programs of the run together, also when somebody ends this one.
            import windows_build
            windows_build.job()
        child = subprocess.Popen(command)
        looked = time.monotonic()
        try:
            while short is None:
                try:
                    code = child.wait(timeout=.1 if os.name == "nt" else LOOK_SECONDS)
                    return code if code >= 0 else 128 - code
                except subprocess.TimeoutExpired:
                    pass
                if time.monotonic() - looked >= LOOK_SECONDS:
                    looked = time.monotonic()
                    short = shortage(folders, least)
        except KeyboardInterrupt:
            # The terminal told the child as well.
            child.wait()
            return 130
        except SystemExit:
            stop(child)
            raise
        stop(child)
    print(short, file=sys.stderr, flush=True)
    return 1


def watched(command):
    """`command`, run under this watch."""
    return [sys.executable, "-B", str(Path(__file__).resolve()), *map(str, command)]


def main(command):
    if not command:
        sys.exit(__doc__)
    # Who ends this program wants the run to end. On Windows the job sees to that.
    signal.signal(signal.SIGTERM, lambda number, _: sys.exit(128 + number))
    sys.exit(run(command, places(dict(os.environ))))


if __name__ == "__main__":
    main(sys.argv[1:])
