"""What scripts/wasm_stage.py gets from Unix, for Windows: file locks, stopping every program
that a build started, taking the place of this process, and publishing over a file in use."""
import ctypes
from contextlib import contextmanager
from ctypes import wintypes
import errno
import msvcrt
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time

kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.CreateJobObjectW.restype = wintypes.HANDLE
kernel.CreateJobObjectW.argtypes = [wintypes.LPVOID, wintypes.LPCWSTR]
kernel.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID, wintypes.DWORD]
kernel.QueryInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, wintypes.LPVOID,
                                             wintypes.DWORD, wintypes.LPVOID]
kernel.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
kernel.GetCurrentProcess.restype = wintypes.HANDLE
kernel.OpenProcess.restype = wintypes.HANDLE
kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
kernel.IsProcessInJob.argtypes = [wintypes.HANDLE, wintypes.HANDLE, ctypes.POINTER(wintypes.BOOL)]
kernel.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
kernel.CloseHandle.argtypes = [wintypes.HANDLE]
kernel.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
kernel.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(ctypes.c_uint64)] * 4

KILL_ON_JOB_CLOSE = 0x2000
TERMINATE_QUERY_WAIT = 0x0001 | 0x1000 | 0x100000


class Limits(ctypes.Structure):
    """JOBOBJECT_EXTENDED_LIMIT_INFORMATION"""
    _fields_ = [("process_time", ctypes.c_int64), ("job_time", ctypes.c_int64),
                ("flags", wintypes.DWORD), ("smallest", ctypes.c_size_t), ("largest", ctypes.c_size_t),
                ("processes", wintypes.DWORD), ("affinity", ctypes.c_size_t),
                ("priority", wintypes.DWORD), ("scheduling", wintypes.DWORD),
                ("io", ctypes.c_uint64 * 6), ("process_memory", ctypes.c_size_t),
                ("job_memory", ctypes.c_size_t), ("peak_process", ctypes.c_size_t),
                ("peak_job", ctypes.c_size_t)]


class Members(ctypes.Structure):
    """JOBOBJECT_BASIC_PROCESS_ID_LIST"""
    _fields_ = [("assigned", wintypes.DWORD), ("listed", wintypes.DWORD), ("ids", ctypes.c_size_t * 4096)]


class Listed(ctypes.Structure):
    """PROCESSENTRY32W"""
    _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("id", wintypes.DWORD),
                ("heap", ctypes.c_size_t), ("module", wintypes.DWORD), ("threads", wintypes.DWORD),
                ("parent", wintypes.DWORD), ("priority", wintypes.LONG), ("flags", wintypes.DWORD),
                ("file", wintypes.WCHAR * 260)]


kernel.Process32FirstW.argtypes = kernel.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(Listed)]


def need(done):
    if not done:
        raise ctypes.WinError(ctypes.get_last_error())
    return done


_job = None


def job():
    """The job of this process. Windows puts every program that it starts, and every program
    those start, in the same job, and ends them all when this process is gone, however it ends."""
    global _job
    if _job is None:
        made = need(kernel.CreateJobObjectW(None, None))
        limits = Limits(flags=KILL_ON_JOB_CLOSE)
        need(kernel.SetInformationJobObject(made, 9, ctypes.byref(limits), ctypes.sizeof(limits)))
        need(kernel.AssignProcessToJobObject(made, kernel.GetCurrentProcess()))
        _job = made
    return _job


def members():
    found = Members()
    need(kernel.QueryInformationJobObject(job(), 3, ctypes.byref(found), ctypes.sizeof(found), None))
    return set(found.ids[:found.listed])


def stop(keep):
    """End every program of the job outside `keep` and wait until all are gone. Their files are
    free then, and the checkout they worked in can be deleted."""
    while left := members() - keep:
        for pid in left:
            handle = kernel.OpenProcess(TERMINATE_QUERY_WAIT, False, pid)
            if not handle:
                continue
            # The number may belong to another program by now, which is none of our business.
            ours = wintypes.BOOL()
            if kernel.IsProcessInJob(handle, job(), ctypes.byref(ours)) and ours.value:
                kernel.TerminateProcess(handle, 1)
                kernel.WaitForSingleObject(handle, 5000)
            kernel.CloseHandle(handle)
        time.sleep(.01)


def parents():
    """The program that started each running one."""
    found, entry = {}, Listed(size=ctypes.sizeof(Listed))
    listed = kernel.CreateToolhelp32Snapshot(2, 0)
    more = kernel.Process32FirstW(listed, ctypes.byref(entry))
    while more:
        found[entry.id] = entry.parent
        more = kernel.Process32NextW(listed, ctypes.byref(entry))
    kernel.CloseHandle(listed)
    return found


def began(handle):
    """When the program behind `handle` started."""
    times = [ctypes.c_uint64() for _ in range(4)]
    need(kernel.GetProcessTimes(handle, *map(ctypes.byref, times)))
    return times[0].value


def end_started_by(pid, patience=10):
    """End every program under `pid`, except this one and those between the two."""
    keep, above, listed = {pid}, os.getpid(), parents()
    while above in listed and above not in keep:
        keep.add(above)
        above = listed[above]
    # A number is used again when its program is gone. Nothing began before the one that started it.
    under = {}
    if handle := kernel.OpenProcess(TERMINATE_QUERY_WAIT, False, pid):
        under[pid] = began(handle)
        kernel.CloseHandle(handle)
    last, found = time.monotonic() + patience, True
    while found and time.monotonic() < last:
        found = False
        for child, parent in parents().items():
            if parent not in under or child in keep or child == parent:
                continue
            handle = kernel.OpenProcess(TERMINATE_QUERY_WAIT, False, child)
            if not handle:
                continue
            when = began(handle)
            if when >= under[parent]:
                under[child] = when
                found = True
                kernel.TerminateProcess(handle, 1)
                kernel.WaitForSingleObject(handle, 5000)
            kernel.CloseHandle(handle)


