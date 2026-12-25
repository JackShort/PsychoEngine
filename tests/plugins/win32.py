"""What a test sees of another program on Windows: its windows, icons and version details.

Everything goes through the functions Explorer and Task Manager use. Run as a program it is one of
the helpers below, which need a process of their own. Only the standard library is used.
"""
import ctypes as c
from ctypes import wintypes as w
import json
from pathlib import Path
import struct
import subprocess
import sys
import time
import zlib

user, kernel, gdi = (c.WinDLL(n, use_last_error=True) for n in ("user32", "kernel32", "gdi32"))
shell, version = (c.WinDLL(n, use_last_error=True) for n in ("shell32", "version"))
VISIT = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
P = c.c_void_p
for library, name, result, arguments in [
    (user, "EnumWindows", w.BOOL, [VISIT, w.LPARAM]), (user, "EnumChildWindows", w.BOOL, [w.HWND, VISIT, w.LPARAM]),
    (user, "GetWindowThreadProcessId", w.DWORD, [w.HWND, P]), (user, "IsWindowVisible", w.BOOL, [w.HWND]),
    (user, "GetWindowLongW", w.LONG, [w.HWND, c.c_int]), (user, "GetClassNameW", c.c_int, [w.HWND, w.LPWSTR, c.c_int]), (user, "IsHungAppWindow", w.BOOL, [w.HWND]),
    (user, "SendMessageTimeoutW", P, [w.HWND, w.UINT, w.WPARAM, P, w.UINT, w.UINT, P]),
    (user, "PostMessageW", w.BOOL, [w.HWND, w.UINT, w.WPARAM, w.LPARAM]),
    (user, "GetWindowRect", w.BOOL, [w.HWND, P]), (user, "GetDC", w.HDC, [w.HWND]), (user, "ReleaseDC", c.c_int, [w.HWND, w.HDC]),
    (user, "PrintWindow", w.BOOL, [w.HWND, w.HDC, w.UINT]), (user, "PrivateExtractIconsW", w.UINT, [w.LPCWSTR, c.c_int, c.c_int, c.c_int, P, P, w.UINT, w.UINT]),
    (user, "DrawIconEx", w.BOOL, [w.HDC, c.c_int, c.c_int, w.HICON, c.c_int, c.c_int, w.UINT, P, w.UINT]), (user, "DestroyIcon", w.BOOL, [w.HICON]),
    (user, "CreateWindowStationW", P, [P, w.DWORD, w.DWORD, P]), (user, "SetProcessWindowStation", w.BOOL, [P]),
    (user, "CreateDesktopW", P, [w.LPCWSTR, P, P, w.DWORD, w.DWORD, P]),
    (user, "SetThreadDesktop", w.BOOL, [P]), (user, "GetUserObjectInformationW", w.BOOL, [P, c.c_int, P, w.DWORD, P]),
    (gdi, "CreateCompatibleDC", w.HDC, [w.HDC]), (gdi, "CreateDIBSection", P, [w.HDC, P, w.UINT, P, P, w.DWORD]),
    (gdi, "SelectObject", P, [w.HDC, P]), (gdi, "DeleteObject", w.BOOL, [P]), (gdi, "DeleteDC", w.BOOL, [w.HDC]),
    (shell, "ExtractIconExW", w.UINT, [w.LPCWSTR, c.c_int, P, P, w.UINT]), (shell, "ShellExecuteExW", w.BOOL, [P]),
    (shell, "SHGetFileInfoW", P, [w.LPCWSTR, w.DWORD, P, w.UINT, w.UINT]),
    (version, "GetFileVersionInfoSizeW", w.DWORD, [w.LPCWSTR, P]), (version, "GetFileVersionInfoW", w.BOOL, [w.LPCWSTR, w.DWORD, w.DWORD, P]),
    (version, "VerQueryValueW", w.BOOL, [P, w.LPCWSTR, P, P]),
    (user, "MoveWindow", w.BOOL, [w.HWND, c.c_int, c.c_int, c.c_int, c.c_int, w.BOOL]),
    (user, "SystemParametersInfoW", w.BOOL, [w.UINT, w.UINT, P, w.UINT]),
    (kernel, "GetProcessId", w.DWORD, [w.HANDLE]), (kernel, "WaitForSingleObject", w.DWORD, [w.HANDLE, w.DWORD]),
    (kernel, "GetExitCodeProcess", w.BOOL, [w.HANDLE, P]), (kernel, "TerminateProcess", w.BOOL, [w.HANDLE, w.UINT]),
    (kernel, "CreateProcessW", w.BOOL, [w.LPCWSTR, w.LPWSTR, P, P, w.BOOL, w.DWORD, P, w.LPCWSTR, P, P]),
    (kernel, "CreateFileW", w.HANDLE, [w.LPCWSTR, w.DWORD, w.DWORD, P, w.DWORD, w.DWORD, w.HANDLE]),
    (kernel, "GetConsoleScreenBufferInfo", w.BOOL, [w.HANDLE, P]), (kernel, "CreateToolhelp32Snapshot", w.HANDLE, [w.DWORD, w.DWORD]),
    (kernel, "ReadConsoleOutputCharacterW", w.BOOL, [w.HANDLE, w.LPWSTR, w.DWORD, w.DWORD, P]),
    (kernel, "Process32FirstW", w.BOOL, [w.HANDLE, P]), (kernel, "Process32NextW", w.BOOL, [w.HANDLE, P]), (kernel, "CloseHandle", w.BOOL, [w.HANDLE]),
]:
    function = getattr(library, name)
    function.restype, function.argtypes = result, arguments


