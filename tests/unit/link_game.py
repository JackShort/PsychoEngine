"""Unit tests for unified auto-discovery and static linking in scripts/link_game.py."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
from scripts import check_game, link_game


class LinkGameAutoDiscoveryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def write(self, rel, text):
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("w", encoding="utf-8", newline="\n") as fh:
            fh.write(text)
        return path

    def stage_stub(self, stage_rel="stage"):
        stage = self.root / stage_rel
        self.write(f"{stage_rel}/packages/pe-linked/package.blood",
                   'Package { name: "pe-linked", caps: [], deps: [] }\n')
        self.write(f"{stage_rel}/packages/pe-linked/src/source.blood", "")
        self.write(f"{stage_rel}/packages/pe-menu/package.blood",
                   'Package { name: "pe-menu", caps: [], deps: [] }\n')
        self.write(f"{stage_rel}/packages/pe-menu/src/linked.blood", "")
        return stage

    def test_single_venom_json_state_auto_discovery(self):
        self.write("proj/game.json", json.dumps({
            "schema": 1, "id": "solo-json", "name": "Solo JSON",
            "scene": "main", "rules": "game",
        }))
        self.write("proj/scripts/game.venom", """@derive(std.Json)
pub struct State { pub score: i64 = 0i64 }
pub fn step(mut s: State, mut f: pe.Frame) {
    s.score += f.tick.to_i64()
}
pub fn on_reload(mut s: State, mut _f: pe.Frame) {
    s.score += 100i64
}
""")
        by_dir = link_game.Link(self.root / "proj")
        by_game_json = link_game.Link(self.root / "proj/game.json")
        self.assertEqual(by_dir.digest, by_game_json.digest)
        self.assertEqual(by_dir.origin, "scripts-auto")
        self.assertEqual(by_dir.state_mode, "json")
        self.assertFalse(by_dir.level)
        self.assertEqual(by_dir.game, "solo-json")
        self.assertEqual(by_dir.package, "scripts")
        self.assertEqual(by_dir.namespace, "game")
        self.assertIn("on_reload", by_dir.world_hooks)
        self.assertIn("scripts/src/game.venom.blood", by_dir.files)

        stage = self.stage_stub("stage-json")
        by_dir.install(stage)
        src = stage / "packages/pe-linked/src/source.blood"
        text = src.read_text(encoding="utf-8")
        self.assertIn("s.root.enter(move l, root_hooks())", text)
        self.assertIn("h.on_reload = .Some", text)
        self.assertFalse((stage / "packages/pe-linked/src/checkpoint.blood").exists())
        by_dir.verify_player(src)

    def test_single_venom_recorded_and_level_auto_discovery(self):
        self.write("proj/game.json", json.dumps({
            "schema": 1, "id": "solo-rec", "name": "Solo Rec",
            "scene": "main", "rules": "game",
        }))
        self.write("proj/scripts/game.venom", """pub struct Level { pub weights: Vec<i64> }
pub struct State { pub total: i64, pub tick: u32 }
pub fn level() -> Level { Level { weights: [3i64, 5i64] } }
pub fn enter_recorded(lv: Level) -> State { State { total: lv.weights[0u64], tick: 0u32 } }
pub fn step(lv: Level, mut s: State, mut f: pe.Frame) {
    s.tick = f.tick
    s.total += lv.weights[(f.tick.to_u64()) % lv.weights.len()]
}
pub fn report(_lv: Level, s: State) -> str { "{\\"total\\":${s.total}}" }
""")
        link = link_game.Link(self.root / "proj")
        self.assertEqual(link.origin, "scripts-auto")
        self.assertEqual(link.state_mode, "recorded")
        self.assertTrue(link.level)
        self.assertTrue(link.use_enter_recorded)
        self.assertTrue(link.init_takes_level)
        self.assertTrue(link.step_takes_level)
        self.assertTrue(link.report_takes_level)

        stage = self.stage_stub("stage-rec")
        link.install(stage)
        src = stage / "packages/pe-linked/src/source.blood"
        text = src.read_text(encoding="utf-8")
        self.assertIn("game.enter_recorded(level)", text)
        self.assertIn("game.step(s.level[0], mut s.state, mut frame)", text)
        self.assertIn("s.root.enter_recorded(move l, start, step, report)", text)
        self.assertTrue((stage / "packages/pe-linked/src/checkpoint.blood").is_file())
        link.verify_player(src)

    def test_multifile_scripts_auto_discovery_same_and_qualified_namespaces(self):
        self.write("proj/game.json", json.dumps({
            "schema": 1, "id": "multi-scripts", "name": "Multi Scripts",
            "scene": "main", "rules": "game",
        }))
        self.write("proj/scripts/game.venom", """@derive(std.Json)
