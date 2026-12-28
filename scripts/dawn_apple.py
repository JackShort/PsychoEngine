#!/usr/bin/env python3
"""Build the macOS WebGPU binding with the official arm64 Dawn distribution.

The engine decodes commands in Venom. These objects bind individual WebGPU
operations and Apple surfaces. This build neither invokes nor links Rust.
"""
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

from native_libraries import ROOT, archive, digest

REVISION = "2dbf4a96a139011949c7c57d096c4302482131f5"
RELEASE = "v20261225.195847"
NAME = f"Dawn-{REVISION}-macos-latest-Release"
ARTIFACT = {
    "url": f"https://github.com/google/dawn/releases/download/{RELEASE}/{NAME}.tar.gz",
    "sha256": "bf50b43a5d7cc0d0b3323d0e2ebc284a6643a5658dd88c5ce09109411b377751",
}
SOURCE = ROOT / "ffi/wgpu/dawn"
OUTPUT = ROOT / "ffi/wgpu/lib/libpe_wgpu.a"


# Upstream macOS SDK archives can omit the two public Platform declarations.
# The fallback headers are unmodified from https://github.com/google/dawn/tree/
# 2dbf4a96a139011949c7c57d096c4302482131f5/include/dawn/platform
# and retain their upstream BSD notices. Keep them in step with the library.
PLATFORM_HEADERS = {
    "DawnPlatform.h": "e40a208fde1c27520d15515655ad48a0fc7f84e6cd344644b9debf0cb32277e7",
    "dawn_platform_export.h": "8a4572e603a646777c230d25ba4141bc2112ed80ab37cf5f00c5b48b370a8f53",
}


def platform_headers(includes):
    for name, expected in PLATFORM_HEADERS.items():
        relative = Path("dawn/platform") / name
        header = includes / relative
        if not header.is_file():
            header = SOURCE / "include" / relative
        if not header.is_file() or digest(header) != expected:
            raise ValueError(f"{header} does not match the Dawn platform API for {REVISION}")


def kit():
    explicit = os.environ.get("PSYCHOENGINE_DAWN_ARCHIVE")
    if explicit:
        path = Path(explicit)
        if not path.is_file() or digest(path) != ARTIFACT["sha256"]:
            raise ValueError(f"{path} does not match {NAME}")
        return path
    library = os.environ.get("PSYCHOENGINE_LIBRARIES")
    return archive(ARTIFACT, Path(library) if library else None, os.environ.get("PE_OFFLINE") == "1")


def run(*args):
    subprocess.run(args, check=True, env={**os.environ, "ZERO_AR_DATE": "1"})


def build():
    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        raise ValueError("The Apple WebGPU target requires macOS on Apple Silicon")
    path = kit()
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".dawn-", dir=OUTPUT.parent) as temp:
        work = Path(temp)
        run("tar", "-xzf", path, "-C", work, f"{NAME}/include", f"{NAME}/lib")
        sdk = work / NAME
        includes = sdk / "include"
        platform_headers(includes)
        lib = sdk / "lib"
        objects = []
        for src in sorted(SOURCE.glob("*.mm")):
            obj = work / f"{src.stem}.o"
            run("xcrun", "clang++", "-std=c++20", "-fno-rtti", "-arch", "arm64", "-mmacosx-version-min=26.0",
                "-fobjc-arc", "-fvisibility=hidden", "-O2", "-DNDEBUG", "-Wall", "-Wextra",
                f"-ffile-prefix-map={ROOT}=/psychoengine", f"-ffile-prefix-map={sdk}=/dawn",
                "-DDAWN_HAVE_UTILS_BUILD_CONFIG=1", "-I", SOURCE,
                "-I", includes, "-I", includes / "src/tint", "-I", SOURCE / "include", "-c", src, "-o", obj)
            objects.append(obj)
        result = work / OUTPUT.name
        run("xcrun", "libtool", "-static", "-no_warning_for_no_symbols",
            *objects, lib / "libwebgpu_dawn.a", "-o", result)
        if os.fsencode(ROOT) in result.read_bytes():
            raise ValueError("WebGPU library embeds the checkout path")
        if not OUTPUT.is_file() or digest(OUTPUT) != digest(result):
            result.replace(OUTPUT)


if __name__ == "__main__":
    try:
        build()
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Apple WebGPU build failed: {exc}")
