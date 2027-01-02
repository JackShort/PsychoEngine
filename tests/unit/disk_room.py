#!/usr/bin/env python3
"""scripts/disk_room.py: a run ends with a plain message, and with everything it started, when the disk runs low."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import disk_room
from native_player import posix_sh

# Writes its file again and again, and starts one more of its kind first.
WRITER = """
import subprocess, sys, time
from pathlib import Path
file, more = Path(sys.argv[1]), int(sys.argv[2])
if more:
    subprocess.Popen([sys.executable, "-c", sys.argv[3], str(file) + "x", str(more - 1), sys.argv[3]])
for turn in range(600):
    file.write_text(str(turn))
    time.sleep(.05)
"""


class DiskRoom(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="disk room ", ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)

    def start(self, room, look):
        """Python that fakes the free bytes. `room` is an expression for them."""
        return textwrap.dedent(f"""
            import sys, types
            from pathlib import Path
            sys.path.insert(0, {str(SCRIPTS)!r})
            import disk_room
            base = Path({str(self.base)!r})
            disk_room.LOOK_SECONDS = {look}
            disk_room.places = lambda env: [base]
            disk_room.shutil.disk_usage = lambda folder: types.SimpleNamespace(free={room})
        """)

    def shell(self, room, *command, look=.1, before="", handing_over='with_disk_room "$folder" "$@"'):
        """Run `command` as the shell scripts do."""
        (self.base / "disk_room.py").write_text(self.start(room, look) + "disk_room.main(sys.argv[1:])\n")
        code = f'scripts=$1; folder=$2; shift 2; . "$scripts/disk_room.sh"; {before} ({handing_over})'
        return subprocess.run([posix_sh(), "-c", code, "sh", SCRIPTS.as_posix(), self.base.as_posix(), *command],
                              text=True, timeout=60, capture_output=True)

    def python(self, room, *command):
        """Run `command` as the Python scripts do."""
        code = self.start(room, .1) + textwrap.dedent("""
            import subprocess
            with disk_room.watched():
                code = subprocess.run(sys.argv[1:]).returncode
            print("the block goes on")
            sys.exit(code != 0)
        """)
        return subprocess.run([sys.executable, "-B", "-c", code, *command], text=True, timeout=60, capture_output=True)

    def assert_stands_still(self, *files):
        last = [f.read_text() for f in files]
        time.sleep(.4)
        self.assertEqual([f.read_text() for f in files], last)

    def test_with_room_the_command_says_how_it_ends(self):
        done = self.shell("3 << 30", sys.executable, "-c", "import sys; print('a b' in sys.argv); sys.exit(7)", "a b")
        self.assertEqual((done.returncode, done.stdout, done.stderr), (7, "True\n", ""))
        done = self.python("3 << 30", sys.executable, "-c", "print('made')")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(sorted(done.stdout.split("\n")), ["", "made", "the block goes on"])

    def test_the_watch_ends_with_the_command(self):
        began = time.monotonic()
        # Whoever reads the output waits until the watch has let go of it too.
        self.assertEqual(self.shell("3 << 30", sys.executable, "-c", "", look=50).returncode, 0)
        self.assertLess(time.monotonic() - began, 20)

    def test_a_run_ends_with_all_it_started_when_the_disk_runs_low(self):
        for run in (self.shell, self.python):
            with self.subTest(run.__name__):
                file, second = self.base / run.__name__, self.base / (run.__name__ + "x")
                # Room until the second program writes as well.
                done = run(f"(3 << 30) if not Path({str(second)!r}).exists() else (1 << 30)",
                           sys.executable, "-c", WRITER, str(file), "1", WRITER)
                self.assertNotEqual(done.returncode, 0)
                self.assertIn("the disk is nearly full: 1.0 GB left at " + str(self.base), done.stderr)
                self.assertEqual(done.stderr.count("nearly full"), 1)
                self.assert_stands_still(file, second)

    def test_without_room_from_the_start_nothing_goes_on(self):
        sleeper = [sys.executable, "-c", "import time; time.sleep(50)"]
        for handing_over in ('with_disk_room "$folder" "$@"',
                             # The watch may be there before the command is.
                             'sleep() { command sleep 1; }; '
                             'eval "$(sed "s/exec /sleep; exec /" "$scripts/disk_room.sh")"; with_disk_room "$folder" "$@"'):
            began = time.monotonic()
            done = self.shell("1 << 30", *sleeper, handing_over=handing_over)
            self.assertNotEqual(done.returncode, 0)
            self.assertIn("nearly full", done.stderr)
            self.assertLess(time.monotonic() - began, 20)
        done = self.python("1 << 30", sys.executable, "-c", "print('made')")
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertIn("nearly full", done.stderr)

    def test_what_runs_beside_it_goes_on(self):
        other = self.base / "other"
        beside = [sys.executable, "-c", "import sys, time; from pathlib import Path; time.sleep(2); "
                                        "Path(sys.argv[1]).write_text('done')", str(other)]
        quoted = " ".join("'" + a.replace("\\", "/").replace("'", "'\\''") + "'" for a in beside)
        done = self.shell("1 << 30", sys.executable, "-c", WRITER, str(self.base / "turn"), "0",
                          before=quoted + " >/dev/null 2>&1 &")
        self.assertIn("nearly full", done.stderr)
        last = time.monotonic() + 20
        while not other.exists() and time.monotonic() < last:
            time.sleep(.1)
        self.assertEqual(other.read_text(), "done")

    def test_each_disk_is_looked_at_once(self):
        found = disk_room.places({**os.environ, "BLOOD_CACHE_DIR": str(self.base / "not" / "made yet")})
        self.assertTrue(found)
        self.assertTrue(all(f.is_dir() for f in found))
        self.assertEqual(len({f.stat().st_dev for f in found}), len(found))


if __name__ == "__main__":
    unittest.main()