def ending(pid):
    """A function that waits up to so many seconds and says whether `pid` has ended by then."""
    handle = kernel.OpenProcess(TERMINATE_QUERY_WAIT, False, pid)
    if not handle:
        return lambda seconds: True
    return lambda seconds: kernel.WaitForSingleObject(handle, int(seconds * 1000)) == 0


def run(command, cwd):
    """The exit code of `command`. An interrupted build ends it with everything it started."""
    keep = members()
    child = subprocess.Popen(command, cwd=cwd, stdin=subprocess.DEVNULL,
                             creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
    try:
        while True:
            # A wait without an end would hold back Ctrl+C until the compiler is done.
            try:
                return child.wait(timeout=.1)
            except subprocess.TimeoutExpired:
                pass
    except BaseException:
        stop(keep)
        child.wait()
        raise


def lock(file):
    """Wait until this process alone holds `file`. Windows lets go when the process ends."""
    while True:
        file.seek(0)
        try:
            return msvcrt.locking(file.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError as error:
            if error.errno != errno.EACCES:
                raise
        time.sleep(.05)


def remove(folder, patience=10):
    """Delete `folder`. The programs of a killed build need a moment to let go of theirs."""
    end = time.monotonic() + patience
    # The compiler's cache has paths over 260 characters. Without this prefix Python takes them
    # for missing, passes over them and then finds that the folder is not empty.
    folder = "\\\\?\\" + os.path.abspath(folder)
    while os.path.isdir(folder):
        try:
            shutil.rmtree(folder)
        except OSError:
            if time.monotonic() >= end:
                raise
            # Nor does Windows delete a file that is read-only, as some of that cache are.
            for place, _, files in os.walk(folder):
                for name in files:
                    try:
                        os.chmod(os.path.join(place, name), stat.S_IWRITE)
                    except OSError:
                        pass
            time.sleep(.05)


@contextmanager
def temporary_directory(**place):
    """tempfile.TemporaryDirectory for a folder that a compiler writes in."""
    folder = tempfile.mkdtemp(**place)
    try:
        yield folder
    finally:
        remove(folder)


def forget_killed_build(record, folders):
    """Delete what a build left that was ended without a word, then note this build's folders.

    Venom goes on with the checkout that its database recorded for as long as that folder is
    there, so the sources of a killed build would come back in the next one.
    """
    if record.is_file():
        for line in record.read_text(encoding="utf-8").splitlines():
            old = Path(line)
            if old.name.startswith(("pe-player-web-stage.", ".player-web.")):
                remove(old)
    record.write_text("\n".join(map(str, folders)), encoding="utf-8")


def replace(new, target, patience=10):
    """os.replace that waits for a reader. Windows refuses while anybody has `target` open."""
    end = time.monotonic() + patience
    while True:
        try:
            return os.replace(new, target)
        except PermissionError:
            if time.monotonic() >= end:
                raise
        time.sleep(.05)


def publish(files, output, patience=10):
    """Install all of `files` in `output`, or leave every old one as it was."""
    before = {file: file.with_name(file.name + ".before") for file in files}
    for file, old in before.items():
        if (output / file.name).is_file():
            shutil.copy2(output / file.name, old)
    done = []
    try:
        for file in files:
            done.append(file)
            replace(file, output / file.name, patience)
    except BaseException:
        for file in done:
            if not file.exists():
                if before[file].exists():
                    replace(before[file], output / file.name, patience)
                else:
                    (output / file.name).unlink()
        raise


def private_copy(path):
    """An open copy of `path` without a name. An open original could not be replaced."""
    copy = tempfile.TemporaryFile()
    with open(path, "rb") as file:
        shutil.copyfileobj(file, copy)
    copy.seek(0)
    return copy


def become(program, *args):
    """Run `program` with this process's input and output, and end with its exit code. An exec
    would let the caller go on before the program is done. An open file among `args` goes along
    under the same number, which is what the program is told."""
    path = shutil.which(program)
    if not path:
        raise SystemExit(f"{program} is not on PATH")
    job()
    words = [program]
    for word in args:
        if not isinstance(word, str):
            number = os.dup(word.fileno())
            os.set_inheritable(number, True)
            word = str(number)
        words.append(word)
    # Only the C runtime's own spawn hands over numbered files. It does not quote.
    raise SystemExit(os.spawnv(os.P_WAIT, path, [subprocess.list2cmdline([word]) for word in words]))


def adapter(folder, name, clang):
    """Make `folder/name.exe`, which runs `folder/name.py`, and return it."""
    program = folder / (name + ".exe")
    # Venom fingerprints its compiler executable. A new COFF timestamp on
    # this otherwise identical launcher used to invalidate every shard.
    subprocess.run([clang, "-O1", "-Wall", "-Werror", "-D_CRT_SECURE_NO_WARNINGS", "-fuse-ld=lld",
                    "-Wl,/timestamp:0", str(Path(__file__).parent / "windows/launch.c"), "-o", str(program)],
                   check=True, stdin=subprocess.DEVNULL)
    os.environ["PE_LAUNCH_PYTHON"] = sys.executable
    return program