pub struct State { pub score: i64 = 0i64 }
pub fn step(mut s: State, mut f: pe.Frame) {
    s.score += strike_damage(f.tick) + math_util.bias()
}
""")
        # Unqualified sibling helper -> automatically staged in entry namespace `game`!
        self.write("proj/scripts/combat.venom", """pub fn strike_damage(tick: u32) -> i64 { tick.to_i64() * 10i64 }
""")
        # Qualified sibling `.blood` helper -> automatically staged in `namespace math_util;`!
        self.write("proj/scripts/math_util.blood", """pub fn bias() -> i64 { 7i64 }
""")
        # Unit test file MUST be ignored.
        self.write("proj/scripts/combat_tests.blood", 'test "ignored" { assert true }\n')

        link1 = link_game.Link(self.root / "proj")
        self.assertEqual(link1.origin, "scripts-auto")
        self.assertEqual(link1.state_mode, "json")
        self.assertIn("scripts/src/game.venom.blood", link1.files)
        self.assertIn("scripts/src/combat.venom.blood", link1.files)
        self.assertIn("scripts/src/math_util.blood", link1.files)
        self.assertNotIn("scripts/src/combat_tests.blood", link1.files)
        self.assertTrue(
            link1.files["scripts/src/combat.venom.blood"].decode("utf-8").startswith("namespace game; ")
        )
        self.assertTrue(
            link1.files["scripts/src/math_util.blood"].decode("utf-8").startswith("namespace math_util; ")
        )

        # Editing sibling helper changes digest cleanly; editing test file does NOT.
        self.write("proj/scripts/combat_tests.blood", 'test "still ignored" { assert 1 == 1 }\n')
        self.assertEqual(link1.digest, link_game.Link(self.root / "proj").digest)
        self.write("proj/scripts/combat.venom", """pub fn strike_damage(tick: u32) -> i64 { tick.to_i64() * 25i64 }
""")
        self.assertNotEqual(link1.digest, link_game.Link(self.root / "proj").digest)

    def test_scripts_auto_rejects_unconfined_apis(self):
        self.write("proj/game.json", json.dumps({"schema": 1, "id": "bad", "rules": "game"}))
        self.write("proj/scripts/game.venom", """@derive(std.Json)
pub struct State { pub t: u64 = 0u64 }
pub fn step(mut s: State, mut _f: pe.Frame) { s.t = std.time.now_ns() }
""")
        with self.assertRaisesRegex(ValueError, "std\\.time"):
            link_game.Link(self.root / "proj")

    def test_convention_packages_game_core_and_compiled_menu_zero_manifest(self):
        self.write("proj/game.json", json.dumps({
            "schema": 1, "id": "conv-bout", "name": "Conv Bout",
            "scene": "main", "rules": "game",
        }))
        self.write("proj/ui/config.json", json.dumps({
            "version": 1, "entry": "venom:conv-menu", "initial": {"clicks": 0},
        }))
        self.write("proj/packages/core/package.blood",
                   'Package { name: "conv-core", caps: [], deps: [] }\n')
        self.write("proj/packages/core/src/core.blood",
                   "namespace conv_core\npub struct Arena { pub bias: i64 }\n")
        self.write("proj/game/package.blood",
                   'Package {\n    name: "conv-game"\n    caps: []\n    deps: [Dep { name: "pe-play", caps: [] }, Dep { name: "conv-core", caps: [] }]\n}\n')
        self.write("proj/game/src/game.blood", """namespace conv_game
pub struct Level { pub arena: conv_core.Arena }
pub struct State { pub score: i64 }
pub fn level() -> Level { Level { arena: conv_core.Arena { bias: 4i64 } } }
pub fn start(lv: Level) -> State { State { score: lv.arena.bias } }
pub fn step(lv: Level, mut s: State, mut _f: pe.Frame) { s.score += lv.arena.bias }
pub fn report(_lv: Level, s: State) -> str { std.json.encode(s.score) }
""")
        self.write("proj/menu/package.blood",
                   'Package { name: "conv-menu", caps: [], deps: [Dep { name: "interface", caps: [] }] }\n')
        self.write("proj/menu/src/menu.blood", """namespace conv_menu
