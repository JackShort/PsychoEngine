"""Exercise the local Venom cross-build planner and binary checks without a network or build."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import time
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import cross_build as cross
import vc_runtime
import player_sources
import wasm_stage

MAC_ARM, LINUX_X64, LINUX_ARM64, WIN, WASM = cross.TARGETS
DEFAULT_MAX_GLIBC = "2.39"
GLIBC_VERSION_RE = re.compile(r"\bGLIBC_([0-9]+(?:\.[0-9]+)+)\b")


def write_pe(path, dll=False, stack=8 << 20, subsystem=2):
    body = bytearray(192)
    body[:2] = b"MZ"
    body[64:70] = b"PE\0\0\x64\x86"
    struct.pack_into("<I", body, 60, 64)
    struct.pack_into("<HH", body, 86, 0x2002 if dll else 2, 0x20b)
    struct.pack_into("<H", body, 88 + 68, subsystem)
    struct.pack_into("<Q", body, 88 + 72, stack)
    path.write_bytes(body)


def write_elf(path, machine):
    body = bytearray(128)
    body[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<HH", body, 16, 2, machine)
    struct.pack_into("<Q", body, 32, 64)
    struct.pack_into("<HH", body, 54, 56, 1)
    path.write_bytes(body)


class WindowsStack(unittest.TestCase):
    """The build scripts read this header on every host, Windows included."""

    def test_small_reserve_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "pe.exe"
            write_pe(path)
            self.assertEqual(cross.release_env.windows_stack(path), 8 << 20)
            self.assertEqual(cross.binary_info(path, WIN), "PE32+")
            for stack in (1 << 20, 2 << 20):
                write_pe(path, stack=stack)
                with self.assertRaisesRegex(ValueError, "main-thread stack"):
                    cross.release_env.windows_stack(path)
                with self.assertRaisesRegex(ValueError, "main-thread stack"):
                    cross.binary_info(path, WIN)
            path.write_bytes(path.read_bytes()[:90])
            with self.assertRaisesRegex(ValueError, "PE32"):
                cross.release_env.windows_stack(path)

    def test_a_player_with_a_console_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "pe.exe"
            write_pe(path)
            cross.release_env.windowed(path)
            write_pe(path, subsystem=3)
            with self.assertRaisesRegex(ValueError, "not as a windowed program"):
                cross.release_env.windowed(path)


class CrossBuild(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "scratch with spaces"
        self.root.mkdir()
        self.lab = self.root / "private"
        self.fake_venom = self.root / "venom"
        self.fake_venom.write_bytes(b"#!/bin/sh\n")
        self.fake_store = self.root / "std-store"
        self.fake_store.mkdir()
        change = mock.patch.object(cross, "LAB", self.lab)
        change.start()
        self.addCleanup(change.stop)

    def options(self, target, *extra):
        return cross.parse(["--target", target, "--output", str(self.root / "pe"), *extra])

    def tool_env(self):
        return {
            "VENOM_BIN": str(self.fake_venom),
            "BLOOD_STD_STORE": str(self.fake_store),
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        }

    def test_locked_five_target_matrix_and_dry_runs_are_read_only(self):
        self.assertEqual(
            list(cross.TARGETS.keys()),
            ["macos-arm64", "linux-x64", "linux-arm64", "windows-x64", "wasm32"],
        )
        with mock.patch.object(cross.release_env, "tool_environment", return_value=self.tool_env()), \
             mock.patch.object(cross, "host_target", return_value=MAC_ARM), \
             mock.patch.object(cross.shutil, "which", return_value="/opt/homebrew/bin/tool"), \
             mock.patch.object(cross, "read", return_value="blood 0.0.23"), \
             mock.patch.object(cross.subprocess, "run") as run:
            for target, (triple, _) in cross.TARGETS.items():
                p = cross.build(self.options(target, "--dry-run", "--bootstrap"))
                self.assertEqual(p["toolchain"], "venom")
                self.assertEqual(p["target"], target)
                self.assertEqual(p["triple"], triple)
                self.assertEqual(p["mode"], "dryRun")
                self.assertEqual(p["workspaceSha256"], cross.sha(cross.ROOT / "workspace.blood"))
                self.assertEqual(p["output"], str(self.root / "pe"))
                if target == WASM:
                    self.assertEqual(p["package"], "web")
                    self.assertTrue(p["artifact"].endswith("player_bg.wasm"))
                    self.assertEqual(p["command"][-1], "web")
                else:
                    self.assertEqual(p["package"], "engine")
                    self.assertEqual(p["command"][0], str(self.fake_venom))
                    self.assertTrue(set(["build", "pe.main", "--release", "--fp-strict"]).issubset(p["command"]))
                    if target == MAC_ARM:
                        self.assertNotIn("--target", p["command"])
                    else:
                        self.assertEqual(p["command"][p["command"].index("--target") + 1], triple)
                    self.assertTrue(p["artifact"].endswith("engine.exe" if target == WIN else "engine"))
            run.assert_not_called()
        self.assertFalse(self.lab.exists())

    def test_desktop_and_web_packages_and_check_mode(self):
        with mock.patch.object(cross.release_env, "tool_environment", return_value=self.tool_env()), \
             mock.patch.object(cross, "host_target", return_value=MAC_ARM), \
             mock.patch.object(cross.shutil, "which", return_value="/opt/homebrew/bin/tool"), \
             mock.patch.object(cross, "read", return_value="blood 0.0.23"):
            p = cross.plan(self.options(WIN, "--package", "desktop"))
            self.assertEqual(p["package"], "desktop")
            self.assertEqual(p["entry"], "pe_player_desktop.main")
            self.assertTrue(p["artifact"].endswith("psychoengine-player.exe"))

            chk = cross.plan(self.options(LINUX_X64, "--package", "desktop", "--check"))
            self.assertEqual(chk["mode"], "check")
            self.assertEqual(chk["command"][1:3], ["check", "--all-errors"])
            self.assertEqual(chk["command"][-1], "targets/player-desktop")

            chk_pe = cross.plan(self.options(LINUX_ARM64, "--check"))
            self.assertEqual(chk_pe["command"][-1], "targets/pe")

            wasm_plan = cross.plan(self.options(WASM, "--package", "engine"))
            self.assertEqual(wasm_plan["package"], "web")
            self.assertEqual(wasm_plan["entry"], "player-web")
            self.assertEqual(wasm_plan["tools"]["wasmLd"], "/opt/homebrew/bin/tool")
        with mock.patch.object(cross.release_env, "tool_environment", return_value=self.tool_env()), \
             mock.patch.object(cross, "host_target", return_value=WIN), \
             mock.patch.object(cross, "read", return_value="blood 0.0.26"):
            native_win = cross.plan(self.options(WIN, "--package", "desktop"))
            self.assertEqual(native_win["triple"], "x86_64-pc-windows-msvc")
            self.assertNotIn("--target", native_win["command"])
        with self.assertRaises(SystemExit):
            cross.parse(["--target", LINUX_X64, "--output", "x", "--check", "--dry-run"])

    def test_windows_is_refused_elsewhere_with_the_way_that_works(self):
        with mock.patch.object(cross.release_env, "tool_environment", return_value=self.tool_env()), \
             mock.patch.object(cross, "host_target", return_value=MAC_ARM), \
             mock.patch.object(cross.shutil, "which", return_value="/opt/homebrew/bin/tool"), \
             mock.patch.object(cross, "read", return_value="blood 0.0.26"), \
             mock.patch.object(cross.subprocess, "run") as run:
            for more in ([], ["--check"]):
                with self.assertRaisesRegex(ValueError, "on a Windows PC.*target/native/windows-x64"):
                    cross.build(self.options(WIN, "--package", "desktop", *more))
            self.assertEqual(cross.build(self.options(WIN, "--dry-run"))["target"], WIN)
            run.assert_not_called()

    def test_known_headers_and_wrong_cpu(self):
        path = self.root / "bin"
        # macOS ARM64 Mach-O
        path.write_bytes(struct.pack("<IIII", 0xfeedfacf, 0x0100000c, 0, 2) + bytes(96))
        self.assertEqual(cross.binary_info(path, MAC_ARM), "Mach-O-arm64")
        # Intel x86_64 Mach-O is rejected on the locked macos-arm64 target.
        path.write_bytes(struct.pack("<IIII", 0xfeedfacf, 0x01000007, 0, 2) + bytes(96))
        with self.assertRaisesRegex(ValueError, "ARM64 Mach-O"):
            cross.binary_info(path, MAC_ARM)

        # Linux x64 & arm64 ELF64
        write_elf(path, 62)
        self.assertEqual(cross.binary_info(path, LINUX_X64), "ELF64-glibc-x64")
        with self.assertRaisesRegex(ValueError, "ELF"):
            cross.binary_info(path, LINUX_ARM64)

        write_elf(path, 183)
        self.assertEqual(cross.binary_info(path, LINUX_ARM64), "ELF64-glibc-arm64")
        with self.assertRaisesRegex(ValueError, "ELF"):
            cross.binary_info(path, LINUX_X64)

        # WebAssembly 1.0 module
        path.write_bytes(b"\x00asm\x01\x00\x00\x00" + bytes(16))
        self.assertEqual(cross.binary_info(path, WASM), "Wasm32")
        path.write_bytes(b"not-wasm" + bytes(16))
        with self.assertRaisesRegex(ValueError, "WebAssembly"):
            cross.binary_info(path, WASM)

    def test_delivery_must_be_executable_and_atomic(self):
        src, dst = self.root / "engine.exe", self.root / "pe.exe"
        p = dict(target=WIN, package="engine", artifact=str(src), output=str(dst))
        write_pe(src, dll=True)
        with self.assertRaises(ValueError):
            cross.deliver(p, False)
        self.assertFalse(dst.exists())
        write_pe(src)
        dst.write_bytes(b"untouched")
        with self.assertRaises(FileExistsError):
            cross.deliver(p, False)
        self.assertEqual(dst.read_bytes(), b"untouched")
        cross.deliver(p, True)
        self.assertEqual(dst.read_bytes(), src.read_bytes())
        self.assertEqual(p["sha256"], hashlib.sha256(dst.read_bytes()).hexdigest())
        self.assertEqual(p["format"], "PE32+")

        # Desktop and wasm deliveries must reject authoring-only markers.
        wasm_src = self.root / "player_bg.wasm"
        wasm_dst = self.root / "out.wasm"
        wasm_src.write_bytes(b"\x00asm\x01\x00\x00\x00// pe-authoring-only: kiln\n")
        pw = dict(target=WASM, package="web", artifact=str(wasm_src), output=str(wasm_dst))
        with self.assertRaisesRegex(ValueError, "authoring tool kiln"):
            cross.deliver(pw, True)
        self.assertFalse(wasm_dst.exists())

    def test_inspect_windows_runtime_and_security_flags(self):
        path = self.root / "pe.exe"
        write_pe(path)
        body = bytearray(path.read_bytes()) + bytearray(512)
        struct.pack_into("<H", body, 70, 1)
        struct.pack_into("<H", body, 84, 240)
        struct.pack_into("<H", body, 88 + 70, 0x160)
        struct.pack_into("<II", body, 88 + 120, 0x1000, 40)
        struct.pack_into("<III", body, 88 + 240 + 12, 0x1000, 256, 384)
        struct.pack_into("<I", body, 384 + 12, 0x1080)
        body[512:525] = b"KERNEL32.dll\0"
        path.write_bytes(body)
        self.assertEqual(inspect_binary(WIN, path)["libraries"], ["kernel32.dll"])
        struct.pack_into("<H", body, 88 + 70, 0x60)
        path.write_bytes(body)
        with self.assertRaisesRegex(ValueError, "NX"):
            inspect_binary(WIN, path)
        body[512:525] = b"libgcc_a.dll\0"
        path.write_bytes(body)
        with self.assertRaisesRegex(ValueError, "compiler runtime"):
            inspect_binary(WIN, path)
        # Approved VC++ CRT DLL is refused when missing beside the binary, allowed when bundled beside it.
        struct.pack_into("<H", body, 88 + 70, 0x160)
        body[512:544] = b"VCRUNTIME140.dll\0" + bytes(15)
        # Also include KERNEL32.dll so system import check passes.
        struct.pack_into("<II", body, 88 + 120, 0x1000, 60)
        struct.pack_into("<I", body, 384 + 20 + 12, 0x10a0)
        body[544:557] = b"KERNEL32.dll\0"
        path.write_bytes(body)
        with self.assertRaisesRegex(ValueError, "Unsatisfied compiler runtime DLL: vcruntime140.dll"):
            inspect_binary(WIN, path)
        write_pe(self.root / "vcruntime140.dll", dll=True)
        info = inspect_binary(WIN, path)
        self.assertEqual(info["libraries"], ["kernel32.dll", "vcruntime140.dll"])
        self.assertEqual(info["bundledRuntime"], ["vcruntime140.dll"])
        # Debug VC++ CRT DLLs are ALWAYS refused even if present beside the binary.
        body[512:544] = b"VCRUNTIME140D.dll\0" + bytes(14)
        path.write_bytes(body)
        write_pe(self.root / "vcruntime140d.dll", dll=True)
        with self.assertRaisesRegex(ValueError, "Unsatisfied compiler runtime DLL: vcruntime140d.dll"):
            inspect_binary(WIN, path)
        # Windows 10/11 OneCore API sets (e.g. from onecore_apiset.lib) satisfy system imports without umbrella kernel32.dll.
        onecore_body = bytearray(path.read_bytes()) + bytearray(128)
        struct.pack_into("<H", onecore_body, 88 + 70, 0x160)
        struct.pack_into("<II", onecore_body, 88 + 120, 0x1000, 60)
        struct.pack_into("<I", onecore_body, 384 + 12, 0x1080)
        struct.pack_into("<I", onecore_body, 384 + 20 + 12, 0x10c0)
        core_dll = b"api-ms-win-core-processthreads-l1-1-0.dll\0"
        sec_dll = b"api-ms-win-security-base-l1-1-0.dll\0"
        onecore_body[512:512 + len(core_dll)] = core_dll
        onecore_body[576:576 + len(sec_dll)] = sec_dll
        path.write_bytes(onecore_body)
        self.assertEqual(
            inspect_binary(WIN, path)["libraries"],
            ["api-ms-win-core-processthreads-l1-1-0.dll", "api-ms-win-security-base-l1-1-0.dll"],
        )

    @unittest.skipIf(os.name == "nt", "fcntl flock lock test requires POSIX")
    def test_lock_excludes_the_second_writer(self):
        with cross.exclusive(self.lab):
            with self.assertRaisesRegex(ValueError, "already using this lab"):
                with cross.exclusive(self.lab):
                    self.fail("parallel cache writer admitted")

    def test_failed_compile_and_existing_symlink_leave_destination_untouched(self):
        output = self.root / "pe"
        output.write_bytes(b"old application")
        p = dict(
            target=MAC_ARM,
            triple="aarch64-apple-darwin",
            package="engine",
            output=str(output),
            artifact=str(self.lab / "out/macos-arm64/engine"),
            command=[str(self.fake_venom), "build", "pe.main"],
        )
        failure = cross.subprocess.CalledProcessError(1, [str(self.fake_venom)])
        with mock.patch.object(cross, "plan", return_value=p), \
             mock.patch.object(cross.release_env, "tool_environment", return_value=self.tool_env()), \
             mock.patch.object(cross.subprocess, "run", side_effect=failure):
            with self.assertRaises(cross.subprocess.CalledProcessError):
                cross.build(self.options(MAC_ARM, "--replace"))
        self.assertEqual(output.read_bytes(), b"old application")

        if os.name != "nt":
            link = self.root / "pe-link"
            link.symlink_to(output)
            p_link = dict(p, output=str(link))
            with mock.patch.object(cross, "plan", return_value=p_link), \
                 mock.patch.object(cross.subprocess, "run") as run:
                with self.assertRaisesRegex(ValueError, "Output already exists"):
                    cross.build(cross.parse(["--target", MAC_ARM, "--output", str(link), "--replace"]))
                run.assert_not_called()
            self.assertEqual(output.read_bytes(), b"old application")


def _find_bundled_dll(folder, lower_name):
    direct = folder / lower_name
    if direct.is_file():
        return direct
    for entry in folder.iterdir():
        if entry.is_file() and entry.name.lower() == lower_name:
            return entry
    return None


def _is_valid_x64_dll(path):
    raw = path.read_bytes()
    if len(raw) < 64 or raw[:2] != b"MZ":
        return False
    pe = struct.unpack_from("<I", raw, 60)[0]
    if pe + 26 > len(raw):
        return False
    hdr = raw[pe:pe + 26]
    return (
        hdr[:6] == b"PE\x00\x00\x64\x86"
        and hdr[24:] == b"\x0b\x02"
        and (struct.unpack_from("<H", hdr, 22)[0] & 0x2002) == 0x2002
    )


def _pe_section_offset(data, sections, count, rva):
    for i in range(count):
        start, size, position = struct.unpack_from("<III", data, sections + 40 * i + 12)
        if start <= rva < start + size:
            return position + rva - start
    raise ValueError("Unmapped Windows import table address")


def windows_delay_imports(binary):
    """Extract sorted lower-case delay-loaded DLL names from PE32+ data directory 13."""
    data = Path(binary).read_bytes()
    if len(data) < 64 or data[:2] != b"MZ":
        raise ValueError("Missing Windows executable header")
    pe = struct.unpack_from("<I", data, 60)[0]
    header = pe + 24
    sections = header + struct.unpack_from("<H", data, pe + 20)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]
    num_dirs = struct.unpack_from("<I", data, header + 108)[0]
    if num_dirs <= 13 or header + 112 + 14 * 8 > len(data):
        return []
    ddir, dlen = struct.unpack_from("<II", data, header + 112 + 13 * 8)
    if not ddir or not dlen:
        return []
    dbase = _pe_section_offset(data, sections, count, ddir)
    dlimit = min(len(data), dbase + max(dlen, 32))
    dlls = set()
    pos = dbase
    while pos + 32 <= dlimit:
        attrs, name_rva = struct.unpack_from("<II", data, pos)
        if not name_rva:
            break
        if attrs & 1:
            start = _pe_section_offset(data, sections, count, name_rva)
            lib = data[start:data.index(b"\0", start, start + 256)].decode("ascii").lower()
            dlls.add(lib)
        pos += 32
    return sorted(dlls)


def plan_ir_smoke(target, package="engine", *, out_dir, env=None):
    """Plan a `--emit ir --target <triple>` cross-target IR smoke compile command."""
    cross.require(target in cross.TARGETS, f"Unsupported target: {target}")
    pkg_key = "web" if target == WASM else package
    cross.require(pkg_key in cross.PACKAGES, f"Unsupported package: {pkg_key}")
    e = cross.release_env.tool_environment(os.environ if env is None else env)
    venom = cross.resolve_venom_bin(e["VENOM_BIN"])
    triple, _ = cross.TARGETS[target]
    if target == WIN and cross.host_target() == WIN:
        triple = "x86_64-pc-windows-msvc"
    entry, _, _ = cross.PACKAGES[pkg_key]
    store_args = cross.release_env.venom_store_args(e, slot=f"ir-smoke-{pkg_key}-{target}")
    cmd = [
        venom, "build", entry,
        "--emit", "ir",
        "--target", triple,
        "--fp-strict",
    ]
    if target == WASM:
        cmd.extend(["--wasm-stack-size", "4194304"])
        e.pop("BLOOD_CPU", None)
    cmd.extend([*store_args, "-o", str(Path(out_dir))])
    return {
        "target": target,
        "triple": triple,
        "package": pkg_key,
        "entry": entry,
        "output": str(Path(out_dir)),
        "command": cmd,
        "env": e,
    }


def verify_ir_smoke_dir(ir_dir, expected_triple):
    """Verify a `--emit ir` output directory contains LLVM IR targeting `expected_triple`."""
    ir_dir = Path(ir_dir)
    files = sorted(ir_dir.rglob("*.ll"))
    cross.require(bool(files), f"No .ll files emitted in {ir_dir}")
    needle = f'target triple = "{expected_triple}"'
    matched = [p.relative_to(ir_dir).as_posix() for p in files if needle in p.read_text(encoding="utf-8", errors="replace")]
    cross.require(bool(matched), f"No emitted IR matched {needle} in {ir_dir}")
    return {"files": len(files), "matched": len(matched), "triple": expected_triple}


def windows_linkage(binary):
    """Inspect compiler runtime imports and linker flags in our PE32+ builds."""
    data = binary.read_bytes()
    pe = struct.unpack_from("<I", data, 60)[0]
    header = pe + 24
    sections = header + struct.unpack_from("<H", data, pe + 20)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]

    def offset(rva):
        return _pe_section_offset(data, sections, count, rva)

    directory, length = struct.unpack_from("<II", data, header + 120)
    base = offset(directory)
    cross.require(0 < length <= 65536 and base + length <= len(data), "Bad PE imports")
    dlls = set()
    bundled_runtime = []
    for pos in range(base, base + length - 19, 20):
        name = struct.unpack_from("<I", data, pos + 12)[0]
        if not name:
            break
        start = offset(name)
        lib = data[start:data.index(b"\0", start, start + 256)].decode("ascii").lower()
        dlls.add(lib)

    delay_libs = windows_delay_imports(binary)
    dlls.update(delay_libs)

    for lib in sorted(dlls):
        if lib.startswith(("libgcc", "libstdc++", "libwinpthread", "libc++")):
            raise ValueError("Unsatisfied compiler runtime DLL: " + lib)
        if vc_runtime.is_vc_family(lib):
            cross.require(lib in vc_runtime.ALLOWED_DLLS, "Unsatisfied compiler runtime DLL: " + lib)
            beside = _find_bundled_dll(binary.parent, lib)
            cross.require(
                beside is not None and _is_valid_x64_dll(beside),
                "Unsatisfied compiler runtime DLL: " + lib,
            )
            bundled_runtime.append(lib)
        elif not vc_runtime.is_windows_builtin(lib):
            beside = _find_bundled_dll(binary.parent, lib)
            cross.require(
                beside is not None and _is_valid_x64_dll(beside),
                "Missing bundled runtime DLL beside executable: " + lib,
            )

    cross.require(
        "kernel32.dll" in dlls or any(d.startswith("api-ms-win-core-") for d in dlls),
        "Missing system imports",
    )
    flags = struct.unpack_from("<H", data, header + 70)[0]
    cross.require(flags & 0x160 == 0x160, "Expected high-entropy ASLR, dynamic base and NX")
    result = dict(libraries=sorted(dlls), highEntropy=True, dynamicBase=True, nx=True)
    if bundled_runtime:
        result["bundledRuntime"] = bundled_runtime
    if delay_libs:
        result["delayLibraries"] = delay_libs
    return result


def _parse_glibc_version(text):
    cross.require(
        isinstance(text, str) and bool(re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", text)),
        f"Invalid GLIBC version: {text!r}",
    )
    return tuple(int(part) for part in text.split("."))


def _compare_glibc_versions(left, right):
    a = _parse_glibc_version(left)
    b = _parse_glibc_version(right)
    width = max(len(a), len(b))
    a_pad = a + (0,) * (width - len(a))
    b_pad = b + (0,) * (width - len(b))
    return (a_pad > b_pad) - (a_pad < b_pad)


def _extract_glibc_versions(symbol_text):
    found = set(GLIBC_VERSION_RE.findall(symbol_text or ""))
    return sorted(found, key=lambda v: (*_parse_glibc_version(v), v))


def _read_elf_dynamic_symbols(binary):
    """Query dynamic symbol versions from a Linux ELF binary via readelf or objdump."""
    candidates = (
        ("readelf", ("--dyn-syms", "-W")),
        ("llvm-readelf", ("--dyn-syms", "-W")),
        ("objdump", ("-T",)),
        ("llvm-objdump", ("-T",)),
    )
    for tool_name, flags in candidates:
        tool = shutil.which(tool_name)
        if not tool:
            continue
        try:
            proc = subprocess.run(
                [tool, *flags, str(binary)],
                capture_output=True,
                text=True,
                check=False,
            )
        except OSError:
            continue
        if proc.returncode == 0:
            return proc.stdout
    return None


def linux_linkage(binary, *, max_glibc=None):
    """Inspect Linux ELF GLIBC_* symbol versions and enforce the maximum GLIBC ceiling."""
    ceiling = (max_glibc if max_glibc is not None else (os.environ.get("PE_MAX_GLIBC") or DEFAULT_MAX_GLIBC)).strip()
    _parse_glibc_version(ceiling)
    sym_text = _read_elf_dynamic_symbols(binary)
    versions = _extract_glibc_versions(sym_text) if sym_text is not None else []
    max_found = None
    for ver in versions:
        if max_found is None or _compare_glibc_versions(ver, max_found) > 0:
            max_found = ver
    if max_found is not None and _compare_glibc_versions(max_found, ceiling) > 0:
        raise ValueError(
            f"{Path(binary).name} requires GLIBC_{max_found}, exceeding maximum allowed GLIBC_{ceiling}"
        )
    return dict(abi="glibc", maxGlibc=max_found)


def inspect_binary(name, path, *, max_glibc=None):
    fmt = cross.binary_info(path, name)
    if name == WIN:
        linkage = windows_linkage(path)
    elif name in (LINUX_X64, LINUX_ARM64):
        linkage = linux_linkage(path, max_glibc=max_glibc)
    elif name == WASM:
        linkage = dict(pureVenom=True)
    else:
        outputs = cross.read(["otool", "-L", str(path.resolve())]).splitlines()[1:]
        libraries = [line.split(" (", 1)[0].strip() for line in outputs]
        cross.require(bool(libraries), "Expected Mach-O library references")
        linkage = dict(libraries=libraries)
    return dict(
        target=name,
        format=fmt,
        bytes=path.stat().st_size,
        sha256=cross.sha(path),
        **linkage,
    )



class WasmCheckout(unittest.TestCase):
    """A shared compiler database uses the earliest checkout that still exists."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.source = self.base / "targets/player-web/src/lib.blood"
        self.source.parent.mkdir(parents=True)
        for name in ["pkg", "scripts", "web"]:
            (self.base / name).mkdir(parents=True)
        # The player links a package, which links a plugin. Nobody links the last one.
        for name, links in [("packages/art", ["pe-pcg"]), ("plugins/pcg", []), ("packages/engine", [])]:
            (self.base / name / "src").mkdir(parents=True)
            package = {"plugins/pcg": "pe-pcg"}.get(name, name.split("/")[1])
            deps = "".join(f'Dep {{ name: "{link}", caps: [] }} ' for link in links)
            (self.base / name / "package.blood").write_text(f'Package {{ name: "{package}", deps: [{deps}] }}')
        for name in ["wasm_profile.py", "release_env.py", "wasm_threads.ll"]:
            (self.base / "scripts" / name).write_text("")
        (self.base / "targets/player-web/package.blood").write_text(
            'Package { name: "player-web", deps: [Dep { name: "art", caps: [] }] }')
        (self.base / "targets/player-recorder/src").mkdir(parents=True)
        (self.base / "targets/player-recorder/package.blood").write_text(
            'Package { name: "player-recorder", deps: [Dep { name: "player-web", caps: [] }] }')
        (self.base / "web/player.mjs").write_text("import './video.mjs'")
        (self.base / "web/video.mjs").write_text("export const video = true")
        self.compiler = self.base / "compiler.py"
        self.compiler.write_text("""
from pathlib import Path
import sys, time

db = Path(sys.argv[sys.argv.index("--db") + 1])
out = Path(sys.argv[sys.argv.index("-o") + 1])
if "pe_player_recorder.main" in sys.argv:
    out.write_bytes(b"recorder")
    sys.exit(0)
record = db / "checkout"
name = sys.argv[1]
old = Path(record.read_text()) if record.exists() else None
root = old if old and old.is_dir() else Path.cwd()
record.write_text(str(root))
(db / name).write_text(str(Path.cwd()))
while name == "first" and not (db / "proceed").exists():
    time.sleep(.01)
out.write_bytes((root / "targets/player-web/src/lib.blood").read_bytes() + b" pe-web-player-sources:" + b"0" * 64 + b":end-of-player-sources")
""")

    def launch(self, name):
        self.source.write_text(name)
        command = """
from pathlib import Path
import signal, sys
import transfer, wasm_stage
# This fixture controls both compiler outputs and pauses the player
# compilation after the independent decoder has reached staging.
def build_reader(root, compiler, destination):
    assert destination.name == "transfer.wasm"
    destination.write_text("reader-" + sys.argv[1])
transfer.build = build_reader
orig_run = wasm_stage.run
def fake_run(cmd, cwd):
    if "pe_player_recorder.main" in cmd:
        Path(cmd[cmd.index("-o") + 1]).write_bytes(b"recorder")
        return
    orig_run(cmd, cwd)
wasm_stage.run = fake_run
signal.signal(getattr(signal, "SIGBREAK", signal.SIGTERM), wasm_stage.interrupt)
project = Path.cwd()
with wasm_stage.build(project, project / "db", project / sys.argv[1], False,
                      [sys.executable, str(project / "compiler.py"), sys.argv[1]]) as f:
    assert f.read().decode().split()[0] == sys.argv[1]
"""
        child = subprocess.Popen([sys.executable, "-B", "-c", command, name], cwd=self.base,
                                 env={**os.environ, "PYTHONPATH": str(Path(wasm_stage.__file__).parent)},
                                 creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0))
        self.addCleanup(self.stop, child)
        return child

    @staticmethod
    def interrupt(child):
        # Windows ends a program without a word on terminate(). Ctrl+Break is what it can answer.
        if os.name == "nt":
            child.send_signal(signal.CTRL_BREAK_EVENT)
        else:
            child.terminate()

    @staticmethod
    def stop(child):
        if child.poll() is None:
            child.terminate()
            child.wait(timeout=10)

    def running_stage(self):
        marker = self.base / "db/first"
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if marker.exists() and marker.stat().st_size:
                return Path(marker.read_text())
            time.sleep(.01)
        self.fail("staged compiler did not start")

    def test_linked_thread_compiler_cache_stays_outside_private_checkout(self):
        # The compiler accepts a local --db, but rejects a local object
        # cache. Stop at the compiler boundary to check both actual paths.
        for suffix in (".py", ".ll"):
            (self.base / "scripts" / ("wasm_threads" + suffix)).touch()
        database = (self.base / "db").resolve()
        paths = {}

        def compiler(command, stage):
            if "pe_player_recorder.main" in command:
                Path(command[command.index("-o") + 1]).write_bytes(b"recorder")
                return
            paths["stage"] = stage.resolve()
            paths["db"] = Path(command[command.index("--db") + 1]).resolve()
            paths["objects"] = Path(os.environ["BLOOD_CACHE_DIR"]).resolve()
            raise InterruptedError

        env = {"PE_LINK_GAME": "fixture", "BLOOD_CC": "clang", "BLOOD_WASM_LD": "wasm-ld"}
        if os.name == "nt":
            launcher = mock.patch("windows_build.adapter", lambda folder, name, clang: folder / (name + ".exe"))
            launcher.start()
            self.addCleanup(launcher.stop)
        with mock.patch.dict(os.environ, env), mock.patch("link_game.configured") as configured, \
                mock.patch("transfer.build"), \
                mock.patch.object(wasm_stage, "run", compiler), self.assertRaises(InterruptedError):
            configured.return_value.game = "table"
            wasm_stage.build(self.base, database, self.base / "player", True, ["venom"])
        self.assertTrue(paths["db"].is_relative_to(paths["stage"]))
        self.assertFalse(paths["objects"].is_relative_to(paths["stage"]))
        self.assertEqual(paths["objects"].parent, database)
        # The next build of this game goes on from here, also after one that stopped
        self.assertEqual(paths["stage"], (self.base / "target/games/table/build/web-threaded").resolve())
        self.assertTrue(paths["stage"].exists())

    def test_stage_holds_what_the_manifests_link(self):
        stage = self.base / "stage"
        stage.mkdir()
        wasm_stage.prepare(self.base, stage)
        found = sorted(p.parent.relative_to(stage).as_posix() for p in stage.rglob("package.blood"))
        self.assertEqual(found, ["packages/art", "plugins/pcg", "targets/player-recorder", "targets/player-web"])

    def test_parallel_builds_see_their_own_checkout(self):
        first = self.launch("first")
        stage = self.running_stage()
        second = self.launch("second")
        with self.assertRaises(subprocess.TimeoutExpired):
            second.wait(timeout=.3)
        self.assertFalse((self.base / "db/second").exists())
        (self.base / "db/proceed").touch()
        self.assertEqual(first.wait(timeout=15), 0)
        self.assertEqual(second.wait(timeout=15), 0)
        self.assertFalse(stage.exists())
        for name in ("first", "second"):
            self.assertEqual((self.base / name / "player_bg.wasm").read_text().split()[0], name)
            self.assertEqual((self.base / name / "transfer.wasm").read_text(), "reader-" + name)
            self.assertEqual((self.base / name / "video.mjs").read_bytes(), (self.base / "web/video.mjs").read_bytes())
        # Each is marked with what it was compiled from, also when that was edited meanwhile
        marks = [player_sources.read(self.base / name / "player_bg.wasm", player_sources.WEB_PLAYER) for name in ("first", "second")]
        self.assertTrue(all(marks) and marks[0] != marks[1])
        self.assertEqual(marks[1], player_sources.digest(self.base, player_sources.WEB_PLAYER))

    def test_cancelled_build_releases_checkout_and_preserves_player(self):
        previous = self.base / "first/player_bg.wasm"
        previous.parent.mkdir()
        previous.write_text("previous")
        decoder = previous.with_name("transfer.wasm")
        decoder.write_text("previous reader")
        first = self.launch("first")
        stage = self.running_stage()
        self.interrupt(first)
        self.assertNotEqual(first.wait(timeout=15), 0)
        self.assertFalse(stage.exists())
        self.assertEqual(previous.read_text(), "previous")
        self.assertEqual(decoder.read_text(), "previous reader")
        self.assertEqual(self.launch("second").wait(timeout=15), 0)

    @unittest.skipUnless(os.name == "nt", "Unix lets a build clean up when it is asked to end")
    def test_killed_build_takes_its_compiler_along_and_leaves_no_old_sources(self):
        first = self.launch("first")
        stage = self.running_stage()
        first.kill()
        first.wait(timeout=15)
        # A compiler that lived on would see this file and write the player.
        (self.base / "db/proceed").touch()
        time.sleep(.5)
        self.assertTrue(stage.is_dir())
        self.assertFalse(list(self.base.glob(".player-web.*/player_bg.wasm")))
        self.assertFalse((self.base / "first/player_bg.wasm").exists())
        self.assertEqual(self.launch("second").wait(timeout=15), 0)
        self.assertFalse(stage.exists())
        self.assertFalse(list(self.base.glob(".player-web.*")))
        self.assertEqual((self.base / "second/player_bg.wasm").read_text().split()[0], "second")


