"""The authoring script writes to folders of any depth."""

from pathlib import Path
import shutil
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts import author


class Paths(unittest.TestCase):
    def test_a_folder_may_lie_past_260_characters(self):
        top = Path(tempfile.mkdtemp(prefix="author-"))
        try:
            folder = author.deep(top.joinpath(*[f"{i} tief für 日本 {'x' * 50}" for i in range(5)]))
            self.assertGreater(len(str(folder)), 300)
            folder.mkdir(parents=True)
            author.record(folder / "author.json", {"complete": True})
            self.assertIn("true", (folder / "author.json").read_text())
            self.assertEqual(author.deep(folder), folder)
        finally:
            shutil.rmtree(author.deep(top / ("x" * 120)).parent)

    def test_a_short_folder_keeps_its_ordinary_spelling(self):
        self.assertEqual(author.deep(ROOT / "a"), ROOT / "a")


if __name__ == "__main__":
    unittest.main()
