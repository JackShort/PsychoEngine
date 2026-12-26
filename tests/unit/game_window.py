"""The window code of the desktop player on Windows, in a hidden window: game_window.c.

It needs what end_session.py needs. Without that the test is skipped.
"""
from pathlib import Path
import subprocess
import tempfile
import unittest

import end_session


@unittest.skipUnless(end_session.READY, "needs Windows, cl and the SDL of scripts/native_libraries.py")
class GameWindow(unittest.TestCase):
    def test_sizes_modes_reasons_and_long_texts(self):
        with tempfile.TemporaryDirectory() as folder:
            end_session.build_with_sdl("game_window.c", Path(folder), "window.exe")
            done = subprocess.run([Path(folder) / "window.exe"], stdout=subprocess.PIPE, text=True, encoding="utf-8", timeout=60)
        self.assertEqual((done.returncode, done.stdout), (0, ""))


if __name__ == "__main__":
    unittest.main()
