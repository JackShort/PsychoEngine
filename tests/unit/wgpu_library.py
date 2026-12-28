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
                "surface_apple.mm", "surface_win32.cpp", "surface_linux.cpp",
            ):
                (src / name).write_text("// stub\n", encoding="utf-8")

            expected_shared = [
                "commands.cpp", "device.cpp", "objects.cpp", "pipelines.cpp",
                "submission.cpp", "timestamps.cpp", "wgsl.cpp",
            ]
            for target, shim in (
                ("macos-arm64", "surface_apple.mm"),
                ("macos-x64", "surface_apple.mm"),
                ("windows-x64", "surface_win32.cpp"),
                ("linux-x64", "surface_linux.cpp"),
            ):
                picked = [p.name for p in dawn_build.sources_for(target, source=src)]
                self.assertEqual(picked, [*expected_shared, shim], target)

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
        shim = dawn_build.SURFACE_SHIM[family]
        (self.source / "device.cpp").write_text(
            '#include "webgpu/webgpu_cpp.h"\n'
            'extern "C" const char* pe_test_place() { return __FILE__; }\n',
            encoding="utf-8",
        )
        (self.source / shim).write_text(
            'extern "C" int pe_test_surface() { return 1; }\n',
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
