"""Cross-platform Dawn build tests (scripts/dawn_build.py & scripts/wgpu.sh): zero Rust, no local paths."""
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import dawn_apple
import dawn_build
import native_libraries
import release_env

NAME = "Jörg Doe".encode()


def _make_dummy_dawn_archive(work_dir, target, archive_path):
    """Compile a tiny valid static library and pack it into a Dawn-layout .tar.gz."""
    entry = dawn_build.ARTIFACTS[target]
    name = entry["name"]
    family = dawn_build.platform_family(target)
    staging = work_dir / "stage"
    sdk = staging / name
    (sdk / "include/webgpu").mkdir(parents=True)
    (sdk / "include/src/tint").mkdir(parents=True)
    (sdk / "lib").mkdir(parents=True)
    (sdk / "include/webgpu/webgpu_cpp.h").write_text("// minimal synthetic header\n", encoding="utf-8")

    stub_src = work_dir / "dawn_stub.cpp"
    stub_src.write_text('extern "C" int dawn_stub_symbol() { return 42; }\n', encoding="utf-8")
    lib_path = sdk / entry["dawn_lib"]

    if family == "windows":
        cl, lib_exe, vc_env = dawn_build.discover_msvc()
        obj = work_dir / "dawn_stub.obj"
        subprocess.run(
            [cl, "/nologo", "/c", "/std:c++20", "/O2", "/MD", "/GR-",
             "/experimental:deterministic", f"/pathmap:{work_dir}=/stub",
             f"/Fo{obj.name}", stub_src.name],
            cwd=work_dir, env=vc_env, check=True, stdout=subprocess.DEVNULL,
        )
        subprocess.run(
            [lib_exe, "/nologo", "/Brepro", f"/OUT:{lib_path}", obj.name],
            cwd=work_dir, env=vc_env, check=True, stdout=subprocess.DEVNULL,
        )
    elif family == "macos":
        obj = work_dir / "dawn_stub.o"
        subprocess.run(
            ["xcrun", "clang++", "-std=c++20", "-arch", entry["arch"],
             f"-ffile-prefix-map={work_dir}=/stub", "-c", str(stub_src), "-o", str(obj)],
            check=True,
        )
        subprocess.run(
            ["xcrun", "libtool", "-static", "-no_warning_for_no_symbols", str(obj), "-o", str(lib_path)],
            check=True, env={**os.environ, "ZERO_AR_DATE": "1"},
        )
    else:
        cxx, ar = dawn_build.discover_linux_toolchain()
        obj = work_dir / "dawn_stub.o"
        subprocess.run(
            [cxx, "-std=c++20", "-fPIC", f"-ffile-prefix-map={work_dir}=/stub",
             "-c", str(stub_src), "-o", str(obj)],
            check=True,
        )
        subprocess.run(
            [ar, "rcs", str(lib_path), str(obj)],
            check=True, env={**os.environ, "ZERO_AR_DATE": "1"},
        )

    with tarfile.open(archive_path, "w:gz") as box:
        box.add(sdk, arcname=name)
    return hashlib.sha256(archive_path.read_bytes()).hexdigest()