pub fn view(_g: std.json.Value, _f: std.json.Value, _s: std.json.Value) -> Vec<interface.Piece> { [] }
pub fn handle(_e: std.json.Value, _g: std.json.Value, _f: std.json.Value, mut _s: std.json.Value) -> Vec<std.json.Value> { [] }
""")
        link = link_game.Link(self.root / "proj")
        self.assertEqual(link.origin, "convention-packages")
        self.assertEqual(link.package, "conv-game")
        self.assertEqual(link.namespace, "conv_game")
        self.assertTrue(link.level)
        self.assertEqual(link.state_mode, "recorded")
        self.assertEqual(link.menu, "conv-menu")
        self.assertEqual(link.menu_namespace, "conv_menu")
        self.assertIn("conv-core/package.blood", link.files)
        self.assertIn("conv-game/src/game.blood", link.files)
        self.assertIn("conv-menu/src/menu.blood", link.files)
        self.assertIn("// @menu venom:conv-menu", link.directive)

        stage = self.stage_stub("stage-conv")
        link.install(stage)
        linked_menu = (stage / "packages/pe-menu/src/linked.blood").read_text(encoding="utf-8")
        self.assertIn('ENTRY: str = "venom:conv-menu"', linked_menu)
        self.assertIn("conv_menu.view(game, frame, state)", linked_menu)
        self.assertTrue((stage / "packages/pe-linked/src/checkpoint.blood").is_file())
        link.verify_player(stage / "packages/pe-linked/src/source.blood")

        # Impure capability in a convention package MUST be rejected.
        self.write("proj/packages/core/package.blood",
                   'Package { name: "conv-core", caps: [.Fs], deps: [] }\n')
        with self.assertRaisesRegex(ValueError, "pure Venom"):
            link_game.Link(self.root / "proj")

    def test_a_check_takes_what_the_game_needs_and_names_the_files_of_the_project(self):
        self.write("proj/game.json", json.dumps({
            "schema": 1, "id": "checked", "name": "Checked", "scene": "main", "rules": "game",
        }))
        script = self.write("proj/scripts/game.venom", """pub struct State { pub tick: u32 }
pub fn step(mut s: State, mut f: pe.Frame) { s.tick = f.tick }
""")
        link = link_game.Link(self.root / "proj")
        stage = self.root / "stage-check"
        stage.mkdir()
        self.assertEqual(check_game.fill(link, stage), {"scripts"})
        self.assertTrue((stage / "packages/pe-play/package.blood").is_file())
        self.assertIn('"packages/*"', (stage / "workspace.blood").read_text())
        self.assertFalse((stage / "packages/render").exists())
        said = "refused at packages/scripts/src/game.venom.blood:2:5, see packages/pe-play/src/asks.blood:9"
        self.assertEqual(check_game.where(link, said),
                         f"refused at {script.resolve().as_posix()}:2:5, see packages/pe-play/src/asks.blood:9")

        self.write("pure/package.blood", 'Package { name: "pure", caps: [], deps: [Dep { name: "no-such", caps: [] }] }\n')
        source = self.write("pure/src/rules.blood", "namespace pure\npub fn step() {}\n")
        link = link_game.Link(self.root / "pure")
        self.assertEqual(check_game.where(link, "packages/pure/src/rules.blood:1"), f"{source.resolve().as_posix()}:1")
        with self.assertRaisesRegex(ValueError, "needs the package no-such"):
            check_game.fill(link, self.root / "stage-none")

    def test_the_next_build_of_a_game_finds_the_last_one(self):
        link = mock.Mock(game="table")

        def build(files):
            def fill(stage):
                for name, text in files.items():
                    (stage / name).parent.mkdir(parents=True, exist_ok=True)
                    (stage / name).write_text(text)
            with link_game.lasting_stage(self.root, link, "web", fill) as stage:
                return stage

        stage = build({"packages/a/one.blood": "1", "packages/a/two.blood": "2", "packages/b/three.blood": "3", "pkg": "file"})
        self.assertEqual(stage, self.root / "target/games/table/build/web")
        (stage / "target/db").mkdir(parents=True)
        (stage / "target/db/object").write_text("compiled")
        # Windows keeps file times in steps of 100 ns.
        os.utime(stage / "packages/a/one.blood", ns=(500, 500))
        self.assertEqual(build({"packages/a/one.blood": "1", "packages/a/two.blood": "new", "pkg/four.blood": "4"}), stage)
        self.assertEqual((stage / "packages/a/one.blood").stat().st_mtime_ns, 500)
        self.assertEqual((stage / "packages/a/two.blood").read_text(), "new")
        self.assertEqual((stage / "pkg/four.blood").read_text(), "4")
        self.assertFalse((stage / "packages/b").exists())
        self.assertEqual((stage / "target/db/object").read_text(), "compiled")
        self.assertEqual(sorted(p.name for p in stage.parent.iterdir()), [".web.lock", "web"])

    def test_project_local_link_json_precedence_and_explicit_state_mode(self):
        self.write("proj/game.json", json.dumps({"schema": 1, "id": "manifest-win", "rules": "game"}))
        self.write("proj/pkg-json/package.blood",
                   'Package { name: "pkg-json", caps: [], deps: [Dep { name: "pe-play", caps: [] }] }\n')
        self.write("proj/pkg-json/src/game.blood", """namespace pkg_json