class TransferCacheTests(unittest.TestCase):
    def test_transfer_build_caches_by_input_digest_and_invalidates_on_edit(self):
        import transfer
        with tempfile.TemporaryDirectory(prefix="pe-transfer-cache-test-") as td:
            root = Path(td)
            for rel, body in (
                ("pkg/brotli/src/lib.blood", "namespace brotli\n"),
                ("packages/pe-codec/src/lib.blood", "namespace pe_codec\n"),
                ("tools/transfer/src/lib.blood", "namespace transfer // v1\n"),
                ("web/transfer.mjs", "export function bindTransfer() {}\n"),
                ("scripts/transfer.py", "# stub\n"),
                ("scripts/venom.pin", "name=venom-v16\n"),
            ):
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(body, encoding="utf-8")
            fake_compiler = root / "venom"
            fake_compiler.write_text("#!/bin/sh\n", encoding="utf-8")

            compile_calls = []

            def fake_run(cmd, cwd):
                compile_calls.append(list(cmd))
                out_path = Path(cmd[cmd.index("-o") + 1])
                out_path.write_bytes(b"\x00asm\x01\x00\x00\x00" + str(len(compile_calls)).encode())

            out1 = root / "out1/transfer.wasm"
            out2 = root / "out2/transfer.wasm"
            out3 = root / "out3/transfer.wasm"
            with mock.patch.object(transfer, "run", side_effect=fake_run), \
                    mock.patch.object(transfer.release_env, "verify"), \
                    mock.patch.object(transfer.release_env, "for_game"), \
                    mock.patch.object(transfer.subprocess, "run"):
                transfer.build(root, str(fake_compiler), out1)
                self.assertEqual(len(compile_calls), 1)
                first_bytes = out1.read_bytes()

                # Identical inputs -> cache hit, compiler not invoked
                transfer.build(root, str(fake_compiler), out2)
                self.assertEqual(len(compile_calls), 1)
                self.assertEqual(out2.read_bytes(), first_bytes)

                # Source edit -> cache miss, compiler invoked again
                (root / "tools/transfer/src/lib.blood").write_text("namespace transfer // v2\n", encoding="utf-8")
                transfer.build(root, str(fake_compiler), out3)
                self.assertEqual(len(compile_calls), 2)
                self.assertNotEqual(out3.read_bytes(), first_bytes)


class LinuxGlibcCeilingTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.elf = self.root / "pe"
        write_elf(self.elf, 62)

    def test_synthetic_minimal_elf_reports_none_and_passes(self):
        info = inspect_binary(LINUX_X64, self.elf)
        self.assertEqual(info["abi"], "glibc")
        self.assertIsNone(info["maxGlibc"])

    def test_readelf_and_objdump_glibc_version_reporting_and_ceiling(self):
        readelf_out = (
            "    12: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND memcpy@GLIBC_2.14 (3)\n"
            "    15: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND __libc_start_main@GLIBC_2.34 (4)\n"
            "    18: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND pidfd_getpid@GLIBC_2.39 (5)\n"
            "    19: 0000000000000000     0 FUNC    GLOBAL DEFAULT  UND fopen@GLIBC_2.2.5 (2)\n"
        )
        with mock.patch("shutil.which", side_effect=lambda name: "/usr/bin/readelf" if name == "readelf" else None), \
             mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, readelf_out, "")):
            info = inspect_binary(LINUX_X64, self.elf)
            self.assertEqual(info["maxGlibc"], "2.39")
            with self.assertRaisesRegex(ValueError, r"GLIBC_2\.39.*GLIBC_2\.34"):
                inspect_binary(LINUX_X64, self.elf, max_glibc="2.34")
            with mock.patch.dict(os.environ, {"PE_MAX_GLIBC": "2.38"}):
                with self.assertRaisesRegex(ValueError, r"GLIBC_2\.39.*GLIBC_2\.38"):
                    inspect_binary(LINUX_X64, self.elf)

        objdump_out = (
            "0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.17)  clock_gettime\n"
            "0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.40)  future_libc_sym\n"
        )
        with mock.patch("shutil.which", side_effect=lambda name: "/usr/bin/objdump" if name == "objdump" else None), \
             mock.patch("subprocess.run", return_value=subprocess.CompletedProcess([], 0, objdump_out, "")):
            with self.assertRaisesRegex(ValueError, r"GLIBC_2\.40.*GLIBC_2\.39"):
                inspect_binary(LINUX_X64, self.elf)
            allowed = inspect_binary(LINUX_X64, self.elf, max_glibc="2.40")
            self.assertEqual(allowed["maxGlibc"], "2.40")

    def test_glibc_version_comparison_handles_three_part_versions(self):
        self.assertLess(_compare_glibc_versions("2.2.5", "2.17"), 0)
        self.assertEqual(_compare_glibc_versions("2.39", "2.39.0"), 0)
        self.assertGreater(_compare_glibc_versions("2.39.1", "2.39"), 0)


class WindowsDelayImportAndIrSmokeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def _write_pe_with_delay_imports(self, path, imports, delay_imports):
        write_pe(path)
        body = bytearray(path.read_bytes()) + bytearray(2048)
        # PE header at offset 64, optional header at 88, 1 section header at 88 + 240 = 328.
        struct.pack_into("<H", body, 70, 1)
        struct.pack_into("<H", body, 84, 240)
        struct.pack_into("<H", body, 88 + 70, 0x160)
        struct.pack_into("<I", body, 88 + 108, 16)  # NumberOfRvaAndSizes = 16
        # Section .rdata: RVA 0x1000, size 0x600, raw offset 512.
        sec = 88 + 240
        body[sec:sec + 6] = b".rdata"
        struct.pack_into("<III", body, sec + 12, 0x1000, 0x600, 512)
        imp_off = 512
        imp_len = (len(imports) + 1) * 20
        struct.pack_into("<II", body, 88 + 112 + 1 * 8, 0x1000, imp_len)
        delay_off = imp_off + imp_len + 16
        delay_rva = 0x1000 + (delay_off - 512)
        delay_len = (len(delay_imports) + 1) * 32
        if delay_imports:
            struct.pack_into("<II", body, 88 + 112 + 13 * 8, delay_rva, delay_len)
        str_off = delay_off + delay_len + 16
        for idx, name in enumerate(imports):
            enc = name.encode("ascii") + b"\0"
            body[str_off:str_off + len(enc)] = enc
            struct.pack_into("<I", body, imp_off + idx * 20 + 12, 0x1000 + (str_off - 512))
            str_off += len(enc)
        for idx, name in enumerate(delay_imports):
            enc = name.encode("ascii") + b"\0"
            body[str_off:str_off + len(enc)] = enc
            # ImgDelayDescr: grAttrs=1 (dlattrRva), rvaDLLName
            struct.pack_into("<II", body, delay_off + idx * 32, 1, 0x1000 + (str_off - 512))
            str_off += len(enc)
        path.write_bytes(body)

    def test_windows_delay_imports_require_bundled_valid_dlls_and_reject_runtime_dlls(self):
        exe = self.root / "psychoengine-player.exe"
        self._write_pe_with_delay_imports(exe, ["KERNEL32.dll"], ["SDL3.dll", "D3D12.dll"])
        self.assertEqual(windows_delay_imports(exe), ["d3d12.dll", "sdl3.dll"])

        # Missing SDL3.dll beside executable MUST fail inspection.
        with self.assertRaisesRegex(ValueError, "Missing bundled runtime DLL beside executable: sdl3.dll"):
            inspect_binary(WIN, exe)

        # Corrupt / non-PE DLL beside executable MUST also fail inspection.
        (self.root / "SDL3.dll").write_bytes(b"not-a-dll")
        with self.assertRaisesRegex(ValueError, "Missing bundled runtime DLL beside executable: sdl3.dll"):
            inspect_binary(WIN, exe)

        # Valid x64 SDL3.dll beside executable passes (and D3D12.dll is a Windows builtin).
        write_pe(self.root / "SDL3.dll", dll=True)
        info = inspect_binary(WIN, exe)
        self.assertEqual(info["libraries"], ["d3d12.dll", "kernel32.dll", "sdl3.dll"])
        self.assertEqual(info["delayLibraries"], ["d3d12.dll", "sdl3.dll"])

        # Forbidden compiler runtime DLL in DelayImport table MUST be refused.
        self._write_pe_with_delay_imports(exe, ["KERNEL32.dll"], ["libstdc++-6.dll"])
        with self.assertRaisesRegex(ValueError, "Unsatisfied compiler runtime DLL: libstdc\\+\\+-6.dll"):
            inspect_binary(WIN, exe)

    def test_cross_target_ir_smoke_command_planning_and_triple_verification(self):
        fake_venom = self.root / "venom"
        fake_venom.write_bytes(b"#!/bin/sh\n")
        fake_store = self.root / "std-store"
        fake_store.mkdir()
        env = {
            "VENOM_BIN": str(fake_venom),
            "BLOOD_STD_STORE": str(fake_store),
            "BLOOD_CPU": "native",
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        }
        with mock.patch.object(cross.release_env, "tool_environment", side_effect=lambda _: dict(env)), \
                mock.patch.object(cross, "host_target", return_value=MAC_ARM):
            for target, (triple, _) in cross.TARGETS.items():
                out_dir = self.root / "ir" / target
                p = plan_ir_smoke(target, "desktop", out_dir=out_dir, env=env)
                cmd = p["command"]
                self.assertEqual(p["triple"], triple)
                self.assertEqual(cmd[:2], [str(fake_venom), "build"])
                self.assertEqual(cmd[cmd.index("--emit") + 1], "ir")
                self.assertEqual(cmd[cmd.index("--target") + 1], triple)
                self.assertIn("--fp-strict", cmd)
                self.assertEqual(cmd[cmd.index("-o") + 1], str(out_dir))
                slot = cmd[cmd.index("--slot") + 1]
                self.assertTrue(slot.startswith("ir-smoke-"))
                if target == WASM:
                    self.assertEqual(p["entry"], "player-web")
                    self.assertIn("--wasm-stack-size", cmd)
                    self.assertNotIn("BLOOD_CPU", p["env"])
                else:
                    self.assertEqual(p["entry"], "pe_player_desktop.main")

                # Verify IR output directory validation matches expected triple and rejects wrong triples.
                out_dir.mkdir(parents=True)
                (out_dir / "shard0.ll").write_text(f'target triple = "{triple}"\ndefine void @f() {{ ret void }}\n')
                checked = verify_ir_smoke_dir(out_dir, triple)
                self.assertEqual(checked, {"files": 1, "matched": 1, "triple": triple})
                with self.assertRaisesRegex(ValueError, "No emitted IR matched"):
                    verify_ir_smoke_dir(out_dir, "riscv64-unknown-none")

            # Explicit VENOM_DB overrides --slot cleanly.
            custom_db = self.root / "ir-db"
            env_db = dict(env, VENOM_DB=str(custom_db))
            with mock.patch.object(cross.release_env, "tool_environment", return_value=env_db):
                p_db = plan_ir_smoke(LINUX_X64, "engine", out_dir=self.root / "ir-linux", env=env_db)
                self.assertEqual(p_db["command"][p_db["command"].index("--db") + 1], str(custom_db))
                self.assertNotIn("--slot", p_db["command"])


if __name__ == "__main__":
    if sys.argv[1:2] == ["--inspect"]:
        args = sys.argv[2:]
        max_glibc = None
        if "--max-glibc" in args:
            idx = args.index("--max-glibc")
            if idx + 1 >= len(args):
                raise SystemExit("--max-glibc requires a version argument")
            max_glibc = args[idx + 1]
            args = args[:idx] + args[idx + 2:]
        if len(args) != 2 or args[0] not in cross.TARGETS:
            raise SystemExit("--inspect requires a target name and executable path")
        print(json.dumps(inspect_binary(args[0], Path(args[1]), max_glibc=max_glibc)))
    else:
        unittest.main()
