"""Which players scripts/check.sh --changed builds before its tests, and when it builds none."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import native_player
import ready_players

TABLE = ROOT / "scripts/player_tests.txt"


def rows():
    lines = [line for line in TABLE.read_text(encoding="utf-8").splitlines() if line and not line.startswith("#")]
    return [line.split("\t") for line in lines]


@unittest.skipIf(os.name == "nt", "runs the function of a POSIX script")
class Picked(unittest.TestCase):
    """Runs ready_players() of check.sh itself, with a Python that only says what it was asked for."""

    def asked(self, listing, status=0):
        source = (ROOT / "scripts/check.sh").read_text(encoding="utf-8")
        function = re.search(r"^ready_players\(\) \{\n.*?^\}\n", source, re.S | re.M)[0]
        with tempfile.TemporaryDirectory() as folder:
            at = Path(folder)
            (at / "python3").write_text(f'#!/bin/sh\nshift 2\necho "asked $*"\nexit {status}\n')
            (at / "python3").chmod(0o755)
            (at / "list").write_text(listing, encoding="utf-8")
            env = dict(os.environ, PATH=f"{at}{os.pathsep}{os.environ['PATH']}", ROOT=str(ROOT))
            done = subprocess.run(["sh", "-eu", "-c", function + 'ready_players "$1"', "sh", str(at / "list")],
                                  env=env, capture_output=True, text=True)
        self.assertEqual(done.stderr, "")
        return done.returncode, done.stdout.strip()

    def test_a_run_without_such_a_test_starts_nothing(self):
        name = rows()[0][1]
        listing = f"query-v2 test scope=reaching\nrender.a cube (depth 0, Direct)\n{name} and more (depth 1, Direct)\nok listed=2 picked=2\n"
        self.assertEqual(self.asked(listing), (0, ""))

    def test_each_listed_test_asks_for_its_player_once(self):
        wanted = {}
        for kind, name in rows():
            wanted.setdefault(name, []).append(kind)
        self.assertIn(["native", "web"], [sorted(kinds) for kinds in wanted.values()])
        for name, kinds in wanted.items():
            self.assertEqual(self.asked(f"{name} (depth 7, ForcedAll)\n"), (0, f"asked {' '.join(sorted(kinds))}"), name)
        everything = "".join(f"{name} (depth 7, ForcedAll)\n" for _, name in rows())
        self.assertEqual(self.asked(everything), (0, "asked native web"))

    def test_a_failed_build_is_not_hidden(self):
        self.assertEqual(self.asked(f"{rows()[0][1]} (depth 0, Direct)\n", status=1)[0], 1)


class Table(unittest.TestCase):
    def test_every_listed_test_exists(self):
        found = set()
        for path in (*ROOT.glob("packages/*/src/*_tests.blood"), *ROOT.glob("targets/*/src/*_tests.blood")):
            package = re.search(r'\bname\s*:\s*"([^"]+)"', (path.parents[1] / "package.blood").read_text(encoding="utf-8"))
            if package:
                found |= {f"{package[1]}.{name}" for name in re.findall(r'^test "(.+)" \{$', path.read_text(encoding="utf-8"), re.M)}
        for row in rows():
            self.assertEqual(len(row), 2, row)
            self.assertIn(row[0], ready_players.COMMANDS)
            self.assertIn(row[1], found, "renamed or removed? Change scripts/player_tests.txt too")


class Ready(unittest.TestCase):
    def test_desktop_players_need_a_receipt_for_these_sources(self):
        with tempfile.TemporaryDirectory() as folder, \
                mock.patch.object(ready_players.player_sources, "digest", side_effect=lambda root, package="game": f"<{package}>"), \
                mock.patch.object(ready_players.native_player, "_compiler_pin_digest", return_value="pin"):
            root = Path(folder)
            out = root / "target/native"
            (out / "authoring").mkdir(parents=True)
            self.assertFalse(ready_players.native_ready(root))
            name = "psychoengine-player" + (".exe" if sys.platform == "win32" else "")
            (out / name).write_bytes(b"")
            (out / "authoring" / name).write_bytes(b"")
            self.assertFalse(ready_players.native_ready(root))
            good = {"compilerPinSha256": "pin", "sourceSha256": "<game>",
                    "authoringSourceSha256": native_player.sha(b"<game>\n<author-worker>\n")}
            receipt = out / native_player.RECEIPT
            receipt.write_text(json.dumps(good))
            self.assertTrue(ready_players.native_ready(root))
            for change in ({"compilerPinSha256": "old"}, {"sourceSha256": "old"}, {"authoringSourceSha256": "old"}, {"linkedGame": "x"}):
                receipt.write_text(json.dumps(good | change))
                self.assertFalse(ready_players.native_ready(root), change)

    def test_builds_only_what_is_not_ready(self):
        for native, web, wanted in ((True, True, []), (False, True, ["native"]), (True, False, ["web"]), (False, False, ["native", "web"])):
            with mock.patch.dict(ready_players.READY, {"native": lambda n=native: n, "web": lambda w=web: w}), \
                    mock.patch.dict(os.environ), mock.patch.object(ready_players, "build", return_value=[]) as build:
                for name in ("PSYCHOENGINE_PLAYER_BIN", "ENGINE_NATIVE_PLAYER"):
                    os.environ.pop(name, None)
                ready_players.main(["native", "web"])
                build.assert_called_once_with(wanted)
                os.environ["PSYCHOENGINE_PLAYER_BIN"] = "/a/player"
                build.reset_mock()
                ready_players.main(["native", "web"])
                build.assert_called_once_with([kind for kind in wanted if kind != "native"])


if __name__ == "__main__":
    unittest.main()