class DawnBuildMetadata(unittest.TestCase):
    def test_all_platforms_pinned_with_valid_sha256(self):
        self.assertEqual(
            set(dawn_build.ARTIFACTS.keys()),
            {"macos-arm64", "macos-x64", "linux-x64", "windows-x64"},
        )
        for target, entry in dawn_build.ARTIFACTS.items():
            self.assertIn(dawn_build.REVISION, entry["name"], target)
            self.assertIn(dawn_build.RELEASE, entry["url"], target)
            self.assertRegex(entry["sha256"], r"^[0-9a-f]{64}$", target)
            expected_out = "pe_wgpu.lib" if target.startswith("windows") else "libpe_wgpu.a"
            self.assertEqual(entry["output"], expected_out, target)
        # dawn_apple remains a compatible macos-arm64 wrapper.
        self.assertEqual(dawn_apple.ARTIFACT, dawn_build.ARTIFACTS["macos-arm64"])
        self.assertEqual(dawn_apple.REVISION, dawn_build.REVISION)

    def test_sources_for_selects_only_target_platform_shim(self):
        with tempfile.TemporaryDirectory() as td:
            src = Path(td)
            for name in (
                "device.cpp", "commands.cpp", "objects.cpp", "pipelines.cpp",
                "submission.cpp", "timestamps.cpp", "wgsl.cpp",
                *dawn_build.SURFACE_SHIM.values(), *dawn_build.RT_SHIM.values(), *dawn_build.VIDEO_SHIM.values(),
            ):
                (src / name).write_text("// stub\n", encoding="utf-8")

            expected_shared = [
                "commands.cpp", "device.cpp", "objects.cpp", "pipelines.cpp",
                "submission.cpp", "timestamps.cpp", "wgsl.cpp",
            ]
            for target in ("macos-arm64", "macos-x64", "windows-x64", "linux-x64"):
                family = dawn_build.platform_family(target)
                shims = [names[family] for names in (dawn_build.SURFACE_SHIM, dawn_build.RT_SHIM, dawn_build.VIDEO_SHIM)]
                picked = [p.name for p in dawn_build.sources_for(target, source=src)]
                self.assertEqual(picked, [*expected_shared, *shims], target)

    def test_platform_headers_verified_and_tamper_rejected(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            includes = base / "sdk-include"
            includes.mkdir()
            source = base / "src"
            dst = source / "include/dawn/platform"
            dst.mkdir(parents=True)
            for name in dawn_build.PLATFORM_HEADERS:
                shutil.copyfile(ROOT / "ffi/wgpu/dawn/include/dawn/platform" / name, dst / name)
            dawn_build.platform_headers(includes, source=source)

            tampered = dst / "DawnPlatform.h"
            tampered.write_bytes(tampered.read_bytes() + b"\n// tampered\n")
            with self.assertRaisesRegex(ValueError, "does not match the Dawn platform API"):
                dawn_build.platform_headers(includes, source=source)

    def test_kit_rejects_mismatched_archive_hash(self):
        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "bad.tar.gz"
            bad.write_bytes(b"not-a-real-dawn-archive")
            with patch.dict(os.environ, {"PSYCHOENGINE_DAWN_ARCHIVE": str(bad)}):
                with self.assertRaisesRegex(ValueError, "does not match"):
                    dawn_build.kit("windows-x64")

    def test_zero_cargo_or_rust_in_wgpu_scripts(self):
        self.assertFalse((ROOT / "ffi/wgpu/native").exists())
        self.assertFalse((ROOT / "scripts/wgpu_notices.py").exists())
        for rel in ("scripts/wgpu.sh", "scripts/dawn_build.py", "scripts/dawn_apple.py"):
            text = (ROOT / rel).read_text(encoding="utf-8")
            self.assertNotIn("ffi/wgpu/native", text, rel)
            self.assertIsNone(re.search(r"\bcargo\b", text, re.I), rel)
            self.assertNotIn("Cargo.toml", text, rel)

    def test_windows_dawn_build_compiles_in_parallel_with_deterministic_lib_order(self):
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            source = base / "src"
            work = base / "work"
            sdk = work / "sdk"
            includes = sdk / "include"
            (sdk / "lib").mkdir(parents=True)
            (sdk / "lib/webgpu_dawn.lib").write_bytes(b"dawn")
            source.mkdir()
            includes.mkdir()
            sources = []
            for name in ("a.cpp", "b.cpp", "c.cpp", "d.cpp"):
                p = source / name
                p.write_text(f"int fn_{p.stem}() {{ return 0; }}\n", encoding="utf-8")
                sources.append(p)
            result = work / "pe_wgpu.lib"

            lib_cmds = []
            compile_calls = []

            def fake_run(*args, cwd=None, env=None, input_text=None):
                if args[0] == "fake-cl.exe":
                    compile_calls.append(Path(args[-1]).name)
                elif args[0] == "fake-lib.exe":
                    lib_cmds.append(list(args))
                else:
                    raise AssertionError(args)

            with patch.object(dawn_build, "discover_msvc", return_value=("fake-cl.exe", "fake-lib.exe", {})), \
                    patch.object(dawn_build, "run", side_effect=fake_run):
                dawn_build._build_windows(
                    dawn_build.ARTIFACTS["windows-x64"],
                    sources, base, source, sdk, includes, work, result,
                )

            self.assertEqual(sorted(compile_calls), ["a.cpp", "b.cpp", "c.cpp", "d.cpp"])
            self.assertEqual(len(lib_cmds), 1)
            objs = [a for a in lib_cmds[0] if a.endswith(".obj")]
            self.assertEqual(objs, ["a.obj", "b.obj", "c.obj", "d.obj"])


class DawnBuildLocalPathScrubbing(unittest.TestCase):
    def setUp(self):
        self.target = native_libraries.here()
        if self.target not in dawn_build.ARTIFACTS:
            self.skipTest(f"No Dawn toolchain configured for host {self.target}")
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.home = self.base / os.fsdecode(NAME)
        self.root = self.home / "my games" / "engine"
        self.source = self.root / "ffi/wgpu/dawn"
        self.output_dir = self.root / "ffi/wgpu/lib"
        (self.source / "include/dawn/platform").mkdir(parents=True)
        for name in dawn_build.PLATFORM_HEADERS:
            shutil.copyfile(
                ROOT / "ffi/wgpu/dawn/include/dawn/platform" / name,
                self.source / "include/dawn/platform" / name,
            )
        family = dawn_build.platform_family(self.target)
        (self.source / "device.cpp").write_text(
            '#include "webgpu/webgpu_cpp.h"\n'
            'extern "C" const char* pe_test_place() { return __FILE__; }\n',
            encoding="utf-8",
        )
        for part, names in (("surface", dawn_build.SURFACE_SHIM), ("rt", dawn_build.RT_SHIM), ("video", dawn_build.VIDEO_SHIM)):
            (self.source / names[family]).write_text(
                f'extern "C" int pe_test_{part}() {{ return 1; }}\n',
                encoding="utf-8",
            )
        archive_work = self.base / "archive-build"
        archive_work.mkdir()
        self.archive = self.base / "dawn-synthetic.tar.gz"
        sha = _make_dummy_dawn_archive(archive_work, self.target, self.archive)
        self.artifact = {**dawn_build.ARTIFACTS[self.target], "sha256": sha}

    def test_compiled_library_scrubs_checkout_and_home_paths(self):
        env_patch = {
            "PSYCHOENGINE_DAWN_ARCHIVE": str(self.archive),
            "HOME": str(self.home),
        }
        if os.name == "nt":
            env_patch["USERPROFILE"] = str(self.home)
        with patch.dict(os.environ, env_patch):
            out = dawn_build.build(
                self.target,
                root=self.root,
                source=self.source,
                output_dir=self.output_dir,
                artifact=self.artifact,
            )
        self.assertTrue(out.is_file())
        data = out.read_bytes()
        self.assertNotIn(NAME, data)
        self.assertNotIn(NAME.lower(), data.lower())
        self.assertRegex(data, rb"/psychoengine[/\\]ffi[/\\]wgpu[/\\]dawn[/\\]device\.cpp")

        # Second build with identical inputs hits the stamp without invoking extraction/compiler.
        with patch.dict(os.environ, env_patch), \
                patch.object(dawn_build, "extract", side_effect=AssertionError("should not re-extract")):
            out2 = dawn_build.build(
                self.target,
                root=self.root,
                source=self.source,
                output_dir=self.output_dir,
                artifact=self.artifact,
            )
        self.assertEqual(out2, out)

        # Editing a Dawn source invalidates the stamp and triggers a real rebuild.
        (self.source / "device.cpp").write_text(
            'extern "C" const char* pe_test_dawn_v2() { return __FILE__; }\n',
            encoding="utf-8",
        )
        with patch.dict(os.environ, env_patch):
            out3 = dawn_build.build(
                self.target,
                root=self.root,
                source=self.source,
                output_dir=self.output_dir,
                artifact=self.artifact,
            )
        self.assertIn(b"pe_test_dawn_v2", out3.read_bytes())

    def test_library_embedding_home_path_is_refused(self):
        leaked = self.home.as_posix() + "/leaked_secret"
        (self.source / "device.cpp").write_text(
            f'extern "C" const char* pe_test_leak() {{ return "{leaked}"; }}\n',
            encoding="utf-8",
        )
        env_patch = {
            "PSYCHOENGINE_DAWN_ARCHIVE": str(self.archive),
            "HOME": str(self.home),
        }
        if os.name == "nt":
            env_patch["USERPROFILE"] = str(self.home)
        with patch.dict(os.environ, env_patch):
            with self.assertRaisesRegex(ValueError, "embeds a local machine path"):
                dawn_build.build(
                    self.target,
                    root=self.root,
                    source=self.source,
                    output_dir=self.output_dir,
                    artifact=self.artifact,
                )
        expected = self.output_dir / self.artifact["output"]
        self.assertFalse(expected.exists())


DXC_SEARCH = r"""
#include <windows.h>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>
namespace pe::platform {
std::vector<std::string> runtimeSearchPaths(const uint8_t *dxcPath, size_t dxcLen);
bool prepareD3D12Compiler(uint32_t dx12Compiler, const uint8_t *dxcPath, size_t dxcLen);
}
static unsigned long long readBytes() {
    IO_COUNTERS io{};
    GetProcessIoCounters(GetCurrentProcess(), &io);
    return io.ReadTransferCount;
}
int main(int count, char **values) {
    const std::string dir = count > 1 ? values[1] : "";
    const auto *text = reinterpret_cast<const uint8_t *>(dir.data());
    const auto before = readBytes();
    const auto dirs = pe::platform::runtimeSearchPaths(text, dir.size());
    pe::platform::prepareD3D12Compiler(2, text, dir.size());
    std::printf("read %llu\n", readBytes() - before);
    for (const auto &one : dirs)
        std::printf("dir %s\n", one.c_str());
}
"""


@unittest.skipUnless(os.name == "nt", "DXC is a part of Direct3D 12")
class DxcSearch(unittest.TestCase):
    """Every start of a device looks for DXC, so also every picture of the preview."""

    @classmethod
    def setUpClass(cls):
        library = ROOT / "ffi/wgpu/lib/pe_wgpu.lib"
        cls.dxc = ROOT / "target/native/dxcompiler.dll"
        if not library.is_file() or not cls.dxc.is_file():
            raise unittest.SkipTest("Build the Dawn library and DXC first")
        cls.temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temp.cleanup)
        work = Path(cls.temp.name)
        (work / "search.cpp").write_text(DXC_SEARCH, encoding="utf-8")
        cl, _, env = dawn_build.discover_msvc()
        subprocess.run(
            [cl, "/nologo", "/std:c++20", "/O2", "/MD", "/EHsc", "search.cpp", "/link", str(library),
             "d3d12.lib", "dxgi.lib", "dxguid.lib", "onecore_apiset.lib", "ole32.lib", "user32.lib", "advapi32.lib"],
            check=True, cwd=work, env=env, stdout=subprocess.DEVNULL,
        )
        cls.program = work / "search.exe"

    def search(self, folder):
        env = {k: v for k, v in os.environ.items() if k not in ("PSYCHOENGINE_DXC_DIR", "ENGINE_HOME")}
        lines = subprocess.run([self.program, str(folder)], check=True, capture_output=True, text=True,
                               encoding="utf-8", env=env).stdout.splitlines()
        return int(lines[0].split()[1]), [Path(line[4:]) for line in lines[1:]]

    def folder(self, change=None):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        data = self.dxc.read_bytes()
        (Path(temp.name) / "dxcompiler.dll").write_bytes(change(data) if change else data)
        return Path(temp.name)

    def test_finds_dxc_without_reading_the_whole_file(self):
        folder = self.folder()
        read, dirs = self.search(folder)
        self.assertEqual(dirs[0], folder)
        # The file has 22 MB, and it used to be read twice, together with those of every Windows SDK.
        self.assertLess(read, 1 << 20)

    def test_refuses_an_old_a_strange_and_a_broken_file(self):
        def older(data):
            at = data.rindex(b"\xbd\x04\xef\xfe\x00\x00\x01\x00") + 8
            return data[:at] + (6).to_bytes(2, "little") + (1).to_bytes(2, "little") + data[at + 4:]

        interface = bytes.fromhex("87468b226a5a3047900c9702b2203f54")
        for change in (older, lambda data: data.replace(interface, bytes(16)), lambda data: b"MZ" + bytes(1 << 16)):
            folder = self.folder(change)
            self.assertNotIn(folder, self.search(folder)[1])


class Player(unittest.TestCase):
    def test_a_player_with_the_home_folder_is_refused_with_either_slash(self):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "player"
            file.write_bytes(b"/user/crates")
            release_env.verify(file)
            home = str(Path(os.environ.get("HOME") or Path.home()).absolute())
            for text in {home + os.sep, Path(home).as_posix() + "/"}:
                file.write_bytes(b"\0" + os.fsencode(text) + b"crates\0")
                with self.assertRaisesRegex(ValueError, "absolute local path"):
                    release_env.verify(file)


if __name__ == "__main__":
    unittest.main()
