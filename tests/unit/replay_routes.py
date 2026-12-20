"""Regression checks for interrupted and resumed authoring replays."""
from pathlib import Path
from tempfile import TemporaryDirectory
import sys
import unittest
from unittest.mock import Mock, patch
import runpy

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import record
from collection import player, read

replay = runpy.run_path(str(ROOT / "scripts" / "replay-routes.py"))["replay"]


class ReplayTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.receipt = self.base / "author.json"
        self.active = dict(project=str(self.base), revision="r1")
        self.seal = dict(build="one", manifestSha256="expected")
        self.rows = [dict(name=n, runner="native", verdict="pass") for n in ("start", "finish")]
        self.report = dict(self.active, export=str(self.base), session="s", complete=True,
                           preview=False, verification=self.seal, build="one", routes=self.rows)
        record(self.receipt, self.report)
        self.before = self.receipt.read_bytes()
        self.launches = []
        self.fail = None

    def client(self, operation, **params):
        if operation == "session.attach":
            return self.active
        if operation == "build.verify":
            return self.seal
        if operation == "route.list":
            return dict(routes=[dict(id=n) for n in ("start", "finish")])
        self.assertEqual(operation, "route.play")
        self.assertEqual(params["runner"], "browser")
        self.launches.append(params["requestKey"])
        return dict(verdict="fail" if params["route"] == self.fail else "pass", checks=[], evidence="ref")

    def run_replay(self, compare=lambda c, r: [dict(ticks=1), dict(ticks=2)]):
        with patch.dict(replay.__globals__, Client=Mock(return_value=Mock(side_effect=self.client)),
                        verify=lambda *a: self.seal, routes=compare):
            replay(Path("pe"), self.base)

    def test_interrupted_pair_and_idempotent_retry(self):
        self.fail = "finish"
        with self.assertRaisesRegex(ValueError, "finish failed"):
            self.run_replay()
        self.assertEqual(self.before, self.receipt.read_bytes())
        self.fail = None
        self.run_replay()
        self.assertEqual(self.launches[:2], self.launches[2:])
        self.assertEqual(len(read(self.receipt)["routes"]), 4)
        updated = self.receipt.read_bytes()
        self.run_replay()
        self.assertEqual(len(self.launches), 4)
        self.assertEqual(self.receipt.read_bytes(), updated)

    def test_invalid_recording_never_replaces_original(self):
        def mismatch(client, staged):
            raise ValueError("recording differs")
        with self.assertRaisesRegex(ValueError, "recording differs"):
            self.run_replay(mismatch)
        self.assertEqual(self.before, self.receipt.read_bytes())

    def test_reject_revision_change_before_playing(self):
        self.active["revision"] = "r2"
        with self.assertRaisesRegex(ValueError, "has moved"):
            self.run_replay()
        self.assertEqual(self.before, self.receipt.read_bytes())
        self.assertFalse(self.launches)

    def test_two_different_routes_do_not_make_a_pair(self):
        for browser in (["finish"], ["start", "start"]):
            expanded = self.rows + [dict(name=n, runner="browser", verdict="pass") for n in browser]
            record(self.receipt, dict(self.report, routes=expanded))
            with self.assertRaisesRegex(ValueError, "native and browser routes"):
                player(None, self.base, None, dict(id="test"))


if __name__ == "__main__":
    unittest.main()
