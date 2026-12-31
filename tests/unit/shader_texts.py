"""The shaders name nothing that WGSL reserves, and generated leaf shader files stay <= 800 LOC."""
from pathlib import Path
import re
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import particle_shader_texts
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


class SplitShaderFiles(unittest.TestCase):
    def test_chunked_shader_reconstructs_exact_text_under_800_loc(self):
        big = "".join(f"const C_{i}: u32 = {i}u;\n" for i in range(1600))
        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp)
            generated = shader_texts.split_shader_files(
                out_dir,
                "wgsl_",
                "pe_render_shaders",
                [("big", "WGSL_BIG", "packages/render/shaders/big.wgsl", big)],
                "scripts/shader_texts.py",
            )
            self.assertEqual(
                sorted(p.name for p in generated),
                ["wgsl_big.blood", "wgsl_big_part_0.blood", "wgsl_big_part_1.blood", "wgsl_big_part_2.blood"],
            )
            for path, body in generated.items():
                self.assertLessEqual(body.count("\n"), shader_texts.MAX_FILE_LINES, path.name)
            chunks = []
            for idx in range(3):
                part = generated[out_dir / f"wgsl_big_part_{idx}.blood"]
                m = re.search(r'r#"(.*)"#\n\Z', part, flags=re.S)
                self.assertIsNotNone(m)
                chunks.append(m.group(1))
            self.assertEqual("".join(chunks), big)
            join_file = generated[out_dir / "wgsl_big.blood"]
            self.assertIn(
                'pub const WGSL_BIG: str = "${WGSL_BIG_PART_0}${WGSL_BIG_PART_1}${WGSL_BIG_PART_2}"',
                join_file,
            )

    def test_pe_render_shaders_leaf_package_and_shims_stay_small(self):
        leaf_dir = shader_texts.RENDER_SHADERS_DIR
        self.assertTrue((shader_texts.ROOT / "packages/pe-render-shaders/package.blood").is_file())
        leaf_files = sorted(leaf_dir.glob("*.blood"))
        self.assertGreaterEqual(len(leaf_files), 65)
        for path in leaf_files:
            lines = path.read_bytes().count(b"\n")
            self.assertLessEqual(lines, shader_texts.MAX_FILE_LINES, f"{path.name} has {lines} lines")
        for shim in (shader_texts.OUT, particle_shader_texts.OUT):
            lines = shim.read_bytes().count(b"\n")
            self.assertLess(lines, 100, f"{shim.name} shim has {lines} lines (expected < 100)")
        for plugin in shader_texts.SPLIT_PLUGINS:
            src_dir = shader_texts.ROOT / "plugins" / plugin / "src"
            for path in sorted(src_dir.glob("wgsl_*.blood")) + [src_dir / "shader_files.blood"]:
                lines = path.read_bytes().count(b"\n")
                self.assertLessEqual(lines, shader_texts.MAX_FILE_LINES, f"{path} has {lines} lines")


if __name__ == "__main__":
    unittest.main()