@derive(std.Json)
pub struct State { pub n: i64 = 0i64 }
pub fn step(mut s: State, mut _f: pe.Frame) { s.n += 1i64 }
""")
        self.write("proj/scripts/game.venom", """@derive(std.Json)
pub struct State { pub x: i64 = 0i64 }
pub fn step(mut s: State, mut _f: pe.Frame) { s.x += 1i64 }
""")
        self.write("proj/link.json", json.dumps({
            "game": "manifest-win",
            "rules": "game",
            "package": "pkg-json",
            "namespace": "pkg_json",
            "state": "json",
            "packages": {"pkg-json": "pkg-json"},
        }))

        # Passing the project directory via PE_LINK_GAME picks up `<project>/link.json` automatically!
        with mock.patch.dict(os.environ, {"PE_LINK_GAME": str(self.root / "proj")}):
            link = link_game.configured()
        self.assertIsNotNone(link)
        self.assertEqual(link.origin, "project-manifest")
        self.assertEqual(link.package, "pkg-json")
        self.assertEqual(link.state_mode, "json")
        self.assertFalse(link.level)

        # Invalid `"state"` or `"level": true` + `"state": "json"` are rejected cleanly.
        self.write("proj/link.json", json.dumps({
            "game": "manifest-win", "rules": "game", "package": "pkg-json",
            "namespace": "pkg_json", "state": "bogus", "packages": {"pkg-json": "pkg-json"},
        }))
        with self.assertRaisesRegex(ValueError, "state"):
            link_game.Link(self.root / "proj/link.json")

        self.write("proj/link.json", json.dumps({
            "game": "manifest-win", "rules": "game", "package": "pkg-json",
            "namespace": "pkg_json", "level": True, "state": "json",
            "packages": {"pkg-json": "pkg-json"},
        }))
        with self.assertRaisesRegex(ValueError, "level"):
            link_game.Link(self.root / "proj/link.json")

    def test_sync_stage_skips_unchanged_files_preserves_mtimes_and_avoids_temp_copy(self):
        repo = self.root / "repo"
        stage = self.root / "stage"
        self.write("repo/workspace.blood", 'Workspace { members: ["packages/*"] }\n')
        self.write("repo/packages/engine/package.blood", 'Package { name: "engine", caps: [], deps: [] }\n')
        self.write("repo/packages/engine/src/lib.blood", "namespace engine\npub fn x() -> i64 { 1i64 }\n")
        self.write("repo/packages/engine/target/ignored.o", "ignored")
        self.write("repo/packages/pe-linked/package.blood", 'Package { name: "pe-linked", caps: [], deps: [] }\n')
        self.write("repo/packages/pe-linked/src/source.blood", "namespace pe_linked // stock\n")
        self.write("repo/packages/pe-linked/src/checkpoint.blood", "namespace pe_linked // stock-cp\n")
        if os.name != "nt":
            (repo / "packages/engine/src/alias.blood").symlink_to("lib.blood")

        self.write("game_proj/game.json", json.dumps({"schema": 1, "id": "fast-sync", "rules": "game"}))
        self.write("game_proj/scripts/game.venom", """pub struct Level { pub n: i64 }
