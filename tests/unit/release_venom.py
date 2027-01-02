"""Comprehensive Pure-Venom release packaging, signing, install.sh, pin & rollback tests."""
import atexit
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest
from unittest.mock import patch
import zipfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "scripts/release"))

import assemble
import macos_runtime
import cross_build
import driver as d
import product
import release_licenses
import signing
import stage_host
import tasks
import trial


_SHARED_KEY_DIR = None
_SHARED_KEY_PATH = None


def _shared_fixture_key():
    """Generate one ephemeral 3072-bit RSA test key per test process instead of per test."""
    global _SHARED_KEY_DIR, _SHARED_KEY_PATH
    if _SHARED_KEY_PATH is None or not _SHARED_KEY_PATH.is_file():
        _SHARED_KEY_DIR = tempfile.TemporaryDirectory(prefix="pe-release-venom-key-")
        atexit.register(_SHARED_KEY_DIR.cleanup)
        _SHARED_KEY_PATH = signing.fixture_key(Path(_SHARED_KEY_DIR.name))
    return _SHARED_KEY_PATH


def make_macho_arm64(extra=b""):
    return struct.pack("<IIII", 0xFEEDFACF, 0x0100000C, 0, 2) + bytes(64) + extra


def make_elf64_x64(extra=b""):
    body = bytearray(128)
    body[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<HH", body, 16, 2, 62)
    struct.pack_into("<Q", body, 32, 64)
    struct.pack_into("<HH", body, 54, 56, 1)
    return bytes(body) + extra


def make_pe32_plus_x64(stack=8 << 20):
    body = bytearray(192)
    body[:2] = b"MZ"
    body[64:70] = b"PE\0\0\x64\x86"
    struct.pack_into("<I", body, 60, 64)
    struct.pack_into("<HH", body, 86, 2, 0x20B)
    struct.pack_into("<Q", body, 88 + 72, stack)
    return bytes(body)


def make_wasm_module(*, import_count=0, include_name_section=False):
    """Build a minimal valid WebAssembly 1.0 module with configurable imports and name section."""
    parts = [b"\x00asm\x01\x00\x00\x00"]
    if import_count > 0:
        # Section 2 (Import): count + simple env.f func import entries.
        entry = b"\x03env\x01f\x00\x00"
        payload = bytes([import_count]) + entry * import_count
        parts.append(bytes([2, len(payload)]) + payload)
    if include_name_section:
        payload = b"\x04name\x01\x00"
        parts.append(bytes([0, len(payload)]) + payload)
    return b"".join(parts)


def make_fake_pe_script(path, version, *, support_guard=True):
    """Create an executable standalone CLI script emulating installed Pure-Venom `pe`."""
    schema = "a" * 64
    script = textwrap.dedent(f"""\
        #!/usr/bin/env python3
        import hashlib, json, os, sys
        from pathlib import Path

        VERSION = {version!r}
        SCHEMA = {schema!r}
        SUPPORT_GUARD = {support_guard!r}

        def home_dir():
            return Path(os.environ.get("ENGINE_HOME") or os.getcwd())

        def prefix_dir():
            if os.environ.get("PSYCHOENGINE_HOME"):
                return Path(os.environ["PSYCHOENGINE_HOME"])
            return Path(os.environ.get("HOME", ".")) / ".local/share/psychoengine"

        def verify_dist(root):
            mpath = root / "distribution.json"
            if not mpath.is_file():
                return None
            meta = json.loads(mpath.read_text(encoding="utf-8"))
            if meta.get("schema") != "psychoengine.distribution.v1" or meta.get("version") != VERSION:
                return {{"verified": False, "error": "version or schema mismatch"}}
            total = 0
            count = 0
            for rel, spec in meta.get("files", {{}}).items():
                fp = root / rel
                if not fp.is_file():
                    return {{"verified": False, "error": "missing " + rel}}
                raw = fp.read_bytes()
                if len(raw) != spec["bytes"]:
                    return {{"verified": False, "error": "incorrect size for " + rel}}
                if hashlib.sha256(raw).hexdigest() != spec["sha256"]:
                    return {{"verified": False, "error": "checksum mismatch for " + rel}}
                total += len(raw)
                count += 1
            return {{"verified": True, "files": count, "bytes": total}}

        args = sys.argv[1:]
        op = args[0] if args else ""
        if op in ("version", "--version", "-V"):
            print(json.dumps({{
                "name": "PsychoEngine", "version": VERSION, "engine": VERSION,
                "api": 1, "dispatcherProtocol": 1, "schema": SCHEMA, "language": "Venom"
            }}))
            sys.exit(0)
        if op == "api":
            print(json.dumps({{
                "schema": SCHEMA, "engine": VERSION, "builtinCount": 67,
                "pluginCount": 22, "pluginCommandCount": 267, "pluginSchemaCount": 120,
                "playerCache": "static-v7-gzip-sha-br11-module-environment2",
                "pluginCommands": ["ocean.describe"]
            }}))
            sys.exit(0)
        if op == "cache":
            print(json.dumps({{"ok": False, "operation": "cache", "code": "unknown_operation", "message": "unknown"}}))
            sys.exit(1)
        if op == "__pe_activation_guard":
            if not SUPPORT_GUARD:
                print(json.dumps({{"ok": False, "operation": "__pe_activation_guard", "code": "unknown_operation"}}))
                sys.exit(1)
            print("ready", flush=True)
            sys.stdin.read()
            sys.exit(0)
        if op == "doctor":
            h = home_dir()
            inv = verify_dist(h)
            mode = "distribution" if inv is not None else "checkout"
            ready = bool(inv and inv.get("verified")) if mode == "distribution" else True
            print(json.dumps({{
                "name": "PsychoEngine", "version": VERSION, "schema": SCHEMA,
                "mode": mode, "home": str(h), "inventory": inv, "ready": ready
            }}))
            sys.exit(0 if ready else 1)
        if op == "project.create":
            req = json.loads(args[1])
            proj = Path(req["path"])
            (proj / "scenes").mkdir(parents=True, exist_ok=True)
            (proj / "scripts").mkdir(parents=True, exist_ok=True)
            (proj / "ui").mkdir(parents=True, exist_ok=True)
            (proj / ".engine").mkdir(parents=True, exist_ok=True)
            (proj / "game.json").write_text('{{"schema":1,"id":"blank"}}\\n')
            (proj / "game.lock").write_text('{{"engine":"' + VERSION + '"}}\\n')
            (proj / "scenes/main.scene.json").write_text('{{"entities":[]}}\\n')
            (proj / "scripts/game.venom").write_text('pub fn step(s: str) -> str {{ s }}\\n')
            (proj / "ui/game.jsx").write_text('export default () => null\\n')
            (proj / "ui/game.css").write_text('body {{ margin: 0; }}\\n')
            (proj / ".engine/venom.sqlite").write_bytes(b"sqlite")
            print(json.dumps({{"project": str(proj), "template": "blank", "revision": "rev1"}}))
            sys.exit(0)
        if op == "pin":
            ver = args[1]
            (Path.cwd() / ".psychoengine-version").write_text(ver + "\\n")
            print(json.dumps({{"project": str(Path.cwd()), "pin": ver}}))
            sys.exit(0)
        if op == "unpin":
            p = Path.cwd() / ".psychoengine-version"
            if p.exists():
                p.unlink()
            print(json.dumps({{"project": str(Path.cwd()), "pin": None}}))
            sys.exit(0)
        if op == "versions":
            lines = (prefix_dir() / "active").read_text().splitlines()
            print(json.dumps({{"active": lines[0], "previous": lines[1] if len(lines) > 1 and lines[1] else None}}))
            sys.exit(0)
        if op == "rollback":
            pref = prefix_dir()
            lines = (pref / "active").read_text().splitlines()
            cur = lines[0]
            prev = lines[1] if len(lines) > 1 and lines[1] else ""
            if not prev:
                print(json.dumps({{"ok": False, "code": "no_previous", "message": "no previous release"}}))
                sys.exit(1)
            (pref / "active").write_text(prev + "\\n" + cur + "\\n")
            print(json.dumps({{"active": prev, "previous": cur}}))
            sys.exit(0)
        print(json.dumps({{"ok": False, "operation": op, "code": "unknown_operation"}}))
        sys.exit(1)
    """)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(script, encoding="utf-8")
    path.chmod(0o755)
    return path


def runnable(script):
    """What starts this script here. Windows starts no scripts, only programs and command files."""
    if sys.platform != "win32":
        return script
    command = script.with_name(script.name + ".cmd")
    command.write_text(f'@"{sys.executable}" -B "{script}" %*\n', encoding="utf-8")
    return command


class PureVenomStaticGuardTests(unittest.TestCase):
    """Ensure ZERO Cargo.toml / cargo engine builds / Intel macOS / Linux musl / wasm-bindgen remain."""

    def test_zero_legacy_rust_or_retired_targets_in_owned_scripts(self):
        owned = [
            ROOT / "scripts/release/driver.py",
            ROOT / "scripts/release/product.py",
            ROOT / "scripts/release/assemble.py",
            ROOT / "scripts/release/signing.py",
            ROOT / "scripts/release/stage_host.py",
            ROOT / "scripts/release/trial.py",
            ROOT / "scripts/release/install.sh.in",
            ROOT / "scripts/release/install.ps1.in",
            ROOT / "scripts/tasks.py",
            ROOT / "scripts/cross_build.py",
        ]
        forbidden = [
            re.compile(r"Cargo\.toml"),
            re.compile(r"Cargo\.lock"),
            re.compile(r"\bcargo\s+(?:build|test|metadata|check)\b"),
            re.compile(r"x86_64-apple-darwin"),
            re.compile(r"Darwin-x86_64"),
            re.compile(r"macos-x64"),
            re.compile(r"linux-musl"),
            re.compile(r"wasm-bindgen"),
            re.compile(r"crates/engine/skills"),
            re.compile(r"CARGO_TARGET_DIR"),
            re.compile(r"CARGO_BUILD_JOBS"),
        ]
        for file_path in owned:
            text = file_path.read_text(encoding="utf-8")
            for pat in forbidden:
                self.assertIsNone(
                    pat.search(text),
                    f"Forbidden legacy reference {pat.pattern!r} found in {file_path.relative_to(ROOT)}",
                )
        # Ensure scripts/wgpu.sh is cleanly retained for native desktop Dawn (ffi/wgpu/dawn)
        # with zero Rust/Cargo references.
        self.assertIn("scripts/wgpu.sh", (ROOT / "scripts/release/driver.py").read_text(encoding="utf-8"))
        self.assertIn("scripts/wgpu.sh", (ROOT / "scripts/cross_build.py").read_text(encoding="utf-8"))
        wgpu_sh = (ROOT / "scripts/wgpu.sh").read_text(encoding="utf-8")
        self.assertIn("scripts/dawn_build.py", wgpu_sh)
        self.assertNotIn("ffi/wgpu/native", wgpu_sh)
        self.assertIsNone(re.search(r"\bcargo\b", wgpu_sh, re.I))

    def test_locked_platform_matrix_and_host_resolution(self):
        self.assertEqual(
            product.TRIPLES,
            {
                "macos-arm64": "aarch64-apple-darwin",
                "linux-x64": "x86_64-unknown-linux-gnu",
                "windows-x64": "x86_64-pc-windows-gnu",
            },
        )
        with patch.object(d.platform, "system", return_value="Darwin"), \
             patch.object(d.platform, "machine", return_value="arm64"):
            self.assertEqual(d.resolve_host_target(), "macos-arm64")
        with patch.object(d.platform, "system", return_value="Darwin"), \
             patch.object(d.platform, "machine", return_value="x86_64"):
            with self.assertRaisesRegex(ValueError, "Intel macOS"):
                d.resolve_host_target()
        with patch.object(d.platform, "system", return_value="Linux"), \
             patch.object(d.platform, "machine", return_value="x86_64"):
            self.assertEqual(d.resolve_host_target(), "linux-x64")

    def test_version_and_workspace_digest_read_pure_venom_sources_only(self):
        self.assertFalse((ROOT / "Cargo.toml").exists())
        self.assertFalse((ROOT / "Cargo.lock").exists())
        ver = d.workspace_version(ROOT)
        self.assertRegex(ver, r"^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?$")
        self.assertEqual(
            product.workspace_digest(ROOT),
            release_licenses.inspect_workspace(ROOT)["workspaceSha256"],
        )
        pin = product.venom_pin(ROOT)
        self.assertIsNotNone(pin)
        self.assertIn("name", pin)
        self.assertIn("library", pin)
        self.assertIn("compiler", pin)


class MacOSRuntimeTests(unittest.TestCase):
    @unittest.skipIf(sys.platform == "win32", "makes symbolic links, which need a special right on Windows")
    def test_reviewed_libraries_are_bound_to_their_origin_and_abi(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with patch.object(macos_runtime, "prefix", side_effect=lambda package: root / package):
                def locate(name):
                    return macos_runtime._dependency(name, macos_runtime.APP_LIBS)

                for major in (3, 4):
                    base = root / f"openssl@{major}" / "lib"
                    base.mkdir(parents=True)
                    for lib in ("libssl", "libcrypto"):
                        path = base / f"{lib}.{major}.dylib"
                        path.touch()
                        self.assertEqual(locate(str(path)), path)
                        self.assertEqual(locate("@rpath/" + path.name), path)
                        (base / f"{lib}.dylib").symlink_to(path.name)
                with self.assertRaises(ValueError):
                    locate("@rpath/libssl.dylib")  # ambiguous when both majors are installed
                brotli = root / "brotli" / "lib"
                brotli.mkdir(parents=True)
                for part in ("enc", "dec", "common"):
                    lib = brotli / f"libbrotli{part}.1.dylib"
                    lib.touch()
                    self.assertEqual(locate(str(lib)), lib)
                forged = root / "libssl.3.dylib"
                forged.touch()
                wrong_major = root / "openssl@4" / "lib" / forged.name
                wrong_major.touch()
                (brotli / "libbrotlienc.dylib").symlink_to(forged)
                for invalid in (
                    str(forged), str(wrong_major), str(brotli / "libbrotlienc.dylib"),
                    "@rpath/other/libcrypto.3.dylib", "@rpath/../libssl.3.dylib", "@rpath/libssl.5.dylib",
                    "@rpath/libbrotlihelper.1.dylib", "libssl.4.dylib", "@loader_path/libssl.3.dylib",
                ):
                    with self.subTest(load=invalid), self.assertRaises(ValueError):
                        locate(invalid)

    @unittest.skipUnless(sys.platform == "darwin", "needs macOS linker and code signing")
    def test_macho_transitive_brotli_closure_is_relocatable(self):
        # Link small libraries with the same direct and transitive imports
        # even on Macs where the codecs use Apple's built-in compression.
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            lib = root / "brotli" / "lib"
            lib.mkdir(parents=True)
            player = root / "bundle" / "player"
            player.parent.mkdir()
            common = lib / "libbrotlicommon.1.dylib"
            enc = lib / "libbrotlienc.1.dylib"
            dec = lib / "libbrotlidec.1.dylib"

            def build(path, source, *deps):
                flags = [] if path == player else ["-dynamiclib", "-install_name", str(path)]
                subprocess.run(
                    ["/usr/bin/clang", "-Wl,-headerpad_max_install_names", *flags,
                     "-x", "c", "-", *(["-x", "none"] if deps else []), *deps, "-o", path],
                    input=source, text=True, check=True,
                )

            build(common, "int shared(void) { return 21; }")
            with ThreadPoolExecutor(max_workers=2) as pool:
                f_enc = pool.submit(build, enc, "int shared(void); int encode(void) { return shared(); }", common)
                f_dec = pool.submit(build, dec, "int shared(void); int decode(void) { return shared(); }", common)
                f_enc.result()
                f_dec.result()
            build(player, "int encode(void), decode(void); int main(void) { return encode()+decode()!=42; }", enc, dec)
            with patch.object(macos_runtime, "prefix", side_effect=lambda package: root / package):
                receipts = macos_runtime.relocate(player)
            self.assertEqual(set(receipts), {common.name, enc.name, dec.name})
            lib.rename(lib.parent / "away")
            macos_runtime.check_local(player, set(receipts))
            for name, fingerprint in receipts.items():
                self.assertEqual(hashlib.sha256((player.parent / name).read_bytes()).hexdigest(), fingerprint)
            subprocess.run([player], env={"PATH": "/usr/bin:/bin"}, check=True)
            with self.assertRaisesRegex(ValueError, "Unbundled import"):
                macos_runtime.check_local(player, {enc.name, dec.name})
            with self.assertRaisesRegex(ValueError, "Unreferenced"):
                macos_runtime.check_local(player, set(receipts) | {"unused.dylib"})


class WasmZeroImportAndTrialTests(unittest.TestCase):
    def test_wasm_zero_import_verifier(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            clean = base / "clean.wasm"
            clean.write_bytes(make_wasm_module(import_count=0, include_name_section=False))
            info = product.verify_wasm_zero_imports(clean, require_zero_names=True)
            self.assertEqual(info["imports"], 0)
            self.assertEqual(info["nameSections"], 0)

            imp = base / "with_import.wasm"
            imp.write_bytes(make_wasm_module(import_count=1))
            with self.assertRaisesRegex(ValueError, "0 host imports"):
                product.verify_wasm_zero_imports(imp)

            named = base / "with_names.wasm"
            named.write_bytes(make_wasm_module(import_count=0, include_name_section=True))
            self.assertEqual(product.verify_wasm_zero_imports(named, require_zero_names=False)["nameSections"], 1)
            with self.assertRaisesRegex(ValueError, "unstripped 'name'"):
                product.verify_wasm_zero_imports(named, require_zero_names=True)

            bad = base / "bad.wasm"
            bad.write_bytes(b"not-wasm")
            with self.assertRaisesRegex(ValueError, "WebAssembly 1.0"):
                product.verify_wasm_zero_imports(bad)

        built_wasm = ROOT / "target/client/player_bg.wasm"
        if built_wasm.is_file():
            live = product.verify_wasm_zero_imports(built_wasm, require_zero_names=True)
            self.assertEqual((live["imports"], live["nameSections"]), (0, 0))

    def test_trial_prepare_stages_pure_venom_workspace(self):
        with tempfile.TemporaryDirectory() as td:
            # Build a minimal synthetic Pure-Venom root so copy stays instant.
            fake_root = Path(td) / "src"
            (fake_root / "packages/engine/src").mkdir(parents=True)
            (fake_root / "workspace.blood").write_text('Workspace { members: ["packages/*"] }\n')
            (fake_root / "LICENSE").write_text("MIT License\n")
            (fake_root / "packages/engine/src/lib.blood").write_text(
                'namespace engine\npub const ENGINE_VERSION: str = "0.2.0-venom"\n'
            )
            staged = Path(td) / "staged"
            trial.prepare(staged, version="0.1.0-rc.1", root=fake_root)
            self.assertEqual(d.workspace_version(staged), "0.1.0-rc.1")
            self.assertFalse((staged / "Cargo.toml").exists())
            self.assertFalse((staged / "Cargo.lock").exists())
            # Original root stays untouched.
            self.assertEqual(d.workspace_version(fake_root), "0.2.0-venom")

    def test_tasks_uses_venom_scripts_and_pe_target_dir(self):
        discovered = tasks.discover_tasks()
        self.assertGreater(len(discovered), 0)
        kinds = {t.name: tasks.task_summary(t)[0] for t in discovered}
        self.assertIn("fix", kinds.values())
        for t in discovered:
            self.assertIsNotNone(tasks.find_task_script(t, "solution"), f"missing solution script in {t.name}")

        with tempfile.TemporaryDirectory() as td:
            tdir = Path(td) / "target"
            exe = tdir / "release" / ("engine.exe" if os.name == "nt" else "engine")
            exe.parent.mkdir(parents=True)
            exe.write_bytes(b"bin")
            with patch.dict(os.environ, {"PE_TARGET_DIR": str(tdir)}):
                self.assertEqual(tasks.resolve_engine_bin(None), exe)


class FullPureVenomAssemblyAndInstallTests(unittest.TestCase):
    """End-to-end staged assembly across all 3 locked targets + live install.sh, pin & rollback."""

    def _assemble_version(self, out_dir, key_path, version, *, targets, support_guard=True):
        work = out_dir / f"inputs-{version}"
        player_dir = work / "client"
        player_dir.mkdir(parents=True)
        (player_dir / "player_bg.wasm").write_bytes(make_wasm_module(import_count=0))
        (player_dir / "transfer.wasm").write_bytes(b"\0asm\1\0\0\0")
        (player_dir / "player.js").write_text("export function boot() { return 0; }\n", encoding="utf-8")
        (player_dir / "video.mjs").write_text("export default class VideoSurfaceManager {}\n", encoding="utf-8")

        native_cli = make_fake_pe_script(work / "host/pe", version, support_guard=support_guard)
        # A fixture stands in for the programs of other systems, so only real releases pass
        # release_licenses.py --binary, which refuses a program of another architecture.
        binaries = {}
        desktop_players = {}
        for tgt in targets:
            if tgt == "macos-arm64":
                binaries[tgt] = native_cli
                dp = work / f"desktop/{tgt}/psychoengine-player"
                dp.parent.mkdir(parents=True, exist_ok=True)
                dp.write_bytes(make_macho_arm64())
                dp.chmod(0o755)
                desktop_players[tgt] = dp
            elif tgt == "linux-x64":
                b = work / f"bin/{tgt}/pe"
                b.parent.mkdir(parents=True, exist_ok=True)
                b.write_bytes(make_elf64_x64())
                b.chmod(0o755)
                binaries[tgt] = b
                dp = work / f"desktop/{tgt}/psychoengine-player"
                dp.parent.mkdir(parents=True, exist_ok=True)
                dp.write_bytes(make_elf64_x64())
                dp.chmod(0o755)
                desktop_players[tgt] = dp
            elif tgt == "windows-x64":
                b = work / f"bin/{tgt}/pe.exe"
                b.parent.mkdir(parents=True, exist_ok=True)
                b.write_bytes(make_pe32_plus_x64())
                binaries[tgt] = b
                dp = work / f"desktop/{tgt}/psychoengine-player.exe"
                dp.parent.mkdir(parents=True, exist_ok=True)
                dp.write_bytes(make_pe32_plus_x64())
                desktop_players[tgt] = dp

        assets_dir = out_dir / f"v{version}"
        receipt = assemble.build_assets(
            ROOT,
            assets_dir,
            version,
            runnable(native_cli),
            player_dir,
            binaries,
            key_path,
            fixture=True,
            desktop_players=desktop_players,
        )
        return assets_dir, receipt

    def test_full_matrix_assembly_signing_tamper_and_local_install_pin_rollback(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            key = _shared_fixture_key()

            release_store = base / "releases"
            release_store.mkdir()

            host_arch = f"{platform.system()}-{platform.machine()}"
            host_target = (
                "macos-arm64" if host_arch == "Darwin-arm64"
                else "linux-x64" if host_arch == "Linux-x86_64"
                else None
            )

            # 1. Assemble ALL THREE locked shipping targets (macos-arm64, linux-x64 glibc, windows-x64),
            # overlapped with v0.2.0 (support_guard=False) when running live POSIX install checks.
            if host_target is not None:
                with ThreadPoolExecutor(max_workers=2) as pool:
                    f1 = pool.submit(
                        self._assemble_version,
                        release_store, key, "0.1.0",
                        targets=("macos-arm64", "linux-x64", "windows-x64"),
                        support_guard=True,
                    )
                    f2 = pool.submit(
                        self._assemble_version,
                        release_store, key, "0.2.0",
                        targets=(host_target,),
                        support_guard=False,
                    )
                    v1_assets, r1 = f1.result()
                    v2_assets, _ = f2.result()
            else:
                v1_assets, r1 = self._assemble_version(
                    release_store, key, "0.1.0",
                    targets=("macos-arm64", "linux-x64", "windows-x64"),
                    support_guard=True,
                )
                v2_assets = None
            self.assertEqual(r1["toolchain"], "venom")
            self.assertEqual(sorted(r1["packages"].keys()), ["linux-x64", "macos-arm64", "windows-x64"])

            # Verify archive naming, contents, notices, skills, templates, desktop player, and 0-import wasm.
            mac_tar = v1_assets / "psychoengine-0.1.0-macos-arm64.tar.gz"
            lin_tar = v1_assets / "psychoengine-0.1.0-linux-x64.tar.gz"
            win_zip = v1_assets / "psychoengine-0.1.0-windows-x64.zip"
            for art in (mac_tar, lin_tar, win_zip):
                self.assertTrue(art.is_file(), art)

            with tarfile.open(mac_tar, "r:gz") as tf:
                names = set(tf.getnames())
                for required in (
                    "psychoengine/bin/pe",
                    "psychoengine/DISPATCHER",
                    "psychoengine/VERSION",
                    "psychoengine/PLATFORM",
                    "psychoengine/distribution.json",
                    "psychoengine/target/native/psychoengine-player",
                    "psychoengine/target/native/NATIVE-THIRD-PARTY-NOTICES.txt",
                    "psychoengine/target/client/player_bg.wasm",
                    "psychoengine/target/client/player.js",
                    "psychoengine/target/client/video.mjs",
                    "psychoengine/target/client/transfer.wasm",
                    "psychoengine/THIRD-PARTY-NOTICES.txt",
                    "psychoengine/web/THIRD-PARTY-NOTICES.txt",
                    "psychoengine/licenses/manifest.json",
                    "psychoengine/skills/psychoengine/SKILL.md",
                    "psychoengine/templates/blank/scripts/game.venom",
                    "psychoengine/examples/programs/lib/scene.venom",
                    "psychoengine/scripts/install.sh",
                    "psychoengine/scripts/install.ps1",
                ):
                    self.assertIn(required, names, f"missing {required} in {mac_tar.name}")

            with zipfile.ZipFile(win_zip, "r") as zf:
                znames = set(zf.namelist())
                self.assertIn("psychoengine/bin/pe.exe", znames)
                self.assertIn("psychoengine/target/native/psychoengine-player.exe", znames)
                self.assertIn("psychoengine/target/client/player_bg.wasm", znames)

            # Verify detached RSA-SHA256 signature & checksums, and tamper rejection.
            verified = signing.check(v1_assets, v1_assets / "signing-public.pem")
            self.assertEqual(verified, r1["signed"])
            tamper_dir = base / "tamper"
            shutil.copytree(v1_assets, tamper_dir)
            sig = tamper_dir / "SHA256SUMS.sig"
            sig_bytes = bytearray(sig.read_bytes())
            sig_bytes[0] ^= 0xFF
            sig.write_bytes(bytes(sig_bytes))
            with self.assertRaises(subprocess.CalledProcessError):
                signing.check(tamper_dir, tamper_dir / "signing-public.pem")

            # 2. Live POSIX install.sh into isolated temp HOME (no dev tools on PATH!).
            if host_target is None:
                return
            (release_store / "latest").write_text("v0.2.0\n", encoding="utf-8")

            fake_home = base / "empty home"
            fake_home.mkdir()
            prefix = fake_home / ".local/share/psychoengine"
            sys_env = {
                "HOME": str(fake_home),
                "SHELL": "/bin/zsh",
                "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                "PSYCHOENGINE_RELEASE_DIR": str(release_store),
                "PSYCHOENGINE_BROWSER_OFFLINE": "1",
            }
            # Install v0.1.0 first (tests native __pe_activation_guard path + .zshrc PATH update).
            subprocess.run(["/bin/sh", str(v1_assets / "install.sh"), "0.1.0"], cwd=fake_home, env=sys_env, check=True)
            self.assertEqual((prefix / "active").read_text().splitlines(), ["0.1.0", ""])
            self.assertTrue((prefix / "bootstrap.sha256").is_file())
            self.assertTrue((prefix / "versions/0.1.0/target/native/psychoengine-player").is_file())
            zshrc = (fake_home / ".zshrc").read_text()
            self.assertEqual(zshrc.count(str(prefix / "bin")), 1)

            # Install v0.2.0 via `latest` (tests fallback lockdir + activation update + idempotent .zshrc).
            subprocess.run(["/bin/sh", str(v2_assets / "install.sh"), "latest"], cwd=fake_home, env=sys_env, check=True)
            self.assertEqual((prefix / "active").read_text().splitlines(), ["0.2.0", "0.1.0"])
            self.assertEqual((fake_home / ".zshrc").read_text(), zshrc)
            self.assertFalse((prefix / ".activation.lock.d").exists())

            # Test tampered archive refusal leaves `active` untouched.
            corrupt_store = base / "corrupt-store"
            shutil.copytree(v2_assets, corrupt_store / "v0.2.0")
            corrupt_archive = corrupt_store / "v0.2.0" / f"psychoengine-0.2.0-{host_target}.tar.gz"
            cbytes = bytearray(corrupt_archive.read_bytes())
            cbytes[0] ^= 1
            corrupt_archive.write_bytes(bytes(cbytes))
            bad_run = subprocess.run(
                ["/bin/sh", str(v2_assets / "install.sh"), "0.2.0"],
                cwd=fake_home,
                env=dict(sys_env, PSYCHOENGINE_RELEASE_DIR=str(corrupt_store)),
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(bad_run.returncode, 0)
            self.assertIn("checksum mismatch", bad_run.stderr.lower())
            self.assertEqual((prefix / "active").read_text().splitlines(), ["0.2.0", "0.1.0"])

            # Verify installed pe doctor, pin, unpin, versions, rollback!
            exe = prefix / "bin/pe"
            run_env = dict(sys_env, PATH=f"{prefix / 'bin'}:/usr/bin:/bin", PSYCHOENGINE_HOME=str(prefix))
            doc1 = json.loads(subprocess.check_output(
                [str(exe), "doctor"], cwd=fake_home,
                env=dict(run_env, ENGINE_HOME=str(prefix / "versions/0.1.0")), text=True,
            ))
            self.assertTrue(doc1["ready"] and doc1["inventory"]["verified"])

            proj = base / "my-game"
            proj.mkdir()
            pinned = json.loads(subprocess.check_output([str(exe), "pin", "0.1.0"], cwd=proj, env=run_env, text=True))
            self.assertEqual(pinned["pin"], "0.1.0")
            self.assertEqual((proj / ".psychoengine-version").read_text().strip(), "0.1.0")
            unpinned = json.loads(subprocess.check_output([str(exe), "unpin"], cwd=proj, env=run_env, text=True))
            self.assertIsNone(unpinned["pin"])
            self.assertFalse((proj / ".psychoengine-version").exists())

            vers = json.loads(subprocess.check_output([str(exe), "versions"], cwd=fake_home, env=run_env, text=True))
            self.assertEqual(vers, {"active": "0.2.0", "previous": "0.1.0"})
            rb1 = json.loads(subprocess.check_output([str(exe), "rollback"], cwd=fake_home, env=run_env, text=True))
            self.assertEqual(rb1, {"active": "0.1.0", "previous": "0.2.0"})
            rb2 = json.loads(subprocess.check_output([str(exe), "rollback"], cwd=fake_home, env=run_env, text=True))
            self.assertEqual(rb2, {"active": "0.2.0", "previous": "0.1.0"})


class MultiHostStageAndWindowsPackagingTests(unittest.TestCase):
    """Verify multi-host stage bundles, tamper refusal, and native Windows MSVC packaging."""

    @staticmethod
    def _make_signed_pe_dll(*, version=(14, 42, 34438, 0), extra=b""):
        pe = 64
        opt = pe + 24
        cert_off = 512
        cert_blob = b"Microsoft Corporation\x00" + extra
        ver_off = cert_off + len(cert_blob) + 16
        ver_blob = struct.pack(
            "<IIII",
            0xFEEF04BD,
            0x00010000,
            (version[0] << 16) | version[1],
            (version[2] << 16) | version[3],
        )
        body = bytearray(ver_off + len(ver_blob) + 32)
        body[:2] = b"MZ"
        struct.pack_into("<I", body, 0x3C, pe)
        body[pe:pe + 4] = b"PE\0\0"
        struct.pack_into("<H", body, pe + 4, 0x8664)
        struct.pack_into("<H", body, pe + 6, 0)
        struct.pack_into("<H", body, pe + 20, 240)
        struct.pack_into("<H", body, pe + 22, 0x2002)
        struct.pack_into("<H", body, opt, 0x20B)
        struct.pack_into("<I", body, opt + 108, 16)
        struct.pack_into("<II", body, opt + 112 + 4 * 8, cert_off, len(cert_blob))
        body[cert_off:cert_off + len(cert_blob)] = cert_blob
        body[ver_off:ver_off + len(ver_blob)] = ver_blob
        return bytes(body)

    def test_prebuilt_target_and_partial_target_options(self):
        with tempfile.TemporaryDirectory() as td:
            stage = Path(td) / "win.zip"
            parsed = d.options([
                "engine", "0.5.0",
                "--target", "macos-arm64",
                "--target", "windows-x64",
                "--allow-partial-targets",
                "--prebuilt-target", f"windows-x64={stage}",
            ])
            self.assertEqual(parsed.targets, ["macos-arm64", "windows-x64"])
            self.assertTrue(parsed.allow_partial_targets)
            self.assertEqual(parsed.prebuilt_targets["windows-x64"], stage.absolute())

            # Partial release without --allow-partial-targets or --dry-run remains refused.
            with self.assertRaises(SystemExit):
                d.options(["engine", "0.5.0", "--target", "macos-arm64"])

    def test_host_stage_zip_verification_and_windows_msvc_assembly(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            stage_src = base / "win-stage-src"
            (stage_src / "bin").mkdir(parents=True)
            (stage_src / "native/authoring").mkdir(parents=True)

            pe_bytes = make_pe32_plus_x64()
            player_bytes = make_pe32_plus_x64()
            vc_bytes = self._make_signed_pe_dll()
            sdl_bytes = self._make_signed_pe_dll(version=(3, 4, 22, 0))
            for folder in ("bin", "native", "native/authoring"):
                for name in ("libcrypto-3.dll", "libssl-3.dll"):
                    (stage_src / folder / name).write_bytes(vc_bytes)
            (stage_src / "bin/pe.exe").write_bytes(pe_bytes)
            (stage_src / "bin/vcruntime140.dll").write_bytes(vc_bytes)
            (stage_src / "native/psychoengine-player.exe").write_bytes(player_bytes)
            (stage_src / "native/vcruntime140.dll").write_bytes(vc_bytes)
            (stage_src / "native/SDL3.dll").write_bytes(sdl_bytes)
            (stage_src / "native/authoring/psychoengine-player.exe").write_bytes(player_bytes)
            (stage_src / "native/authoring/SDL3.dll").write_bytes(sdl_bytes)
            (stage_src / "native/authoring/vcruntime140.dll").write_bytes(vc_bytes)

            book = release_licenses.collect("x86_64-pc-windows-msvc")
            base_notice = book.files["native/NATIVE-THIRD-PARTY-NOTICES.txt"].decode("utf-8")
            full_notice = (base_notice.rstrip("\n") + "\n\nMicrosoft Visual C++ Redistributable Runtime\n").encode("utf-8")
            (stage_src / "native/NATIVE-THIRD-PARTY-NOTICES.txt").write_bytes(full_notice)
            receipt = {
                "schema": 1,
                "toolchain": "venom",
                "target": "windows-x64",
                "triple": "x86_64-pc-windows-msvc",
                "version": "0.5.0",
                "bytes": len(player_bytes),
                "sha256": hashlib.sha256(player_bytes).hexdigest(),
                "noticesSha256": hashlib.sha256(full_notice).hexdigest(),
                "runtimeDlls": {"vcruntime140.dll": hashlib.sha256(vc_bytes).hexdigest()},
            }
            (stage_src / "native/psychoengine-player.json").write_text(json.dumps(receipt, indent=2) + "\n")

            files = {}
            for p in sorted(stage_src.rglob("*")):
                if p.is_file():
                    rel = p.relative_to(stage_src).as_posix()
                    files[rel] = {"bytes": p.stat().st_size, "sha256": hashlib.sha256(p.read_bytes()).hexdigest()}
            ws_sha = product.workspace_digest(ROOT)
            meta = {
                "schema": stage_host.SCHEMA,
                "toolchain": "venom",
                "target": "windows-x64",
                "triple": "x86_64-pc-windows-msvc",
                "version": "0.5.0",
                "revision": "a" * 40,
                "dirty": False,
                "workspaceSha256": ws_sha,
                "files": files,
            }
            (stage_src / "host-stage.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n")

            stage_zip = base / "psychoengine-0.5.0-windows-x64-stage.zip"
            stage_host._write_stage_zip(stage_src, stage_zip)

            loaded, unpacked = stage_host.load_and_verify_stage(
                stage_zip,
                base / "unpacked",
                expected_target="windows-x64",
                expected_version="0.5.0",
                expected_revision="a" * 40,
                expected_workspace_sha=ws_sha,
            )
            self.assertEqual(loaded["triple"], "x86_64-pc-windows-msvc")

            # Wrong revision must be rejected.
            with self.assertRaisesRegex(ValueError, "revision"):
                stage_host.load_and_verify_stage(
                    stage_zip,
                    base / "bad-rev",
                    expected_target="windows-x64",
                    expected_version="0.5.0",
                    expected_revision="b" * 40,
                )

            # Assemble a fixture windows-x64 zip with native MSVC triple and verify all companion DLLs + authoring worker enter it.
            key = _shared_fixture_key()
            work = base / "inputs"
            player_dir = work / "client"
            player_dir.mkdir(parents=True)
            (player_dir / "player_bg.wasm").write_bytes(make_wasm_module(import_count=0))
            (player_dir / "transfer.wasm").write_bytes(b"\0asm\1\0\0\0")
            (player_dir / "player.js").write_text("export function boot() { return 0; }\n", encoding="utf-8")
            (player_dir / "video.mjs").write_text("export default class VideoSurfaceManager {}\n", encoding="utf-8")
            native_cli = make_fake_pe_script(work / "host/pe", "0.5.0")

            assets_dir = base / "releases/v0.5.0"
            assemble.build_assets(
                ROOT,
                assets_dir,
                "0.5.0",
                runnable(native_cli),
                player_dir,
                {"windows-x64": unpacked / "bin/pe.exe"},
                key,
                fixture=True,
                desktop_players={"windows-x64": unpacked / "native/psychoengine-player.exe"},
                triples={"windows-x64": "x86_64-pc-windows-msvc"},
            )
            win_zip = assets_dir / "psychoengine-0.5.0-windows-x64.zip"
            with zipfile.ZipFile(win_zip, "r") as zf:
                znames = set(zf.namelist())
                for req in (
                    "psychoengine/bin/pe.exe",
                    "psychoengine/bin/vcruntime140.dll",
                    "psychoengine/target/native/psychoengine-player.exe",
                    "psychoengine/target/native/SDL3.dll",
                    *(f"psychoengine/{folder}/{name}" for folder in ("bin", "target/native", "target/native/authoring")
                      for name in ("libcrypto-3.dll", "libssl-3.dll")),
                    "psychoengine/target/native/vcruntime140.dll",
                    "psychoengine/target/native/psychoengine-player.json",
                    "psychoengine/target/native/NATIVE-THIRD-PARTY-NOTICES.txt",
                    "psychoengine/target/native/authoring/psychoengine-player.exe",
                    "psychoengine/target/native/authoring/SDL3.dll",
                    "psychoengine/target/native/authoring/vcruntime140.dll",
                ):
                    self.assertIn(req, znames, f"missing {req} in {win_zip.name}")
                lic_manifest = json.loads(zf.read("psychoengine/licenses/manifest.json"))
                self.assertEqual(lic_manifest["target"], "x86_64-pc-windows-msvc")


if __name__ == "__main__":
    unittest.main()