# Real pixels, whatever the display's scale.
user.SetProcessDpiAwarenessContext(P(-4))


def check(ok, what):
    if not ok:
        raise OSError(what + ": " + str(c.WinError(c.get_last_error())))
    return ok


def free():
    """The main monitor without the task bar: left, top, right and bottom."""
    area = w.RECT()
    check(user.SystemParametersInfoW(0x30, 0, c.byref(area), 0), "SystemParametersInfo")
    return area.left, area.top, area.right, area.bottom


def png(path, width, height, rgba):
    rows = b"".join(b"\0" + rgba[y * width * 4:(y + 1) * width * 4] for y in range(height))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    Path(path).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) +
                           chunk(b"IDAT", zlib.compress(rows, 1)) + chunk(b"IEND", b""))


# Processes

class Entry(c.Structure):
    _fields_ = [("size", w.DWORD), ("usage", w.DWORD), ("pid", w.DWORD), ("heap", P), ("module", w.DWORD), ("threads", w.DWORD),
                ("parent", w.DWORD), ("priority", w.LONG), ("flags", w.DWORD), ("name", w.WCHAR * 260)]


def processes():
    """Name and parent of every process, by ID."""
    snapshot, entry, out = kernel.CreateToolhelp32Snapshot(2, 0), Entry(size=c.sizeof(Entry)), {}
    more = kernel.Process32FirstW(snapshot, c.byref(entry))
    while more:
        out[entry.pid] = (entry.name, entry.parent)
        more = kernel.Process32NextW(snapshot, c.byref(entry))
    kernel.CloseHandle(snapshot)
    return out


# Windows

class Window:
    def __init__(self, handle):
        self.handle = handle
        name = c.create_unicode_buffer(256)
        user.GetClassNameW(handle, name, 256)
        self.kind = name.value

    def ask(self, message, a=0, b=None, wait=2000):
        """Send a message. None when the window does not answer in time."""
        out = c.c_size_t()
        return out.value if user.SendMessageTimeoutW(self.handle, message, a, b, 2, wait, c.byref(out)) else None

    @property
    def text(self):
        buffer = c.create_unicode_buffer(32768)
        self.ask(0x0D, len(buffer), c.cast(buffer, P))
        return buffer.value

    @property
    def hung(self):
        return bool(user.IsHungAppWindow(self.handle))

    def icon(self, large):
        return self.ask(0x7F, 1 if large else 0)

    def place(self, x, y, width, height):
        user.MoveWindow(self.handle, x, y, width, height, True)

    def close(self):
        user.PostMessageW(self.handle, 0x10, 0, 0)

    def children(self):
        out = []
        user.EnumChildWindows(self.handle, VISIT(lambda h, _: out.append(Window(h)) or True), 0)
        return out

    def picture(self):
        """Width, height and RGBA of the window as Windows composes it, also when covered."""
        area = w.RECT()
        check(user.GetWindowRect(self.handle, c.byref(area)), "GetWindowRect")
        size = area.right - area.left, area.bottom - area.top
        return *size, painted(*size, lambda dc: user.PrintWindow(self.handle, dc, 2))


