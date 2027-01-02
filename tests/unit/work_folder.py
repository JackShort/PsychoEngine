#!/usr/bin/env python3
"""scripts/work_folder.py: a test run has a work folder of its own, and nothing of it stays behind."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
from native_player import posix_sh
import work_folder

# Says where its temporary files go, leaves some there, and then waits for a line.
WORKER = """
import os, sys, tempfile
from pathlib import Path
base = Path(tempfile.gettempdir())
locked = base / "a folder" / "locked.txt"
locked.parent.mkdir()
locked.write_text("left")
locked.chmod(0o400)
deep = str(base.joinpath("a folder", *["some long name of a folder" * 4] * 3))
if os.name == "nt":
    deep = os.sep * 2 + "?" + os.sep + deep
os.makedirs(deep)
open(os.path.join(deep, "file"), "w").close()
print(os.getpid(), base, sep="\\n", flush=True)
sys.stdin.readline()
"""


# Says where compiled scripts go.
SCRIPT_FOLDERS = 'import os; print(os.environ["PE_SCRIPT_CACHE"], os.environ["PE_SCRIPT_TEST_CACHE"], sep="\\n", flush=True)'


class WorkFolder(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="work folder ", ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve()
        self.own = self.home / ".blood"
        # A test run around this one has set some of them.
        self.env = {k: v for k, v in os.environ.items() if k not in ("_PE_WORK_FOLDER", "PE_SCRIPT_CACHE", "PE_SCRIPT_TEST_CACHE")}
        self.env["HOME"] = self.home.as_posix()

    def started(self, *command, earlier="", before=""):
        """`command` in a shell that has asked for a work folder. `earlier` runs ahead of that, and `before` the command."""
        code = f'scripts=$1; shift; . "$scripts/work_folder.sh"; {earlier} own_work_folder "$scripts"; {before} "$@"'
        run = subprocess.Popen([posix_sh(), "-euc", code, "sh", SCRIPTS.as_posix(), *command], text=True,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.env)
        self.closing(run)
        return run

    def closing(self, run):
        for end in (run.stdout.close, run.stdin.close, run.wait, run.kill):
            self.addCleanup(end)

    def worker(self, **how):
        run = self.started(sys.executable, "-c", WORKER, **how)
        return run, int(run.stdout.readline()), Path(run.stdout.readline().rstrip("\n"))

    def assert_gone(self, folder):
        last = time.monotonic() + 30
        while folder.exists() and time.monotonic() < last:
            time.sleep(.05)
        self.assertFalse(folder.exists())

    def test_a_run_has_a_folder_of_its_own(self):
        (one, _, first), (two, _, second) = self.worker(), self.worker()
        self.assertEqual([f.parent.resolve() for f in (first, second)], [self.own / "tmp"] * 2)
        self.assertNotEqual(first, second)
        one.communicate("\n")
        self.assertEqual(one.returncode, 0)
        self.assert_gone(first)
        self.assertTrue((second / "a folder" / "locked.txt").exists())
        two.communicate("\n")
        self.assert_gone(second)

    def test_python_programs_get_one_as_well(self):
        code = ("import os, subprocess, sys; sys.path.insert(0, sys.argv[1]); import work_folder; env = work_folder.own(dict(os.environ)); "
                "assert work_folder.own(env) is env; sys.exit(subprocess.call([sys.executable, '-c', sys.argv[2]], env=env))")
        run = subprocess.Popen([sys.executable, "-B", "-c", code, str(SCRIPTS), WORKER], text=True, env=self.env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.closing(run)
        folder = Path([run.stdout.readline(), run.stdout.readline()][1].rstrip("\n"))
        self.assertEqual(folder.parent.resolve(), self.own / "tmp")
        run.communicate("\n")
        self.assertEqual(run.returncode, 0)
        self.assert_gone(folder)

    def test_it_goes_after_a_run_that_was_cut_off(self):
        run, pid, folder = self.worker()
        run.kill()
        os.kill(pid, signal.SIGTERM)
        self.assert_gone(folder)

    def test_a_later_run_clears_what_a_dead_one_left(self):
        ended = subprocess.Popen([sys.executable, "-c", ""])
        ended.wait()
        left, strange = self.own / "tmp" / f"{ended.pid}_", self.own / "tmp" / "strange"
        for folder in (left, strange):
            folder.mkdir(parents=True)
            (folder / "file").write_text("left")
        run, _, folder = self.worker()
        self.assert_gone(left)
        self.assertTrue(folder.exists() and strange.exists())
        run.communicate("\n")

    def test_what_a_run_starts_shares_its_folder(self):
        run = self.started(posix_sh(), "-euc", 'first=$TMPDIR; . "$0/work_folder.sh"; own_work_folder "$0"; '
                           '[ "$TMPDIR$TEMP$TMP" = "$first$first$first" ]', SCRIPTS.as_posix())
        run.communicate()
        self.assertEqual(run.returncode, 0)

    def test_a_program_that_took_the_place_of_the_shell_keeps_the_folder(self):
        run, _, folder = self.worker(before="exec")
        time.sleep(.5)
        self.assertTrue((folder / "a folder" / "locked.txt").exists())
        run.communicate("\n")
        self.assert_gone(folder)

    def test_an_older_folder_with_the_same_number_is_not_taken_over(self):
        run, _, folder = self.worker(earlier='n=$$; if [ -r /proc/self/winpid ]; then read -r n < /proc/self/winpid; fi; '
                                             'mkdir -p "$HOME/.blood/tmp/$n/old";')
        self.assertTrue(folder.name.endswith("_"))
        self.assertEqual([f.name for f in folder.iterdir()], ["a folder"])
        run.communicate("\n")
        self.assert_gone(folder)

    def watched(self, first="pass"):
        """A run with a folder, and the watch over them, which does `first` before anything else."""
        run = subprocess.Popen([sys.executable, "-c", "input()"], stdin=subprocess.PIPE)
        folder = self.own / "tmp" / str(run.pid)
        folder.mkdir(parents=True)
        code = ("import sys; sys.path.insert(0, sys.argv[1]); import pathlib, work_folder; "
                f"{first}; work_folder.main(int(sys.argv[2]), pathlib.Path(sys.argv[3]))")
        watch = subprocess.Popen([sys.executable, "-B", "-c", code, str(SCRIPTS), str(run.pid), str(folder)],
                                 stdin=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        for end in (watch.stderr.close, watch.wait, run.stdin.close, run.wait, watch.kill, run.kill):
            self.addCleanup(end)
        return run, watch, folder

    def assert_watched_to_the_end(self, run, watch, folder):
        """What the watch had to say."""
        with self.assertRaises(subprocess.TimeoutExpired):
            watch.wait(1)
        self.assertTrue(folder.exists())
        run.communicate(b"\n")
        said = watch.communicate(timeout=30)[1]
        self.assertFalse(folder.exists())
        return said

    def test_the_first_run_of_all_is_watched_to_its_end(self):
        self.assertEqual(self.assert_watched_to_the_end(*self.watched()), "")

    def test_a_fault_with_the_folders_of_others_does_not_end_the_watch(self):
        said = self.assert_watched_to_the_end(*self.watched("work_folder.sweep = None"))
        self.assertIn("TypeError", said)

    def test_two_runs_may_sweep_at_the_same_time(self):
        folders = self.home / "swept"
        for name in "abc":
            (folders / name).mkdir(parents=True)

        def done(folder):
            if folder.name == "b":
                # The other run is faster.
                folder.rmdir()
            return folder.stat().st_mtime > 0

        work_folder.sweep(folders, done)
        self.assertEqual(list(folders.iterdir()), [])

    def test_compiled_scripts_stay_until_no_run_uses_their_compiler(self):
        scripts, now = self.own / "scripts", time.time()
        for name, days in (("old", 20), ("recent", 3)):
            (scripts / name).mkdir(parents=True)
            (scripts / name / "program").write_text("compiled")
            os.utime(scripts / name, (now - days * 86400,) * 2)
        run = self.started(sys.executable, "-c", SCRIPT_FOLDERS + "; input()")
        one, two = (Path(run.stdout.readline().rstrip("\n")) for _ in range(2))
        self.assertEqual((one, one.parent.resolve()), (two, scripts))
        self.assertIn(f"name={one.name}", (SCRIPTS / "venom.pin").read_text().splitlines())
        self.assert_gone(scripts / "old")
        run.communicate("\n")
        self.assertTrue(one.is_dir() and (scripts / "recent" / "program").exists())


if __name__ == "__main__":
    unittest.main()
