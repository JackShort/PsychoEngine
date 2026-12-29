"""Check the mark that tells the engine whether a native player belongs to it."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cross_build
import player_sources as sources


class PlayerSources(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name, text in {
            "targets/player-desktop/package.blood":
                '/// Dep { name: "in-a-comment" }\nPackage {\n    name: "player-desktop"\n    caps: [.Fs]\n    deps: [\n'
                '        Dep { name: "world", caps: [] }\n        // Dep { name: "retired" }\n'
                '        Dep { name: "wgpu", allow_ffi: true }\n    ]\n'
                '    test_deps: [\n        Dep { name: "verify", caps: [.Fs] },\n    ]\n}\n',
            "targets/player-desktop/src/main.blood": "pub fn main() {}\n",
            "packages/world/package.blood": 'Package { name: "world", deps: [Dep { name: "math" }] }\n',
            "packages/world/src/a.blood": "rules\n",
            "packages/world/src/a_tests.blood": "tests\n",
            "packages/world/shaders/a.wgsl": "shader\n",
            "packages/world/tests/b.blood": "tests\n",
            "packages/world/README.md": "words\n",
            "pkg/math/package.blood": 'Package { name: "math", deps: [] }\n',
            "ffi/wgpu/package.blood": 'Package { name: "wgpu", deps: [] }\n',
            "ffi/wgpu/dawn/device.cpp": "binding\n",
            "ffi/wgpu/lib/built.h": "output\n",
            "ffi/wgpu/vendor/macos-arm64/include/x.h": "fetched\n",
            "packages/verify/package.blood": 'Package { name: "verify", deps: [] }\n',
            "packages/engine/package.blood": 'Package { name: "engine", deps: [Dep { name: "world" }] }\n',
            "packages/engine/src/lib.blood": "engine\n",
            "scripts/dawn_build.py": "REVISION = 1\n",
        }.items():
            self.write(name, text)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())
        return path

    def program(self, name, body=sources.EMPTY):
        path = self.root / name
        path.write_bytes(b"\xcf\xfa" + body + b"\x00rest")
        path.chmod(0o755)
        return path

    def test_only_what_the_player_links_counts(self):
        start = sources.digest(self.root)
        for name in ("packages/engine/src/lib.blood", "packages/verify/package.blood",
                     "packages/world/src/a_tests.blood", "packages/world/tests/b.blood",
                     "packages/world/README.md", "ffi/wgpu/lib/built.h",
                     "ffi/wgpu/vendor/macos-arm64/include/x.h", "packages/world/.hidden.blood"):
            text = (self.root / name).read_text() if (self.root / name).exists() else ""
            self.write(name, text + 'Package { name: "verify", deps: [] }\n' if name.endswith("package.blood") else text + "more\n")
            self.assertEqual(sources.digest(self.root), start, name)
        for name in ("packages/world/src/a.blood", "packages/world/shaders/a.wgsl", "ffi/wgpu/dawn/device.cpp",
                     "pkg/math/package.blood", "scripts/dawn_build.py", "targets/player-desktop/src/main.blood"):
            path = self.root / name
            text = path.read_text()
            path.write_text(text + "// edited\n")
            self.assertNotEqual(sources.digest(self.root), start, name)
            path.write_text(text)
            self.assertEqual(sources.digest(self.root), start, name)

    def test_an_unchanged_checkout_keeps_its_digest(self):
        start = sources.digest(self.root)
        for path in self.root.rglob("*.blood"):
            os.utime(path, (1, 1))
        # Git on Windows may write other line ends for the same sources.
        self.write("packages/world/src/a.blood", "rules\r\n")
        self.assertEqual(sources.digest(self.root), start)

    def test_a_missing_package_is_an_error(self):
        self.write("packages/world/package.blood", 'Package { name: "world", deps: [Dep { name: "gone" }] }\n')
        with self.assertRaisesRegex(ValueError, "No package 'gone'"):
            sources.digest(self.root)

    def test_a_pair_from_one_tree_matches_and_an_edit_parts_it(self):
        engine, player = self.program("engine"), self.program("player")
        now = sources.digest(self.root)
        for program in (engine, player):
            self.assertEqual(sources.compare(program, self.root), "none")
            sources.mark(program, now, self.root)
            self.assertEqual(sources.read(program), now)
            self.assertEqual(sources.compare(program, self.root), "same")
            self.assertTrue(os.access(program, os.X_OK))
        self.write("packages/world/shaders/a.wgsl", "another shader\n")
        self.program("engine")
        sources.mark(engine, sources.digest(self.root), self.root)
        self.assertEqual(sources.compare(engine, self.root), "same")
        self.assertEqual(sources.compare(player, self.root), "other")
        self.assertNotEqual(sources.read(engine), sources.read(player))
        self.assertEqual(sources.compare(self.root / "gone", self.root), "missing")

    def test_a_program_is_not_marked_with_what_it_was_not_built_from(self):
        program = self.program("engine")
        before = sources.digest(self.root)
        self.write("packages/world/src/a.blood", "edited while the compiler ran\n")
        with self.assertRaisesRegex(ValueError, "changed during the build"):
            sources.mark(program, before, self.root)
        self.assertIsNone(sources.read(program))
        now = sources.digest(self.root)
        with self.assertRaisesRegex(ValueError, "no place for its source mark"):
            sources.mark(self.program("other", b"nothing"), now, self.root)
        with self.assertRaisesRegex(ValueError, "Not a source digest"):
            sources.mark(program, "0" * 64, self.root)

    def test_the_compiler_cache_keeps_its_own_copy(self):
        cached = self.program("cached")
        out = self.root / "engine"
        os.link(cached, out)
        sources.mark(out, sources.digest(self.root), self.root)
        self.assertIsNone(sources.read(cached))
        self.assertIsNotNone(sources.read(out))

    def test_cross_built_programs_are_marked(self):
        now = sources.digest(self.root)
        for package, name in (("engine", "pe"), ("desktop", "player")):
            plan = {"artifact": str(self.program("built")), "output": str(self.root / "out" / name),
                    "target": "linux-x64", "package": package}
            with mock.patch.object(cross_build, "ROOT", self.root), \
                    mock.patch.object(cross_build, "binary_info", return_value="ELF"), \
                    mock.patch.object(cross_build.release_env, "verify"), \
                    mock.patch.object(cross_build.release_env, "for_game"):
                cross_build.deliver(plan, False, now)
            self.assertEqual(sources.read(plan["output"]), now)

    def test_this_checkout(self):
        folders = [p.relative_to(ROOT).as_posix() for p in sources.linked()]
        for used in ("packages/world", "packages/render", "packages/pe-gpu-abi", "ffi/wgpu", "targets/player-desktop"):
            self.assertIn(used, folders)
        for unused in ("packages/engine", "targets/pe", "targets/player-web", "plugins/modeler"):
            self.assertNotIn(unused, folders)
        self.assertIn("packages/render/shaders/path_trace.wgsl", sources.names())
        # The engine reads the same text. Exactly one place in it is written by the build.
        text = (ROOT / "packages/world/src/player_sources.blood").read_bytes()
        self.assertEqual(text.count(sources.EMPTY), 1)


if __name__ == "__main__":
    unittest.main()
