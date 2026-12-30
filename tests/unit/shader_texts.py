"""The shaders name nothing that WGSL reserves. Only a graphics card would tell, with every picture lost."""
from pathlib import Path
import sys
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import shader_texts


class ReservedWords(unittest.TestCase):
    def test_finds_a_word_and_its_line(self):
        self.assertEqual(shader_texts.reserved("fn glided(from:vec4u){}"), ("from", 1))
        self.assertEqual(shader_texts.reserved("/* of\n */ // from\nlet of=1;"), ("of", 3))
        self.assertIsNone(shader_texts.reserved("let offset=formed; // of a target"))

    def test_no_shader_uses_one(self):
        found = [path for top in ("packages", "plugins", "targets") for path in (shader_texts.ROOT / top).rglob("*.wgsl")]
        self.assertGreater(len(found), 50)
        for path in found:
            with self.subTest(path=str(path.relative_to(shader_texts.ROOT))):
                self.assertIsNone(shader_texts.reserved(path.read_text(encoding="utf-8")))


if __name__ == "__main__":
    unittest.main()
