#!/usr/bin/env python3
"""Put the C and C++ libraries that ffi/* links into ffi/*/vendor/<platform>, which Git ignores.

  native_libraries.py                    for this computer
  native_libraries.py --platform linux-x64
  native_libraries.py --check            change nothing, say what is missing or different

SDL comes from its own release for Windows. On a Mac and on Linux it is the one that is installed.
scripts/wgpu.sh makes the graphics library.

An archive has a fixed version and a SHA-256, and a file from it is only used if the archive matches.
It is taken from --from or PSYCHOENGINE_LIBRARIES (a folder that holds the archives, at any depth),
else from PsychoEngine-tools beside the main checkout, else from ffi/.archives, and downloaded into
that folder only if none has it. --offline never downloads.

meshoptimizer is built from the sources in the tree with clang++ (or CXX), or on Windows with cl from a
Visual Studio prompt. That needs a computer of the platform itself.

Exit status: 0 everything is there. 1 something is missing, different or failed.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
RECEIPT = "libraries.json"
SDL = "https://github.com/libsdl-org/SDL/releases/download/release-3.4.22/"
# files: name in the vendor folder -> (name in the archive, SHA-256 or None where only the archive's is known).
# trees: folder in the vendor folder -> folder in the archive.
ARCHIVES = {
    "macos-arm64": [],
    "linux-x64": [],
    "linux-arm64": [],
    "windows-x64": [
        dict(package="sdl3", url=SDL + "SDL3-devel-3.4.22-VC.zip", sha256="8e2abf2c6a0d91593b1cc9af6da5368f916da7fc8defae1bb1921247ba30954b",
             files={"lib/SDL3.lib": ("SDL3-3.4.22/lib/x64/SDL3.lib", "80695134c2b3b93d0719cfc4b7bcdc700677e76066d53d5fe1c9922f393751bd"),
                    "lib/SDL3.dll": ("SDL3-3.4.22/lib/x64/SDL3.dll", "6cffcf8abea2d0368ac7685e1e9bdf02a4f8d02bc33f623801f5898de70c9aa1"),
                    "LICENSE.txt": ("SDL3-3.4.22/LICENSE.txt", None)},
             trees={"include/SDL3": "SDL3-3.4.22/include/SDL3"}),
    ],
}
MACHINES = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}
SYSTEMS = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}


def here():
    return f"{SYSTEMS.get(platform.system(), platform.system().lower())}-{MACHINES.get(platform.machine().lower(), platform.machine().lower())}"


def digest(path):
    state = hashlib.sha256()
    with open(path, "rb") as file:
        while part := file.read(1 << 20):
            state.update(part)
    return state.hexdigest()


def tools_beside_checkout():
    """PsychoEngine-tools lies beside the main checkout, also when this is another worktree of it."""
    try:
        git = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ROOT.parent / "PsychoEngine-tools"
    return Path(git).parent.parent / "PsychoEngine-tools"


def archive(entry, given, offline):
    name = entry["url"].rsplit("/", 1)[1]
    kept = ROOT / "ffi/.archives"
    for folder in ([given] if given else []) + [tools_beside_checkout(), kept]:
        for path in sorted(folder.rglob(name)) if folder.is_dir() else []:
            if digest(path) == entry["sha256"]:
                return path
            print(f"{path} has another SHA-256 than the fixed version, so it is not used", file=sys.stderr)
    if offline:
        raise ValueError(f"{name} is not on this computer, and --offline does not download it")
    kept.mkdir(parents=True, exist_ok=True)
    print("downloading " + entry["url"], file=sys.stderr)
    part = kept / (name + ".part")
    with urllib.request.urlopen(entry["url"], timeout=60) as answer, open(part, "wb") as file:
        shutil.copyfileobj(answer, file)
    if digest(part) != entry["sha256"]:
        part.unlink()
        raise ValueError(f"{name} from the net has another SHA-256 than the fixed version")
    part.replace(kept / name)
    return kept / name


def current(target, wanted):
    """Whether the folder holds exactly what was put there for `wanted`, unchanged."""
    try:
        receipt = json.loads((target / RECEIPT).read_text(encoding="utf-8"))
        return receipt["from"] == wanted and all(digest(target / name) == sha for name, sha in receipt["files"].items())
    except (OSError, ValueError, KeyError):
        return False


def place(target, wanted, contents):
    """Write each file beside its place first, so that a run that is stopped leaves no half library."""
    written = {}
    for name, raw in contents.items():
        path = target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        part = path.with_name(path.name + ".part")
        part.write_bytes(raw)
        part.replace(path)
        written[name] = hashlib.sha256(raw).hexdigest()
    (target / RECEIPT).write_bytes((json.dumps({"from": wanted, "files": written}, indent=2) + "\n").encode())


def unpack(entry, path):
    contents = {}
    with zipfile.ZipFile(path) as box:
        members = dict(entry["files"])
        for ours, theirs in entry.get("trees", {}).items():
            for name in box.namelist():
                rest = name.removeprefix(theirs + "/")
                if rest != name and rest and not rest.endswith("/") and ".." not in Path(rest).parts:
                    members[f"{ours}/{rest}"] = (name, None)
        for ours, (theirs, sha256) in members.items():
            raw = box.read(theirs)
            if ours.endswith((".h", ".txt")):
                raw = raw.replace(b"\r\n", b"\n")
            if sha256 and hashlib.sha256(raw).hexdigest() != sha256:
                raise ValueError(f"{theirs} in {path.name} has another SHA-256 than expected")
            contents[ours] = raw
    return contents


def compiler():
    """clang++ and its archiver, or cl and lib."""
    if os.environ.get("CXX"):
        cxx = shutil.which(os.environ["CXX"])
    else:
        usual = Path(os.environ.get("ProgramFiles", "")) / "LLVM/bin/clang++.exe"
        tools = tools_beside_checkout()
        bundled = next((p for p in sorted(tools.glob("llvm-*/bin/clang++.exe"), reverse=True) if p.is_file()), None) if tools.is_dir() else None
        cxx = (
            shutil.which("clang++")
            or (str(bundled) if bundled else None)
            or (str(usual) if usual.is_file() else None)
            or shutil.which("cl" if os.name == "nt" else "c++")
        )
    if not cxx:
        raise ValueError("meshoptimizer needs clang++. Install LLVM, or set CXX")
    if Path(cxx).stem.lower() == "cl":
        return cxx, shutil.which("lib")
    beside = lambda *names: next((str(p) for n in names if (p := Path(cxx).with_name(n)).is_file()), None) or next(filter(None, map(shutil.which, names)), None)
    return cxx, beside("llvm-lib.exe", "llvm-lib") if os.name == "nt" else beside("ar", "llvm-ar")


def meshoptimizer(name, check):
    source = ROOT / "ffi/codecs/vendor/meshoptimizer/src"
    target = ROOT / "ffi/codecs/vendor" / name
    wanted = "sources " + hashlib.sha256(b"".join(p.name.encode() + p.read_bytes() for p in sorted(source.iterdir()))).hexdigest()
    if current(target, wanted):
        return True
    if check:
        return False
    if name != here():
        raise ValueError(f"meshoptimizer for {name} has to be built on a computer of that kind")
    cxx, archiver = compiler()
    if not archiver:
        raise ValueError("no archiver beside " + cxx)
    windows, visual = name.startswith("windows"), Path(cxx).stem.lower() == "cl"
    flags = ["-c", "-std=c++11", "-O2", "-fno-exceptions", "-fno-rtti"]
    if visual:
        flags = ["/nologo", "/c", "/O2", "/MD", "/GR-", "/Zl"]
    elif windows:
        flags += ["--target=x86_64-pc-windows-msvc", "-fms-runtime-lib=dll"]
    elif name.startswith("macos"):
        flags += ["-arch", "arm64", "-mmacosx-version-min=13.0"]
    else:
        flags += ["-fPIC"]
    library = "meshoptimizer.lib" if windows else "libmeshoptimizer.a"
    with tempfile.TemporaryDirectory(prefix="meshoptimizer-") as folder:
        work, objects = Path(folder), []
        for path in sorted(source.glob("*.cpp")):
            made = work / (path.stem + (".obj" if windows else ".o"))
            subprocess.run([cxx, *flags, str(path), *(["/Fo" + str(made)] if visual else ["-o", str(made)])], check=True,
                           stdout=subprocess.DEVNULL if visual else None)
            objects.append(str(made))
        made = work / library
        subprocess.run([archiver, "/nologo", f"/out:{made}", *objects] if windows else [archiver, "rcs", str(made), *objects], check=True)
        place(target, wanted, {"lib/" + library: made.read_bytes()})
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--platform", choices=sorted(ARCHIVES), default=here())
    parser.add_argument("--from", dest="source", type=Path, default=os.environ.get("PSYCHOENGINE_LIBRARIES") or None)
    parser.add_argument("--offline", action="store_true", help="never download")
    parser.add_argument("--check", action="store_true", help="change nothing, only say what is missing or different")
    args = parser.parse_args()
    if args.platform not in ARCHIVES:
        parser.error(f"no libraries are fixed for {args.platform}")
    bad = False

    def report(library, work):
        nonlocal bad
        try:
            state = work()
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            state = str(error)
        bad |= state is not True
        print(f"{library}: " + ("there" if state is True else state or "missing or different"))

    for entry in ARCHIVES[args.platform]:
        target = ROOT / "ffi" / entry["package"] / "vendor" / args.platform

        def fetch(entry=entry, target=target):
            if current(target, entry["sha256"]):
                return True
            if args.check:
                return False
            place(target, entry["sha256"], unpack(entry, archive(entry, args.source and Path(args.source), args.offline)))
            return True
        report(entry["package"], fetch)
    report("meshoptimizer", lambda: meshoptimizer(args.platform, args.check))
    return int(bad)


if __name__ == "__main__":
    sys.exit(main())
