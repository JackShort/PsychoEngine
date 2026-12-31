#!/usr/bin/env python3
"""Fast, cross-platform unit tests for `scripts/hot_reload.py` and `scripts/hot.sh`."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import hot_reload as hr  # noqa: E402


class HotReloadUnitTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory(prefix="pe-hot-unit-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def test_platform_and_dylib_ext(self) -> None:
        self.assertTrue(hr.supported_platform("darwin"))
        self.assertTrue(hr.supported_platform("linux"))
        self.assertFalse(hr.supported_platform("win32"))
        self.assertEqual(hr.dylib_ext("darwin"), ".dylib")
        self.assertEqual(hr.dylib_ext("linux"), ".so")
        with self.assertRaises(ValueError):
            hr.require_supported_platform("win32")

    def test_validate_def_fqn(self) -> None:
        self.assertEqual(
            hr.validate_def_fqn("pe_player_desktop.hot_reload_probe_value"),
            "pe_player_desktop.hot_reload_probe_value",
        )
        self.assertEqual(hr.validate_def_fqn("  a.b.c_1 "), "a.b.c_1")
        for bad in ("", "unqualified", "a..b", "a.b;rm", ".leading", "trailing."):
            with self.assertRaises(ValueError):
                hr.validate_def_fqn(bad)

    def test_store_isolation_and_commands(self) -> None:
        self.assertEqual(hr.store_args({}, slot="hot"), ["--slot", "hot"])
        custom_db = self.root / "custom-hot-db"
        self.assertEqual(hr.store_args({}, db_dir=custom_db), ["--db", str(custom_db)])
        self.assertTrue(custom_db.is_dir())

        env_db = self.root / "env-hot-db"
        self.assertEqual(hr.store_args({"PE_HOT_DB": str(env_db)}), ["--db", str(env_db)])

        env = hr.hot_environment({"PATH": os.environ.get("PATH", ""), "HOME": str(self.root)})
        self.assertEqual(env["BLOOD_DEV_CC"], "libllvm")

        host_cmd = hr.build_host_command(
            "/bin/venom",
            "pe_player_desktop.main",
            self.root / "host",
            store_flags=["--slot", "hot"],
        )
        self.assertEqual(
            host_cmd,
            [
                "/bin/venom",
                "build",
                "pe_player_desktop.main",
                "--dev",
                "--hot-swap",
                "--fp-strict",
                "--lto",
                "off",
                "-o",
                str(self.root / "host"),
                "--slot",
                "hot",
            ],
        )

        patch_cmd = hr.build_patch_command(
            "/bin/venom",
            "pe_player_desktop.main",
            "pe_player_desktop.hot_reload_probe_value",
            self.root / "patch.dylib",
            store_flags=["--slot", "hot"],
        )
        self.assertEqual(
            patch_cmd,
            [
                "/bin/venom",
                "build",
                "pe_player_desktop.main",
                "--release",
                "--fp-strict",
                "--emit",
                "patch-dylib",
                "--patch-def",
                "pe_player_desktop.hot_reload_probe_value",
                "-o",
                str(self.root / "patch.dylib"),
                "--slot",
                "hot",
            ],
        )

    def test_parse_patch_compiler_output(self) -> None:
        sig, ms = hr.parse_patch_compiler_output(
            "ok: hot-patch pe_player_desktop.hot_reload_probe_value (sig=9333832424398103121, 142ms) -> /tmp/p.dylib\n"
        )
        self.assertEqual(sig, "9333832424398103121")
        self.assertEqual(ms, 142)
        self.assertEqual(hr.parse_patch_compiler_output("unexpected"), (None, None))

    def test_discover_hot_swappable_defs(self) -> None:
        src = """
// @hot_swappable commented out should be ignored
namespace pe_player_desktop

pub fn normal_fn(x: i64) -> i64 { x }

@hot_swappable
pub fn hot_one(a: i64) -> i64 { a + 1i64 }

@hot_swappable
@cold
priv fn hot_two() -> str { "@hot_swappable fn fake()" }

