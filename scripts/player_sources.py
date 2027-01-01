#!/usr/bin/env python3
"""Mark the engine and its players with the sources that decide a picture.

Two programs draw for the engine: the native player and the browser player. They link the same
worlds, shaders and wire formats as the engine, and each is built by its own script. The mark of a
player is the SHA-256 of its sources. The build scripts write it into that player and into the
engine, which carries the marks of both. The engine refuses a player with another mark than its own
(packages/engine/src/player_sources.blood).

  player_sources.py                        print the digests of this checkout
  player_sources.py mark PROGRAM DIGESTS   write them into a freshly linked engine
  player_sources.py compare PROGRAM        tell whether a program was built from this checkout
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
DESKTOP_ENTRY = "player-desktop-bin"
WEB_PLAYER = "player-web"
# packages/world/src/player_sources.blood holds these texts with 64 zeros behind each. A program
# has a place for a mark if it reads it: the engine for both, a player for its own.
PREFIXES = {PLAYER: b"pe-player-sources:", WEB_PLAYER: b"pe-web-player-sources:"}
# A linker lets a text share the end of a longer one. Only a text that ends with these words could
# share the zeros in front of them, so writing a mark changes no other text of the program.
CLOSING = b":end-of-player-sources"
NO_DIGEST = "0" * 64
DIGEST = re.compile(r"[0-9a-f]{64}")
# The folders that hold packages. Everything else in a checkout is content or tools.
WORKSPACE = ("pkg", "packages", "plugins", "ffi", "targets")
KINDS = {".blood", ".wgsl", ".c", ".h", ".cpp", ".hpp", ".m", ".mm"}
# Code from outside the packages. The first names the graphics library that is linked instead of
# compiled, the second is linked into the browser player with threads. The engine compares the
# player's JavaScript with its own web folder, so that needs no mark.
PINS = {PLAYER: ("scripts/dawn_build.py",), WEB_PLAYER: ("scripts/wasm_threads.ll",)}
# Files that carry shaders as text, some of them in several parts.
SHADER_TEXTS = re.compile(
    r"/src/(wgsl_\w+|shader_files|shaders_text|particle_shader_files|cloud_text\w*|storm_text|game_material_(texts|stdlib)\w*)\.blood$")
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


def manifest(path, text):
    """Read the same dependency set from a package on disk or a generated overlay."""
    text = re.sub(r"//.*", "", text)
    text = re.sub(r"\btest_deps\s*:\s*\[[^\]]*\]", "", re.sub(r"\bcaps\s*:\s*\[[^\]]*\]", "", text))
    name = re.search(r'\bname\s*:\s*"([^"]+)"', text)
    require(name, f"{path} has no package name")
    links = re.findall(r'\bDep\s*\{\s*name\s*:\s*"([^"]+)"', text)
    return name[1], links


def packages(root=ROOT):
    """Read the package manifests: name -> (folder, names of the packages it links)."""
    found = {}
    for top in WORKSPACE:
        for folder, files in walk(Path(root) / top):
            if "package.blood" not in files:
                continue
            path = folder / "package.blood"
            name, links = manifest(path, path.read_text(encoding="utf-8"))
            found[name] = (folder, links)
    return found


def linked(root=ROOT, package=PLAYER, tops=()):
    """List the folders of a package, of all packages below `tops`, and of everything they link."""
    known = packages(root)
    folders, waiting = {}, [package]
    waiting += [name for name, (folder, _) in known.items() if folder.relative_to(root).parts[0] in tops]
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
    found = {rel for rel in PINS.get(package, ()) if (root / rel).is_file()}
    # The compatibility mark still says player-desktop. A split checkout
    # runs the shipping wrapper and its transitive dependencies too. Keep
    # author-only code out of the game's identity.
    entry = DESKTOP_ENTRY if package == PLAYER and (root / "targets" / DESKTOP_ENTRY / "package.blood").is_file() else package
    for top in linked(root, entry):
        for folder, files in walk(top):
            found |= {
                (folder / f).relative_to(root).as_posix()
                for f in files
                if Path(f).suffix in KINDS and not f.endswith("_tests.blood")
            }
    return sorted(found, key=str.encode)


def digest(root=ROOT, package=PLAYER, *, observe=None):
    """SHA-256 over the path and content of each source. Times, line ends and rebuilds do not count."""
    state = hashlib.sha256()
    for name in names(root, package):
        raw = (Path(root) / name).read_bytes()
        if observe is not None:
            observe(name, raw)
        # The compiler preserves CRLF inside raw strings. A player built from
        # a converted shader table cannot specialize the same multiline marks
        # as its LF counterpart. Reject it before giving it the same stamp.
        if name.startswith("packages/pe-render-shaders/src/") or SHADER_TEXTS.search(name):
            require(b"\r\n" not in raw, f"{name} contains CRLF. Restore LF line endings in generated shaders before building.")
        content = hashlib.sha256(raw.replace(b"\r\n", b"\n")).hexdigest()
        state.update(f"{name}\0{content}\n".encode())
    return state.hexdigest()


def digests(root=ROOT, packages=tuple(PREFIXES)):
    """What a program has to be marked with: the engine with all, a player with its own."""
    return {package: digest(root, package) for package in packages}


def as_text(sources):
    """The digests as the command line prints and takes them."""
    return "\n".join(f"{package} {said}" for package, said in sources.items())


def from_text(text):
    lines = [line.split() for line in text.splitlines() if line.strip()]
    sources = dict(line for line in lines if len(line) == 2)
    require(len(lines) == len(sources) and sources.keys() == PREFIXES.keys(), f"Not the digests of {' and '.join(PREFIXES)}: {text!r}")
    return sources


def empty(package=PLAYER):
    """The place for a mark, as the compiler leaves it."""
    return PREFIXES[package] + NO_DIGEST.encode() + CLOSING


def found(data, package):
    pattern = re.escape(PREFIXES[package]) + rb"([0-9a-f]{64})(?![0-9a-f])"
    said = {m[1].decode() for m in re.finditer(pattern, data)} - {NO_DIGEST}
    require(len(said) < 2, f"More than one source mark of {package}")
    return said.pop() if said else None


def read(program, package=PLAYER):
    """Return the digest of a player's sources that a program was marked with, or None."""
    return found(Path(program).read_bytes(), package)


