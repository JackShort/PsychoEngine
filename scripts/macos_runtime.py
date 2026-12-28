"""Relocate the reviewed macOS libraries of the player, launcher and compiler.

Only Apple system frameworks remain external. Every copied dependency gets
a fresh local signature after its install names have been rewritten.
"""
from pathlib import Path
import hashlib
import os
import re
import shutil
import subprocess
import tempfile

# The public launcher is also copied to PREFIX/bin. Its target release keeps
# its libraries installed, so no Homebrew path has to survive either launch.
APP_LIBS = {
    "libSDL3": "sdl3",
    "libssl": ("openssl@3", "openssl@4"),
    "libcrypto": ("openssl@3", "openssl@4"),
    "libbrotlidec": "brotli",
    "libbrotlienc": "brotli",
    "libbrotlicommon": "brotli",
}
COMPILER_LIBS = {
    "libclang-cpp": "llvm@22",
    "libLLVM": "llvm@22",
    "libzstd": "zstd",
    **{"liblld" + suffix: "lld@22" for suffix in ("Common", "COFF", "ELF", "MachO", "MinGW", "Wasm")},
}
SYSTEM = ("/usr/lib/", "/System/Library/")


def prefix(package):
    return Path("/opt/homebrew/opt") / package


def _otool(path, flag):
    return subprocess.check_output(["/usr/bin/otool", flag, path], text=True)


def _loads(path):
    libraries = []
    for line in _otool(path, "-L").splitlines()[1:]:
        name = line.strip().partition(" (compatibility version")[0]
        if name and not name.startswith(SYSTEM):
            libraries.append(name)
    if path.suffix == ".dylib":
        identity = _otool(path, "-D").splitlines()[1].strip()
        if identity in libraries:
            libraries.remove(identity)
    return libraries


def _rpaths(path):
    return re.findall(r"cmd LC_RPATH\s+cmdsize \d+\s+path (.*?) \(offset ", _otool(path, "-l"))


def _dependency(name, approved):
    leaf = Path(name).name
    match = re.fullmatch(r"(lib[A-Za-z0-9+-]+)(?:\.([0-9]+)(?:\.[0-9]+)*)?\.dylib", leaf)
    if not match or match[1] not in approved:
        raise ValueError(f"Unreviewed native dependency {name}")
    by_rpath = name == "@rpath/" + leaf
    if not by_rpath and (not Path(name).is_absolute() or ".." in Path(name).parts):
        raise ValueError(f"Unexpected origin of {name}")
    packages = approved[match[1]]
    if isinstance(packages, str):
        packages = (packages,)
    elif match[2]:
        # Resolve the install name's ABI, even if brew's unversioned 'openssl'
        # symlink currently selects another major. Only reviewed versions qualify.
        packages = tuple(p for p in packages if p == f"openssl@{match[2]}")
    found = []
    for package in packages:
        base = prefix(package) / "lib"
        candidate = base / leaf
        if not candidate.is_file() or not candidate.resolve().is_relative_to(base.resolve()):
            continue
        if by_rpath or Path(name).resolve() == candidate.resolve():
            found.append(candidate)
    if len(found) != 1:
        raise ValueError(f"Unexpected origin of {name}: expected exactly one reviewed Homebrew library")
    return found[0]


def _sign(path):
    subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", "--identifier",
                    "org.psychoengine." + path.name.removesuffix(".new"), path],
                   check=True, stderr=subprocess.PIPE)
    subprocess.run(["/usr/bin/codesign", "--verify", "--strict", path], check=True)


def check_local(player, libraries):
    """Each reachable import must be signed and resolvable inside this release."""
    reached = set()
    queue = [player]
    while queue:
        path = queue.pop()
        if _rpaths(path):
            raise ValueError(f"Unexpected search paths in {path.name}")
        subprocess.run(["/usr/bin/codesign", "--verify", "--strict", path], check=True)
        for load in _loads(path):
            name = Path(load).name
            if load != "@loader_path/" + name or name not in libraries:
                raise ValueError(f"Unbundled import {load} in {path.name}")
            if name not in reached:
                reached.add(name)
                queue.append(player.parent / name)
    if libraries != reached:
        raise ValueError("Unreferenced player libraries")


def relocate(binary, *, launcher_version="", compiler=False):
    """Stage and sign the complete closure before publishing any replacement."""
    binary = Path(binary)
    approved = COMPILER_LIBS if compiler else APP_LIBS
    with tempfile.TemporaryDirectory(dir=binary.parent) as work:
        folder = Path(work)
        queued = {binary.name: binary}
        paths = []
        while queued:
            name, source = queued.popitem()
            path = folder / name
            if path.exists():
                continue
            shutil.copyfile(source, path)
            path.chmod(0o755)
            main = name == binary.name
            prefix_path = "@rpath/" if main and launcher_version else "@loader_path/"
            changes = []
            if not main:
                changes += ["-id", "@rpath/" + name]
            for original in _loads(source):
                dep = _dependency(original, approved)
                queued[dep.name] = dep
                changes += ["-change", original, prefix_path + dep.name]
            for rpath in dict.fromkeys(_rpaths(source)):
                changes += ["-delete_rpath", rpath]
            if main and launcher_version:
                changes += ["-add_rpath", "@loader_path/../versions/" + launcher_version + "/bin",
                            "-add_rpath", "@loader_path"]
            if changes:
                subprocess.run(["/usr/bin/install_name_tool", *changes, path], check=True, stderr=subprocess.PIPE)
            if any(not entry.startswith(prefix_path) for entry in _loads(path)):
                raise ValueError(f"Unresolved dependency in {name}")
            if any(not entry.startswith("@loader_path") for entry in _rpaths(path)):
                raise ValueError(f"External library search path in {name}")
            _sign(path)
            paths.append(path)
        if not launcher_version:
            check_local(folder / binary.name, {p.name for p in paths if p.name != binary.name})
        receipts = {}
        for path in paths:
            if path.name != binary.name:
                receipts[path.name] = hashlib.sha256(path.read_bytes()).hexdigest()
                os.replace(path, binary.parent / path.name)
        os.replace(folder / binary.name, binary)
        return dict(sorted(receipts.items()))
