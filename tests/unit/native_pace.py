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


def span(name, frame, ms, tick, cat="cpu", **more):
    args = {"frame": frame, **more} if cat == "gpu" else {"frame": frame, "tick": tick, **more}
    return {"ph": "X", "cat": cat, "name": name, "dur": ms * 1000, "args": args}


class NativePaceTests(unittest.TestCase):
    def test_pictures_of_the_menu_do_not_count_and_parts_follow_the_ticks(self):
        events = [span("Frame", 1, 900, 0), span("encode", 1, 800, 0), {"ph": "M", "name": "process_name"}]
        for tick in range(1, 400):
            slow = 2 if tick >= 300 else 1
            events += [span("Frame", tick + 1, 10 * slow, tick), span("encode", tick + 1, 4 * slow, tick)]
            if tick < 398:  # the card answers later
                events += [span("Device frame", tick + 1, 8 * slow, tick, "gpu", unnamedMs=1),
                           span("lamps", tick + 1, 2, tick, "gpu"), span("lamps", tick + 1, 1, tick, "gpu"),
                           span("forward", tick + 1, 5, tick, "gpu"), span("tiny", tick + 1, .001, tick, "gpu")]
        rows = native_pace.pictures(events)
        self.assertEqual(len(rows), 399)
        whole = native_pace.summary(rows.values())
        self.assertEqual((whole["pictures"], whole["p50"], whole["p95"], whole["card"]), (399, 10, 20, 9.97))
        self.assertEqual(list(whole["passes"].items()), [("forward", 5), ("lamps", 3)])
        early, *_, late = native_pace.parts(rows)
        self.assertEqual((early["ticks"], early["p50"], early["processor"]), ([1, 99], 10, {"encode": 4}))
        self.assertEqual((late["ticks"], late["p50"], late["processor"]), ([300, 399], 20, {"encode": 8}))
        self.assertIn("300-399", native_pace.text("1.1", {"size": [4, 3], **whole, "parts": [early, late]}))

    def test_a_card_that_gives_no_times(self):
        found = native_pace.summary(native_pace.pictures([span("Frame", 1, 10, 1)]).values())
        self.assertIsNone(found["card"])
        self.assertIn("-", native_pace.text("1.1", {"size": [4, 3], **found, "parts": [found]}))

    def test_the_triangles_of_the_last_picture(self):
        self.assertIsNone(native_pace.triangles({"geometry": {}}))
        rows = [{"model": "coat", "opaque": 900, "transparent": 100, "sun": [1, 2, 3, 0, 0], "piecesByLevel": [4]}]
        drawn = native_pace.triangles({"geometry": {"visuals": {"triangles": 1500, "shadowTriangles": 2500, "heaviest": rows}}})
        self.assertEqual(drawn, {"view": 1500, "shadows": 2500, "heaviest": [["coat", 1000, 6]]})
        found = native_pace.summary(native_pace.pictures([span("Frame", 1, 10, 1)]).values())
        told = native_pace.text("1.1", {"size": [4, 3], **found, "parts": [found], "triangles": drawn})
        self.assertIn("1,500 in view, 2,500 in", told)
        self.assertIn("coat", told)

    def test_the_program_of_an_app_or_a_folder(self):
        with tempfile.TemporaryDirectory() as tmp:
            inside = Path(tmp).resolve() / "game.app/Contents/MacOS"
            inside.mkdir(parents=True)
            # Windows knows a program by its ending, the others by its mode.
            game = inside / ("game.exe" if sys.platform == "win32" else "game")
            game.write_text("")
            game.chmod(0o755)
            (inside / "notes.txt").write_text("")
            self.assertEqual(native_pace.program(Path(tmp) / "game.app"), game)
            self.assertEqual(native_pace.program(inside), game)
            self.assertEqual(native_pace.program(game), game)
            game.unlink()
            with self.assertRaisesRegex(ValueError, "holds 0 programs"):
                native_pace.program(inside)

    def test_the_card_is_timed_only_when_asked(self):
        args = argparse.Namespace(scale=.5, passes=False, after={"phase": "menu"}, within=60)
        plain = list(native_pace.steps(90, args))
        self.assertEqual([next(iter(step)) for step in plain], ["traceFrames", "wait", "wait", "trace", "exit"])
        self.assertEqual(plain[1]["wait"], {"phase": "menu"})
        args.passes = True
        self.assertIn("measureGpu", str(list(native_pace.steps(90, args))))


if __name__ == "__main__":
    unittest.main()