def mark(program, sources, root=ROOT):
    """Write the digests that were taken before the compiler ran into the program it made.

    `root` is where the compiler read the sources. None says that it was a private copy, which nobody
    could edit meanwhile.
    """
    program = Path(program)
    data = program.read_bytes()
    for package, said in sources.items():
        require(DIGEST.fullmatch(said) and said != NO_DIGEST, f"Not a source digest: {said!r}")
        require(empty(package) in data, f"{program.name} has no place for its source mark of {package}")
        require(root is None or digest(root, package) == said, "The player's source changed during the build. Run it again")
        data = data.replace(empty(package), PREFIXES[package] + said.encode() + CLOSING)
    # The compiler may share its output with its cache, so the marked program is a new file.
    fresh = program.with_name(program.name + ".marked")
    fresh.write_bytes(data)
    shutil.copymode(program, fresh)
    os.replace(fresh, program)


def compare(program, root=ROOT):
    """Return "same", "other", "none" (never marked) or "missing"."""
    if not Path(program).is_file():
        return "missing"
    data = Path(program).read_bytes()
    said = {package: found(data, package) for package in PREFIXES}
    said = {package: one for package, one in said.items() if one}
    if not said:
        return "none"
    return "same" if all(one == digest(root, package) for package, one in said.items()) else "other"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command")
    one = commands.add_parser("mark")
    one.add_argument("program", type=Path)
    one.add_argument("digests")
    two = commands.add_parser("compare")
    two.add_argument("program", type=Path)
    args = parser.parse_args()
    if args.command == "mark":
        mark(args.program, from_text(args.digests))
    elif args.command == "compare":
        print(compare(args.program))
    else:
        print(as_text(digests()))


if __name__ == "__main__":
    # A shell reads the answers, and keeps the other half of a Windows line end in every word
    sys.stdout.reconfigure(newline="\n")
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit("Source mark failed: " + str(error))
