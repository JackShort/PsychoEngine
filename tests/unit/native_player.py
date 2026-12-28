"""Check the Venom desktop player's build script and notices without compiling."""
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import native_notices as notices
import native_player as player
import release_licenses as licenses


class NativePlayer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode("utf-8"))

    def sources(self):
        for name, text in [
            ("workspace.blood", 'Workspace { members: ["packages/*", "targets/*"] }\n'),
            ("packages/engine/src/lib.blood", 'pub const ENGINE_VERSION: str = "1.2.3"\n'),
            ("targets/player-desktop/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
            ("packages/render/shaders/a.wgsl", "@compute fn main() {}\n"),
            ("packages/render/tests/t.blood", "test \"ignored\" {}\n"),
            ("packages/render/.hidden", "ignored\n"),
            ("plugins/cloth/src/lib.blood", "namespace pe_cloth\n"),
            ("plugins/cloth/tests/t.blood", "test \"ignored\" {}\n"),
        ]:
            self.write(name, text)

    def test_linked_level_is_explicit_and_changes_the_binding(self):
        self.write("tables/package.blood", 'Package { name: "tables", caps: [], deps: [Dep { name: "pe-play" }] }')
        self.write("tables/src/game.blood", """
namespace tables
pub struct Level { pub rows: Vec<u64> }
pub struct State { pub n: u64 }
pub fn level() -> Level { Level { rows: [3u64] } }
pub fn start(data: Level) -> State { State { n: data.rows[0] } }
pub fn step(data: Level, mut s: State, mut _f: pe.Frame) { s.n += data.rows[0] }
pub fn report(_data: Level, s: State) -> str { std.json.encode(s.n) }
""")
        spec = dict(game="example", rules="game", package="tables",
                    namespace="tables", packages={"tables": "tables"})

        def binding(**extra):
            self.write("link.json", json.dumps(dict(spec, **extra)))
            return player.link_game.Link(self.root / "link.json")

        stock = binding()
        self.assertEqual(stock.script(), binding(level=False).script())
        with self.assertRaisesRegex(ValueError, "level"):
            binding(level="false")
        linked = binding(level=True)
        self.assertNotEqual(stock.digest, linked.digest)
        self.write("stage/packages/pe-linked/package.blood", 'Package { name: "pe-linked", caps: [], deps: [] }')
        self.write("stage/packages/pe-linked/src/source.blood", "")
        linked.install(self.root / "stage")
        folder = self.root / "stage/packages/pe-linked/src"
        source = folder / "source.blood"
        linked.verify_player(source)
        with self.assertRaisesRegex(ValueError, "does not contain"):
            stock.verify_player(source)
        self.assertIn("tables.step(s.level[0], mut s.state, mut frame)", source.read_text())
        self.assertTrue((folder / "checkpoint.blood").is_file())

    def test_linked_receipt_checks_the_embedded_game_and_menu(self):
        linked = ROOT / "tests/fixtures/linked-menu/binding.json"
        with mock.patch.dict(os.environ, {"PE_LINK_GAME": str(linked)}):
            link = player.link_game.configured()
            with self.assertRaisesRegex(ValueError, "does not contain"):
                self.build("macos-arm64", "macos-arm64")
            # A marker without the game code or a different menu cannot
            # be shipped, even if the digest appears in a debug string.
            for text in (link.directive, link.script().replace(link.menu, "elsewhere")):
                with self.assertRaisesRegex(ValueError, "does not contain"):
                    self.build("macos-arm64", "macos-arm64", payload=text.encode())
            built = self.build("macos-arm64", "macos-arm64", payload=link.script().encode())
            self.assertEqual(built["linkedGame"], link.digest)
            self.assertEqual(built["sourceSha256"], player.source_digest(self.root))
        self.assertNotEqual(built["sourceSha256"], player.source_digest(self.root))

    def test_linked_compiler_uses_a_private_checkout_database(self):
        linked = ROOT / "tests/fixtures/linked-menu/binding.json"
        self.sources()
        for package in ("pe-linked", "pe-menu"):
            self.write(f"packages/{package}/package.blood", 'Package { deps: [] }')
            self.write(f"packages/{package}/src/lib.blood", "")
        db = self.root / "live-stock-db"
        env = {"VENOM_BIN": sys.executable, "BLOOD_STD_STORE": str(self.root),
               "VENOM_DB": str(db), "PE_LINK_GAME": str(linked)}
        seen = []

        def compile_player(command, cwd, **_):
            selected = Path(command[command.index("--db") + 1])
            self.assertNotEqual(selected, db)
            self.assertIn(cwd, selected.parents)
            self.assertIn("fixture-pilot", (cwd / "packages/pe-linked/src/source.blood").read_text())
            seen.append(selected)
            Path(command[command.index("-o") + 1]).write_bytes(b"stock image")

        with mock.patch.dict(os.environ, env), mock.patch.object(player, "ROOT", self.root), \
                mock.patch.object(player.release_env, "tool_environment", return_value=env), \
                mock.patch.object(player.subprocess, "run", side_effect=compile_player):
            with self.assertRaisesRegex(ValueError, "does not contain"):
                player.native(self.root / "player")
        self.assertEqual(len(seen), 1)
        self.assertFalse(seen[0].exists())

    def test_source_digest_tracks_venom_sources_and_ignores_tests(self):
        self.sources()
        initial = player.source_digest(self.root)
        self.assertEqual(len(initial), 64)
        # Re-computing on identical files is deterministic.
        self.assertEqual(player.source_digest(self.root), initial)
        # Test files, hidden files, and unrelated docs do not alter the source digest.
        self.write("packages/render/tests/t.blood", "changed")
        self.write("packages/render/.hidden", "changed")
        self.write("docs/page.md", "changed")
        self.assertEqual(player.source_digest(self.root), initial)
        # Editing any compiled Venom source or shader changes the digest.
        self.write("packages/render/shaders/a.wgsl", "changed")
        self.assertNotEqual(player.source_digest(self.root), initial)

    def test_version_reads_engine_lib_blood_and_env_override(self):
        self.sources()
        with mock.patch.dict(os.environ, {"PSYCHOENGINE_BUILD_VERSION": ""}):
            self.assertEqual(player.version(self.root), "1.2.3")
        with mock.patch.dict(os.environ, {"PSYCHOENGINE_BUILD_VERSION": "2.4.6-rc.1"}):
            self.assertEqual(player.version(self.root), "2.4.6-rc.1")

    def build(self, here, target, **changes):
        """A build whose compiler and notice steps only write files."""
        self.sources()
        self.ran = []
        self.write("LICENSE", "MIT License\nCopyright (c) 2026 John Osman-Short\n")

        def cross_fn(name, binary, jobs):
            changes.get("during", lambda: None)()
            binary.write_bytes(b"player for " + name.encode())

        def native_fn(binary, jobs, entry=None):
            changes.get("during", lambda: None)()
            binary.write_bytes(changes.get("payload", b"venom-native-player"))

        def run_fn(command, **_):
            self.ran.append([Path(a).name for a in command])
            if "--output" in command and any(str(a).endswith("native_notices.py") for a in command):
                Path(command[command.index("--output") + 1]).write_bytes(b"notices")
                return mock.Mock(returncode=0, stderr="")
            if target == "wasm32" and command[:1] == ["sh"]:
                wasm = self.root / "target/client/player_bg.wasm"
                wasm.parent.mkdir(parents=True, exist_ok=True)
                wasm.write_bytes(b"\x00asm\x01\x00\x00\x00")
                (self.root / "target/client/player.js").write_bytes(b"export {};\n")
            return mock.Mock(returncode=0, stderr="")

        patches = [
            mock.patch.object(player, "ROOT", self.root),
            mock.patch.object(player, "host", return_value=here),
            mock.patch.object(player, "cross", side_effect=cross_fn),
            mock.patch.object(player, "native", side_effect=native_fn),
            mock.patch.object(player.subprocess, "run", side_effect=run_fn),
            mock.patch.object(player, "source_digest", side_effect=lambda: digest(self.root)),
            mock.patch.object(player, "version", side_effect=lambda: orig_version(self.root)),
            mock.patch.dict(os.environ, {"PSYCHOENGINE_BUILD_VERSION": ""}),
        ]
        orig_version = player.version
        for p in patches:
            p.start()
        try:
            return player.build(target, None, self_test=changes.get("self_test", False))
        finally:
            for p in reversed(patches):
                p.stop()

    def test_windows_player_has_a_receipt_that_pins_it(self):
        out = self.build("macos-arm64", "windows-x64")
        folder = self.root / "target/native/windows-x64"
        record = json.loads((folder / "psychoengine-player.json").read_text())
        self.assertEqual(out.pop("player"), str(folder / "psychoengine-player.exe"))
        self.assertEqual(out, record)
        self.assertEqual(
            (record["toolchain"], record["target"], record["triple"], record["version"]),
            ("venom", "windows-x64", "x86_64-pc-windows-gnu", "1.2.3"),
        )
        self.assertEqual(record["sha256"], hashlib.sha256(b"player for windows-x64").hexdigest())
        self.assertNotIn(str(self.root), json.dumps(record))
        self.assertEqual(
            self.ran[-1][2:],
            ["shader_compiler.py", "--output", "windows-x64", "--arch", "x64", "--notices", "NATIVE-THIRD-PARTY-NOTICES.txt"],
        )

    def test_native_host_build_produces_receipt_and_optional_self_test(self):
        out = self.build("macos-arm64", "macos-arm64", self_test=True)
        self.assertTrue(out["selfTest"])
        self.assertEqual(out["toolchain"], "venom")
        self.assertEqual(out["target"], "macos-arm64")
        self.assertEqual(out["sha256"], hashlib.sha256(b"venom-native-player").hexdigest())
        self.assertTrue((self.root / "target/native/psychoengine-player.json").is_file())
        self.assertEqual(self.ran[-1], ["psychoengine-player", "--headless", "--self-test"])

    def test_wasm32_build_returns_wasm_receipt(self):
        out = self.build("macos-arm64", "wasm32")
        self.assertEqual(out["toolchain"], "venom")
        self.assertEqual(out["target"], "wasm32")
        self.assertEqual(out["triple"], "wasm32-unknown-unknown")
        self.assertEqual(out["sha256"], hashlib.sha256(b"\x00asm\x01\x00\x00\x00").hexdigest())
        self.assertEqual(Path(out["player"]), self.root / "target/client/player_bg.wasm")

    def test_a_player_with_the_path_tracer_does_not_ship(self):
        shader = (ROOT / "packages/render/shaders/path_trace.wgsl").read_bytes()
        self.assertIn(player.release_env.TRACER, shader)
        with self.assertRaisesRegex(ValueError, "holds the path tracer"):
            self.build("macos-arm64", "macos-arm64", payload=b"player" + shader)
        self.assertFalse((self.root / "target/native/psychoengine-player.json").exists())
        # The single-line pipeline descriptor placeholder stub is permitted.
        ok = self.build("macos-arm64", "macos-arm64", payload=b"player" + player.release_env.VENOM_TRACER_STUB)
        self.assertEqual(ok["target"], "macos-arm64")

    def test_a_player_with_an_authoring_tool_does_not_ship(self):
        with self.assertRaisesRegex(ValueError, "holds the authoring tool kiln"):
            self.build("macos-arm64", "macos-arm64", payload=b"player// pe-authoring-only: kiln\nfn main() {}")
        self.assertFalse((self.root / "target/native/psychoengine-player.json").exists())

    def test_a_build_that_stops_leaves_no_receipt(self):
        self.build("macos-arm64", "windows-x64")
        receipt = self.root / "target/native/windows-x64/psychoengine-player.json"
        self.assertTrue(receipt.is_file())

        def stop():
            raise ValueError("compiler")

        with self.assertRaisesRegex(ValueError, "compiler"):
            self.build("macos-arm64", "windows-x64", during=stop)
        self.assertFalse(receipt.exists())

        with self.assertRaisesRegex(ValueError, "changed during"):
            self.build(
                "macos-arm64",
                "windows-x64",
                during=lambda: self.write("targets/player-desktop/src/main.blood", "edited"),
            )
        self.assertFalse(receipt.exists())

    def test_unsupported_target_names_locked_matrix(self):
        for retired in ("macos-x64", "linux-musl"):
            with self.assertRaisesRegex(ValueError, "Locked platform matrix"):
                self.build("macos-arm64", retired)

    def test_native_notices_render_and_detect_tamper(self):
        # Verify tracked native notices file exists, is non-empty, and documents the Venom + C-FFI stack.
        tracked = (ROOT / "licenses/native/NATIVE-THIRD-PARTY-NOTICES.txt").read_bytes()
        for expected in (b"SDL3", b"Dawn and Tint", b"OpenSSL", b"Brotli", b"pkg/brotli"):
            self.assertIn(expected, tracked)
        self.assertIsNone(licenses.PRIVATE.search(tracked))

        # Verify native_notices.render() produces valid notices on a synthetic Venom collection.
        catalog, _, catalog_files = licenses.load_catalog(ROOT)
        book = licenses.Collection("aarch64-apple-darwin")
        book.data["workspaceSha256"] = "a" * 64
        book.data["lockSha256"] = "a" * 64
        book.data["workspace"] = {
            "totalPackages": 52,
            "categories": {"ffi": 5, "packages": 17, "pkg": 6, "plugins": 22, "targets": 3},
            "targets": {
                "web": {"totalPackages": 28, "corePackages": 9, "pluginCount": 15, "vendoredPackages": ["abi", "brotli", "gpu"], "ffiPackages": 0, "rustCrates": 0, "wasmBindgen": False},
                "desktop": {"totalPackages": 36, "corePackages": 10, "pluginCount": 15, "vendoredPackages": ["abi", "brotli", "gpu"], "ffiPackages": 5, "rustCrates": 0, "wasmBindgen": False},
                "native": {"totalPackages": 46, "corePackages": 16, "pluginCount": 22, "vendoredPackages": ["abi", "brotli", "gpu"], "ffiPackages": 2, "rustCrates": 0, "wasmBindgen": False},
            },
        }
        book.data["venom"] = dict(catalog["toolchain"])
        book.data["vendoredPackages"] = [dict(r, manifestSha256="b" * 64, activeForTarget=True) for r in catalog["vendoredPackages"]]
        book.data["stdlibAttributions"] = [dict(r) for r in catalog["stdlibAttributions"]]
        book.data["ffiLibraries"] = [dict(r, activeForTarget="macos" in r["platforms"]) for r in catalog["ffiLibraries"]]
        book.data["systemLibraries"] = {"platform": "macos", "libs": sorted(catalog["systemLibraries"]["macos"]), "frameworks": ["Metal"]}
        book.data["webRuntime"] = licenses.inspect_web_runtime(ROOT)
        book.data["fonts"] = [dict(f, noticeSha256=licenses.digest(catalog_files[f["notice"]])) for f in catalog["fonts"]]
        for rel, raw in catalog_files.items():
            book.put(rel, raw)
        body, open_review = notices.render(book, ROOT)
        self.assertEqual(open_review, [])
        for expected in (b"SDL3", b"Dawn and Tint", b"OpenSSL", b"Brotli", b"pkg/brotli"):
            self.assertIn(expected, body)


digest = player.source_digest

if __name__ == "__main__":
    unittest.main()
