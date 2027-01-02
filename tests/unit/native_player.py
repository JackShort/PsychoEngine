"""Check the Venom desktop player's build script and notices without compiling."""
import hashlib
import json
import os
from pathlib import Path
import struct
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
import vc_runtime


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
            ("packages/engine/package.blood", 'Package { name: "engine", deps: [Dep { name: "render" }] }\n'),
            ("packages/engine/src/lib.blood", 'pub const ENGINE_VERSION: str = "1.2.3"\n'),
            ("targets/player-desktop/package.blood",
             'Package { name: "player-desktop", deps: [Dep { name: "render", caps: [] }, Dep { name: "pe-cloth" }] }\n'),
            ("targets/player-desktop-bin/package.blood",
             'Package { name: "player-desktop-bin", deps: [Dep { name: "player-desktop" }] }\n'),
            ("targets/author-worker/package.blood",
             'Package { name: "author-worker", deps: [Dep { name: "player-desktop" }] }\n'),
            ("targets/player-desktop-bin/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
            ("targets/author-worker/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
            ("packages/render/package.blood", 'Package { name: "render", deps: [] }\n'),
            ("plugins/cloth/package.blood", 'Package { name: "pe-cloth", deps: [] }\n'),
            ("targets/player-desktop/src/main.blood", "pub fn run_desktop_entry() -> u8 { 0u8 }\n"),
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
        self.write("targets/player-desktop/package.blood",
                   'Package { name: "player-desktop", deps: [Dep { name: "pe-linked" }, Dep { name: "pe-menu" }] }\n')
        for package in ("pe-linked", "pe-menu"):
            self.write(f"packages/{package}/package.blood", 'Package { name: "%s", deps: [] }' % package)
            self.write(f"packages/{package}/src/lib.blood", "")
        db = self.root / "live-stock-db"
        env = {"VENOM_BIN": sys.executable, "BLOOD_STD_STORE": str(self.root),
               "VENOM_DB": str(db), "PE_LINK_GAME": str(linked)}
        seen = []

        def compile_player(command, cwd, **_):
            selected = Path(command[command.index("--db") + 1])
            self.assertNotEqual(selected, db)
            self.assertIn(cwd, selected.parents)
            self.assertTrue((cwd / "targets/player-desktop-bin/src/main.blood").is_file())
            self.assertTrue((cwd / "targets/player-desktop/src/main.blood").is_file())
            self.assertFalse((cwd / "targets/author-worker").exists())
            self.assertIn("fixture-pilot", (cwd / "packages/pe-linked/src/source.blood").read_text())
            self.assertEqual(command[command.index("--opt") + 1], "1")
            pkg_opt = command[command.index("--pkg-opt") + 1]
            self.assertTrue(pkg_opt.startswith(player.LOCAL_HOT_PKGS))
            self.assertIn(",fixture-pilot=3", pkg_opt)
            seen.append(selected)
            Path(command[command.index("-o") + 1]).write_bytes(b"stock image")

        clean_opt = {k: "" for k in ("PE_RELEASE_BUILD", "PE_NATIVE_OPT", "PE_BUILD_OPT", "PE_BUILD_LTO")}
        with mock.patch.dict(os.environ, {**clean_opt, **env}), mock.patch.object(player, "ROOT", self.root), \
                mock.patch.object(player.release_env, "tool_environment", return_value=env), \
                mock.patch.object(player.subprocess, "run", side_effect=compile_player):
            with self.assertRaisesRegex(ValueError, "does not contain"):
                player.native(self.root / "player")
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0].relative_to(self.root).parts[:2], ("target", "games"))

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
        # The player does not link the engine, so an edit there leaves it current.
        self.write("packages/engine/src/lib.blood", "changed")
        self.assertEqual(player.source_digest(self.root), initial)
        # Editing any compiled Venom source or shader changes the digest.
        self.write("packages/render/shaders/a.wgsl", "changed")
        self.assertNotEqual(player.source_digest(self.root), initial)

    def test_a_linked_game_gets_every_package_that_its_copy_links(self):
        self.sources()
        self.write("plugins/snow/package.blood", 'Package { name: "pe-snow", deps: [Dep { name: "art-cook" }] }\n')
        self.write("packages/art-cook/package.blood", 'Package { name: "art-cook", deps: [Dep { name: "art" }] }\n')
        self.write("packages/art/package.blood", 'Package { name: "art", deps: [] }\n')
        self.write("packages/art/checks/package.blood", 'Package { name: "art-checks", deps: [] }\n')
        self.write("plugins/snow/checks/package.blood", 'Package { name: "snow-checks", deps: [] }\n')
        self.assertEqual(player.sources(self.root), [
            "workspace.blood", "packages/art", "packages/art-cook", "packages/render",
            "plugins/cloth", "plugins/snow", "targets/player-desktop",
        ])

    def test_separate_native_entrypoints_select_their_own_packages(self):
        self.sources()
        for entry, excluded in (("player-desktop-bin", "author-worker"), ("author-worker", "player-desktop-bin")):
            folders = player.sources(self.root, entry)
            self.assertIn("targets/player-desktop", folders)
            self.assertIn("targets/" + entry, folders)
            self.assertNotIn("targets/" + excluded, folders)

    def test_desktop_source_mark_includes_the_shipping_entry(self):
        self.sources()
        first = player.source_digest(self.root)
        self.write("targets/author-worker/src/main.blood", "editor-only change")
        self.assertEqual(player.source_digest(self.root), first)
        self.write("targets/player-desktop-bin/src/main.blood", "new shipping code")
        self.assertNotEqual(player.source_digest(self.root), first)

    def test_both_players_are_marked_with_their_sources(self):
        self.sources()
        sources = player.player_sources.digest(self.root)
        env = {"VENOM_BIN": sys.executable, "BLOOD_STD_STORE": str(self.root), "VENOM_DB": str(self.root / "db")}
        during = []

        def run(command, **_):
            if "-o" in command:
                for change in during:
                    change()
                Path(command[command.index("-o") + 1]).write_bytes(b"image " + player.player_sources.empty())

        with mock.patch.dict(os.environ, {"PE_LINK_GAME": ""}), mock.patch.object(player, "ROOT", self.root), \
                mock.patch.object(player.release_env, "tool_environment", return_value=env), \
                mock.patch.object(player.sys, "platform", "linux"), \
                mock.patch.object(player.subprocess, "run", side_effect=run):
            for entry in (player.ENTRY, player.AUTHORING_ENTRY):
                out = self.root / "player"
                player.native(out, entry=entry)
                self.assertEqual(player.player_sources.read(out), sources)
            # An edit while the compiler runs leaves the player before it in place.
            during.append(lambda: self.write("packages/render/shaders/a.wgsl", "edited"))
            with self.assertRaisesRegex(ValueError, "changed during"):
                player.native(out)
            self.assertEqual(player.player_sources.read(out), sources)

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
                return mock.Mock(returncode=0, stdout="", stderr="")
            if any(str(a).endswith("vc_runtime.py") for a in command):
                dlls = changes.get("runtime_dlls", {})
                return mock.Mock(returncode=0, stdout=json.dumps({"found": True, "runtimeDlls": dlls}), stderr="")
            if target == "wasm32" and command[:1] == ["sh"]:
                wasm = self.root / "target/client/player_bg.wasm"
                wasm.parent.mkdir(parents=True, exist_ok=True)
                wasm.write_bytes(b"\x00asm\x01\x00\x00\x00")
                (self.root / "target/client/player.js").write_bytes(b"export {};\n")
            return mock.Mock(returncode=0, stdout="", stderr="")

        patches = [
            mock.patch.object(player, "ROOT", self.root),
            mock.patch.object(player, "host", return_value=here),
            mock.patch.object(player, "cross", side_effect=cross_fn),
            mock.patch.object(player, "native", side_effect=native_fn),
            mock.patch.object(player.subprocess, "run", side_effect=run_fn),
            mock.patch.object(player, "source_digest", side_effect=lambda: digest(self.root)),
            mock.patch.object(player, "version", side_effect=lambda: orig_version(self.root)),
            # The player here is no real program, so say which libraries it asks for.
            mock.patch.object(player.native_libraries, "ROOT", self.root),
            mock.patch("vc_runtime.pe_imports", return_value={"sdl3.dll", "kernel32.dll"}),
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
        for package, name in (("sdl3", "SDL3.dll"), ("net-tls", "libssl-3.dll")):
            self.write(f"ffi/{package}/vendor/windows-x64/lib/{name}", "the library")
        out = self.build("macos-arm64", "windows-x64")
        folder = self.root / "target/native/windows-x64"
        self.assertEqual([file.name for file in folder.glob("*.dll")], ["SDL3.dll"], "only what the player asks for")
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
            self.ran[-2][2:],
            [
                "vc_runtime.py",
                "--binary",
                "psychoengine-player.exe",
                "--output",
                "windows-x64",
                "--arch",
                "x64",
                "--notices",
                "NATIVE-THIRD-PARTY-NOTICES.txt",
            ],
        )
        self.assertEqual(
            self.ran[-1][2:],
            ["shader_compiler.py", "--output", "windows-x64", "--arch", "x64", "--notices", "NATIVE-THIRD-PARTY-NOTICES.txt"],
        )

    def test_native_windows_host_uses_msvc_triple_and_records_runtime_dlls(self):
        self.write("scripts/native_notices.py", "")
        pin = {"msvcp140.dll": "a" * 64, "vcruntime140.dll": "b" * 64}
        out = self.build("windows-x64", "windows-x64", runtime_dlls=pin)
        folder = self.root / "target/native"
        record = json.loads((folder / "psychoengine-player.json").read_text())
        self.assertEqual(record["triple"], "x86_64-pc-windows-msvc")
        self.assertEqual(record["runtimeDlls"], pin)
        self.assertEqual(out["triple"], "x86_64-pc-windows-msvc")
        self.assertEqual(out["runtimeDlls"], pin)
        # native_notices.py received x86_64-pc-windows-msvc, not windows-gnu.
        notice_cmd = next(cmd for cmd in self.ran if "native_notices.py" in cmd)
        self.assertIn("x86_64-pc-windows-msvc", notice_cmd)
        # vc_runtime.py ran before shader_compiler.py so DXC updates preserve the VC++ notice section.
        vc_idx = next(i for i, cmd in enumerate(self.ran) if "vc_runtime.py" in cmd)
        dxc_idx = next(i for i, cmd in enumerate(self.ran) if "shader_compiler.py" in cmd)
        self.assertLess(vc_idx, dxc_idx)

    def test_native_host_build_produces_receipt_and_optional_self_test(self):
        out = self.build("macos-arm64", "macos-arm64", self_test=True)
        self.assertTrue(out["selfTest"])
        self.assertEqual(out["toolchain"], "venom")
        self.assertEqual(out["target"], "macos-arm64")
        self.assertEqual(out["sha256"], hashlib.sha256(b"venom-native-player").hexdigest())
        self.assertTrue((self.root / "target/native/psychoengine-player.json").is_file())
        self.assertEqual(self.ran[-1], ["psychoengine-player", "--headless", "--self-test"])

    def test_a_player_of_a_game_leaves_the_stock_player_alone(self):
        stock = Path(self.build("macos-arm64", "macos-arm64")["player"])
        before = stock.read_bytes()
        own = self.root / "target/games/table/native"
        with mock.patch.dict(os.environ, {"PE_PLAYER_OUT": str(own)}):
            out = self.build("macos-arm64", "macos-arm64", payload=b"player with a table")
        self.assertEqual(Path(out["player"]).parent, own)
        self.assertTrue((own / "psychoengine-player.json").is_file())
        self.assertEqual(stock.read_bytes(), before)

    def test_wasm32_build_returns_wasm_receipt(self):
        out = self.build("macos-arm64", "wasm32")
        self.assertEqual(out["toolchain"], "venom")
        self.assertEqual(out["target"], "wasm32")
        self.assertEqual(out["triple"], "wasm32-unknown-unknown")
        self.assertEqual(out["sha256"], hashlib.sha256(b"\x00asm\x01\x00\x00\x00").hexdigest())
        self.assertEqual(Path(out["player"]), self.root / "target/client/player_bg.wasm")

    def test_a_player_with_the_path_tracer_does_not_ship(self):
        shader = (ROOT / "plugins/path-tracer/shaders/path_trace.wgsl").read_bytes()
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

        # Windows MSVC notices include the Microsoft VC++ Redistributable attribution.
        win_book = licenses.Collection("x86_64-pc-windows-msvc")
        win_book.data.update({k: v for k, v in book.data.items() if k not in ("target", "targetLabel", "targetFormat", "platform", "systemLibraries", "ffiLibraries", "vendoredPackages")})
        win_book.data["vendoredPackages"] = [dict(r, manifestSha256="b" * 64, activeForTarget="windows" in r["platforms"]) for r in catalog["vendoredPackages"]]
        win_book.data["ffiLibraries"] = [dict(r, activeForTarget="windows" in r["platforms"]) for r in catalog["ffiLibraries"]]
        win_book.data["systemLibraries"] = {"platform": "windows", "libs": sorted(catalog["systemLibraries"]["windows"]), "frameworks": []}
        for rel, raw in catalog_files.items():
            win_book.put(rel, raw)
        win_body, win_review = notices.render(win_book, ROOT)
        self.assertEqual(win_review, [])
        self.assertTrue(win_body.startswith(b"PsychoEngine desktop player for x86_64-pc-windows-msvc\n"))
        self.assertIn(b"Microsoft Visual C++ Redistributable Runtime", win_body)
        self.assertIn(b"licenses/ffi/msvc-redist.txt", win_body)


