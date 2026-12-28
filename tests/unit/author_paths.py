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
    def test_program_companions_use_the_source_language_and_their_own_libraries(self):
        with tempfile.TemporaryDirectory(prefix="companions-") as folder:
            root = Path(folder)
            source = root / "yard.demo.venom"
            source.write_text("run")
            self.assertEqual(author.program_inputs(source), {"gameplay": "", "modules": {}})
            modules = root / "yard.demo.modules"
            (root / "lib").mkdir()
            (modules / "lib").mkdir(parents=True)
            (root / "lib/shared.venom").write_text("game library")
            (modules / "lib/shared.venom").write_text("module library")
            (root / "yard.demo.game.venom").write_text("// @use shared\nstep")
            (root / "yard.demo.game.psy").write_text("obsolete")
            (modules / "old.psy").write_text("obsolete")
            (modules / "terrain.venom").write_text("terrain")
            (modules / "ball.venom").write_text("// @use shared\nball")
            (root / "yard.demo.data.json").write_text('{"name":"a"}')
            inputs = author.program_inputs(source)
            self.assertEqual(inputs["gameplay"], "game library\n// @use shared\nstep")
            self.assertEqual(list(inputs["modules"]), ["ball", "terrain"])
            self.assertEqual(inputs["modules"]["ball"], "module library\n// @use shared\nball")
            self.assertEqual(inputs["data"], {"name": "a"})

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
