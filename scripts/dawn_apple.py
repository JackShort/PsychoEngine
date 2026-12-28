#!/usr/bin/env python3
"""Compatibility entry point for the Apple Silicon Dawn WebGPU build.

All desktop platforms (macOS, Linux, Windows) are built by scripts/dawn_build.py.
"""
import subprocess
import sys

from dawn_build import (
    ARTIFACTS,
    PLATFORM_HEADERS,
    RELEASE,
    REVISION,
    SOURCE,
    build as _build,
    kit as _kit,
    platform_headers,
)
from native_libraries import ROOT

ARTIFACT = ARTIFACTS["macos-arm64"]
NAME = ARTIFACT["name"]
OUTPUT = ROOT / "ffi/wgpu/lib" / ARTIFACT["output"]


def kit():
    return _kit("macos-arm64")


def build():
    return _build("macos-arm64")


if __name__ == "__main__":
    try:
        build()
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"Apple WebGPU build failed: {exc}")