def _synth_pe(is_dll, imports=(), *, machine=0x8664, signed=True, version=(14, 44, 35211, 0)):
    raw = bytearray(0x600)
    raw[:2] = b"MZ"
    struct.pack_into("<I", raw, 0x3C, 0x80)
    raw[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", raw, 0x84, machine)
    struct.pack_into("<H", raw, 0x86, 1)  # 1 section
    struct.pack_into("<H", raw, 0x94, 240)
    struct.pack_into("<H", raw, 0x96, 0x2022 if is_dll else 0x0022)
    opt = 0x98
    struct.pack_into("<H", raw, opt, 0x20B)
    struct.pack_into("<I", raw, opt + 108, 16)
    sec = opt + 240
    raw[sec:sec + 6] = b".rdata"
    struct.pack_into("<4I", raw, sec + 8, 0x400, 0x1000, 0x400, 0x200)
    if imports:
        dir_sz = (len(imports) + 1) * 20
        struct.pack_into("<II", raw, opt + 112 + 8, 0x1000, dir_sz)
        str_off = 0x200 + dir_sz + 16
        for i, name in enumerate(imports):
            desc = 0x200 + i * 20
            struct.pack_into("<I", raw, desc + 12, 0x1000 + (str_off - 0x200))
            enc = name.encode("ascii") + b"\0"
            raw[str_off:str_off + len(enc)] = enc
            str_off += len(enc)
    if version is not None:
        fixed = struct.pack("<IIII", 0xFEEF04BD, 0x10000, version[0] << 16 | version[1], version[2] << 16 | version[3])
        raw[0x500:0x500 + len(fixed)] = fixed
    if signed:
        cert = b"PKCS7\0Microsoft Corporation\0"
        cert_off = len(raw)
        raw.extend(cert)
        struct.pack_into("<II", raw, opt + 112 + 4 * 8, cert_off, len(cert))
    return bytes(raw)


class VcRuntime(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.redist = self.root / "VC/Redist/MSVC/14.44.35112/x64/Microsoft.VC143.CRT"
        self.redist.mkdir(parents=True)
        self.out = self.root / "player"
        self.out.mkdir()

    def test_stages_transitive_closure_and_updates_notices_before_dxc(self):
        exe = self.out / "psychoengine-player.exe"
        exe.write_bytes(_synth_pe(False, ["KERNEL32.dll", "MSVCP140.dll", "MSVCP140_ATOMIC_WAIT.dll"]))
        (self.redist / "msvcp140.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll", "VCRUNTIME140.dll", "VCRUNTIME140_1.dll"]))
        (self.redist / "msvcp140_atomic_wait.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll", "MSVCP140.dll", "VCRUNTIME140.dll"]))
        (self.redist / "vcruntime140.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll", "api-ms-win-crt-runtime-l1-1-0.dll"]))
        (self.redist / "vcruntime140_1.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll", "VCRUNTIME140.dll"]))

        notice_path = self.out / "NATIVE-THIRD-PARTY-NOTICES.txt"
        notice_path.write_text(
            "PsychoEngine desktop player for x86_64-pc-windows-msvc\n\n"
            "Direct3D 12 shader compiler\n===========================\ndxcompiler.dll 1.10.2611.19\n",
            encoding="utf-8",
        )
        res = vc_runtime.stage(exe, self.out, "x64", source=self.redist, notices=notice_path, verify_signature=False)
        self.assertEqual(
            res["required"],
            ["msvcp140.dll", "msvcp140_atomic_wait.dll", "vcruntime140.dll", "vcruntime140_1.dll"],
        )
        self.assertEqual(set(res["runtimeDlls"]), set(res["required"]))
        for name in res["required"]:
            self.assertTrue((self.out / name).is_file(), name)
        text = notice_path.read_text(encoding="utf-8")
        # VC++ section appears BEFORE DXC section so DXC re-staging preserves it.
        self.assertLess(text.index(vc_runtime.HEADING), text.index(vc_runtime.DXC_HEADING))
        # Idempotent on repeated runs.
        vc_runtime.stage(exe, self.out, "x64", source=self.redist, notices=notice_path, verify_signature=False)
        self.assertEqual(notice_path.read_text(encoding="utf-8").count(vc_runtime.HEADING), 1)

    def test_refuses_debug_unsigned_wrong_arch_and_system32(self):
        exe = self.out / "psychoengine-player.exe"
        exe.write_bytes(_synth_pe(False, ["KERNEL32.dll", "MSVCP140D.dll"]))
        with self.assertRaisesRegex(vc_runtime.Refused, "unsupported or debug"):
            vc_runtime.stage(exe, self.out, "x64", source=self.redist, verify_signature=False)

        exe.write_bytes(_synth_pe(False, ["KERNEL32.dll", "VCRUNTIME140.dll"]))
        (self.redist / "vcruntime140.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll"], signed=False))
        with self.assertRaisesRegex(vc_runtime.Refused, "no Microsoft signature"):
            vc_runtime.stage(exe, self.out, "x64", source=self.redist, verify_signature=False)

        (self.redist / "vcruntime140.dll").write_bytes(_synth_pe(True, ["KERNEL32.dll"], machine=0xAA64))
        with self.assertRaisesRegex(vc_runtime.Refused, "not a DLL for x64"):
            vc_runtime.stage(exe, self.out, "x64", source=self.redist, verify_signature=False)

        sys_fake = self.root / "System32"
        sys_fake.mkdir()
        with self.assertRaisesRegex(vc_runtime.Refused, "system directories"):
            vc_runtime.locate(sys_fake, "x64")

    def test_mingw_player_without_vc_imports_stages_nothing_and_clears_stale(self):
        exe = self.out / "psychoengine-player.exe"
        exe.write_bytes(_synth_pe(False, ["KERNEL32.dll", "USER32.dll"]))
        (self.out / "msvcp140.dll").write_bytes(b"stale")
        res = vc_runtime.stage(exe, self.out, "x64", verify_signature=False)
        self.assertEqual(res["required"], [])
        self.assertEqual(res["runtimeDlls"], {})
        self.assertFalse((self.out / "msvcp140.dll").exists())


digest = player.source_digest

if __name__ == "__main__":
    unittest.main()
