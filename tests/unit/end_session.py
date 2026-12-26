"""Signing out of Windows with a game open: the game writes its save before Windows gets its answer.

The game is end_session.c with the desktop player's own window code, in a hidden window. It needs
Windows, the SDL of ffi/sdl3/vendor (scripts/native_libraries.py) or of PSYCHOENGINE_SDL, and cl from a
Visual Studio prompt. Without one of them the tests are skipped.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
SDL = Path(os.environ.get("PSYCHOENGINE_SDL") or ROOT / "ffi/sdl3/vendor/windows-x64")
QUERY, END = 0x11, 0x16  # WM_QUERYENDSESSION, WM_ENDSESSION
LOGOFF = 0x80000000
READY = sys.platform == "win32" and shutil.which("cl") and (SDL / "include/SDL3/SDL.h").is_file()


def build_with_sdl(source, folder, name):
    """A program from a file of this folder and the window code of the desktop player, with the SDL that it needs."""
    lib = SDL / "lib" if (SDL / "lib/SDL3.lib").is_file() else SDL / "lib/x64"
    shutil.copy(lib / "SDL3.dll", folder)
    c = ROOT / "ffi/sdl3/c"
    built = subprocess.run(
        ["cl", "/nologo", "/std:clatest", "/experimental:c11atomics", "/utf-8", "/W3", "/WX", "/wd4819", "/O2",
         "/DWIN32_LEAN_AND_MEAN", "/DUNICODE", "/D_UNICODE", "/D_CRT_SECURE_NO_WARNINGS", f"/I{c}", f"/I{SDL / 'include'}",
         ROOT / "tests/unit" / source, c / "pe_sdl3_shim.c", c / "win_helpers.c", f"/Fe:{name}",
         "/link", lib / "SDL3.lib", "user32.lib", "gdi32.lib", "kernel32.lib"],
        cwd=folder, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=120)
    if built.returncode:
        raise AssertionError(built.stdout)


@unittest.skipUnless(READY, "needs Windows, cl and the SDL of scripts/native_libraries.py")
class EndSession(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import ctypes
        from ctypes import wintypes
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.folder = Path(temp.name)
        build_with_sdl("end_session.c", cls.folder, "game.exe")
        cls.user = ctypes.WinDLL("user32", use_last_error=True)
        cls.user.SendMessageTimeoutW.argtypes = [
            wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM, wintypes.UINT, wintypes.UINT, ctypes.POINTER(ctypes.c_size_t)]
        cls.answer = ctypes.c_size_t

    def play(self, how):
        self.save = self.folder / f"{self.id().rsplit('.', 1)[-1]}.save"
        game = subprocess.Popen([self.folder / "game.exe", self.save, how], stdout=subprocess.PIPE, text=True)
        self.addCleanup(game.stdout.close)
        self.addCleanup(game.wait)
        self.addCleanup(game.kill)
        self.window = int(game.stdout.readline())
        return game

    def send(self, message, wide):
        """As Windows does it: from another program, waiting for the answer. None if the program ended instead."""
        out = self.answer(99)
        there = self.user.SendMessageTimeoutW(self.window, message, wide, LOGOFF, 0, 5000, out)
        return out.value if there else None

    def ends_well(self, game):
        self.assertEqual(self.send(QUERY, 0), 1)
        self.assertFalse(self.save.exists())
        self.send(END, 1)
        self.assertTrue(self.save.exists(), "Windows had its answer before the save was written")
        self.assertEqual(game.wait(5), 0)
        self.assertEqual(self.save.read_text(), "saved")

    def test_a_game_that_draws_saves_before_windows_goes_on(self):
        self.ends_well(self.play("draws"))

    def test_a_game_that_waits_for_events_does_too(self):
        self.ends_well(self.play("waits"))

    def test_a_shutdown_that_was_called_off_changes_nothing(self):
        game = self.play("draws")
        self.assertEqual(self.send(QUERY, 0), 1)
        self.assertEqual(self.send(END, 0), 0)
        time.sleep(0.3)
        self.assertIsNone(game.poll())
        self.assertFalse(self.save.exists())
        self.ends_well(game)


if __name__ == "__main__":
    unittest.main()
