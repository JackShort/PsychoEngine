"""Unit tests for the reading of times in scripts/native_pace.py."""
import argparse
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts import native_pace


def span(name, frame, ms, **more):
    return {"ph": "X", "cat": "gpu", "name": name, "dur": ms * 1000, "args": {"frame": frame, **more}}


class NativePaceTests(unittest.TestCase):
    def test_passes_are_averaged_over_the_last_pictures_and_sorted(self):
        last = native_pace.LAST
        events = [{"ph": "X", "cat": "cpu", "tid": 1, "name": "encode", "dur": 9000, "args": {"frame": 1}}]
        for frame in range(last + 30):
            slow = 0 if frame >= 30 else 50
            events += [span("Device frame", frame, 10 + slow, unnamedMs=1), span("lamps", frame, 2 + slow),
                       span("lamps", frame, 1), span("forward", frame, 6), span("tiny", frame, 0.001)]
        found = native_pace.by_pass(events)
        self.assertEqual(found, {"frames": last, "ms": 10, "unnamed": 1, "passes": {"forward": 6, "lamps": 3}})
        self.assertEqual(list(found["passes"]), ["forward", "lamps"])
        with self.assertRaisesRegex(ValueError, "times no passes"):
            native_pace.by_pass(events[:1])

    def test_the_program_of_an_app_or_a_folder(self):
        with tempfile.TemporaryDirectory() as tmp:
            inside = Path(tmp).resolve() / "game.app/Contents/MacOS"
            inside.mkdir(parents=True)
            (inside / "game").write_text("")
            (inside / "game").chmod(0o755)
            (inside / "notes.txt").write_text("")
            self.assertEqual(native_pace.program(Path(tmp) / "game.app"), inside / "game")
            self.assertEqual(native_pace.program(inside), inside / "game")
            self.assertEqual(native_pace.program(inside / "game"), inside / "game")
            (inside / "game").unlink()
            with self.assertRaisesRegex(ValueError, "holds 0 programs"):
                native_pace.program(inside)

    def test_the_card_is_timed_only_when_asked(self):
        args = argparse.Namespace(scale=.5, passes=False, after={"phase": "menu"}, within=60)
        plain = list(native_pace.steps(90, args))
        self.assertEqual([next(iter(step)) for step in plain], ["command", "wait", "wait", "exit"])
        self.assertEqual(plain[1]["wait"], {"phase": "menu"})
        args.passes = True
        self.assertIn({"trace": "frames.json"}, list(native_pace.steps(90, args)))


if __name__ == "__main__":
    unittest.main()
