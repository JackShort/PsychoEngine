"""The private channel of the service on Windows: ffi/pipe/c, with a small service in a process of its own.

It needs Windows and cl from a Visual Studio prompt. Without them the tests are skipped.
"""
import ctypes
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
READY = sys.platform == "win32" and shutil.which("cl")
OK, INVALID, WOULD_BLOCK, CLOSED, FAILED, TAKEN, FOREIGN, ABSENT, BUSY = 0, -1, -2, -3, -4, -5, -6, -7, -8
CALLS = ["listen", "accept", "connect", "recv", "send", "wait", "close"]


class Result(ctypes.Structure):
    _fields_ = [("bytes", ctypes.c_uint64), ("status", ctypes.c_int32), ("code", ctypes.c_int32)]


class Pipes:
    """The C calls, with the answer as (status, value)."""

    def __init__(self, dll):
        self.c = ctypes.CDLL(str(dll))
        u64, size, p = ctypes.c_uint64, ctypes.c_size_t, ctypes.POINTER(Result)
        for name, back, given in (("listen", u64, [ctypes.c_char_p, size, p]), ("accept", u64, [u64, p]),
                                  ("connect", u64, [ctypes.c_char_p, size, ctypes.c_uint32, p]),
                                  ("recv", None, [u64, ctypes.c_char_p, size, p]), ("send", None, [u64, ctypes.c_char_p, size, p]),
                                  ("wait", ctypes.c_int32, [ctypes.c_uint32]), ("close", ctypes.c_int32, [u64])):
            call = getattr(self.c, "pe_pipe_" + name)
            call.restype, call.argtypes = back, given
        self.wait, self.close = self.c.pe_pipe_wait, self.c.pe_pipe_close

    def listen(self, address):
        out, raw = Result(), address if isinstance(address, bytes) else address.encode()
        handle = self.c.pe_pipe_listen(raw, len(raw), out)
        return out.status, handle

    def accept(self, listener):
        out = Result()
        handle = self.c.pe_pipe_accept(listener, out)
        return out.status, handle

    def connect(self, address, ms=2000):
        out, raw = Result(), address if isinstance(address, bytes) else address.encode()
        handle = self.c.pe_pipe_connect(raw, len(raw), ms, out)
        return out.status, handle

    def recv(self, handle, cap=1 << 16):
        out, buf = Result(), ctypes.create_string_buffer(cap)
        self.c.pe_pipe_recv(handle, buf, cap, out)
        return out.status, buf.raw[:out.bytes]

    def send(self, handle, data):
        out = Result()
        self.c.pe_pipe_send(handle, data, len(data), out)
        return out.status, out.bytes


def serve(address, dll):
    """Answers each line with "N:" and the line, N being its length. "bye" closes right after the answer."""
    pipes = Pipes(dll)
    status, listener = pipes.listen(address)
    print(status, flush=True)
    if status != OK:
        return
    callers = {}
    while True:
        while True:
            status, handle = pipes.accept(listener)
            if status != OK:
                assert status == WOULD_BLOCK, status
                break
            callers[handle] = [b"", b""]
        for handle, parts in list(callers.items()):
            while True:
                status, data = pipes.recv(handle)
                if status != OK:
                    break
                parts[0] += data
            last = False
            while b"\n" in parts[0]:
                line, parts[0] = parts[0].split(b"\n", 1)
                parts[1] += b"%d:%s\n" % (len(line), line)
                last = last or line == b"bye"
            sent = OK
            while parts[1] and sent == OK:
                sent, n = pipes.send(handle, parts[1][:1 << 17])
                parts[1] = parts[1][n:]
            if CLOSED in (status, sent) or last and not parts[1]:
                pipes.close(handle)
                del callers[handle]
        pipes.wait(60000)


