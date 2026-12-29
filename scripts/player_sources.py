#!/usr/bin/env python3
"""Mark the engine and the native player with the sources that decide a picture.

The engine asks a separate program, the native player, to draw previews. Both link the same
worlds, shaders and wire formats, and each is built by its own script. The mark is the SHA-256 of
those sources. The build scripts write it into both programs, the player says it when it starts,
and the engine refuses a player with another one (packages/engine/src/player_sources.blood).

  player_sources.py                       print the digest of this checkout
  player_sources.py mark PROGRAM DIGEST   write the digest into a freshly linked program
  player_sources.py compare PROGRAM       tell whether a program was built from this checkout
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
PLAYER = "player-desktop"
# packages/world/src/player_sources.blood holds this text with 64 zeros behind it.
PREFIX = b"pe-player-sources:"
EMPTY = PREFIX + b"0" * 64
MARK = re.compile(re.escape(PREFIX) + rb"([0-9a-f]{64})(?![0-9a-f])")
# The folders that hold packages. Everything else in a checkout is content or tools.
WORKSPACE = ("pkg", "packages", "plugins", "ffi", "targets")
KINDS = {".blood", ".wgsl", ".c", ".h", ".cpp", ".hpp", ".m", ".mm"}
# Names the graphics library that is linked instead of compiled.
PINS = ("scripts/dawn_build.py",)
SKIPPED = {"tests", "target", "lib", "node_modules"}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def walk(at):
    """Yield (folder, files) without tests, build outputs, prebuilt libraries and hidden names."""
    for folder, dirs, files in os.walk(at):
        here = Path(folder)
        dirs[:] = sorted(
            d for d in dirs
            if not d.startswith(".") and d not in SKIPPED
            and not (here.name == "vendor" and d.startswith(("macos-", "linux-", "windows-")))
        )
        yield here, sorted(f for f in files if not f.startswith("."))


def packages(root=ROOT):
    """Read the package manifests: name -> (folder, names of the packages it links)."""
    found = {}
    for top in WORKSPACE:
        for folder, files in walk(Path(root) / top):
            if "package.blood" not in files:
                continue
            path = folder / "package.blood"
            text = re.sub(r"//.*", "", path.read_text(encoding="utf-8"))
            text = re.sub(r"\btest_deps\s*:\s*\[[^\]]*\]", "", re.sub(r"\bcaps\s*:\s*\[[^\]]*\]", "", text))
            name = re.search(r'\bname\s*:\s*"([^"]+)"', text)
            require(name, f"{path} has no package name")
            links = re.findall(r'\bDep\s*\{\s*name\s*:\s*"([^"]+)"', text)
            found[name[1]] = (folder, links)
    return found


def linked(root=ROOT, package=PLAYER):
    """List the folders of a package and of everything it links."""
    known = packages(root)
    folders, waiting = {}, [package]
    while waiting:
        name = waiting.pop()
        if name in folders:
            continue
        require(name in known, f"No package '{name}' in {root}")
        folders[name], links = known[name]
        waiting += links
    return sorted(folders.values())


def names(root=ROOT, package=PLAYER):
    root = Path(root)
    found = {rel for rel in PINS if (root / rel).is_file()}
    for top in linked(root, package):
        for folder, files in walk(top):
            found |= {
                (folder / f).relative_to(root).as_posix()
                for f in files
                if Path(f).suffix in KINDS and not f.endswith("_tests.blood")
            }
    return sorted(found, key=str.encode)


def digest(root=ROOT, package=PLAYER):
    """SHA-256 over the path and content of each source. Times, line ends and rebuilds do not count."""
    state = hashlib.sha256()
    for name in names(root, package):
        content = hashlib.sha256((Path(root) / name).read_bytes().replace(b"\r\n", b"\n")).hexdigest()
        state.update(f"{name}\0{content}\n".encode())
    return state.hexdigest()


def read(program):
    """Return the digest a program was marked with, or None."""
    found = {m[1].decode() for m in MARK.finditer(Path(program).read_bytes())} - {"0" * 64}
    require(len(found) < 2, f"{Path(program).name} carries more than one source mark")
    return found.pop() if found else None


def mark(program, sources, root=ROOT):
    """Write the digest that was taken before the compiler ran into the program it made."""
    program = Path(program)
    require(re.fullmatch(r"[0-9a-f]{64}", sources) and sources != "0" * 64, f"Not a source digest: {sources!r}")
    require(digest(root) == sources, "The player's source changed during the build. Run it again")
    data = program.read_bytes()
    require(EMPTY in data, f"{program.name} has no place for its source mark")
    # The compiler may share its output with its cache, so the marked program is a new file.
    fresh = program.with_name(program.name + ".marked")
    fresh.write_bytes(data.replace(EMPTY, PREFIX + sources.encode()))
    shutil.copymode(program, fresh)
    os.replace(fresh, program)


def compare(program, root=ROOT):
    """Return "same", "other", "none" (never marked) or "missing"."""
    if not Path(program).is_file():
        return "missing"
    said = read(program)
    return "none" if said is None else "same" if said == digest(root) else "other"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command")
    one = commands.add_parser("mark")
    one.add_argument("program", type=Path)
    one.add_argument("digest")
    two = commands.add_parser("compare")
    two.add_argument("program", type=Path)
    args = parser.parse_args()
    if args.command == "mark":
        mark(args.program, args.digest)
    elif args.command == "compare":
        print(compare(args.program))
    else:
        print(digest())


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit("Source mark failed: " + str(error))