@hot_swappable pub fn inline_attr_fn<T>(x: T) -> T { x }
"""
        defs = hr.discover_hot_swappable_defs_in_text(src)
        self.assertEqual(
            defs,
            [
                "pe_player_desktop.hot_one",
                "pe_player_desktop.hot_two",
                "pe_player_desktop.inline_attr_fn",
            ],
        )

        # Also verify our real targets/player-desktop/src/hot_reload.blood hooks are discovered!
        real_defs = hr.discover_hot_swappable_defs(ROOT / "targets/player-desktop/src/hot_reload.blood")
        self.assertIn("pe_player_desktop.hot_reload_probe_value", real_defs)
        self.assertIn("pe_player_desktop.hot_reload_probe_banner", real_defs)

    def test_atomic_publication_and_sequence_monotonicity(self) -> None:
        hot_dir = self.root / "session"
        p1 = hr.publish_patch(
            hot_dir,
            "pe_player_desktop.hot_reload_probe_value",
            self.root / "gen1.dylib",
            sig_hash="9333832424398103121",
            compile_ms=120,
        )
        self.assertEqual(p1["seq"], 1)
        self.assertEqual(p1["action"], "patch")
        self.assertEqual(p1["sigHash"], "9333832424398103121")

        # Verify current.json on disk matches atomically written payload.
        on_disk = json.loads((hot_dir / hr.CURRENT_FILE).read_text(encoding="utf-8"))
        self.assertEqual(on_disk, p1)

        p2 = hr.publish_batch(
            hot_dir,
            [
                {"def": "a.one", "dylib": str(self.root / "1.dylib"), "sigHash": "11", "compileMs": 50},
                {"def": "a.two", "dylib": str(self.root / "2.dylib"), "sigHash": "22", "compileMs": 60},
            ],
        )
        self.assertEqual(p2["seq"], 2)
        self.assertEqual(len(p2["patches"]), 2)

        p3 = hr.publish_build_error(hot_dir, "type mismatch at line 9")
        self.assertEqual(p3["seq"], 3)
        self.assertEqual(p3["action"], "error")
        self.assertIn("type mismatch", p3["message"])

        p4 = hr.publish_rollback(hot_dir)
        self.assertEqual(p4["seq"], 4)
        self.assertEqual(p4["action"], "rollback")

    def test_watch_snapshot_diff_and_slot_filtering(self) -> None:
        src_dir = self.root / "src"
        src_dir.mkdir()
        a = src_dir / "alpha.blood"
        t = src_dir / "alpha_tests.blood"
        a.write_text("namespace demo\n@hot_swappable\npub fn tick() -> i64 { 1i64 }\n", encoding="utf-8")
        t.write_text("test \"ignored\" {}\n", encoding="utf-8")

        snap1 = hr.snapshot_watch_files([src_dir])
        self.assertEqual(list(snap1.keys()), [a.resolve()])

        a.write_text("namespace demo\n@hot_swappable\npub fn tick() -> i64 { 222i64 }\n", encoding="utf-8")
        snap2 = hr.snapshot_watch_files([src_dir])
        changed = hr.diff_watch_snapshots(snap1, snap2)
        self.assertEqual(changed, [a.resolve()])

        self.assertEqual(hr.resolve_defs_for_changes(changed), ["demo.tick"])
        self.assertEqual(hr.resolve_defs_for_changes(changed, registered_slots={"demo.other"}), [])
        self.assertEqual(hr.resolve_defs_for_changes(changed, registered_slots={"demo.tick"}), ["demo.tick"])
        self.assertEqual(hr.resolve_defs_for_changes(changed, explicit_defs=["demo.forced"]), ["demo.forced"])

    def test_build_host_receipt_reuse_without_compiling(self) -> None:
        fake_venom = self.root / "venom"
        fake_venom.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        fake_venom.chmod(0o755)
        out_bin = self.root / "target/hot/psychoengine-player-hot"

        def fake_run(cmd, **_kwargs):
            out_idx = cmd.index("-o") + 1
            target = Path(cmd[out_idx])
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(b"fake-hot-host")
            return subprocess.CompletedProcess(cmd, 0)

        env = {"VENOM_BIN": str(fake_venom), "BLOOD_STD_STORE": str(self.root), "HOME": str(self.root), "PATH": ""}
        with (
            mock.patch.object(hr, "require_supported_platform"),
            mock.patch.object(hr, "_ensure_macos_signed_without_strip"),
            mock.patch.object(hr.subprocess, "run", side_effect=fake_run) as mocked,
        ):
            r1 = hr.build_host(workspace=self.root, out_bin=out_bin, env=env)
            self.assertFalse(r1["reused"])
            self.assertEqual(mocked.call_count, 1)

            r2 = hr.build_host(workspace=self.root, out_bin=out_bin, env=env)
            self.assertTrue(r2["reused"])
            self.assertEqual(mocked.call_count, 1)

            r3 = hr.build_host(workspace=self.root, out_bin=out_bin, force=True, env=env)
            self.assertFalse(r3["reused"])
            self.assertEqual(mocked.call_count, 2)

    def test_build_patch_prefers_fast_anchor_and_falls_back_to_full_entry(self) -> None:
        fake_venom = self.root / "venom"
        fake_venom.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        fake_venom.chmod(0o755)
        hot_dir = self.root / "session"
        calls: list[list[str]] = []

        def fake_run(cmd, **_kwargs):
            calls.append(list(cmd))
            entry = cmd[2]
            out_path = Path(cmd[cmd.index("-o") + 1])
            if entry == hr.DEFAULT_PATCH_ENTRY:
                return subprocess.CompletedProcess(
                    cmd,
                    1,
                    stdout="",
                    stderr="--patch-def `pe_player_desktop.other_fn` not found in the closed build graph",
                )
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"dylib-bytes")
            return subprocess.CompletedProcess(
                cmd,
                0,
                stdout="ok: hot-patch pe_player_desktop.other_fn (sig=123456, 210ms) -> " + str(out_path) + "\n",
                stderr="",
            )

        env = {"VENOM_BIN": str(fake_venom), "BLOOD_STD_STORE": str(self.root), "HOME": str(self.root), "PATH": ""}
        with (
            mock.patch.object(hr, "require_supported_platform"),
            mock.patch.object(hr.subprocess, "run", side_effect=fake_run),
        ):
            res = hr.build_patch("pe_player_desktop.other_fn", hot_dir=hot_dir, workspace=self.root, env=env, seq_hint=1)
            self.assertTrue(res["ok"])
            self.assertEqual(res["patchEntry"], hr.DEFAULT_ENTRY)
            self.assertEqual(res["sigHash"], "123456")
            self.assertEqual(res["compilerMs"], 210)
            self.assertEqual([c[2] for c in calls], [hr.DEFAULT_PATCH_ENTRY, hr.DEFAULT_ENTRY])

    def test_cli_rollback_and_status_subcommands(self) -> None:
        hot_dir = self.root / "cli-session"
        proc = subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/hot_reload.py"), "rollback", "--dir", str(hot_dir)],
            capture_output=True,
            text=True,
            check=True,
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["ok"])
        self.assertEqual(data["publication"]["action"], "rollback")
        self.assertEqual(data["publication"]["seq"], 1)

        # Status before host writes status.json returns exit 1 cleanly.
        st_missing = subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/hot_reload.py"), "status", "--dir", str(hot_dir)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(st_missing.returncode, 1)

        # Once status.json is written, status returns exit 0 with parsed receipt.
        (hot_dir / hr.STATUS_FILE).write_text(json.dumps({"ok": True, "seq": 1, "generation": 1}), encoding="utf-8")
        st_ok = subprocess.run(
            [sys.executable, "-B", str(ROOT / "scripts/hot_reload.py"), "status", "--dir", str(hot_dir)],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(json.loads(st_ok.stdout)["generation"], 1)


if __name__ == "__main__":
    unittest.main()
