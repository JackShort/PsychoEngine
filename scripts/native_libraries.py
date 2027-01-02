#!/usr/bin/env python3
"""Put the C and C++ libraries that ffi/* links into ffi/*/vendor/<platform>, which Git ignores.

  native_libraries.py                    for this computer
  native_libraries.py --platform linux-x64
  native_libraries.py --check            change nothing, say what is missing or different

SDL comes from its own release for Windows, and OpenSSL from the signed build that Python ships there. On a
Mac and on Linux they are the ones that are installed.
scripts/wgpu.sh makes the graphics library.

An archive has a fixed version and a SHA-256, and a file from it is only used if the archive matches.
It is taken from --from or PSYCHOENGINE_LIBRARIES (a folder that holds the archives, at any depth),
else from PsychoEngine-tools beside the main checkout, else from ffi/.archives, and downloaded into
that folder only if none has it. --offline or PE_OFFLINE=1 never downloads.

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

ROOT = Path(__file__).resolve().parents[1]
RECEIPT = "libraries.json"
BROTLI_RECEIPT = "brotli.json"
CODECS_VENDOR_RECEIPT = "lib/codecs-vendor.json"
SDL = "https://github.com/libsdl-org/SDL/releases/download/release-3.4.22/"
OPENSSL = "https://github.com/python/cpython-bin-deps/archive/refs/tags/"
BROTLI = dict(
    package="codecs",
    filename="brotli-v1.1.0.tar.gz",
    url="https://github.com/google/brotli/archive/refs/tags/v1.1.0.tar.gz",
    sha256="e720a6ca29428b803f4ad165371771f5398faba397edf6778837a18599ea13ff",
    prefix="brotli-1.1.0",
)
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
        dict(package="net-tls", url=OPENSSL + "openssl-bin-3.5.10.zip", filename="cpython-bin-deps-openssl-bin-3.5.10.zip",
             sha256="4ca5d23ea6b3f47f12b965bd4044276e46e6ef16396f46b98b1377265627e33c",
             files={"lib/libssl.lib": ("cpython-bin-deps-openssl-bin-3.5.10/amd64/libssl.lib", "10ed36c875bf311bf525a516f8d855195d66ad9eb904bf284d3ce9e4190a8a18"),
                    "lib/libcrypto.lib": ("cpython-bin-deps-openssl-bin-3.5.10/amd64/libcrypto.lib", "8cb9d4b7d286c1ac1707428266930a1ac8a707f9a9f45f243a00463425961a3b"),
                    "lib/libssl-3.dll": ("cpython-bin-deps-openssl-bin-3.5.10/amd64/libssl-3.dll", "bb341d208efc9bd568ee39200c7fe590057a4ffc08f1553978e11cd740e0caa9"),
                    "lib/libcrypto-3.dll": ("cpython-bin-deps-openssl-bin-3.5.10/amd64/libcrypto-3.dll", "2e9c9fc7863e9eeb8bc5a75b6e149425fe89e55bd6215928daeedba495baa01a"),
                    "LICENSE.txt": ("cpython-bin-deps-openssl-bin-3.5.10/amd64/LICENSE.txt", None)},
             trees={"include/openssl": "cpython-bin-deps-openssl-bin-3.5.10/amd64/include/openssl"}),
    ],
}
# What a Windows program finds beside it, and the package under ffi/ that links it.
BESIDE = {"SDL3.dll": "sdl3", "libcrypto-3.dll": "net-tls", "libssl-3.dll": "net-tls"}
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


def main_checkout():
    """The checkout that this worktree belongs to, or this one."""
    try:
        git = subprocess.run(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ROOT
    return Path(git).parent


def archive_folders():
    """PsychoEngine-tools beside the main checkout, then the archives that this checkout and the main one have loaded."""
    main = main_checkout()
    return list(dict.fromkeys([main.parent / "PsychoEngine-tools", ROOT / "ffi/.archives", main / "ffi/.archives"]))


def download(entry, kept, name, timeout=60):
    """Fetch a pinned archive into the folder `kept`. build.sh, native.sh and wasm.sh may start side by side in a
    fresh checkout, so each writes to a file of its own, and the first complete one stays."""
    import tempfile
    import urllib.request

    kept.mkdir(parents=True, exist_ok=True)
    print("downloading " + entry["url"], file=sys.stderr)
    handle, part = tempfile.mkstemp(prefix=name + ".", suffix=".part", dir=kept)
    part = Path(part)
    try:
        with os.fdopen(handle, "wb") as file, urllib.request.urlopen(entry["url"], timeout=timeout) as answer:
            shutil.copyfileobj(answer, file)
        if digest(part) != entry["sha256"]:
            raise ValueError(f"{name} from the net has another SHA-256 than the fixed version")
        try:
            part.replace(kept / name)
        except OSError:
            # Windows replaces no file that another build reads. Then that one is the archive.
            if not (kept / name).is_file() or digest(kept / name) != entry["sha256"]:
                raise
    finally:
        part.unlink(missing_ok=True)
    return kept / name


def archive(entry, given, offline):
    url_name = entry["url"].rsplit("/", 1)[1]
    name = entry.get("filename") or url_name
    names = (name,) if name == url_name else (name, url_name)
    kept = ROOT / "ffi/.archives"
    for folder in ([given] if given else []) + archive_folders():
        if not folder.is_dir():
            continue
        for candidate in names:
            for path in sorted(folder.rglob(candidate)):
                if digest(path) == entry["sha256"]:
                    return path
                print(f"{path} has another SHA-256 than the fixed version, so it is not used", file=sys.stderr)
    if offline:
        raise ValueError(f"{name} is not on this computer, and --offline does not download it")
    return download(entry, kept, name)


def put_beside(binary, folder, target="windows-x64"):
    """Copy the libraries of BESIDE that a Windows program imports into its folder, and give their names."""
    import shader_compiler
    import vc_runtime

    imports, put = vc_runtime.pe_imports(Path(binary)), []
    for name, package in BESIDE.items():
        source, goal = ROOT / "ffi" / package / "vendor" / target / "lib" / name, Path(folder) / name
        if name.lower() not in imports or not source.is_file():
            continue
        if not goal.is_file() or digest(goal) != digest(source):
            if os.name == "nt":
                shader_compiler.make_way(goal)
            shutil.copy2(source, goal)
        put.append(name)
    return put


def current(target, wanted, receipt=RECEIPT):
    """Whether the folder holds exactly what was put there for `wanted`, unchanged."""
    try:
        data = json.loads((target / receipt).read_text(encoding="utf-8"))
        return data["from"] == wanted and all(digest(target / name) == sha for name, sha in data["files"].items())
    except (OSError, ValueError, KeyError):
        return False


def place(target, wanted, contents, receipt=RECEIPT):
    """Write each file beside its place first, so that a run that is stopped leaves no half library."""
    written = {}
    for name, raw in contents.items():
        path = target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        part = path.with_name(path.name + ".part")
        part.write_bytes(raw)
        part.replace(path)
        written[name] = hashlib.sha256(raw).hexdigest()
    (target / receipt).write_bytes((json.dumps({"from": wanted, "files": written}, indent=2) + "\n").encode())


def unpack(entry, path):
    import zipfile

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


def _find_compiler(env_var, clang_name, fallback_unix, need_msg):
    if os.environ.get(env_var):
        tool = shutil.which(os.environ[env_var])
    else:
        exe = clang_name + ".exe"
        usual = Path(os.environ.get("ProgramFiles", "")) / "LLVM/bin" / exe
        tools = main_checkout().parent / "PsychoEngine-tools"
        bundled = next((p for p in sorted(tools.glob(f"llvm-*/bin/{exe}"), reverse=True) if p.is_file()), None) if tools.is_dir() else None
        tool = (
            shutil.which(clang_name)
            or (str(bundled) if bundled else None)
            or (str(usual) if usual.is_file() else None)
            or shutil.which("cl" if os.name == "nt" else fallback_unix)
        )
    if not tool:
        raise ValueError(need_msg)
    if Path(tool).stem.lower() == "cl":
        return tool, shutil.which("lib")
    beside = lambda *names: next((str(p) for n in names if (p := Path(tool).with_name(n)).is_file()), None) or next(filter(None, map(shutil.which, names)), None)
    return tool, beside("llvm-lib.exe", "llvm-lib") if os.name == "nt" else beside("ar", "llvm-ar")


def compiler():
    """clang++ and its archiver, or cl and lib."""
    return _find_compiler("CXX", "clang++", "c++", "meshoptimizer needs clang++. Install LLVM, or set CXX")


def c_compiler():
    """clang and its archiver, or cl and lib."""
    return _find_compiler("CC", "clang", "cc", "native C codecs need clang. Install LLVM, or set CC")


def codecs_vendor(name, check):
    """Pre-build vendored C codecs (`ufbx` and `miniaudio`) into static libraries under
    `ffi/codecs/vendor/<platform>/lib/` so cold builds skip recompiling ~3 MB of upstream C."""
    codecs_root = ROOT / "ffi/codecs"
    inputs = [
        codecs_root / "vendor/ufbx/ufbx.c",
        codecs_root / "vendor/ufbx/ufbx.h",
        codecs_root / "c/miniaudio_impl.c",
        codecs_root / "vendor/miniaudio/miniaudio.h",
    ]
    target = codecs_root / "vendor" / name
    wanted = "codecs-vendor-c11-o2 " + hashlib.sha256(
        b"".join(p.relative_to(codecs_root).as_posix().encode() + b"\0" + p.read_bytes() for p in inputs)
    ).hexdigest()
    if current(target, wanted, receipt=CODECS_VENDOR_RECEIPT):
        return True
    if check:
        return False
    if name != here():
        raise ValueError(f"codecs-vendor for {name} has to be built on a computer of that kind")
    cc, archiver = c_compiler()
    if not archiver:
        raise ValueError("no archiver beside " + cc)
    windows, visual = name.startswith("windows"), Path(cc).stem.lower() == "cl"
    includes = [
        str(codecs_root / "c"),
        str(codecs_root / "vendor/ufbx"),
        str(codecs_root / "vendor/miniaudio"),
    ]
    if visual:
        flags = ["/nologo", "/c", "/O2", "/DNDEBUG", "/MD", "/Zl", *(f"/I{inc}" for inc in includes)]
    else:
        flags = [
            "-c", "-std=c11", "-O2", "-DNDEBUG", "-ffile-compilation-dir=.",
            "-Wno-unused-function", "-Wno-unused-parameter",
            *(f"-I{inc}" for inc in includes),
        ]
        if windows:
            flags += ["--target=x86_64-pc-windows-msvc", "-fms-runtime-lib=dll"]
        elif name.startswith("macos"):
            flags += ["-arch", "arm64", "-mmacosx-version-min=13.0"]
        else:
            flags += ["-fPIC"]

    units = [
        ("ufbx", codecs_root / "vendor/ufbx/ufbx.c", "ufbx.lib" if windows else "libufbx.a"),
        ("miniaudio", codecs_root / "c/miniaudio_impl.c", "miniaudio.lib" if windows else "libminiaudio.a"),
    ]
    from concurrent.futures import ThreadPoolExecutor
    import tempfile

    with tempfile.TemporaryDirectory(prefix="codecs-vendor-") as folder:
        work = Path(folder)

        def build_one(unit):
            stem, src, lib_name = unit
            obj = work / (stem + (".obj" if windows else ".o"))
            subprocess.run(
                [cc, *flags, str(src), *(["/Fo" + str(obj)] if visual else ["-o", str(obj)])],
                cwd=codecs_root,
                check=True,
                stdout=subprocess.DEVNULL if visual else None,
            )
            made = work / lib_name
            subprocess.run(
                [archiver, "/nologo", f"/out:{made}", str(obj)] if windows else [archiver, "rcs", str(made), str(obj)],
                check=True,
            )
            return "lib/" + lib_name, made.read_bytes()

        with ThreadPoolExecutor(max_workers=len(units)) as pool:
            contents = dict(pool.map(build_one, units))
        place(target, wanted, contents, receipt=CODECS_VENDOR_RECEIPT)
    return True


def meshoptimizer(name, check):
    source = ROOT / "ffi/codecs/vendor/meshoptimizer/src"
    target = ROOT / "ffi/codecs/vendor" / name
    wanted = "sources-ndebug " + hashlib.sha256(b"".join(p.name.encode() + p.read_bytes() for p in sorted(source.iterdir()))).hexdigest()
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
    flags = ["-c", "-std=c++11", "-O2", "-DNDEBUG", "-fno-exceptions", "-fno-rtti", "-ffile-compilation-dir=."]
    if visual:
        flags = ["/nologo", "/c", "/O2", "/DNDEBUG", "/MD", "/GR-", "/Zl"]
    elif windows:
        flags += ["--target=x86_64-pc-windows-msvc", "-fms-runtime-lib=dll"]
    elif name.startswith("macos"):
        flags += ["-arch", "arm64", "-mmacosx-version-min=13.0"]
    else:
        flags += ["-fPIC"]
    library = "meshoptimizer.lib" if windows else "libmeshoptimizer.a"
    from concurrent.futures import ThreadPoolExecutor
    import tempfile

    with tempfile.TemporaryDirectory(prefix="meshoptimizer-") as folder:
        work = Path(folder)
        cpp_sources = sorted(source.glob("*.cpp"))

        def compile_cpp(path):
            made = work / (path.stem + (".obj" if windows else ".o"))
            subprocess.run(
                [cxx, *flags, path.name, *(["/Fo" + str(made)] if visual else ["-o", str(made)])],
                cwd=source,
                check=True,
                stdout=subprocess.DEVNULL if visual else None,
            )
            return str(made)

        workers = min(len(cpp_sources), os.cpu_count() or 4)
        with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
            objects = list(pool.map(compile_cpp, cpp_sources))
        made = work / library
        subprocess.run([archiver, "/nologo", f"/out:{made}", *objects] if windows else [archiver, "rcs", str(made), *objects], check=True)
        place(target, wanted, {"lib/" + library: made.read_bytes()})
    return True


def brotli(name, check, source, offline):
    if not name.startswith("windows"):
        return True
    target = ROOT / "ffi/codecs/vendor" / name
    wanted = BROTLI["sha256"]
    if current(target, wanted, receipt=BROTLI_RECEIPT):
        return True
    if check:
        return False
    if name != here():
        raise ValueError(f"brotli for {name} has to be built on a computer of that kind")
    tarball = archive(BROTLI, source, offline)
    cc, archiver = c_compiler()
    if not archiver:
        raise ValueError("no archiver beside " + cc)
    visual = Path(cc).stem.lower() == "cl"
    prefix = BROTLI["prefix"] + "/"
    from concurrent.futures import ThreadPoolExecutor
    import tarfile
    import tempfile

    with tempfile.TemporaryDirectory(prefix="brotli-") as folder:
        work = Path(folder)
        src_root = work / "src"
        contents = {}
        with tarfile.open(tarball, "r:gz") as box:
            for member in box.getmembers():
                if not member.isfile():
                    continue
                rel = member.name.removeprefix(prefix)
                if rel == member.name or not rel or rel.startswith("/") or ".." in Path(rel).parts:
                    continue
                if rel == "LICENSE":
                    contents["LICENSE"] = box.extractfile(member).read().replace(b"\r\n", b"\n")
                elif rel.startswith(("c/common/", "c/dec/", "c/enc/", "c/include/brotli/")):
                    raw = box.extractfile(member).read()
                    dest = src_root / rel
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    dest.write_bytes(raw)
                    if rel.startswith("c/include/brotli/") and rel.endswith(".h"):
                        contents["include/" + rel.removeprefix("c/include/")] = raw.replace(b"\r\n", b"\n")
        sources = [
            path
            for sub in ("c/common", "c/dec", "c/enc")
            for path in sorted((src_root / sub).glob("*.c"))
        ]
        if not sources or "LICENSE" not in contents or not any(k.startswith("include/brotli/") for k in contents):
            raise ValueError(f"{tarball.name} is missing expected brotli sources, headers, or LICENSE")
        flags = (
            ["/nologo", "/c", "/O2", "/MD", "/Zl", "/DBROTLI_HAVE_LOG2=1", "/Ic/include"]
            if visual else
            ["-c", "-std=c99", "-O2", "--target=x86_64-pc-windows-msvc", "-fms-runtime-lib=dll",
             "-ffile-compilation-dir=.", "-DBROTLI_HAVE_LOG2=1", "-Ic/include"]
        )
        obj_dir = work / "obj"
        obj_dir.mkdir()

        def compile_c(path):
            rel = path.relative_to(src_root).as_posix()
            made = obj_dir / (path.parent.name + "_" + path.stem + ".obj")
            subprocess.run(
                [cc, *flags, rel, *(["/Fo" + str(made)] if visual else ["-o", str(made)])],
                cwd=src_root,
                check=True,
                stdout=subprocess.DEVNULL if visual else None,
            )
            return made.name

        workers = min(len(sources), os.cpu_count() or 4)
        with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
            objects = list(pool.map(compile_c, sources))
        made = work / "brotli.lib"
        subprocess.run([archiver, "/nologo", f"/out:{made}", *objects], cwd=obj_dir, check=True)
        contents["lib/brotli.lib"] = made.read_bytes()
        place(target, wanted, contents, receipt=BROTLI_RECEIPT)
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--platform", choices=sorted(ARCHIVES), default=here())
    parser.add_argument("--from", dest="source", type=Path, default=os.environ.get("PSYCHOENGINE_LIBRARIES") or None)
    parser.add_argument("--offline", action="store_true", default=os.environ.get("PE_OFFLINE") == "1", help="never download")
    parser.add_argument("--check", action="store_true", help="change nothing, only say what is missing or different")
    parser.add_argument("--beside", type=Path, metavar="PROGRAM", help="only copy the libraries that this Windows program imports into its folder")
    args = parser.parse_args()
    if args.beside:
        put_beside(args.beside, args.beside.parent, args.platform)
        return 0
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
    report("codecs-vendor", lambda: codecs_vendor(args.platform, args.check))
    if args.platform.startswith("windows"):
        report("brotli", lambda: brotli(args.platform, args.check, args.source and Path(args.source), args.offline))
    return int(bad)


if __name__ == "__main__":
    sys.exit(main())
