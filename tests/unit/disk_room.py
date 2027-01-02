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

    def run_with(self, room, *command):
        """Run `command` under the watch. `room` is Python for the free bytes at a look."""
        code = textwrap.dedent(f"""
            import sys, types
            from pathlib import Path
            import disk_room
            base = Path(sys.argv[1])
            disk_room.LOOK_SECONDS = .1
            disk_room.shutil.disk_usage = lambda folder: types.SimpleNamespace(free={room})
            sys.exit(disk_room.run(sys.argv[2:], [base]))
        """)
        return subprocess.run([sys.executable, "-B", "-c", code, str(self.base), *command], text=True, timeout=60,
                              capture_output=True, env={**os.environ, "PYTHONPATH": str(SCRIPTS)})

    def test_with_room_the_command_says_how_it_ends(self):
        done = self.run_with("3 << 30", sys.executable, "-c", "import sys; print('made'); sys.exit(7)")
        self.assertEqual((done.returncode, done.stdout, done.stderr), (7, "made\n", ""))

    def test_without_room_nothing_starts(self):
        done = self.run_with("1 << 30", sys.executable, "-c", "print('made')")
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertIn("the disk is nearly full: 1.0 GB left at " + str(self.base), done.stderr)

    def test_a_run_ends_with_all_it_started_when_the_disk_runs_low(self):
        file = self.base / "turn"
        # Room until the second program writes as well.
        done = self.run_with("(3 << 30) if not (base / 'turnx').exists() else (1 << 30)",
                             sys.executable, "-c", WRITER, str(file), "1", WRITER)
        self.assertEqual(done.returncode, 1)
        self.assertIn("the disk is nearly full", done.stderr)
        self.assertEqual(done.stderr.count("\n"), 1)
        files = [file, self.base / "turnx"]
        last = [f.read_text() for f in files]
        time.sleep(.4)
        self.assertEqual([f.read_text() for f in files], last)

    def test_each_disk_is_looked_at_once(self):
        found = disk_room.places({**os.environ, "BLOOD_CACHE_DIR": str(self.base / "not" / "made yet")})
        self.assertTrue(found)
        self.assertTrue(all(f.is_dir() for f in found))
        self.assertEqual(len({f.stat().st_dev for f in found}), len(found))


if __name__ == "__main__":
    unittest.main()
