"""End a build or a test run with a plain message when the disk is nearly full.

  disk_room.py [PID]    watch beside the program PID, or beside the one that started this, until that ends

Without room a compiler or a test fails at whatever it writes next, and its message speaks of a folder or a file
that has no fault. One full disk made 72 tests fail that way.

The watch costs a build nothing: nobody waits for it, neither before the compiler starts nor after it is done.
Shell scripts start it with `disk_room.sh`, and Python ones run the compiler in `with disk_room.watched():`.
"""
from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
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


def shortage(folders):
    """What to tell when a disk has less than `LEAST` left, else None."""
    for folder in folders:
        left = shutil.disk_usage(folder).free
        if left < LEAST:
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


def end(pid):
    """End every program under `pid`, and `pid` itself, but never this one."""
    if os.name == "nt":
        # A shell that handed over to the compiler waits for it there, and ends with its exit code.
        import windows_build
        windows_build.end_started_by(pid)
        return
    running = [p for p in (pid, *started_by(pid)) if p != os.getpid()]
    for number, patience in ((signal.SIGTERM, 5), (signal.SIGKILL, 0)):
        for p in running:
            try:
                os.kill(p, number)
            except ProcessLookupError:
                pass
        last = time.monotonic() + patience
        while (running := [p for p in running if is_running(p)]) and time.monotonic() < last:
            time.sleep(.05)


def is_running(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def ending(pid):
    """A function that waits up to so many seconds and says whether `pid` has ended by then."""
    if os.name == "nt":
        import windows_build
        return windows_build.ending(pid)
    import select
    if hasattr(select, "kqueue"):
        queue = select.kqueue()
        exit_of = select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD | select.KQ_EV_ONESHOT, select.KQ_NOTE_EXIT)
        try:
            queue.control([exit_of], 0)
        except ProcessLookupError:
            return lambda seconds: True
        return lambda seconds: bool(queue.control(None, 1, seconds))
    try:
        file = os.pidfd_open(pid)
    except ProcessLookupError:
        return lambda seconds: True
    return lambda seconds: bool(select.select([file], [], [], seconds)[0])


def watch(pid, folders, ended, clearing=threading.Lock()):
    """Look at `folders` until `ended`, and end what runs under `pid` when one runs out of room."""
    while True:
        if short := shortage(folders):
            with clearing:
                print(short, file=sys.stderr, flush=True)
                # What is to end may not even have started yet.
                while True:
                    end(pid)
                    if ended(.1):
                        return
        if ended(LOOK_SECONDS):
            return


@contextmanager
def watched():
    """Watch while this block runs a compiler. Its exit code tells the block when it was ended."""
    folders = places(dict(os.environ))
    if short := shortage(folders):
        raise SystemExit(short)
    over, clearing = threading.Event(), threading.Lock()
    threading.Thread(target=watch, args=(os.getpid(), folders, over.wait, clearing), daemon=True).start()
    try:
        yield
    finally:
        over.set()
        # The compiler ends first, and what it started may still be running. Otherwise this is free.
        with clearing:
            pass


def main(arguments):
    # Whoever started this may have ended already. Then somebody else has taken its place.
    pid = int(arguments[0]) if arguments else os.getppid()
    if pid > 1:
        watch(pid, places(dict(os.environ)), ending(pid))
    # Who reads the output of the compiler waits until this has let go of it as well.
    os._exit(0)


if __name__ == "__main__":
    main(sys.argv[1:])
