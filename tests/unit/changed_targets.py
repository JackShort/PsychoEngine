"""Which tests scripts/check.sh --changed adds because they start a player as a program of its own."""
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import changed_targets

TABLE = (ROOT / "scripts/player_tests.txt").read_text(encoding="utf-8").splitlines()
NATIVE = {line.split("\t")[1] for line in TABLE if line.startswith("native\t")}


def picked(*changed):
    return set(changed_targets.plan_changed_targets(ROOT, changed)["testTargets"])


class StartPlayers(unittest.TestCase):
    def test_a_change_in_the_player_runs_the_tests_that_start_it(self):
        entry = "targets/player-desktop/src/desktop_host.blood"
        self.assertTrue((ROOT / entry).is_file())
        self.assertEqual(picked(entry), NATIVE | {entry})
        self.assertIn("engine.preview_worker_live_subprocess_and_binary_http_framing", NATIVE)

    def test_what_the_player_links_counts_as_its_own(self):
        self.assertLess(NATIVE, picked("packages/render/src/piece_choice.blood"))
        self.assertLess(NATIVE, picked("packages/render/shaders/main.wgsl"))

    def test_the_author_worker_is_a_player_too(self):
        worker = sorted((ROOT / "targets/author-worker/src").glob("*.blood"))
        source = next(path for path in worker if not path.name.endswith("_tests.blood"))
        self.assertLess(NATIVE, picked(source.relative_to(ROOT).as_posix()))

    def test_other_changes_start_no_player(self):
        # Tests, texts and the command line are in neither program.
        for other in ("targets/pe/src/job_worker_tests.blood", "packages/render/src/render_tests.blood", "docs/INDEX.md", "AGENTS.md"):
            self.assertTrue((ROOT / other).is_file(), other)
            self.assertFalse(NATIVE & picked(other), other)


if __name__ == "__main__":
    unittest.main()