def painted(width, height, draw):
    header = c.create_string_buffer(struct.pack("<IiiHHIIiiII", 40, width, -height, 1, 32, 0, 0, 0, 0, 0, 0))
    screen, bits = user.GetDC(None), P()
    dc = gdi.CreateCompatibleDC(screen)
    bitmap = check(gdi.CreateDIBSection(dc, header, 0, c.byref(bits), None, 0), "CreateDIBSection")
    old = gdi.SelectObject(dc, bitmap)
    try:
        check(draw(dc), "drawing")
        gdi.GdiFlush()
        raw = bytearray(c.string_at(bits, width * height * 4))
    finally:
        gdi.SelectObject(dc, old)
        gdi.DeleteObject(bitmap)
        gdi.DeleteDC(dc)
        user.ReleaseDC(None, screen)
    raw[0::4], raw[2::4] = raw[2::4], raw[0::4]
    return bytes(raw)


def windows(pid):
    """The windows of one process that a person can see. A tool window, such as the one winit keeps for its events, is none."""
    out = []
    def visit(handle, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(handle, c.byref(owner))
        if owner.value == pid and user.IsWindowVisible(handle) and not user.GetWindowLongW(handle, -20) & 0x80:
            out.append(Window(handle))
        return True
    user.EnumWindows(VISIT(visit), 0)
    return out


CONSOLES = ("ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS", "PseudoConsoleWindow")


def consoles():
    """Every console window on the desktop."""
    out = []
    user.EnumWindows(VISIT(lambda h, _: out.append(h) or True), 0)
    return {h for h in out if user.IsWindowVisible(h) and Window(h).kind in CONSOLES}


# What the shell reads from a program

def icon(path, side):
    """The program's first icon at one size, as RGBA over nothing."""
    handle = w.HICON()
    count = user.PrivateExtractIconsW(str(path), 0, side, side, c.byref(handle), None, 1, 0)
    assert count == 1 and handle, (path, side, count)
    out = painted(side, side, lambda dc: user.DrawIconEx(dc, 0, 0, handle, side, side, 0, None, 3))
    user.DestroyIcon(handle)
    return out


class FileInfo(c.Structure):
    _fields_ = [("icon", w.HICON), ("index", c.c_int), ("attributes", w.DWORD), ("name", w.WCHAR * 260), ("kind", w.WCHAR * 80)]


def shown_icons(path):
    """How many icons the file has, and whether Explorer gets a large and a small one."""
    count = shell.ExtractIconExW(str(path), -1, None, None, 0)
    got = []
    for flags in (0x100, 0x101):
        info = FileInfo()
        shell.SHGetFileInfoW(str(path), 0, c.byref(info), c.sizeof(info), flags)
        got.append(bool(info.icon))
        user.DestroyIcon(info.icon)
    return count, got


def details(path):
    """The version details that Properties and Task Manager show."""
    size = check(version.GetFileVersionInfoSizeW(str(path), None), "GetFileVersionInfoSize")
    data = c.create_string_buffer(size)
    check(version.GetFileVersionInfoW(str(path), 0, size, data), "GetFileVersionInfo")
    def query(key):
        at, length = P(), w.UINT()
        check(version.VerQueryValueW(data, key, c.byref(at), c.byref(length)), key)
        return at.value, length.value
    at, length = query("\\")
    fixed = struct.unpack("<13I", c.string_at(at, length))
    at, length = query("\\VarFileInfo\\Translation")
    language, page = struct.unpack("<HH", c.string_at(at, 4))
    out = {"fixed": fixed}
    for key in ("FileDescription", "FileVersion", "OriginalFilename", "ProductName", "ProductVersion"):
        at, _ = query(f"\\StringFileInfo\\{language:04x}{page:04x}\\{key}")
        out[key] = c.wstring_at(at)
    # A game does not have to name these.
    for key in ("CompanyName", "LegalCopyright"):
        at, length = P(), w.UINT()
        if version.VerQueryValueW(data, f"\\StringFileInfo\\{language:04x}{page:04x}\\{key}", c.byref(at), c.byref(length)):
            out[key] = c.wstring_at(at)
    return out


# Starting a program as a person does

class Execute(c.Structure):
    _fields_ = [("size", w.DWORD), ("mask", w.ULONG), ("window", w.HWND), ("verb", w.LPCWSTR), ("file", w.LPCWSTR), ("arguments", w.LPCWSTR),
                ("folder", w.LPCWSTR), ("show", c.c_int), ("instance", w.HINSTANCE), ("list", P), ("kind", w.LPCWSTR), ("key", w.HKEY),
                ("hotkey", w.DWORD), ("icon", w.HANDLE), ("process", w.HANDLE)]


class Startup(c.Structure):
    _fields_ = [("size", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR), ("title", w.LPWSTR), ("place", w.DWORD * 7), ("flags", w.DWORD),
                ("show", w.WORD), ("more", w.WORD), ("data", P), ("handles", w.HANDLE * 3)]


class Handle:
    """A process started here. Leaving the block ends it if it still runs."""
    def __init__(self, handle):
        self.handle, self.pid = handle, kernel.GetProcessId(handle)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.wait(0) is None:
            kernel.TerminateProcess(self.handle, 99)
        kernel.CloseHandle(self.handle)

    def wait(self, seconds):
        """The exit code, or None while it runs."""
        if kernel.WaitForSingleObject(self.handle, round(seconds * 1000)):
            return None
        code = w.DWORD()
        kernel.GetExitCodeProcess(self.handle, c.byref(code))
        return code.value


def opened(path, arguments=""):
    """Open a file as Explorer does: no console, no output."""
    ask = Execute(size=c.sizeof(Execute), mask=0x440, file=str(path), arguments=arguments, folder=str(Path(path).parent), show=1)
    check(shell.ShellExecuteExW(c.byref(ask)), "ShellExecuteEx")
    return Handle(ask.process)


def unseen(command):
    """Start a program in a window station without a screen, as a service has."""
    station = check(user.CreateWindowStationW(None, 0, 0x37F, None), "CreateWindowStation")
    name = c.create_unicode_buffer(256)
    check(user.GetUserObjectInformationW(station, 2, name, 512, None), "GetUserObjectInformation")
    check(user.SetProcessWindowStation(station), "SetProcessWindowStation")
    check(user.CreateDesktopW("default", None, None, 0, 0x1FF, None), "CreateDesktop")
    start, made = Startup(size=c.sizeof(Startup), desktop=name.value + "\\default"), (P * 3)()
    line = c.create_unicode_buffer(subprocess.list2cmdline(command))
    check(kernel.CreateProcessW(None, line, None, None, False, 8, None, None, c.byref(start), made), "CreateProcess")
    return Handle(made[0])


def behind(command):
    """Start a program on a desktop of its own, where it opens windows that nobody sees. This process then sees only that desktop."""
    name = f"checks-{kernel.GetCurrentProcessId()}"
    desktop = check(user.CreateDesktopW(name, None, None, 0, 0x1FF, None), "CreateDesktop")
    check(user.SetThreadDesktop(desktop), "SetThreadDesktop")
    start, made = Startup(size=c.sizeof(Startup), desktop=name), (P * 3)()
    line = c.create_unicode_buffer(subprocess.list2cmdline(command))
    check(kernel.CreateProcessW(None, line, None, None, False, 8, None, None, c.byref(start), made), "CreateProcess")
    return Handle(made[0])


def screen():
    """The text on this process's console."""
    out = kernel.CreateFileW("CONOUT$", 0xC0000000, 3, None, 3, 0, None)
    info = (w.SHORT * 11)()
    check(kernel.GetConsoleScreenBufferInfo(out, info), "GetConsoleScreenBufferInfo")
    width, last, lines, read = info[0], info[3], [], w.DWORD()
    for y in range(last + 1):
        row = c.create_unicode_buffer(width + 1)
        kernel.ReadConsoleOutputCharacterW(out, row, width, y << 16, c.byref(read))
        lines.append(row.value.rstrip())
    return "\n".join(lines).strip()


def on_console(line, work, timeout=60):
    """Run one command line in a hidden console of its own, with nothing redirected. Returns its exit code and the screen."""
    out = Path(work).resolve() / f"console-{time.monotonic_ns()}.json"
    hidden = subprocess.STARTUPINFO(dwFlags=subprocess.STARTF_USESHOWWINDOW, wShowWindow=0)
    subprocess.run([sys.executable, "-X", "utf8", "-B", __file__, "console", str(out), line], cwd=work, startupinfo=hidden,
                   creationflags=subprocess.CREATE_NEW_CONSOLE, timeout=timeout, check=True)
    return tuple(json.loads(out.read_text(encoding="utf-8")))


def apart(action, *arguments, timeout=60):
    """Run a helper below without a console. A child of this process would find this one's."""
    proc = subprocess.run([sys.executable, "-X", "utf8", "-B", __file__, action, *map(str, arguments)],
                          creationflags=subprocess.DETACHED_PROCESS, stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding="utf-8", timeout=timeout)
    assert not proc.returncode, proc.stderr[-3000:]
    return json.loads(proc.stdout)


def message(path, arguments=""):
    """Open a program that cannot start, read its message box and close it with OK."""
    return answered(opened(path, arguments), 30)


def crash(seconds, *command):
    """The message box of a game that fails while nobody sees its window."""
    return answered(behind(command), float(seconds))


def driven(seconds, plan, *command):
    """Send messages to a game that nobody sees. A step of the plan waits until a file exists, moves the
    window, asks the game to close, or asks and tells it what happens to the session or the power. Returns the answers and
    the exit code, or None where the game had to be stopped."""
    out, end = [], time.monotonic() + float(seconds)
    with behind(command) as run:
        for step in json.loads(plan):
            while not Path(step.get("until", ".")).exists():
                assert run.wait(.05) is None and time.monotonic() < end, (step, run.wait(0), out)
            game = next((x for x in windows(run.pid) if x.kind != "#32770"), None)
            if "place" in step:
                game.place(*step["place"])
            if "close" in step:
                game.close()
            for message, a, b in step.get("ask", []):
                # The end of a session may take five seconds.
                out.append(game.ask(message, a, b, 5000))
            time.sleep(step.get("rest", 0))
        return dict(answers=out, code=run.wait(max(0, end - time.monotonic())))


def answered(started, seconds):
    """Also a message box of a process that the program started and that outlives it. `left` are those that stay after the box."""
    with started as run:
        end, family = time.monotonic() + seconds, {run.pid}
        while time.monotonic() < end:
            alive, ended = processes(), run.wait(.05) is not None
            family |= {pid for pid, (_, parent) in alive.items() if parent == run.pid}
            if ended and not family & alive.keys() - {run.pid}:
                break
            box = next((x for pid in family for x in windows(pid) if x.kind == "#32770"), None)
            if box:
                parts = box.children()
                out = dict(title=box.text, text=[x.text for x in parts if x.kind == "Static" and x.text], buttons=[x.text for x in parts if x.kind == "Button"])
                box.close()
                code, last = run.wait(10), time.monotonic() + 10
                while (left := sorted(family & processes().keys() - {run.pid})) and time.monotonic() < last:
                    time.sleep(.05)
                return dict(out, code=code, left=left)
        return dict(code=run.wait(0), text=None)


def hidden(seconds, *command):
    """Exit code of a program without a screen, or None when it had to be stopped."""
    with unseen(command) as run:
        return run.wait(float(seconds))


if __name__ == "__main__":
    action, *rest = sys.argv[1:]
    if action == "console":
        out, line = rest
        code = subprocess.run(line).returncode
        # The game writes after its starter has gone when nothing waits for it.
        time.sleep(1)
        Path(out).write_text(json.dumps([code, screen()]), encoding="utf-8")
    else:
        print(json.dumps({"message": message, "hidden": hidden, "crash": crash, "driven": driven}[action](*rest)))
