"""A windowed game finds the console that started it, unless its output already goes somewhere else.

A worker that outlives the command which started it must not hold on to the terminal. It needs what
end_session.py needs, and is skipped without it.
"""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path[:0] = [str(Path(__file__).resolve().parent), str(Path(__file__).resolve().parents[1] / "plugins")]
from end_session import READY, build_with_sdl
if sys.platform == "win32":
    import win32

ATTACHED, APART = 11, 10
START = """
import subprocess, sys
nothing = dict.fromkeys(("stdin", "stdout", "stderr"), subprocess.DEVNULL) if sys.argv[2] == "nowhere" else {}
sys.exit(subprocess.run([sys.argv[1]], creationflags=subprocess.DETACHED_PROCESS, **nothing).returncode)
"""


@unittest.skipUnless(READY, "needs Windows, cl and the SDL of scripts/native_libraries.py")
class ParentConsole(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.folder = Path(temp.name)
        build_with_sdl("parent_console.c", cls.folder, "game.exe")
        (cls.folder / "start.py").write_text(START, encoding="utf-8")

    def start(self, output):
        """From a program on a console of its own, like a terminal."""
        return win32.on_console(subprocess.list2cmdline([sys.executable, "start.py", str(self.folder / "game.exe"), output]), self.folder)

    def test_without_an_output_it_writes_on_the_console(self):
        code, text = self.start("console")
        self.assertEqual((code, text.strip()), (ATTACHED, "said"))

    def test_a_worker_with_its_outputs_given_leaves_the_console_alone(self):
        self.assertEqual(self.start("nowhere")[0], APART)


if __name__ == "__main__":
    unittest.main()
