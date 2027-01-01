"""Check the marks that tell the engine whether a player belongs to it."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import cli_stamp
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
            "targets/player-web/package.blood": 'Package { name: "player-web", deps: [Dep { name: "math" }] }\n',
            "targets/player-web/src/lib.blood": "page\n",
            "scripts/wasm_threads.ll": "threads\n",
            "scripts/dawn_build.py": "REVISION = 1\n",
        }.items():
            self.write(name, text)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())
        return path

    def program(self, name, body=sources.empty()):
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

    def test_a_converted_shader_table_cannot_share_a_player_mark(self):
        name = "packages/world/src/game_material_texts.blood"
        source = 'pub const MATERIAL_STDLIB: str = r#"let n=1;\nreturn n;"#\n'
        self.write(name, source)
        expected = sources.digest(self.root)
        self.write(name, source.replace("\n", "\r\n"))
        with self.assertRaisesRegex(ValueError, "game_material_texts.blood contains CRLF"):
            sources.digest(self.root)
        self.write(name, source)
        self.assertEqual(sources.digest(self.root), expected)
        for part in ("cloud_text_part_0", "game_material_stdlib", "wgsl_d_move", "storm_text", "shader_files"):
            path = self.write(f"packages/world/src/{part}.blood", source.replace("\n", "\r\n"))
            with self.assertRaisesRegex(ValueError, f"{part}.blood contains CRLF"):
                sources.digest(self.root)
            path.unlink()

    def test_a_missing_package_is_an_error(self):
        self.write("packages/world/package.blood", 'Package { name: "world", deps: [Dep { name: "gone" }] }\n')
        with self.assertRaisesRegex(ValueError, "No package 'gone'"):
            sources.digest(self.root)

    def test_a_pair_from_one_tree_matches_and_an_edit_parts_it(self):
        engine, player = self.program("engine"), self.program("player")
        now = sources.digests(self.root, [sources.PLAYER])
        for program in (engine, player):
            self.assertEqual(sources.compare(program, self.root), "none")
            sources.mark(program, now, self.root)
            self.assertEqual(sources.read(program), now[sources.PLAYER])
            self.assertEqual(sources.compare(program, self.root), "same")
            self.assertTrue(os.access(program, os.X_OK))
        self.write("packages/world/shaders/a.wgsl", "another shader\n")
        self.program("engine")
        sources.mark(engine, sources.digests(self.root, [sources.PLAYER]), self.root)
        self.assertEqual(sources.compare(engine, self.root), "same")
        self.assertEqual(sources.compare(player, self.root), "other")
        self.assertNotEqual(sources.read(engine), sources.read(player))
        self.assertEqual(sources.compare(self.root / "gone", self.root), "missing")

    def test_a_program_is_not_marked_with_what_it_was_not_built_from(self):
        program = self.program("engine")
        before = sources.digests(self.root, [sources.PLAYER])
        self.write("packages/world/src/a.blood", "edited while the compiler ran\n")
        with self.assertRaisesRegex(ValueError, "changed during the build"):
            sources.mark(program, before, self.root)
        self.assertIsNone(sources.read(program))
        # The compiler read a copy of its own, so the edit is none of its business
        copied = self.program("copied")
        sources.mark(copied, before, None)
        self.assertEqual(sources.read(copied), before[sources.PLAYER])
        now = sources.digests(self.root, [sources.PLAYER])
        with self.assertRaisesRegex(ValueError, "no place for its source mark of player-desktop"):
            sources.mark(self.program("other", b"nothing"), now, self.root)
        with self.assertRaisesRegex(ValueError, "Not a source digest"):
            sources.mark(program, {sources.PLAYER: "0" * 64}, self.root)

    def test_each_player_is_compared_with_its_own_sources(self):
        both = sources.empty() + b" " + sources.empty(sources.WEB_PLAYER)
        engine, native, web = self.program("engine", both), self.program("native"), self.program("web", sources.empty(sources.WEB_PLAYER))
        now = sources.digests(self.root)
        self.assertEqual(sources.from_text(sources.as_text(now)), now)
        self.assertNotEqual(*now.values())
        sources.mark(engine, now, self.root)
        sources.mark(native, sources.digests(self.root, [sources.PLAYER]), self.root)
        sources.mark(web, sources.digests(self.root, [sources.WEB_PLAYER]), self.root)
        self.assertEqual({p: sources.read(engine, p) for p in now}, now)
        self.assertIsNone(sources.read(native, sources.WEB_PLAYER))
        self.assertIsNone(sources.read(web))
        states = lambda: [sources.compare(program, self.root) for program in (engine, native, web)]
        self.assertEqual(states(), ["same", "same", "same"])
        for name, expected in (("targets/player-web/src/lib.blood", ["other", "same", "other"]),
                               ("scripts/wasm_threads.ll", ["other", "same", "other"]),
                               ("packages/world/src/a.blood", ["other", "other", "same"]),
                               ("pkg/math/package.blood", ["other", "other", "other"])):
            path = self.root / name
            text = path.read_text()
            path.write_text(text + "// edited\n")
            self.assertEqual(states(), expected, name)
            path.write_text(text)
        # An engine that lost one of its marks would take every player of that kind
        with self.assertRaisesRegex(ValueError, "no place for its source mark of player-web"):
            sources.mark(self.program("half"), now, self.root)
        with self.assertRaisesRegex(ValueError, "Not the digests"):
            sources.from_text(now[sources.PLAYER])

    def test_the_command_line_is_built_again_after_an_edit_and_only_then(self):
        self.write("targets/pe/package.blood", 'Package { name: "pe", deps: [Dep { name: "engine" }] }\n')
        both = sources.empty() + b" " + sources.empty(sources.WEB_PLAYER)
        linked, program, stamp = self.program("engine.new", both), self.root / "engine", self.root / "engine.stamp.json"

        def plan(profile="local"):
            now = sources.digests(self.root)
            digest = cli_stamp.input_digest(profile, sources.as_text(now), self.root, {})
            return digest, sources.as_text(now), cli_stamp.up_to_date(program, stamp, digest, now, self.root)

        digest, said, ready = plan()
        self.assertFalse(ready)
        real_mark = sources.mark
        with mock.patch.object(cli_stamp.release_env, "host"), \
             mock.patch.object(sources, "mark", lambda at, now: real_mark(at, now, self.root)):
            cli_stamp.publish(linked, program, stamp, "local", digest, said)
        self.assertFalse(linked.exists())
        self.assertEqual(plan(), (digest, said, True))
        self.assertFalse(plan("release")[2])
        for name in ("packages/engine/src/lib.blood", "packages/world/src/a.blood", "scripts/build.sh"):
            path = self.root / name
            text = path.read_text() if path.exists() else None
            self.write(name, (text or "") + "// edited\n")
            self.assertFalse(plan()[2], name)
            path.unlink() if text is None else path.write_text(text)
            self.assertTrue(plan()[2], name)
        # A test of the engine is no part of the program
        self.write("packages/engine/src/lib_tests.blood", "test\n")
        self.assertTrue(plan()[2])
        # Another program at its place, or one that lost its stamp, is built again
        program.write_bytes(program.read_bytes() + b"more")
        self.assertFalse(plan()[2])
        stamp.write_text("no json")
        self.assertFalse(plan()[2])

    def test_a_text_at_the_end_of_the_program_texts_is_kept(self):
        # Texts end with a zero byte, and "00000000" can share the end of a longer text.
        now = sources.digests(self.root, [sources.PLAYER])
        with self.assertRaisesRegex(ValueError, "no place for its source mark of player-desktop"):
            sources.mark(self.program("shared", sources.PREFIXES[sources.PLAYER] + b"0" * 64 + b"\0"), now, self.root)
        program = self.program("closed", sources.empty() + b"\0" + b"00000000\0")
        sources.mark(program, now, self.root)
        self.assertEqual(sources.read(program), now[sources.PLAYER])
        self.assertIn(sources.CLOSING + b"\0" + b"00000000\0", program.read_bytes())

    def test_the_compiler_cache_keeps_its_own_copy(self):
        cached = self.program("cached")
        out = self.root / "engine"
        os.link(cached, out)
        sources.mark(out, sources.digests(self.root, [sources.PLAYER]), self.root)
        self.assertIsNone(sources.read(cached))
        self.assertIsNotNone(sources.read(out))

    def test_cross_built_programs_are_marked(self):
        both = sources.empty() + b" " + sources.empty(sources.WEB_PLAYER)
        for package, name, body in (("engine", "pe", both), ("desktop", "player", sources.empty()),
                                    ("web", "player.wasm", sources.empty(sources.WEB_PLAYER))):
            now = sources.digests(self.root, cross_build.MARKS[package])
            plan = {"artifact": str(self.program("built", body)), "output": str(self.root / "out" / name),
                    "target": "wasm32" if package == "web" else "linux-x64", "package": package}
            with mock.patch.object(cross_build, "ROOT", self.root), \
                    mock.patch.object(cross_build, "binary_info", return_value="ELF"), \
                    mock.patch.object(cross_build.release_env, "verify"), \
                    mock.patch.object(cross_build.release_env, "for_game"):
                cross_build.deliver(plan, False, now)
            self.assertEqual({one: sources.read(plan["output"], one) for one in now}, now)

    def test_this_checkout(self):
        folders = [p.relative_to(ROOT).as_posix() for p in sources.linked()]
        for used in ("packages/world", "packages/render", "packages/pe-gpu-abi", "ffi/wgpu", "targets/player-desktop"):
            self.assertIn(used, folders)
        for unused in ("packages/engine", "targets/pe", "targets/player-web", "plugins/modeler"):
            self.assertNotIn(unused, folders)
        names = sources.names()
        self.assertIn("packages/render/shaders/main.wgsl", names)
        # The offline tracer has its own package. It contributes to the
        # desktop mark exactly when the player links that package.
        self.assertEqual("plugins/path-tracer/shaders/path_trace.wgsl" in names, "plugins/path-tracer" in folders)
        folders = [p.relative_to(ROOT).as_posix() for p in sources.linked(package=sources.WEB_PLAYER)]
        self.assertIn("packages/render", folders)
        self.assertNotIn("plugins/path-tracer", folders)
        self.assertNotIn("targets/player-desktop", folders)
        # The engine reads the same texts. Exactly one place for each is written by the build.
        text = (ROOT / "packages/world/src/player_sources.blood").read_bytes()
        for package in sources.PREFIXES:
            self.assertEqual(text.count(sources.empty(package)), 1)


if __name__ == "__main__":
    unittest.main()
