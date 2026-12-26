"""A script that calls itself without an end is stopped, and the player goes on: packages/pe-script/c.

The script is endless_script.c, which fails in the way of a compiled one, so no Venom compiler is needed.
On Windows it needs cl from a Visual Studio prompt or clang, elsewhere cc. Without them the tests are skipped.
"""
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WINDOWS = sys.platform == "win32"
COMPILER = next(filter(None, map(shutil.which, ["cl", "clang"] if WINDOWS else ["cc"])), None)


def build(folder, code, made, *more):
    if Path(COMPILER).stem.lower() == "cl":
        library = "/DGAME" in more
        command = ["cl", "/nologo", "/std:clatest", "/utf-8", "/W4", "/WX", "/wd4702", "/O2", "/DWIN32_LEAN_AND_MEAN", "/D_CRT_SECURE_NO_WARNINGS",
                   *more, *code, "/Fe:" + made, *(["/LD"] if library else [])]
    else:
        command = [COMPILER, "-std=gnu2x", "-Wall", "-Wextra", "-Wno-unused-parameter", "-Wno-infinite-recursion", "-O2",
                   *(["-DWIN32_LEAN_AND_MEAN", "-D_CRT_SECURE_NO_WARNINGS"] if WINDOWS else ["-D_GNU_SOURCE", "-pthread"]),
                   *(word.replace("/", "-", 1) for word in more), *code, "-o", made]
        if "/DGAME" in more:
            command += ["-shared"] if WINDOWS else ["-shared", "-fPIC"]
        elif sys.platform == "linux":
            command += ["-ldl"]
    built = subprocess.run(command, cwd=folder, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=120)
    if built.returncode:
        raise AssertionError(built.stdout)


@unittest.skipUnless(COMPILER, "needs a C compiler")
class EndlessScript(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.folder = Path(temp.name)
        test, loader = ROOT / "tests/unit/endless_script.c", ROOT / "packages/pe-script/c/pe_script_dl.c"
        build(cls.folder, [test], "game.dll", "/DGAME")
        build(cls.folder, [test, loader], "player.exe", "/I" + str(loader.parent))

    def play(self, what):
        run = subprocess.run([self.folder / "player.exe", self.folder / "game.dll", what], cwd=self.folder,
                             stdout=subprocess.PIPE, text=True, timeout=60)
        return run.returncode, run.stdout.split("\n")[0]

    def test_it_stops_each_time_and_the_game_goes_on(self):
        self.assertEqual(self.play("first"), (0, "done"))

    def test_it_does_so_on_six_threads_at_once(self):
        self.assertEqual(self.play("threads"), (0, "done"))

    def test_a_script_that_asks_for_memory_on_its_way_down_leaves_none_of_its_locks_behind(self):
        self.assertEqual(self.play("memory"), (0, "done"))

    def test_other_faults_still_end_the_program(self):
        code, said = self.play("address")
        self.assertEqual(said, "alive")
        self.assertIn(code, [0xC0000005] if WINDOWS else [-signal.SIGSEGV, -signal.SIGBUS])
        code, said = self.play("engine")
        self.assertEqual(said, "alive")
        self.assertIn(code, [0xC00000FD] if WINDOWS else [-signal.SIGSEGV, -signal.SIGBUS])


if __name__ == "__main__":
    unittest.main()