@unittest.skipUnless(READY, "needs Windows and cl")
class NamedPipe(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.dll = Path(temp.name) / "pipe.dll"
        code, libs = ROOT / "ffi/pipe/c", ["advapi32.lib", "kernel32.lib"]
        for made, sources, more in (("pipe.dll", [], ["/DLL", *("/EXPORT:pe_pipe_" + name for name in CALLS)]),
                                    ("quick.exe", [ROOT / "tests/unit/named_pipe.c"], [])):
            built = subprocess.run(
                ["cl", "/nologo", "/std:clatest", "/utf-8", "/W4", "/WX", "/O2", "/DWIN32_LEAN_AND_MEAN", "/D_CRT_SECURE_NO_WARNINGS", f"/I{code}",
                 code / "pe_pipe.c", *sources, "/Fe:" + made, "/link", *more, *libs],
                cwd=temp.name, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=120)
            if built.returncode:
                raise AssertionError(built.stdout)
        cls.pipes = Pipes(cls.dll)

    @classmethod
    def tearDownClass(cls):
        # Windows deletes no library that is in use.
        ctypes.windll.kernel32.FreeLibrary(ctypes.c_void_p(cls.pipes.c._handle))

    def setUp(self):
        self.address = rf"\\.\pipe\pe-test-{os.getpid()}-{self.id().rsplit('.', 1)[-1][5:40]}"

    def service(self, program=(sys.executable, "-B", __file__)):
        run = subprocess.Popen([*program, "serve", self.address, self.dll], stdout=subprocess.PIPE, text=True)
        self.addCleanup(run.stdout.close)
        self.addCleanup(run.wait)
        self.addCleanup(run.kill)
        self.assertEqual(int(run.stdout.readline()), OK)
        return run

    def dial(self):
        status, handle = self.pipes.connect(self.address)
        self.assertEqual(status, OK)
        self.addCleanup(self.pipes.close, handle)
        return handle

    def ask(self, handle, line, seconds=20):
        """Sends a line and reads one."""
        until, left, got = time.monotonic() + seconds, line + b"\n", b""
        while not got.endswith(b"\n"):
            self.assertLess(time.monotonic(), until, "no answer")
            moved = False
            if left:
                status, n = self.pipes.send(handle, left[:1 << 17])
                self.assertIn(status, (OK, WOULD_BLOCK))
                left, moved = left[n:], n > 0
            status, data = self.pipes.recv(handle)
            self.assertIn(status, (OK, WOULD_BLOCK))
            got += data
            if not moved and not data:
                time.sleep(0.0005)
        return got[:-1]

    def test_a_name_belongs_to_one_program_until_it_ends(self):
        self.assertEqual(self.pipes.connect(self.address)[0], ABSENT)
        run = self.service()
        self.assertEqual(self.pipes.listen(self.address), (TAKEN, 0))
        self.assertEqual(self.ask(self.dial(), b"hello"), b"5:hello")
        run.kill()
        run.wait()
        # Nothing is left to clean up.
        status, listener = self.pipes.listen(self.address)
        self.assertEqual(status, OK)
        self.assertEqual(self.pipes.close(listener), OK)
        self.assertEqual(self.pipes.connect(self.address)[0], ABSENT)

    def test_long_requests_and_answers_arrive_whole(self):
        self.service()
        handle, line = self.dial(), bytes(range(32, 127)) * 50000
        self.assertEqual(self.ask(handle, line), b"%d:%s" % (len(line), line))
        self.assertEqual(self.ask(handle, b""), b"0:")

    def test_64_callers_each_get_their_own_answer(self):
        self.service()
        wrong = []

        def caller(number):
            for turn in range(20):
                line = b"%d/%d" % (number, turn)
                status, handle = self.pipes.connect(self.address, 10000)
                if status != OK:
                    return wrong.append(status)
                try:
                    if self.ask(handle, line) != b"%d:%s" % (len(line), line):
                        wrong.append(line)
                except AssertionError as error:
                    wrong.append(error)
                self.pipes.close(handle)

        callers = [threading.Thread(target=caller, args=(number,)) for number in range(64)]
        for one in callers:
            one.start()
        for one in callers:
            one.join()
        self.assertEqual(wrong, [])

    def test_any_program_can_talk_to_it_as_to_a_file(self):
        self.service()
        with open(self.address, "r+b", buffering=0) as pipe:
            pipe.write(b"from python\n")
            self.assertEqual(pipe.read(100), b"11:from python\n")

    def test_the_last_answer_can_be_read_after_the_service_closed(self):
        self.service()
        handle, line = self.dial(), b"x" * 40000 + b"\nbye\n"
        self.assertEqual(self.pipes.send(handle, line), (OK, len(line)))
        time.sleep(0.3)
        got = b""
        while True:
            status, data = self.pipes.recv(handle, 9999)
            if status != OK:
                break
            got += data
        self.assertEqual((status, got), (CLOSED, b"40000:" + b"x" * 40000 + b"\n3:bye\n"))

    def test_callers_who_leave_do_no_harm(self):
        self.service()
        for sent in (b"", b"half a line", b"x" * 60000 + b"\n") * 20:
            status, handle = self.pipes.connect(self.address)
            self.assertEqual(status, OK)
            if sent:
                self.pipes.send(handle, sent)
            self.pipes.close(handle)
        self.assertEqual(self.ask(self.dial(), b"still there"), b"11:still there")

    def test_a_caller_may_leave_at_any_moment(self):
        """The service once waited forever if a caller left between a look at the pipe and the read."""
        self.service([self.dll.with_name("quick.exe")])
        quick = subprocess.run([self.dll.with_name("quick.exe"), "call", self.address, "5000"], capture_output=True, text=True, timeout=60)
        self.assertEqual((quick.returncode, quick.stdout), (0, ""))

    def test_a_service_without_time_is_busy(self):
        status, listener = self.pipes.listen(self.address)
        self.assertEqual(status, OK)
        self.addCleanup(self.pipes.close, listener)
        first = self.dial()
        start = time.monotonic()
        self.assertEqual(self.pipes.connect(self.address, 300)[0], BUSY)
        self.assertGreater(time.monotonic() - start, 0.25)
        # Both callers are there, one after the other.
        status, one = self.pipes.accept(listener)
        self.assertEqual(status, OK)
        second = self.dial()
        status, two = self.pipes.accept(listener)
        self.assertEqual(status, OK)
        self.assertEqual(self.pipes.accept(listener), (WOULD_BLOCK, 0))
        for here, there, word in ((first, one, b"1"), (second, two, b"2")):
            self.pipes.send(here, word)
            self.assertEqual(self.pipes.recv(there), (OK, word))
            self.pipes.close(there)

    def test_waiting_ends_when_something_happens(self):
        status, listener = self.pipes.listen(self.address)
        self.assertEqual(status, OK)
        self.addCleanup(self.pipes.close, listener)
        while self.pipes.wait(0):
            pass

        def after(seconds, what):
            """How long a wait of 5 s takes, if `what` happens in the meantime."""
            timer = threading.Timer(seconds, what)
            start = time.monotonic()
            timer.start()
            self.assertEqual(self.pipes.wait(5000), 1)
            timer.join()
            return time.monotonic() - start

        files = []
        self.addCleanup(lambda: [file.close() for file in files])
        self.assertLess(after(0.2, lambda: files.append(open(self.address, "r+b", buffering=0))), 1)
        status, handle = self.pipes.accept(listener)
        self.assertEqual(status, OK)
        self.assertEqual(self.pipes.recv(handle), (WOULD_BLOCK, b""))
        self.assertLess(after(0.2, lambda: files[0].write(b"now")), 1)
        self.assertEqual(self.pipes.recv(handle), (OK, b"now"))
        self.assertEqual(self.pipes.recv(handle), (WOULD_BLOCK, b""))
        # Room to write again counts too.
        block, sent = b"y" * 65536, 0
        while True:
            status, n = self.pipes.send(handle, block)
            if status == WOULD_BLOCK:
                break
            sent += n
        self.assertGreater(sent, 0)
        self.assertLess(after(0.2, lambda: files[0].read(65536)), 1)
        self.assertEqual(self.pipes.send(handle, block), (OK, 65536))
        self.assertLess(after(0.2, files[0].close), 1)
        self.assertEqual(self.pipes.recv(handle), (CLOSED, b""))
        self.pipes.close(handle)
        # Without news it sleeps.
        while self.pipes.wait(0):
            pass
        start = time.monotonic()
        self.assertEqual(self.pipes.wait(200), 0)
        self.assertGreater(time.monotonic() - start, 0.15)

    def test_a_closed_handle_is_never_taken_for_a_new_one(self):
        status, old = self.pipes.listen(self.address)
        self.assertEqual((status, self.pipes.close(old), self.pipes.close(old)), (OK, OK, INVALID))
        status, new = self.pipes.listen(self.address)
        self.addCleanup(self.pipes.close, new)
        self.assertEqual(status, OK)
        self.assertNotEqual(old, new)
        for handle in (old, 0, 1, 2**64 - 1):
            self.assertEqual(self.pipes.accept(handle), (INVALID, 0))
        # A listener is no connection.
        self.assertEqual(self.pipes.recv(new), (INVALID, b""))
        self.assertEqual(self.pipes.send(new, b"x"), (INVALID, 0))

    def test_addresses_are_local_and_flat(self):
        head = "\\\\.\\pipe\\"
        for bad in ("", "name", head, "\\\\server\\pipe\\name", "\\\\?\\pipe\\name", head + "a\\b", head + "a/b", head + "a\0b", head + "a\nb",
                    head + "a\x7f", head + "a\x85", head + "a" * 248, "/tmp/name", head.encode() + b"\xff"):
            for call in (self.pipes.listen, self.pipes.connect):
                self.assertEqual(call(bad), (INVALID, 0), bad)
        for good in (head + "pe-test-ä b", "\\\\.\\PIPE\\pe-test-big", head + "pe-test-" + "a" * 239):
            status, listener = self.pipes.listen(good)
            self.assertEqual((status, self.pipes.close(listener)), (OK, OK), good)

    def test_only_the_user_is_let_in(self):
        status, listener = self.pipes.listen(self.address)
        self.assertEqual(status, OK)
        self.addCleanup(self.pipes.close, listener)
        # What Windows says about the pipe itself.
        advapi, kernel, word = ctypes.WinDLL("advapi32", use_last_error=True), ctypes.WinDLL("kernel32", use_last_error=True), ctypes.c_void_p
        kernel.LocalFree.argtypes = [word]
        advapi.ConvertSecurityDescriptorToStringSecurityDescriptorW.argtypes = [word, ctypes.c_uint32, ctypes.c_uint32, word, word]
        about, text = word(), ctypes.c_wchar_p()
        # 6: a kernel object. 1 | 4: the owner and who may open it.
        import msvcrt
        with open(self.address, "r+b", buffering=0) as file:
            advapi.GetSecurityInfo.argtypes = [word, ctypes.c_int, ctypes.c_uint32, word, word, word, word, word]
            self.assertEqual(advapi.GetSecurityInfo(msvcrt.get_osfhandle(file.fileno()), 6, 5, None, None, None, None, ctypes.byref(about)), 0)
        self.assertTrue(advapi.ConvertSecurityDescriptorToStringSecurityDescriptorW(about, 1, 5, ctypes.byref(text), None))
        said = text.value
        kernel.LocalFree(about)
        kernel.LocalFree(ctypes.cast(text, word))
        user = said[2:said.index("D:")]
        self.assertRegex(user, r"^S-1-[0-9-]+$")
        self.assertEqual(said, f"O:{user}D:P(A;;FA;;;{user})")
        self.assertIn(user, subprocess.run(["whoami", "/user"], capture_output=True, text=True, errors="replace").stdout)

    def test_a_program_without_the_rights_of_the_user_is_refused(self):
        """As another user would be: this thread keeps its account only for what is forbidden."""
        status, listener = self.pipes.listen(self.address)
        self.assertEqual(status, OK)
        self.addCleanup(self.pipes.close, listener)
        advapi, kernel, word = ctypes.WinDLL("advapi32", use_last_error=True), ctypes.WinDLL("kernel32", use_last_error=True), ctypes.c_void_p
        kernel.GetCurrentProcess.restype = word
        kernel.CloseHandle.argtypes = [word]
        advapi.OpenProcessToken.argtypes = [word, ctypes.c_uint32, word]
        advapi.GetTokenInformation.argtypes = [word, ctypes.c_int, word, ctypes.c_uint32, word]
        advapi.CreateRestrictedToken.argtypes = [word, ctypes.c_uint32, ctypes.c_uint32, word, ctypes.c_uint32, word, ctypes.c_uint32, word, word]
        advapi.ImpersonateLoggedOnUser.argtypes = [word]
        token, less, size = word(), word(), ctypes.c_uint32()
        self.assertTrue(advapi.OpenProcessToken(kernel.GetCurrentProcess(), 0xE, ctypes.byref(token)))
        self.addCleanup(kernel.CloseHandle, token)
        user = ctypes.create_string_buffer(256)  # TOKEN_USER begins as SID_AND_ATTRIBUTES does.
        self.assertTrue(advapi.GetTokenInformation(token, 1, user, 256, ctypes.byref(size)))
        self.assertTrue(advapi.CreateRestrictedToken(token, 0, 1, user, 0, None, 0, None, ctypes.byref(less)))
        self.addCleanup(kernel.CloseHandle, less)
        self.assertTrue(advapi.ImpersonateLoggedOnUser(less))
        try:
            refused = self.pipes.connect(self.address)
        finally:
            advapi.RevertToSelf()
        self.assertEqual(refused, (FOREIGN, 0))
        self.assertEqual(self.pipes.accept(listener), (WOULD_BLOCK, 0))
        self.dial()
        self.assertEqual(self.pipes.accept(listener)[0], OK)

    def test_a_pipe_of_another_user_is_left_alone(self):
        # These belong to Windows and let every user in.
        found = [self.pipes.connect("\\\\.\\pipe\\" + name)[0] for name in ("lsass", "srvsvc", "wkssvc")]
        self.assertEqual(set(found), {FOREIGN})

    def test_no_other_computer_gets_in(self):
        self.service()
        path = self.address.replace("\\\\.\\", "\\\\localhost\\")
        with self.assertRaises(OSError):
            open(path, "r+b", buffering=0)


if __name__ == "__main__":
    if sys.argv[1:2] == ["serve"]:
        serve(*sys.argv[2:])
    else:
        unittest.main()
