#!/usr/bin/env python3
"""Unit tests for local build-time, cache, Wasm direct-build, parallel C++, and fast test-lane speedups."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import changed_targets
import native_libraries
import native_player
import player_sources
import release_env
import transfer
import wasm_stage


class LibLlvmAndExternalCacheTests(unittest.TestCase):
    def test_discover_libllvm_macos_priority_and_skip_c_stub(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            c_stub = base / "libLLVM-C.dylib"
            v22 = base / "v22" / "libLLVM.dylib"
            v23 = base / "v23" / "libLLVM.dylib"
            c_stub.write_bytes(b"stub")
            v22.parent.mkdir()
            v22.write_bytes(b"v22")
            v23.parent.mkdir()
            v23.write_bytes(b"v23")

            found = release_env.discover_libllvm(
                {}, platform_name="darwin", search_paths=[c_stub, v23, v22]
            )
            self.assertEqual(found, str(v23))

            found2 = release_env.discover_libllvm(
                {}, platform_name="darwin", search_paths=[c_stub, v22]
            )
            self.assertEqual(found2, str(v22))

            # Explicit BLOOD_LIBLLVM always wins.
            explicit = release_env.discover_libllvm(
                {"BLOOD_LIBLLVM": "/custom/libLLVM.dylib"},
                platform_name="darwin",
                search_paths=[v23],
            )
            self.assertEqual(explicit, "/custom/libLLVM.dylib")

    def test_discover_libllvm_windows_env_and_dll(self):
        with tempfile.TemporaryDirectory() as td:
            dll = Path(td) / "LLVM-C.dll"
            dll.write_bytes(b"MZ")
            self.assertEqual(
                release_env.discover_libllvm({}, platform_name="win32", search_paths=[dll]),
                str(dll),
            )
            self.assertEqual(
                release_env.discover_libllvm(
                    {"BLOOD_LLVM_DLL": r"C:\LLVM\bin\LLVM-C.dll"},
                    platform_name="win32",
                    search_paths=[],
                ),
                r"C:\LLVM\bin\LLVM-C.dll",
            )

    def test_external_blood_cache_dir_0700_and_rejects_in_tree_path(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            fake_root = base / "repo"
            fake_home = base / "home"
            fake_root.mkdir()
            fake_home.mkdir()

            in_tree = fake_root / "target/blood-cache"
            cache = release_env.blood_cache_dir(
                {"HOME": str(fake_home), "BLOOD_CACHE_DIR": str(in_tree)},
                root=fake_root,
            )
            self.assertFalse(release_env._is_within(cache, fake_root))
            self.assertTrue(cache.is_dir())
            if os.name != "nt":
                self.assertEqual(stat.S_IMODE(cache.stat().st_mode), 0o700)

            external = base / "my-external-cache"
            honored = release_env.blood_cache_dir(
                {"HOME": str(fake_home), "BLOOD_CACHE_DIR": str(external)},
                root=fake_root,
            )
            self.assertEqual(honored.resolve(), external.resolve())
            if os.name != "nt":
                self.assertEqual(stat.S_IMODE(honored.stat().st_mode), 0o700)

    def test_venom_store_args_per_entry_slots_and_explicit_db_override(self):
        self.assertEqual(release_env.venom_store_args({}, slot="pe"), ["--slot", "pe"])
        self.assertEqual(release_env.venom_store_args({}, slot="player"), ["--slot", "player"])
        self.assertEqual(release_env.venom_store_args({}, slot="authoring"), ["--slot", "authoring"])
        self.assertEqual(release_env.venom_store_args({}, slot="test"), ["--slot", "test"])
        with tempfile.TemporaryDirectory() as td:
            db = Path(td) / "explicit-db"
            self.assertEqual(
                release_env.venom_store_args({"VENOM_DB": str(db)}, slot="pe"),
                ["--db", str(db)],
            )
            self.assertTrue(db.is_dir())

    def test_with_env_exports_libllvm_and_external_0700_cache_and_unsets_empty_db(self):
        if os.name == "nt":
            self.skipTest("POSIX sh test")
        with tempfile.TemporaryDirectory() as td:
            fake_home = Path(td).resolve() / "home"
            fake_home.mkdir()
            env = {
                k: v for k, v in os.environ.items()
                if k not in ("BLOOD_LIBLLVM", "BLOOD_CACHE_DIR", "BLOOD_DB", "BLOOD_CC", "BLOOD_DEV_CC", "_PE_WITH_ENV")
            }
            env["HOME"] = str(fake_home)
            env["XDG_CACHE_HOME"] = str(fake_home / ".cache")
            env["BLOOD_DB"] = ""
            out = subprocess.check_output(
                [
                    str(ROOT / "scripts/with-env"),
                    sys.executable, "-B", "-c",
                    "import json, os; print(json.dumps({"
                    "'libllvm': os.environ.get('BLOOD_LIBLLVM', ''), "
                    "'dev_cc': os.environ.get('BLOOD_DEV_CC', ''), "
                    "'cache': os.environ.get('BLOOD_CACHE_DIR', ''), "
                    "'has_blood_db': 'BLOOD_DB' in os.environ}))",
                ],
                env=env,
                text=True,
            )
            data = json.loads(out)
            self.assertFalse(data["has_blood_db"])
            cache = Path(data["cache"])
            self.assertTrue(cache.is_dir())
            self.assertFalse(release_env._is_within(cache, ROOT))
            self.assertEqual(stat.S_IMODE(cache.stat().st_mode), 0o700)
            if sys.platform == "darwin" and Path("/opt/homebrew/opt/llvm@22/lib/libLLVM.dylib").is_file():
                self.assertTrue(Path(data["libllvm"]).is_file())
                self.assertNotEqual(Path(data["libllvm"]).name, "libLLVM-C.dylib")
                self.assertEqual(data["dev_cc"], "libllvm")

            # Explicit BLOOD_DEV_CC or BLOOD_CC must never be overwritten by with-env or tool_environment.
            if sys.platform == "darwin":
                with mock.patch.object(release_env, "discover_libllvm", return_value="/fake/libLLVM.dylib"):
                    t_default = release_env.tool_environment({"HOME": str(fake_home)})
                    self.assertEqual(t_default.get("BLOOD_DEV_CC"), "libllvm")
                    t_explicit_dev = release_env.tool_environment({"HOME": str(fake_home), "BLOOD_DEV_CC": "clang"})
                    self.assertEqual(t_explicit_dev.get("BLOOD_DEV_CC"), "clang")
                    t_explicit_cc = release_env.tool_environment({"HOME": str(fake_home), "BLOOD_CC": "/usr/bin/clang"})
                    self.assertNotIn("BLOOD_DEV_CC", t_explicit_cc)


class CachePrunerTests(unittest.TestCase):
    KEYS = ("0123456789abcdef" * 2, "fedcba9876543210" * 2)

    @staticmethod
    @contextlib.contextmanager
    def lease(path):
        """Hold `path` as a running compiler does: shared, and on Windows on one byte far behind the end."""
        with path.open("a+b") as file:
            if os.name != "nt":
                import fcntl
                fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
            else:
                import ctypes
                import msvcrt

                class Overlapped(ctypes.Structure):
                    _fields_ = [("internal", ctypes.c_size_t * 2), ("offset", ctypes.c_uint32 * 2), ("event", ctypes.c_void_p)]

                place = Overlapped()
                place.offset[1] = 0x7FFFFFFF
                handle = ctypes.c_void_p(msvcrt.get_osfhandle(file.fileno()))
                assert ctypes.windll.kernel32.LockFileEx(handle, 1, 0, 1, 0, ctypes.byref(place))
            yield

    def store(self, cache, key):
        """The store of one checkout in `cache`, with a file that a build of it reads."""
        folder = cache / "v1/ws" / key / "f1"
        file = folder / "k2-tests/bundle/cohort.bin"
        file.parent.mkdir(parents=True)
        file.write_bytes(b"x" * 8192)
        (folder / ".prune.lock").write_bytes(b"")
        (cache / "v1/locks").mkdir(exist_ok=True)
        (cache / "v1/locks" / (key + ".lock")).write_bytes(b"")
        return file

    @unittest.skipUnless(Path(release_env.resolve_venom()[0]).is_file(), "needs the compiler")
    def test_a_store_that_a_build_uses_loses_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("", "atomic-old"):
                cache = Path(tmp).resolve() / name
                used, free = (self.store(cache, key) for key in self.KEYS)
                if name:
                    past = time.time() - 8 * 86400
                    os.utime(cache, (past, past))
            with self.lease(Path(tmp) / "v1/ws" / self.KEYS[0] / "f1/.prune.lock"), \
                    self.lease(Path(tmp) / "atomic-old/v1/ws" / self.KEYS[0] / "f1/.prune.lock"):
                done = release_env.prune_blood_cache(tmp, max_gb=0)
            left = sorted(p.relative_to(Path(tmp)).as_posix() for p in Path(tmp).rglob("cohort.bin"))
            kept = f"v1/ws/{self.KEYS[0]}/f1/k2-tests/bundle/cohort.bin"
            self.assertEqual(left, ["atomic-old/" + kept, kept])
            self.assertIsNone(done["failed"])
            self.assertEqual(done["busyStores"], 1)

    def test_the_compiler_looks_each_time_the_cache_may_be_over_its_limit(self):
        asked = []

        def compiler(cache, max_gb, dry_run, env):
            asked.append(max_gb)
            return {"freed_bytes": 0, "remaining_bytes": remaining << 30, "skipped_busy_stores": 0}, None

        def look(free, hours=0):
            """Whether a build asks the compiler with `free` GiB left, `hours` after the last time it did."""
            stamp = Path(tmp) / ".pe-prune-stamp"
            if stamp.exists():
                then = time.time() - hours * 3600
                os.utime(stamp, (then, then))
            asked.clear()
            with mock.patch.object(release_env, "_trim_with_compiler", compiler), \
                    mock.patch.object(release_env.shutil, "disk_usage", return_value=mock.Mock(free=free << 30)):
                done = release_env.prune_blood_cache(tmp, auto=True, env={"PE_CACHE_MAX_GB": "40"})
            self.assertEqual(done["skipped"], None if asked else "under_limit")
            return bool(asked)

        with tempfile.TemporaryDirectory() as tmp:
            remaining = 30
            self.assertTrue(look(100))             # Nobody has looked yet.
            self.assertFalse(look(95, hours=5))    # It can hold 35 GiB at most.
            remaining = 34
            self.assertTrue(look(89, hours=5))     # It can hold 41.
            self.assertFalse(look(200, hours=23))
            self.assertTrue(look(200, hours=24))   # What others deleted may hide that it grew.
            remaining = 44
            self.assertTrue(look(190))             # Running builds keep it over its limit.
            self.assertFalse(look(180))
            self.assertTrue(look(180, hours=1))
            # The mark of an earlier version says only when it was made.
            (Path(tmp) / ".pe-prune-stamp").write_text("1798876025\n")
            self.assertTrue(look(180))

    def test_a_cache_that_was_not_trimmed_says_why(self):
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(release_env, "resolve_venom", return_value=(tmp + "/gone", tmp)):
                done = release_env.prune_blood_cache(tmp, max_gb=1)
            self.assertIn("no compiler at", done["failed"])
            self.assertFalse((Path(tmp) / ".pe-prune-stamp").exists())
            with mock.patch.object(release_env, "resolve_venom", return_value=(sys.executable, tmp)):
                done = release_env.prune_blood_cache(tmp, max_gb=1)
            self.assertTrue(done["failed"])

    def test_the_limit_of_the_cache_follows_the_room_on_the_disk(self):
        with tempfile.TemporaryDirectory() as tmp:
            for free, limit in ((0, 12), (10, 17), (30, 27), (500, 40)):
                with mock.patch.object(release_env.shutil, "disk_usage", return_value=mock.Mock(free=free << 30)):
                    self.assertEqual(release_env.cache_max_gb(tmp, {}), limit)
            self.assertEqual(release_env.cache_max_gb(tmp, {"PE_CACHE_MAX_GB": "3"}), 3)
            self.assertEqual(release_env.cache_max_gb(tmp, {"BLOOD_CACHE_MAX_GB": "off"}), 0)
            (Path(tmp) / "a").write_bytes(b"x" * 64)
            kept = release_env.prune_blood_cache(tmp, env={"BLOOD_CACHE_MAX_GB": "0"})
            self.assertEqual((kept["skipped"], kept["freedBytes"]), ("disabled", 0))

    @unittest.skipIf(os.name == "nt", "with-env needs a shell")
    def test_both_rules_for_the_limit_of_the_cache_agree(self):
        with tempfile.TemporaryDirectory() as tmp:
            def said(**more):
                env = {"HOME": tmp, "PATH": os.environ["PATH"], "BLOOD_CACHE_DIR": tmp + "/cache", **more}
                run = subprocess.run([ROOT / "scripts/with-env", "printenv", "BLOOD_CACHE_MAX_GB"],
                                     env=env, capture_output=True, text=True, check=True)
                return int(run.stdout)
            # Something else may write to the disk in between.
            self.assertAlmostEqual(said(), release_env.cache_max_gb(tmp, {}), delta=1)
            self.assertEqual(said(PE_CACHE_MAX_GB="7"), 7)
            self.assertEqual(said(BLOOD_CACHE_MAX_GB="9", PE_CACHE_MAX_GB="7"), 9)

    def test_caches_of_threaded_players_go_a_week_after_their_last_use(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("atomic-old", "atomic-new", "objs"):
                (Path(tmp) / name / "objs").mkdir(parents=True)
            past = time.time() - 8 * 86400
            for folder in ("atomic-old/objs", "atomic-old", "objs/objs", "objs"):
                os.utime(Path(tmp) / folder, (past, past))
            asked = []

            def compiler(cache, max_gb, dry_run, env):
                asked.append((Path(cache).name, max_gb, dry_run))
                return {"freed_bytes": 64, "remaining_bytes": 0}, None

            for dry_run in (True, False):
                asked.clear()
                with mock.patch.object(release_env, "_trim_with_compiler", compiler):
                    done = release_env.prune_blood_cache(tmp, max_gb=1, dry_run=dry_run)
                self.assertEqual(asked, [("atomic-old", 0, dry_run), (Path(tmp).name, 1, dry_run)])
                self.assertEqual(done["freedBytes"], 128)


class WasmSpeedupTests(unittest.TestCase):
    def _make_minimal_repo(self, base):
        (base / "workspace.blood").write_text('Workspace { members: ["pkg/*", "packages/*", "targets/*"] }\n')
        for rel, text in (
            ("pkg/math/package.blood", 'Package { name: "math", deps: [] }\n'),
            ("pkg/math/src/lib.blood", "namespace math\n"),
            ("targets/player-web/package.blood", 'Package { name: "player-web", deps: [Dep { name: "math", caps: [] }] }\n'),
            ("targets/player-web/src/lib.blood", "namespace pw // v1\n"),
            ("targets/player-recorder/package.blood", 'Package { name: "player-recorder", deps: [Dep { name: "player-web", caps: [] }] }\n'),
            ("targets/player-recorder/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
            ("scripts/wasm_profile.py", ""),
            ("scripts/release_env.py", ""),
            ("scripts/wasm_threads.ll", ""),
            ("scripts/wasm_threads.py", ""),
            ("scripts/venom.pin", "name=venom-v16\n"),
            ("web/player.mjs", "export const player = 1\n"),
            ("web/video.mjs", "export const video = 1\n"),
        ):
            p = base / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text, encoding="utf-8")

    def test_wasm_env_strips_blood_cpu_and_uses_external_cache(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            fake_home = base / "home"
            fake_home.mkdir()
            with mock.patch.dict(
                os.environ,
                {"BLOOD_CPU": "native", "HOME": str(fake_home), "BLOOD_CACHE_DIR": str(base / "repo/target/db")},
                clear=False,
            ):
                env_wasm = wasm_stage._child_env(["venom", "build", "player-web", "--target", "wasm32-unknown-unknown"], base / "repo")
                self.assertNotIn("BLOOD_CPU", env_wasm)
                self.assertFalse(release_env._is_within(env_wasm["BLOOD_CACHE_DIR"], base / "repo"))

                env_transfer = transfer._wasm_env(base / "repo")
                self.assertNotIn("BLOOD_CPU", env_transfer)
                self.assertFalse(release_env._is_within(env_transfer["BLOOD_CACHE_DIR"], base / "repo"))

    def test_configure_threads_forces_clang_over_libllvm_selectors(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            self._make_minimal_repo(base)
            stage = base / "stage"
            stage.mkdir()
            db = base / "ext-db"
            db.mkdir()
            saved = {
                k: os.environ.get(k)
                for k in (
                    "BLOOD_CC", "BLOOD_WASM_LD", "PE_THREAD_CC", "PE_THREAD_LD",
                    "BLOOD_CACHE_DIR", "BLOOD_DEV_CC", "BLOOD_RELEASE_CC", "BLOOD_TEST_CC",
                )
            }
            try:
                os.environ["BLOOD_CC"] = "/usr/bin/clang"
                os.environ["BLOOD_WASM_LD"] = "/usr/bin/wasm-ld"
                # Explicit =libllvm wins over BLOOD_CC in Venom's cc_digest.blood; configure_threads MUST override!
                os.environ["BLOOD_DEV_CC"] = "libllvm"
                os.environ["BLOOD_RELEASE_CC"] = "libllvm"
                os.environ["BLOOD_TEST_CC"] = "libllvm"
                if os.name == "nt":
                    with mock.patch("windows_build.adapter", lambda folder, name, _cc: folder / (name + ".exe")):
                        wasm_stage.configure_threads(base, stage, db)
                else:
                    wasm_stage.configure_threads(base, stage, db)
                self.assertEqual(os.environ.get("BLOOD_DEV_CC"), "clang")
                self.assertEqual(os.environ.get("BLOOD_RELEASE_CC"), "clang")
                self.assertEqual(os.environ.get("BLOOD_TEST_CC"), "clang")
                self.assertTrue(Path(os.environ["BLOOD_CC"]).is_relative_to(stage))

                child_env = wasm_stage._child_env(
                    ["venom", "build", "player-web", "--target", "wasm32-unknown-unknown", "--dev"],
                    base,
                )
                self.assertEqual(child_env.get("BLOOD_DEV_CC"), "clang")
                self.assertEqual(child_env.get("BLOOD_RELEASE_CC"), "clang")
                self.assertEqual(child_env.get("BLOOD_TEST_CC"), "clang")
                self.assertEqual(child_env.get("BLOOD_CC"), os.environ["BLOOD_CC"])
            finally:
                for k, v in saved.items():
                    if v is None:
                        os.environ.pop(k, None)
                    else:
                        os.environ[k] = v

    def test_direct_mode_preserves_raw_wasm_uses_per_entry_slots_and_caches_recorder(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            self._make_minimal_repo(base)
            out = base / "target/client"
            db = base / "external-locks"
            fake_venom = base / "venom"
            fake_venom.write_text("#!/bin/sh\n")

            calls = []

            def fake_run(cmd, cwd):
                calls.append((list(cmd), Path(cwd).resolve()))
                if wasm_stage.RECORDER_ENTRY in cmd:
                    out_p = Path(cmd[cmd.index("-o") + 1])
                    out_p.write_bytes(b"recorder-bin-" + str(len(calls)).encode())
                elif "player-web" in cmd:
                    out_p = Path(cmd[cmd.index("-o") + 1])
                    out_p.write_bytes(b"\x00asm\x01\x00\x00\x00" + player_sources.empty(player_sources.WEB_PLAYER))

            def fake_transfer(root, compiler, dest):
                dest.write_bytes(b"\x00asm\x01\x00\x00\x00")

            with mock.patch.object(wasm_stage, "run", side_effect=fake_run), \
                    mock.patch.object(transfer, "build", side_effect=fake_transfer), \
                    mock.patch.dict(os.environ, {"PE_WASM_PARALLEL": "0", "PE_LINK_GAME": ""}):
                with wasm_stage.build(base, db, out, False, [str(fake_venom), "build", "player-web"], direct=True, slot="wasm") as f:
                    wasm_bytes = f.read()
                self.assertEqual(player_sources.found(wasm_bytes, player_sources.WEB_PLAYER), player_sources.digest(base, player_sources.WEB_PLAYER))

                # Direct mode ran in cwd=base, used --slot wasm and --slot recorder, and kept .raw.wasm outside target/client!
                rec_calls = [c for c in calls if wasm_stage.RECORDER_ENTRY in c[0]]
                web_calls = [c for c in calls if "player-web" in c[0]]
                self.assertEqual(len(rec_calls), 1)
                self.assertEqual(len(web_calls), 1)
                self.assertEqual(rec_calls[0][1], base)
                self.assertEqual(web_calls[0][1], base)
                self.assertIn("--slot", rec_calls[0][0])
                self.assertEqual(rec_calls[0][0][rec_calls[0][0].index("--slot") + 1], "recorder")
                self.assertIn("--slot", web_calls[0][0])
                self.assertEqual(web_calls[0][0][web_calls[0][0].index("--slot") + 1], "wasm")
                raw_wasm = base / "target/wasm-raw/client/player_bg.raw.wasm"
                self.assertTrue(raw_wasm.is_file())
                # Raw wasm stays UN-MARKED so Venom's build_product_hit matches on 0-edit rebuilds!
                self.assertIn(player_sources.empty(player_sources.WEB_PLAYER), raw_wasm.read_bytes())
                self.assertFalse((out / "player_bg.raw.wasm").exists())

                # Second build with identical sources hits recorder cache (0 new recorder builds)!
                with wasm_stage.build(base, db, out, False, [str(fake_venom), "build", "player-web"], direct=True, slot="wasm"):
                    pass
                rec_calls_2 = [c for c in calls if wasm_stage.RECORDER_ENTRY in c[0]]
                self.assertEqual(len(rec_calls_2), 1)

                # Editing recorder source invalidates recorder cache and triggers 1 rebuild.
                (base / "targets/player-recorder/src/main.blood").write_text("pub fn main() -> u8 { 1u8 }\n")
                with wasm_stage.build(base, db, out, False, [str(fake_venom), "build", "player-web"], direct=True, slot="wasm"):
                    pass
                rec_calls_3 = [c for c in calls if wasm_stage.RECORDER_ENTRY in c[0]]
                self.assertEqual(len(rec_calls_3), 2)

    def test_linked_wasm_runs_parallel_with_jobserver_and_appends_game_pkg_opt(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            self._make_minimal_repo(base)
            for rel, text in (
                ("packages/pe-linked/package.blood", 'Package { name: "pe-linked", caps: [], deps: [] }\n'),
                ("packages/pe-linked/src/source.blood", "namespace pe_linked\n"),
                ("targets/player-web/package.blood",
                 'Package { name: "player-web", deps: [Dep { name: "math", caps: [] }, Dep { name: "pe-linked", caps: [] }] }\n'),
                ("game/game.json", json.dumps({"schema": 1, "id": "par-game", "rules": "game"})),
                ("game/link.json", json.dumps({
                    "game": "par-game", "rules": "game", "package": "my-game",
                    "namespace": "my_game", "packages": {"my-game": "my-game"},
                })),
                ("game/my-game/package.blood", 'Package { name: "my-game", caps: [], deps: [] }\n'),
                ("game/my-game/src/lib.blood", "namespace my_game\npub struct State { pub n: i64 }\npub fn step(mut s: State, mut _f: pe.Frame) { s.n += 1i64 }\n"),
            ):
                p = base / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(text, encoding="utf-8")

            import link_game
            link = link_game.Link(base / "game/link.json")
            out = base / "target/games/par-game/client"
            db = base / "external-locks"
            fake_venom = base / "venom"
            fake_venom.write_text("#!/bin/sh\n")

            active = 0
            peak = 0
            lock = threading.Lock()
            seen_web_cmds = []
            seen_jobserver = []

            def fake_run(cmd, cwd):
                nonlocal active, peak
                if wasm_stage.RECORDER_ENTRY in cmd or "player-web" in cmd:
                    with lock:
                        active += 1
                        peak = max(peak, active)
                        seen_jobserver.append(os.environ.get("BLOOD_JOBSERVER"))
                    time.sleep(0.05)
                    try:
                        out_p = Path(cmd[cmd.index("-o") + 1])
                        if wasm_stage.RECORDER_ENTRY in cmd:
                            out_p.write_bytes(b"recorder-bin")
                        else:
                            seen_web_cmds.append(list(cmd))
                            out_p.write_bytes(
                                b"\x00asm\x01\x00\x00\x00"
                                + player_sources.empty(player_sources.WEB_PLAYER)
                                + link.script().strip().encode("utf-8")
                            )
                    finally:
                        with lock:
                            active -= 1

            def fake_transfer(root, compiler, dest):
                nonlocal active, peak
                with lock:
                    active += 1
                    peak = max(peak, active)
                    seen_jobserver.append(os.environ.get("BLOOD_JOBSERVER"))
                time.sleep(0.05)
                try:
                    dest.write_bytes(b"\x00asm\x01\x00\x00\x00")
                finally:
                    with lock:
                        active -= 1

            compiler_cmd = [
                str(fake_venom), "build", "player-web", "--emit", "cdylib",
                "--target", "wasm32-unknown-unknown", "--opt", "z",
                "--pkg-opt", "world=3,render=3", "--lto", "thin",
            ]
            with mock.patch.object(wasm_stage, "run", side_effect=fake_run), \
                    mock.patch.object(transfer, "build", side_effect=fake_transfer), \
                    mock.patch.dict(os.environ, {
                        "PE_LINK_GAME": str(base / "game/link.json"),
                        "PE_WASM_PARALLEL": "1",
                        "PE_RECORDER_NO_CACHE": "1",
                    }, clear=False):
                os.environ.pop("BLOOD_JOBSERVER", None)
                with wasm_stage.build(base, db, out, False, compiler_cmd, direct=False):
                    pass

            self.assertGreaterEqual(peak, 2)
            self.assertEqual(len(seen_web_cmds), 1)
            pkg_opt_val = seen_web_cmds[0][seen_web_cmds[0].index("--pkg-opt") + 1]
            self.assertEqual(pkg_opt_val, "world=3,render=3,my-game=3")
            if os.name != "nt":
                self.assertTrue(all(v == "1" for v in seen_jobserver))

    def test_wasm_opt_optional_graceful_skip_and_flags(self):
        with tempfile.TemporaryDirectory() as td:
            wasm = Path(td) / "player_bg.wasm"
            wasm.write_bytes(b"\x00asm\x01\x00\x00\x00")
            with mock.patch.dict(os.environ, {"PE_WASM_OPT": "1"}), \
                    mock.patch.object(wasm_stage.shutil, "which", return_value=None):
                self.assertFalse(wasm_stage._maybe_wasm_opt(wasm))

            seen = []

            def fake_run(cmd, cwd):
                seen.append(list(cmd))
                Path(cmd[cmd.index("-o") + 1]).write_bytes(b"\x00asm\x01\x00\x00\x00opt")

            with mock.patch.dict(os.environ, {"PE_WASM_OPT": "1"}), \
                    mock.patch.object(wasm_stage.shutil, "which", return_value="/usr/local/bin/wasm-opt"), \
                    mock.patch.object(wasm_stage, "run", side_effect=fake_run):
                self.assertTrue(wasm_stage._maybe_wasm_opt(wasm, threaded=True))
            self.assertEqual(len(seen), 1)
            for flag in ("-Oz", "--strip-debug", "--strip-producers", "--enable-simd", "--enable-threads"):
                self.assertIn(flag, seen[0])
            self.assertEqual(wasm.read_bytes(), b"\x00asm\x01\x00\x00\x00opt")

    def test_wasm_profile_leaf_handles_dev_explicit_return_opcode(self):
        import wasm_profile
        marker = b"\x42" + wasm_profile.leb(wasm_profile.TAG, signed=True)
        # Func 0: dummy clock source returning i64 0
        f0 = b"\x00\x42\x00\x0b"
        # Func 1: leaf clock (calls func 0, XOR marker, explicit return 0x0f, end 0x0b — emitted by --dev)
        f1 = b"\x00\x10" + wasm_profile.leb(0) + marker + b"\x85\x0f\x0b"
        # Func 2: caller (calls func 1, XOR marker, explicit return 0x0f, end 0x0b)
        f2 = b"\x00\x10" + wasm_profile.leb(1) + marker + b"\x85\x0f\x0b"
        code = wasm_profile.leb(3) + wasm_profile.block(f0) + wasm_profile.block(f1) + wasm_profile.block(f2)
        idx, _, _ = wasm_profile.leaf(code)
        self.assertEqual(idx, 1)


class ParallelCppAndNativePlayerTests(unittest.TestCase):
    def test_meshoptimizer_compiles_in_parallel_preserving_object_order(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            src = root / "ffi/codecs/vendor/meshoptimizer/src"
            src.mkdir(parents=True)
            for name in ("a.cpp", "b.cpp", "c.cpp", "d.cpp"):
                (src / name).write_text(f"int {name[0]} = 0;\n")

            ar_cmds = []
            active = 0
            peak = 0
            lock = threading.Lock()

            def fake_run(cmd, cwd=None, check=False, stdout=None):
                nonlocal active, peak
                if cmd[0] == "fake-cxx":
                    with lock:
                        active += 1
                        peak = max(peak, active)
                    time.sleep(0.03)
                    out = Path(cmd[cmd.index("-o") + 1])
                    out.write_bytes(b"obj")
                    with lock:
                        active -= 1
                elif cmd[0] == "fake-ar":
                    ar_cmds.append(list(cmd))
                    Path(cmd[2]).write_bytes(b"LIBMESH")
                else:
                    raise AssertionError(cmd)

            with mock.patch.object(native_libraries, "ROOT", root), \
                    mock.patch.object(native_libraries, "here", return_value="macos-arm64"), \
                    mock.patch.object(native_libraries, "compiler", return_value=("fake-cxx", "fake-ar")), \
                    mock.patch.object(native_libraries.subprocess, "run", side_effect=fake_run):
                self.assertTrue(native_libraries.meshoptimizer("macos-arm64", check=False))

            self.assertGreaterEqual(peak, 2)
            self.assertEqual(len(ar_cmds), 1)
            obj_names = [Path(p).name for p in ar_cmds[0][3:]]
            self.assertEqual(obj_names, ["a.o", "b.o", "c.o", "d.o"])

    def test_native_player_per_entry_slots_raw_output_and_publish_lock_cleanup(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            for rel, text in (
                ("workspace.blood", 'Workspace { members: ["targets/*"] }\n'),
                ("targets/player-desktop/package.blood", 'Package { name: "player-desktop", deps: [] }\n'),
                ("targets/player-desktop/src/main.blood", "pub fn run() {}\n"),
                ("targets/player-desktop-bin/package.blood", 'Package { name: "player-desktop-bin", deps: [Dep { name: "player-desktop" }] }\n'),
                ("targets/player-desktop-bin/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
                ("targets/author-worker/package.blood", 'Package { name: "author-worker", deps: [Dep { name: "player-desktop" }] }\n'),
                ("targets/author-worker/src/main.blood", "pub fn main() -> u8 { 0u8 }\n"),
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(text, encoding="utf-8")

            env = {
                "VENOM_BIN": sys.executable,
                "BLOOD_STD_STORE": str(root),
                "BLOOD_CACHE_DIR": str(root.parent / "ext-cache"),
            }
            seen = []

            def fake_run(cmd, cwd=None, check=False, stdout=None, env=None):
                seen.append(list(cmd))
                out_p = Path(cmd[cmd.index("-o") + 1])
                out_p.write_bytes(b"raw-bin " + player_sources.empty())
                # Simulate Venom leaving a .publish.lock sidecar beside `-o`.
                out_p.with_name(out_p.name + ".publish.lock").write_bytes(b"")

            out_player = root / "target/native/psychoengine-player"
            out_player.parent.mkdir(parents=True, exist_ok=True)
            out_auth = root / "target/native/authoring/psychoengine-player"
            out_auth.parent.mkdir(parents=True, exist_ok=True)

            with mock.patch.dict(
                os.environ,
                {"PE_LINK_GAME": "", "PE_NATIVE_SYMBOLS": "0", "VENOM_DB": "", "PE_RELEASE_BUILD": "", "PE_NATIVE_OPT": "", "PE_BUILD_OPT": ""},
                clear=False,
            ), \
                    mock.patch.object(native_player, "ROOT", root), \
                    mock.patch.object(native_player.release_env, "tool_environment", return_value=env), \
                    mock.patch.object(native_player.sys, "platform", "linux"), \
                    mock.patch.object(native_player.subprocess, "run", side_effect=fake_run):
                native_player.native(out_player, entry=native_player.ENTRY, dev=True)
                native_player.native(out_auth, entry=native_player.AUTHORING_ENTRY)

            self.assertEqual(len(seen), 2)
            # Player used --slot player, --dev, --lto off; local authoring used --slot authoring, tiered --opt 1 --pkg-opt ..., --lto off
            self.assertEqual(seen[0][seen[0].index("--slot") + 1], "player")
            self.assertIn("--dev", seen[0])
            self.assertNotIn("--release", seen[0])
            self.assertEqual(seen[0][seen[0].index("--lto") + 1], "off")
            self.assertEqual(seen[1][seen[1].index("--slot") + 1], "authoring")
            self.assertEqual(seen[1][seen[1].index("--opt") + 1], "1")
            self.assertEqual(seen[1][seen[1].index("--pkg-opt") + 1], native_player.LOCAL_HOT_PKGS)
            self.assertNotIn("--release", seen[1])

            # Shipping release env (PE_RELEASE_BUILD=1), --release, PE_NATIVE_OPT=3, or --lto thin uses full --release (-O3).
            self.assertEqual(native_player._effective_opt(dev=True, lto="off", env={"PE_RELEASE_BUILD": "1"})[0], ["--dev"])
            self.assertEqual(native_player._effective_opt(dev=False, lto="off", env={"PE_RELEASE_BUILD": "1"})[0], ["--release"])
            self.assertEqual(native_player._effective_opt(dev=False, lto="off", env={}, release=True)[0], ["--release"])
            self.assertEqual(native_player._effective_opt(dev=False, lto="off", env={"PE_NATIVE_OPT": "3"})[0], ["--release"])
            self.assertEqual(native_player._effective_opt(dev=False, lto="off", env={"PE_BUILD_OPT": "2"})[0], ["--opt", "2"])
            self.assertEqual(native_player._effective_opt(dev=False, lto="thin", env={})[0], ["--release"])
            self.assertEqual(
                native_player._effective_opt(dev=False, lto="off", env={})[0],
                ["--opt", "1", "--pkg-opt", native_player.LOCAL_HOT_PKGS],
            )
            fake_link = mock.Mock(package="hero-game")
            self.assertEqual(
                native_player._effective_opt(dev=False, lto="off", env={}, link=fake_link)[0],
                ["--opt", "1", "--pkg-opt", native_player.LOCAL_HOT_PKGS + ",hero-game=3"],
            )

            # Raw `.raw` outputs stay preserved and UN-MARKED; final outputs are marked; publish locks removed!
            raw_player = out_player.with_name("psychoengine-player.raw")
            self.assertTrue(raw_player.is_file())
            self.assertIn(player_sources.empty(), raw_player.read_bytes())
            self.assertFalse(raw_player.with_name(raw_player.name + ".publish.lock").exists())
            self.assertEqual(player_sources.read(out_player), player_sources.digest(root))
            self.assertEqual(player_sources.read(out_auth), player_sources.digest(root))

    def test_end_to_end_tests_run_side_by_side(self):
        spec = importlib.util.spec_from_file_location("run_tests", ROOT / "scripts/run-tests.py")
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        kinds = ["graphics", "processor", None]
        items = [(f"t{i:02}", {"tier": "e2e", **({"heavy": kinds[i % 3]} if i % 3 < 2 else {})}, [kinds[i % 3]])
                 for i in range(18)]
        lock, now, most, started, passed = threading.Lock(), {}, {}, [], []

        def start(name, cmd, seconds, company):
            self.assertTrue(company)
            with lock:
                started.append(name)
                now[cmd[0]] = now.get(cmd[0], 0) + 1
                most[cmd[0]] = max(most.get(cmd[0], 0), now[cmd[0]])
            time.sleep(0.01)
            with lock:
                now[cmd[0]] -= 1
            return int(name == "t04"), "why", "", 0.01

        with contextlib.redirect_stdout(io.StringIO()) as out:
            again = runner.side_by_side(items, 4, start, lambda name, *_: passed.append(name))
        self.assertEqual(sorted(started), [item[0] for item in items], "each test starts once")
        self.assertEqual((most["graphics"], most["processor"]), (1, 1), "two tests shared what each needs whole")
        self.assertEqual([item[0] for item in again], ["t04"])
        self.assertEqual(len(passed), len(items) - 1)
        self.assertIn("  | why", out.getvalue())

    def test_run_tests_dry_run_dev_vm_and_slot(self):
        env = {k: v for k, v in os.environ.items() if k != "VENOM_DB"}
        out_default = subprocess.check_output(
            [sys.executable, "-B", str(ROOT / "scripts/run-tests.py"), "--tier", "venom", "--dry-run"],
            env=env,
            text=True,
        )
        self.assertIn(" test --release --slot test ", out_default)
        out_patient = subprocess.check_output(
            [sys.executable, "-B", str(ROOT / "scripts/run-tests.py"), "--tier", "venom", "--timeout", "900", "--dry-run"],
            env=env,
            text=True,
        )
        self.assertIn(" --timeout=900 ", out_patient)

        out_dev_vm = subprocess.check_output(
            [sys.executable, "-B", str(ROOT / "scripts/run-tests.py"), "--tier", "venom", "--dev", "--vm", "--dry-run"],
            env=env,
            text=True,
        )
        self.assertIn("BLOOD_TEST_VM=1 ", out_dev_vm)
        self.assertIn(" test --dev --slot test ", out_dev_vm)

        out_engine = subprocess.check_output(
            [sys.executable, "-B", str(ROOT / "scripts/run-tests.py"), "--tier", "venom", "--dev", "--engine", "vm", "--dry-run"],
            env=env,
            text=True,
        )
        self.assertIn("--engine vm", out_engine)

    def test_cross_build_uses_external_slot_by_default_and_honors_venom_db(self):
        import cross_build
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            fake_venom = root / "venom"
            fake_venom.write_text("#!/bin/sh\n")
            fake_store = root / "std-store"
            fake_store.mkdir()
            env_default = {
                "VENOM_BIN": str(fake_venom),
                "BLOOD_STD_STORE": str(fake_store),
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            }
            with mock.patch.object(cross_build.release_env, "tool_environment", return_value=env_default), \
                    mock.patch.object(cross_build, "host_target", return_value="macos-arm64"), \
                    mock.patch.object(cross_build, "read", return_value="blood 0.0.28"):
                p = cross_build.plan(cross_build.parse(["--target", "macos-arm64", "--output", str(root / "pe")]))
                self.assertIn("--slot", p["command"])
                self.assertEqual(p["command"][p["command"].index("--slot") + 1], "cross-engine-macos-arm64")
                self.assertNotIn("--db", p["command"])

                chk = cross_build.plan(cross_build.parse(["--target", "macos-arm64", "--output", str(root / "pe"), "--check"]))
                self.assertEqual(chk["command"][chk["command"].index("--slot") + 1], "test")
                self.assertNotIn("--db", chk["command"])

            explicit_db = root / "custom-db"
            env_explicit = dict(env_default, VENOM_DB=str(explicit_db))
            with mock.patch.object(cross_build.release_env, "tool_environment", return_value=env_explicit), \
                    mock.patch.object(cross_build, "host_target", return_value="macos-arm64"), \
                    mock.patch.object(cross_build, "read", return_value="blood 0.0.28"):
                p2 = cross_build.plan(cross_build.parse(["--target", "macos-arm64", "--output", str(root / "pe")]))
                self.assertEqual(p2["command"][p2["command"].index("--db") + 1], str(explicit_db))
                self.assertNotIn("--slot", p2["command"])

    def test_answers_for_the_shell_have_no_windows_line_ends(self):
        with tempfile.TemporaryDirectory() as folder:
            said = lambda script, *args: subprocess.run([sys.executable, "-B", str(ROOT / "scripts" / script), *args], capture_output=True, check=True).stdout
            answer = said("changed_targets.py", "--base", "HEAD", "--for-shell", folder)
            plan = Path(folder) / "plan.json"
            names = [line.split(b"=")[0].decode() for line in answer.splitlines()]
            self.assertNotIn(b"\r", answer + plan.read_bytes())
            for name in ("resolved_base", "changed_count", "target_count", "lint_count", "unit_count", "check_pin", "check_particle_shaders", "check_play"):
                self.assertIn(name, names)

            asked = {"base": "a b", "changedFiles": ["x"], "testTargets": ["p", "q"], "lintFiles": [], "unitTests": ["t.py"], "checkPin": True}
            with contextlib.redirect_stdout(io.StringIO()) as out:
                changed_targets.write_for_shell(asked, Path(folder))
            self.assertEqual(out.getvalue(), "resolved_base='a b'\nchanged_count=1\ntarget_count=2\nlint_count=0\nunit_count=1\ncheck_pin=1\n")
            self.assertEqual((Path(folder) / "target.txt").read_bytes(), b"p\nq\n")
            self.assertEqual(json.loads(plan.read_bytes()), asked)
            self.assertEqual(said("player_sources.py", "compare", str(plan)), b"none\n")

    def test_changed_targets_mapping_and_check_sh_tag_wiring(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            # Minimal repo layout covering packages, plugins, shaders, ffi, and unit tests.
            for rel in (
                "packages/pe-script/package.blood",
                "packages/pe-script/src/compile.blood",
                "packages/pe-script/src/play_files.blood",
                "packages/render/package.blood",
                "packages/render/src/shader_files.blood",
                "packages/render/src/particle_shader_files.blood",
                "packages/render/shaders/main.wgsl",
                "packages/world/package.blood",
                "packages/world/src/game_material_stdlib.blood",
                "packages/world/shaders/stdlib.wgsl",
                "packages/engine/package.blood",
                "packages/engine/src/new_project_files.blood",
                "plugins/vfx/package.blood",
                "plugins/vfx/src/wgsl_particles.blood",
                "plugins/vfx/src/wgsl_veil.blood",
                "plugins/vfx/shaders/particles.wgsl",
                "plugins/vegetation/package.blood",
                "plugins/vegetation/src/pressure_shaders.blood",
                "plugins/vegetation/shaders/pressure/fields.wgsl",
                "ffi/wgpu/package.blood",
                "ffi/wgpu/raw.blood",
                "ffi/wgpu/commands.blood",
                "ffi/wgpu/wgpu_tests.blood",
                "ffi/wgpu/shim.cpp",
                "tests/unit/build_perf.py",
                "scripts/venom.pin",
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("", encoding="utf-8")
            for stem in ("particles", "veil"):
                (root / f"plugins/vfx/src/wgsl_{stem}.blood").write_text(
                    f"/// Embedded WGSL source for `plugins/vfx/shaders/{stem}.wgsl`.\n", encoding="utf-8")

            plan = changed_targets.plan_changed_targets(
                root,
                [
                    "packages/pe-script/src/compile.blood",
                    "packages/pe-script/package.blood",
                    "packages/pe-script/src/deleted_file.blood",
                    "packages/render/shaders/main.wgsl",
                    "packages/world/shaders/stdlib.wgsl",
                    "plugins/vfx/shaders/particles.wgsl",
                    "plugins/vegetation/shaders/pressure/fields.wgsl",
                    "ffi/wgpu/shim.cpp",
                    "examples/programs/demo/game.json",
                    "packages/pe-play/src/api.blood",
                    "scripts/venom.pin",
                    "tests/unit/build_perf.py",
                ],
                base_ref="origin/main",
            )
            # Never pass package.blood or deleted .blood directly to venom test/lint.
            self.assertNotIn("packages/pe-script/package.blood", plan["testTargets"])
            self.assertNotIn("packages/pe-script/src/deleted_file.blood", plan["testTargets"])
            self.assertIn("packages/pe-script", plan["testTargets"])
            self.assertIn("packages/pe-script/src/compile.blood", plan["testTargets"])
            self.assertEqual(plan["lintFiles"], ["packages/pe-script/src/compile.blood"])
            # Shaders map to their generated .blood embeds (falling back to shader_files.blood when unsplit).
            self.assertIn("packages/render/src/shader_files.blood", plan["testTargets"])
            self.assertIn("packages/world/src/game_material_stdlib.blood", plan["testTargets"])
            self.assertIn("packages/render/src/particle_shader_files.blood", plan["testTargets"])
            self.assertIn("plugins/vfx/src/wgsl_particles.blood", plan["testTargets"])
            self.assertNotIn("plugins/vfx/src/wgsl_veil.blood", plan["testTargets"])
            self.assertIn("plugins/vegetation/src/pressure_shaders.blood", plan["testTargets"])
            # When split per-shader files exist in pe-render-shaders, map directly to those leaf files.
            for rel in (
                "packages/pe-render-shaders/package.blood",
                "packages/pe-render-shaders/src/wgsl_main.blood",
                "packages/pe-render-shaders/src/wgsl_main_part_0.blood",
                "packages/pe-render-shaders/src/particle_particles.blood",
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("", encoding="utf-8")
            split_plan = changed_targets.plan_changed_targets(
                root,
                ["packages/render/shaders/main.wgsl", "plugins/vfx/shaders/particles.wgsl"],
                base_ref="origin/main",
            )
            self.assertIn("packages/pe-render-shaders/src/wgsl_main.blood", split_plan["testTargets"])
            self.assertIn("packages/pe-render-shaders/src/wgsl_main_part_0.blood", split_plan["testTargets"])
            self.assertIn("packages/pe-render-shaders/src/particle_particles.blood", split_plan["testTargets"])
            self.assertNotIn("packages/render/src/shader_files.blood", split_plan["testTargets"])
            # The name of a file in a folder says which texts embed it. A text that was edited by hand is checked too.
            for rel, text in (
                ("plugins/fluids/package.blood", ""),
                ("plugins/fluids/shaders/detail/gasForce.wgsl", ""),
                ("plugins/fluids/src/wgsl_d_gas_force.blood", "/// Embedded WGSL source for `plugins/fluids/shaders/detail/gasForce.wgsl`.\n"),
                ("plugins/fluids/src/wgsl_d_gas_advect.blood", "/// Embedded WGSL source for `plugins/fluids/shaders/detail/gasAdvect.wgsl`.\n"),
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(text, encoding="utf-8")
            fluids_plan = changed_targets.plan_changed_targets(root, ["plugins/fluids/shaders/detail/gasForce.wgsl"])
            self.assertEqual(fluids_plan["testTargets"], ["plugins/fluids/src/wgsl_d_gas_force.blood"])
            for rel, check in (
                ("plugins/fluids/src/wgsl_d_gas_force.blood", "checkShaders"),
                ("packages/render/src/cloud_text_part_0.blood", "checkShaders"),
                ("packages/pe-render-shaders/src/particle_particles.blood", "checkParticleShaders"),
                ("targets/pe/src/recipe_files_book.blood", "checkRecipes"),
                ("packages/pe-script/src/play_files_rows.blood", "checkPlay"),
            ):
                self.assertTrue(changed_targets.plan_changed_targets(root, [rel])[check], rel)
            # Native FFI C++ maps to ffi/wgpu package + non-test .blood entry points.
            self.assertIn("ffi/wgpu", plan["testTargets"])
            self.assertIn("ffi/wgpu/raw.blood", plan["testTargets"])
            self.assertIn("ffi/wgpu/commands.blood", plan["testTargets"])
            self.assertNotIn("ffi/wgpu/wgpu_tests.blood", plan["testTargets"])
            # Embedded project/play sources and unit tests are flagged.
            self.assertIn("packages/engine/src/new_project_files.blood", plan["testTargets"])
            self.assertIn("packages/pe-script/src/play_files.blood", plan["testTargets"])
            self.assertEqual(plan["unitTests"], ["tests/unit/build_perf.py"])
            self.assertTrue(plan["checkPin"])
            self.assertTrue(plan["toolchainChanged"])
            self.assertTrue(plan["checkShaders"])
            self.assertTrue(plan["checkParticleShaders"])
            self.assertTrue(plan["checkProjects"])
            self.assertTrue(plan["checkPlay"])

        # Verify check.sh --changed --dry-run, fast dev link-verification, load --stage-only, and tag wiring stay intact.
        check_src = (ROOT / "scripts/check.sh").read_text(encoding="utf-8")
        self.assertIn("--skip-tag soak --skip-tag gpu-bench", check_src)
        self.assertIn("--tag soak", check_src)
        self.assertIn("--tag gpu-bench", check_src)
        self.assertIn("PE_INCLUDE_SOAKS", check_src)
        self.assertIn('verify_opt_flags="--dev --lto off --fp-strict"', check_src)
        self.assertIn("engine.dev.raw", check_src)
        self.assertIn("load --stage-only .", check_src)
        # The store of an older compiler is moved on by a check that names no folder, and by nothing else.
        self.assertRegex(check_src, r"store is pinned to another[^}]*?check --all-errors\n")
        self.assertIn("--read-only-store", check_src)
        build_src = (ROOT / "scripts/build.sh").read_text(encoding="utf-8")
        self.assertIn("--opt 1 --pkg-opt world=3,art=3,pe-math=3 --fp-strict --lto off", build_src)
        self.assertIn("--release)", build_src)
        wasm_src = (ROOT / "scripts/wasm.sh").read_text(encoding="utf-8")
        # A release build for WebAssembly needs LTO, so there is no option to leave it out
        self.assertEqual(wasm_src.count("--lto thin"), 2)
        self.assertNotIn("no-lto", wasm_src)
        if os.name != "nt":
            out = subprocess.check_output(
                ["sh", str(ROOT / "scripts/check.sh"), "--changed", "--dry-run", "HEAD"],
                cwd=ROOT,
                text=True,
            )
            self.assertIn("==> [changed]", out)
            help_out = subprocess.check_output(
                ["sh", str(ROOT / "scripts/check.sh"), "--help"],
                cwd=ROOT,
                text=True,
            )
            self.assertIn("--changed", help_out)


if __name__ == "__main__":
    unittest.main()
