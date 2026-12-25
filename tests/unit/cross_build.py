"""Exercise the local cross-build planner and file checks without a network or build."""
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import cross_build as cross

ARM, INTEL, LINUX, WIN = cross.TARGETS


def write_pe(path, dll=False, stack=8 << 20):
    body = bytearray(192)
    body[:2] = b"MZ"
    body[64:70] = b"PE\0\0\x64\x86"
    struct.pack_into("<I", body, 60, 64)
    struct.pack_into("<HH", body, 86, 0x2002 if dll else 2, 0x20b)
    struct.pack_into("<Q", body, 88 + 72, stack)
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


@unittest.skipIf(os.name == "nt", "scripts/cross_build.py requires a Mac host")
class CrossBuild(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "scratch with spaces"
        self.root.mkdir()
        self.lab = self.root / "private"
        change = mock.patch.object(cross, "LAB", self.lab)
        change.start()
        self.addCleanup(change.stop)

    def options(self, target, *extra):
        return cross.parse(["--target", target, "--output", str(self.root / "pe"), *extra])

    def test_four_dry_runs_are_read_only(self):
        def inspect(cmd):
            if cmd == ["rustc", "-vV"]:
                return "release: 1.99.0\ncommit-hash: " + "a"*40 + "\nhost: aarch64-apple-darwin"
            if cmd[0] == "rustc":
                return str(self.root)
            return "test"
        with mock.patch.object(cross.sys, "platform", "darwin"), \
             mock.patch.object(cross.shutil, "which", return_value="/bin/test"), \
             mock.patch.object(cross, "read", side_effect=inspect), \
             mock.patch.object(cross, "has_std", return_value=True), \
             mock.patch.object(cross.subprocess, "run") as run:
            for target, (triple, _) in cross.TARGETS.items():
                p = cross.build(self.options(target, "--dry-run", "--bootstrap"))
                self.assertEqual(p["target"], target)
                self.assertEqual(p["command"][p["command"].index("--target")+1], triple)
                self.assertTrue(set(["--offline","--locked","--release"]).issubset(p["command"]))
                self.assertIn("/cargo-target/" + triple + "/", p["artifact"])
                self.assertTrue(p["artifact"].endswith("engine.exe" if target == WIN else "engine"))
                self.assertEqual(p["jobs"], 1)
                self.assertEqual(p["output"], str(self.root / "pe"))
            run.assert_not_called()
        self.assertFalse(self.lab.exists())

    def test_desktop_player_plans_and_a_check_links_nothing(self):
        def inspect(cmd):
            if cmd == ["rustc", "-vV"]:
                return "release: 1.99.0\ncommit-hash: " + "a"*40 + "\nhost: aarch64-apple-darwin"
            if cmd[0] == "rustc":
                return str(self.root)
            return "test"
        with mock.patch.object(cross.sys, "platform", "darwin"), \
             mock.patch.object(cross.shutil, "which", return_value="/bin/test"), \
             mock.patch.object(cross, "read", side_effect=inspect), \
             mock.patch.object(cross, "has_std", return_value=True):
            p = cross.plan(self.options(WIN, "--package", "desktop"))
            self.assertEqual(p["command"][1], "build")
            self.assertEqual(p["command"][-4:], ["-p", "desktop", "--bin", "psychoengine-player"])
            self.assertTrue(p["artifact"].endswith("psychoengine-player.exe"))
            self.assertEqual(p["stubbed"], [])
            p = cross.plan(self.options(LINUX, "--package", "desktop", "--check"))
            self.assertEqual((p["command"][1], p["mode"]), ("check", "check"))
            self.assertEqual(p["stubbed"], ["alsa", "libudev"])
            # Stubs never reach a build that links, nor the engine.
            self.assertEqual(cross.plan(self.options(LINUX, "--package", "desktop"))["stubbed"], [])
            self.assertEqual(cross.plan(self.options(LINUX, "--check"))["stubbed"], [])
            self.assertEqual(cross.plan(self.options(LINUX))["command"][-4:], ["-p", "pe", "--bin", "engine"])
        with self.assertRaises(SystemExit):
            cross.parse(["--target", LINUX, "--output", "x", "--check", "--dry-run"])

    def test_pkgconfig_stub_answers_only_for_stubbed_libraries(self):
        def code(*args):
            with mock.patch.object(cross.sys, "stdout", io.StringIO()) as out:
                with self.assertRaises(SystemExit) as stop:
                    cross.stub_pkgconfig(*args)
            return stop.exception.code, out.getvalue()
        self.assertEqual(code("--libs", "--cflags", "alsa"), (0, ""))
        self.assertEqual(code("--modversion", "libudev"), (0, "0.0.0-stub\n"))
        self.assertEqual(code("--libs", "openssl")[0], 1)
        self.assertEqual(code("--libs", "alsa", "x11")[0], 1)
        self.assertEqual(code("--libs")[0], 1)

    def test_known_headers_and_wrong_cpu(self):
        path = self.root / "pe"
        for key, cpu in ((ARM, 0x100000c), (INTEL, 0x1000007)):
            path.write_bytes(struct.pack("<IIII", 0xfeedfacf, cpu, 0, 2) + bytes(96))
            self.assertEqual(cross.binary_info(path, key), "Mach-O")
            with self.assertRaises(ValueError):
                cross.binary_info(path, ARM if key == INTEL else INTEL)
        body = bytearray(128)
        body[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<HH", body, 16, 2, 62)
        struct.pack_into("<Q", body, 32, 64)
        struct.pack_into("<HH", body, 54, 56, 1)
        path.write_bytes(body)
        self.assertEqual(cross.binary_info(path, LINUX), "ELF64-static")
        struct.pack_into("<I",body,64,3)
        path.write_bytes(body)
        with self.assertRaises(ValueError):
            cross.binary_info(path, LINUX)
        struct.pack_into("<IIQQQQ", body, 64, 2, 4, 128, 0, 0, 32)
        path.write_bytes(body + struct.pack("<QQQQ", 7, 512, 0, 0))
        self.assertEqual(cross.binary_info(path, LINUX), "ELF64-static")
        path.write_bytes(body + struct.pack("<QQQQ", 1, 512, 0, 0))
        with self.assertRaisesRegex(ValueError, "DT_NEEDED"):
            cross.binary_info(path, LINUX)
        path.write_bytes(body + bytes(16))
        with self.assertRaisesRegex(ValueError, "Truncated"):
            cross.binary_info(path, LINUX)

    def test_delivery_must_be_executable_and_atomic(self):
        src, dst = self.root / "engine.exe", self.root / "pe.exe"
        p = dict(target=WIN, artifact=str(src), output=str(dst))
        write_pe(src, dll=True)
        with self.assertRaises(ValueError):
            cross.deliver(p, {}, False)
        self.assertFalse(dst.exists())
        write_pe(src)
        dst.write_bytes(b"untouched")
        with self.assertRaises(FileExistsError):
            cross.deliver(p, {}, False)
        self.assertEqual(dst.read_bytes(), b"untouched")
        cross.deliver(p, {}, True)
        self.assertEqual(dst.read_bytes(), src.read_bytes())
        self.assertEqual(p["sha256"], hashlib.sha256(dst.read_bytes()).hexdigest())
        self.assertEqual(p["format"], "PE32+")

    def test_inspect_cross_linker_runtime_and_windows_flags(self):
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

    def test_component_pinned_to_installed_toolchain(self):
        rust = self.root / "lib/rustlib"
        rust.mkdir(parents=True)
        manifest = rust / "multirust-channel-manifest.toml"
        target = cross.TARGETS[WIN][0]
        url = "https://static.rust-lang.org/dist/2026-10-15/rust-std-1.99.1-" + target + ".tar.xz"
        content = f'[pkg.rust-std.target.{target}]\nxz_url = "{url}"\nxz_hash = "' + "e"*64 + '"\n'
        manifest.write_text(content)
        self.assertEqual(cross.rust_std(self.root,target,"1.99.1")["url"],url)
        with self.assertRaises(ValueError):
            cross.rust_std(self.root,target,"1.99.0")
        manifest.write_text(content.replace("static.rust-lang.org","example.invalid"))
        with self.assertRaises(ValueError):
            cross.rust_std(self.root,target,"1.99.1")

    def archive(self, suffixes):
        target = cross.TARGETS[INTEL][0]
        path = self.root / "component.xz"
        with tarfile.open(path,"w:xz") as writer:
            for name in suffixes:
                row = tarfile.TarInfo("bundle/rust-std-" + target + "/lib/rustlib/" + target + "/" + name)
                row.size = 3
                writer.addfile(row,io.BytesIO(b"abc"))
        return path, dict(stem="bundle",sha256=cross.sha(path)), target

    def test_std_refuses_bad_archive_and_escaping_paths(self):
        for names in (["lib/libcore-x.rlib"],["lib/../../outside"]):
            f,pin,t = self.archive(names)
            with self.assertRaises(ValueError):
                cross.unpack_std(f,pin,t,self.lab)
            self.assertFalse(cross.has_std(self.lab,t))
        f,pin,t = self.archive(["lib/libstd-x.rlib","lib/libcore-a.rlib","lib/self-contained/crt2.o"])
        with self.assertRaises(ValueError):
            cross.unpack_std(f,dict(pin,sha256="0"*64),t,self.lab)
        cross.unpack_std(f,pin,t,self.lab)
        self.assertTrue(cross.has_std(self.lab,t))
        self.assertTrue((self.lab / "lib/rustlib" / t / "lib/self-contained/crt2.o").is_file())

    def test_component_cache_publishes_verified_bytes_only(self):
        content = b"verified component"
        pin = dict(stem="rust-std-sample", url="https://static.rust-lang.org/example",
                   sha256=hashlib.sha256(content).hexdigest())
        with mock.patch.object(cross.urllib.request, "urlopen",
                               side_effect=[io.BytesIO(b"incomplete"), io.BytesIO(content)]) as fetch, \
             mock.patch.object(cross.sys, "stderr", io.StringIO()):
            with self.assertRaisesRegex(ValueError, "checksum"):
                cross.component_archive(pin, self.lab)
            self.assertEqual(list(self.lab.iterdir()), [])
            path = cross.component_archive(pin, self.lab)
            self.assertEqual(path.read_bytes(), content)
            self.assertEqual(cross.component_archive(pin, self.lab), path)
            path.write_bytes(b"damaged")
            with self.assertRaisesRegex(ValueError, "checksum"):
                cross.component_archive(pin, self.lab)
            self.assertEqual(fetch.call_count, 2)

    def test_registry_seed_prefers_locked_content_and_preserves_home(self):
        registry = self.root / "existing"
        index = registry / "index" / cross.REGISTRY / ".cache" / cross.index_name("cc")
        archive = registry / "cache" / cross.REGISTRY / "cc-1.0.0.crate"
        for f in (index,archive):
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(b"payload")
        package = [("cc", archive.name, cross.sha(archive))]
        self.assertEqual(cross.seed_cargo(self.lab,[registry],package),[])
        archived = self.lab / "registry/cache" / cross.REGISTRY / archive.name
        self.assertEqual(archived.read_bytes(),archive.read_bytes())
        archived.write_bytes(b"private edit")
        self.assertEqual(archive.read_bytes(),b"payload")
        with self.assertRaises(ValueError):
            cross.seed_cargo(self.lab,[registry],package)

    def test_lock_excludes_the_second_writer(self):
        with cross.exclusive(self.lab):
            with self.assertRaises(ValueError):
                with cross.exclusive(self.lab):
                    self.fail("parallel cache writer admitted")

    def test_build_has_no_ambient_network(self):
        p = dict(output=str(self.root / "pe"),artifact="/absent",std={"ready":False})
        with mock.patch.object(cross, "plan", return_value=p), \
             mock.patch.object(cross.urllib.request, "urlopen") as fetch:
            with self.assertRaisesRegex(ValueError,"bootstrap"):
                cross.build(self.options(INTEL))
            fetch.assert_not_called()

    def test_target_wrappers_and_private_build_environment(self):
        triple, arch = cross.TARGETS[WIN]
        p = dict(target=WIN, triple=triple, tools=dict(zigTarget=arch), jobs=1,
                 std=dict(component=True, root=str(self.root / "std")))
        unsafe = dict(RUSTC="other", RUSTFLAGS="--other", CARGO_ENCODED_RUSTFLAGS="--other",
                      CARGO_TARGET_DIR="other", RUSTC_WRAPPER="wrapper", CARGO_NET_OFFLINE="false")
        with mock.patch.dict(cross.os.environ, unsafe), \
             mock.patch.object(cross.shutil, "which", return_value="/test/tools/zig"), \
             mock.patch.object(cross.release_env, "tool_environment", side_effect=dict):
            env = cross.environment(p)
        for key in ("CARGO_HOME", "CARGO_TARGET_DIR", "ZIG_GLOBAL_CACHE_DIR", "ZIG_LOCAL_CACHE_DIR",
                    "CC_x86_64_pc_windows_gnu", "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER"):
            self.assertIn(self.lab, Path(env[key]).parents)
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
        self.assertEqual(env["CARGO_BUILD_JOBS"], "1")
        self.assertNotIn("RUSTC", env)
        self.assertNotIn("RUSTC_WRAPPER", env)
        flags = env["CARGO_ENCODED_RUSTFLAGS"].split(cross.release_env.SEP)
        self.assertNotIn("--other", flags)
        self.assertIn("--sysroot=" + str(self.root / "std"), flags)
        self.assertTrue(any(s.startswith("-Cdlltool=") for s in flags))
        self.assertEqual(env["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"], "1")
        self.assertNotIn("-Clink-arg=-Wl,-Brepro", flags)
        # The player's bytes depend on neither the clock nor the job count.
        with mock.patch.dict(cross.os.environ, unsafe), \
             mock.patch.object(cross.shutil, "which", return_value="/test/tools/zig"), \
             mock.patch.object(cross.release_env, "tool_environment", side_effect=dict):
            env = cross.environment(dict(p, package="desktop"))
        self.assertNotIn("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", env)
        self.assertIn("-Clink-arg=-Wl,-Brepro", env["CARGO_ENCODED_RUSTFLAGS"].split(cross.release_env.SEP))

    def test_zig_adapts_runtime_aliases_without_dropping_linker_protections(self):
        arch = cross.TARGETS[WIN][1]
        tool = str((self.root / "zig").resolve())
        args = ["-Wl,--dynamicbase", "-lstdc++", "-lmsvcrt", "-l:libpthread.a",
                "-Wl,--nxcompat", "-Wl,--high-entropy-va", "-Wl,--stack,8388608"]
        with mock.patch.object(cross.shutil, "which", return_value=tool), \
             mock.patch.object(cross.os, "execv") as run:
            cross.run_zig(tool, arch, "link", *args)
            call = run.call_args[0][1]
        self.assertEqual(call[:4], [tool, "cc", "-target", arch])
        self.assertIn("-lc++", call)
        self.assertNotIn("-lmsvcrt", call)
        self.assertNotIn("-l:libpthread.a", call)
        self.assertTrue(all(a in call for a in args if a.startswith("-Wl")))

    def test_a_dll_export_list_reaches_zig_as_an_input_file(self):
        arch = cross.TARGETS[WIN][1]
        tool = str((self.root / "zig").resolve())
        args = ["-Wl,/tmp/rustcX/list.def", "-Wl,--nxcompat", "-Wl,-Map,out.def", "-shared"]
        with mock.patch.object(cross.shutil, "which", return_value=tool), \
             mock.patch.object(cross.os, "execv") as run:
            cross.run_zig(tool, arch, "link", *args)
            call = run.call_args[0][1]
        self.assertIn("/tmp/rustcX/list.def", call)
        self.assertNotIn("-Wl,/tmp/rustcX/list.def", call)
        # Only a lone file name: other -Wl arguments pass as they are.
        self.assertIn("-Wl,--nxcompat", call)
        self.assertIn("-Wl,-Map,out.def", call)

    def test_windows_crate_import_libraries_are_named_by_path(self):
        arch = cross.TARGETS[WIN][1]
        tool = str((self.root / "zig").resolve())
        lib = self.root / "lib"
        lib.mkdir()
        for name in ("libwindows.0.52.0.a", "libwinapi_user32.a"):
            (lib / name).write_bytes(b"!<arch>\n")
        args = ["-L", str(lib), "-lwindows.0.52.0", "-lwinapi_user32", "-lwinapi_missing", "-lkernel32"]
        with mock.patch.object(cross.shutil, "which", return_value=tool), \
             mock.patch.object(cross.os, "execv") as run:
            cross.run_zig(tool, arch, "link", *args)
            call = run.call_args[0][1]
        self.assertIn(str(lib / "libwindows.0.52.0.a"), call)
        self.assertIn(str(lib / "libwinapi_user32.a"), call)
        # Absent archives and system libraries stay as they were.
        self.assertIn("-lwinapi_missing", call)
        self.assertIn("-lkernel32", call)

    def test_cc_rs_target_is_translated_once_for_c_and_cpp(self):
        tool = str((self.root / "zig").resolve())
        for target in (WIN, LINUX):
            triple, arch = cross.TARGETS[target]
            for mode in ("cc", "c++"):
                with mock.patch.object(cross.shutil, "which", return_value=tool), \
                     mock.patch.object(cross.os, "execv") as run:
                    cross.run_zig(tool, arch, mode, "-O3", "--target=" + triple, "-c", "input.c")
                    run.assert_called_once_with(tool, [tool, mode, "-target", arch, "-O3", "-c", "input.c"])

    def test_unconfigured_destination_is_not_written_on_failed_compile(self):
        output = self.root / "pe"
        output.write_bytes(b"old application")
        p = dict(output=str(output),artifact="/uncommitted",std={"ready":True},
                 command=["cargo","build"],lockSha256=cross.sha(cross.ROOT/"Cargo.lock"))
        failure = cross.subprocess.CalledProcessError(1, ["cargo"])
        with mock.patch.object(cross,"plan",return_value=p), \
             mock.patch.object(cross,"environment",return_value={"CARGO_HOME":str(self.lab)}), \
             mock.patch.object(cross,"seed_cargo",return_value=[]), \
             mock.patch.object(cross,"seed_pinned",return_value=[]), \
             mock.patch.object(cross.subprocess,"run",side_effect=failure):
            with self.assertRaises(cross.subprocess.CalledProcessError):
                cross.build(self.options(ARM, "--replace"))
        self.assertEqual(output.read_bytes(), b"old application")

    def test_changed_lock_and_existing_link_abort_delivery(self):
        output = self.root / "pe"
        old = self.root / "other"
        old.write_bytes(b"untouched")
        output.symlink_to(old)
        p = dict(output=str(output), artifact="/uncommitted", std={"ready": True},
                 command=["cargo", "build"], lockSha256="0" * 64)
        with mock.patch.object(cross, "plan", return_value=p), \
             mock.patch.object(cross, "environment", return_value={"CARGO_HOME": str(self.lab)}), \
             mock.patch.object(cross, "seed_cargo", return_value=[]), \
             mock.patch.object(cross, "seed_pinned", return_value=[]), \
             mock.patch.object(cross.subprocess, "run") as run, \
             mock.patch.object(cross, "deliver") as deliver:
            with self.assertRaisesRegex(ValueError, "Output already exists"):
                cross.build(self.options(ARM, "--replace"))
            self.assertEqual(old.read_bytes(), b"untouched")
            run.assert_not_called()
            p["output"] = str(old)
            with self.assertRaisesRegex(ValueError, "Cargo.lock changed"):
                cross.build(self.options(ARM, "--replace"))
            run.assert_called_once()
            deliver.assert_not_called()
        self.assertEqual(old.read_bytes(), b"untouched")


def windows_linkage(binary):
    """Inspect compiler runtime imports and linker flags in our PE32+ builds."""
    data = binary.read_bytes()
    pe = struct.unpack_from("<I", data, 60)[0]
    header = pe + 24
    sections = header + struct.unpack_from("<H", data, pe + 20)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]

    def offset(rva):
        for i in range(count):
            start, size, position = struct.unpack_from("<III", data, sections + 40 * i + 12)
            if start <= rva < start + size:
                return position + rva - start
        raise ValueError("Unmapped Windows import table address")

    directory, length = struct.unpack_from("<II", data, header + 120)
    base = offset(directory)
    cross.require(0 < length <= 65536 and base + length <= len(data), "Bad PE imports")
    dlls = set()
    for pos in range(base, base + length - 19, 20):
        name = struct.unpack_from("<I", data, pos + 12)[0]
        if not name:
            break
        start = offset(name)
        lib = data[start:data.index(b"\0", start, start + 256)].decode("ascii").lower()
        cross.require(not lib.startswith(("libgcc", "libstdc++", "libwinpthread", "libc++", "vcruntime", "msvcp")),
                      "Unsatisfied compiler runtime DLL: " + lib)
        dlls.add(lib)
    cross.require("kernel32.dll" in dlls, "Missing system imports")
    flags = struct.unpack_from("<H", data, header + 70)[0]
    cross.require(flags & 0x160 == 0x160, "Expected high-entropy ASLR, dynamic base and NX")
    return dict(libraries=sorted(dlls), highEntropy=True, dynamicBase=True, nx=True)


def inspect_binary(name, path):
    fmt = cross.binary_info(path, name)
    if name == WIN:
        linkage = windows_linkage(path)
    elif name == LINUX:
        linkage = dict(interpreter=False, libraries=[])
    else:
        outputs = cross.read(["otool", "-L", str(path.resolve())]).splitlines()[1:]
        libraries = [line.split(" (", 1)[0].strip() for line in outputs]
        cross.require(libraries and all(s.startswith(("/usr/lib/", "/System/Library/"))
                                        for s in libraries), "Unexpected Mac library reference")
        linkage = dict(libraries=libraries)
    return dict(target=name, format=fmt, bytes=path.stat().st_size,
                sha256=cross.sha(path), **linkage)


def probe(name):
    """Link Rust to C and C++ using the exact target wrappers, without Cargo."""
    spec = cross.parse(["--target", name, "--output", str(cross.LAB / "probe")])
    p = cross.plan(spec)
    cross.require(p["std"]["ready"], "Use --prepare-only --bootstrap for this target first")
    triple = p["triple"]
    suffix = triple.replace("-", "_")
    with cross.exclusive(cross.LAB):
        env = cross.environment(p)
        work = cross.LAB / "probes" / name
        work.mkdir(parents=True, exist_ok=True)
        binary = work / ("hello.exe" if name == WIN else "hello")
        native = triple == p["host"]
        (work / "sample.c").write_text(
            "#include <stdint.h>\nuint32_t add(uint32_t v) { return 21 + v; }\n")
        (work / "sample.cpp").write_text(
            '#include <vector>\nextern "C" unsigned int count(unsigned int n) {\n'
            "    std::vector<int> cells(n);\n    return (unsigned int)cells.size();\n}\n")
        (work / "main.rs").write_text(
            'unsafe extern "C" { fn add(v:u32)->u32; fn count(n:u32)->u32; }\n'
            'fn main() { assert_eq!(unsafe { add(count(21)) }, 42); println!("ok"); }\n')

        def run(*cmd):
            cross.subprocess.run(cmd, cwd=work, env=env, check=True, stdout=sys.stderr)

        run(env["CC_" + suffix], "-O2", "-c", "sample.c", "-o", "c.o")
        run(env["CXX_" + suffix], "-O2", "-std=c++11", "-c", "sample.cpp", "-o", "cpp.o")
        run(env.get("AR_" + suffix, "ar"), "rcs", "libsample.a", "c.o", "cpp.o")
        cx = "stdc++" if "zigTarget" in p["tools"] else "c++"
        linker = env["CARGO_TARGET_" + suffix.upper() + "_LINKER"]
        flags = env["CARGO_ENCODED_RUSTFLAGS"].split(cross.release_env.SEP)
        run("rustc", "--edition=2024", "--target", triple, *flags, "-Clinker=" + linker,
            "-Ccodegen-units=1", "-Cstrip=symbols", "-Cpanic=abort", "-L", "native=.",
            "-lstatic=sample", "-l" + cx, "main.rs", "-o", str(binary))
        report = inspect_binary(name, binary)
        if native:
            run(str(binary))
        print(json.dumps(dict(report, ran=native)))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--inspect"]:
        if len(sys.argv) != 4 or sys.argv[2] not in cross.TARGETS:
            raise SystemExit("--inspect requires a target name and executable path")
        print(json.dumps(inspect_binary(sys.argv[2], Path(sys.argv[3]))))
    elif sys.argv[1:2] == ["--probe"]:
        if len(sys.argv) != 3 or sys.argv[2] not in cross.TARGETS:
            raise SystemExit("--probe requires a target name")
        probe(sys.argv[2])
    else:
        unittest.main()
