"""Unit tests for scripts/native_profile.py, without a game."""
import argparse
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import native_profile

# A player that says it is there and then plays on, as one does that waits for a tick that never comes.
PLAYER = """#!/bin/sh
cp "$2" "$(dirname "$2")/there.json"
exec sleep 60
"""


class NativeProfileTests(unittest.TestCase):
    def run_with(self, player, run, first=None):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            program, report, seen = folder / "game", folder / "report.json", {}
            program.write_text(player)
            program.chmod(0o755)
            report.write_text(json.dumps(run))
            args = argparse.Namespace(first=first, scale=1, after={"frames": 4}, within=20, seconds=3, profile="high", size="64x64")

            def look(pid, seconds, where):
                seen.update(pid=pid, seconds=seconds, steps=json.loads((where / "take.json").read_text()))
                return "calls"

            before, native_profile.sample = native_profile.sample, look
            try:
                self.assertEqual(native_profile.play(program, report, folder, args), "calls")
            finally:
                native_profile.sample = before
            return seen

    def test_it_looks_from_the_middle_or_from_the_tick_that_was_asked_for(self):
        run = {"tick": 640, "recording": {"ticks": 640}}
        self.assertEqual(self.run_with(PLAYER, run)["steps"][2]["wait"], {"tick": 320})
        seen = self.run_with(PLAYER, run, 500)
        self.assertEqual((seen["steps"][2]["wait"], seen["seconds"]), ({"tick": 500}, 3))

    def test_a_player_that_never_gets_there(self):
        with self.assertRaisesRegex(ValueError, "did not reach tick 320:\nno card"):
            self.run_with("#!/bin/sh\necho no card\nexit 1\n", {"tick": 640})


if __name__ == "__main__":
    unittest.main()