pub struct State { pub s: i64 }
pub fn level() -> Level { Level { n: 1i64 } }
pub fn start(lv: Level) -> State { State { s: lv.n } }
pub fn step(lv: Level, mut st: State, mut _f: pe.Frame) { st.s += lv.n }
pub fn report(_lv: Level, st: State) -> str { "${st.s}" }
""")
        link = link_game.Link(self.root / "game_proj")
        entries = ["workspace.blood", "packages/engine", "packages/pe-linked"]

        # First sync copies engine files, writes generated overlays, skips target/ inside engine dir.
        first = link_game.sync_stage(
            repo, stage, entries, generated=link.overlay_files(repo), ignore_dirs=("target", ".git", ".cache")
        )
        self.assertGreater(first["copied"], 0)
        self.assertGreater(first["written"], 0)
        self.assertFalse((stage / "packages/engine/target").exists())
        self.assertIn('Dep { name: "scripts"', (stage / "packages/pe-linked/package.blood").read_text())
        self.assertTrue((stage / "packages/pe-linked/src/checkpoint.blood").read_text().startswith("/// Generated"))

        # Preserve compiler state under stage/target and pin custom mtimes on generated files.
        # Windows keeps them in steps of 100 ns.
        (stage / "target/linked-player-db").mkdir(parents=True)
        (stage / "target/linked-player-db/cache").write_text("warm")
        eng_file = stage / "packages/engine/src/lib.blood"
        gen_file = stage / "packages/pe-linked/src/source.blood"
        game_file = stage / "packages/scripts/src/game.venom.blood"
        os.utime(gen_file, ns=(12300, 12300))
        os.utime(game_file, ns=(23400, 23400))
        eng_mtime_before = eng_file.stat().st_mtime_ns
        self.assertEqual(eng_mtime_before, (repo / "packages/engine/src/lib.blood").stat().st_mtime_ns)

        # Second identical sync: 0 copies, 0 writes, 0 prunes, 0 shutil.copy2 calls, all mtimes preserved!
        with mock.patch.object(link_game.shutil, "copy2", side_effect=AssertionError("unexpected copy2")) as copy2_spy:
            second = link_game.sync_stage(
                repo, stage, entries, generated=link.overlay_files(repo), ignore_dirs=("target", ".git", ".cache")
            )
            copy2_spy.assert_not_called()
        self.assertEqual(second["copied"], 0)
        self.assertEqual(second["written"], 0)
        self.assertEqual(second["pruned"], 0)
        self.assertGreater(second["skipped"], 0)
        self.assertEqual(eng_file.stat().st_mtime_ns, eng_mtime_before)
        self.assertEqual(gen_file.stat().st_mtime_ns, 12300)
        self.assertEqual(game_file.stat().st_mtime_ns, 23400)
        self.assertEqual((stage / "target/linked-player-db/cache").read_text(), "warm")

        # Editing one engine file copies ONLY that one file; removing an entry prunes stale files cleanly.
        self.write("repo/packages/engine/src/lib.blood", "namespace engine\npub fn x() -> i64 { 2i64 }\n")
        os.utime(repo / "packages/engine/src/lib.blood", ns=(eng_mtime_before + 1_000_000, eng_mtime_before + 1_000_000))
        (stage / "packages/stale/old.blood").parent.mkdir(parents=True)
        (stage / "packages/stale/old.blood").write_text("stale")
        third = link_game.sync_stage(
            repo, stage, entries, generated=link.overlay_files(repo), ignore_dirs=("target", ".git", ".cache")
        )
        self.assertEqual(third["copied"], 1)
        self.assertEqual(third["written"], 0)
        self.assertGreaterEqual(third["pruned"], 1)
        self.assertIn("2i64", eng_file.read_text())
        self.assertFalse((stage / "packages/stale").exists())
        self.assertEqual(gen_file.stat().st_mtime_ns, 12300)
        self.assertEqual((stage / "target/linked-player-db/cache").read_text(), "warm")

        # Switching level: True -> False restores stock checkpoint.blood from repo!
        self.write("game_proj/scripts/game.venom", """@derive(std.Json)
pub struct State { pub s: i64 = 0i64 }
pub fn step(mut st: State, mut _f: pe.Frame) { st.s += 1i64 }
""")
        link_no_level = link_game.Link(self.root / "game_proj")
        self.assertFalse(link_no_level.level)
        link_game.sync_stage(
            repo, stage, entries, generated=link_no_level.overlay_files(repo), ignore_dirs=("target", ".git", ".cache")
        )
        self.assertIn("stock-cp", (stage / "packages/pe-linked/src/checkpoint.blood").read_text())


if __name__ == "__main__":
    unittest.main()
