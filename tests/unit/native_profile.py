"""Unit tests for scripts/native_profile.py, without a game."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import native_profile

# A player that says it is there and then plays on, as one does that waits for a tick that never comes.
# Python runs it, since Windows starts no script by itself.
PLAYER = """import pathlib, shutil, sys, time
take = pathlib.Path(sys.argv[2])
shutil.copyfile(take, take.with_name("there.json"))
time.sleep(60)
"""
start = subprocess.Popen


class NativeProfileTests(unittest.TestCase):
    def run_with(self, player, run, first=None):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            program, report, seen = folder / "game", folder / "report.json", {}
            program.write_text(player)
            report.write_text(json.dumps(run))
            args = argparse.Namespace(first=first, scale=1, after={"frames": 4}, within=20, seconds=3, profile="high", size="64x64")

            def look(pid, seconds, where):
                seen.update(pid=pid, seconds=seconds, steps=json.loads((where / "take.json").read_text()))
                return "calls"

            with mock.patch.object(native_profile, "sample", look), \
                    mock.patch.object(subprocess, "Popen", lambda command, **how: start([sys.executable, *command], **how)):
                self.assertEqual(native_profile.play(program, report, folder, args), "calls")
            return seen

    def test_it_looks_from_the_middle_or_from_the_tick_that_was_asked_for(self):
        run = {"tick": 640, "recording": {"ticks": 640}}
        self.assertEqual(self.run_with(PLAYER, run)["steps"][2]["wait"], {"tick": 320})
        seen = self.run_with(PLAYER, run, 500)
        self.assertEqual((seen["steps"][2]["wait"], seen["seconds"]), ({"tick": 500}, 3))

    def test_a_player_that_never_gets_there(self):
        with self.assertRaisesRegex(ValueError, "did not reach tick 320:\nno card"):
            self.run_with("print('no card')\nraise SystemExit(1)\n", {"tick": 640})


if __name__ == "__main__":
    unittest.main()
