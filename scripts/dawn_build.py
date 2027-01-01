#!/usr/bin/env python3
"""Build the native WebGPU binding with the official Dawn distribution.

The engine decodes commands in Venom. These objects bind individual WebGPU
operations, Tint WGSL reflection, and native desktop surfaces across macOS,
Linux, and Windows. This build neither invokes nor links Rust.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from native_libraries import ROOT, archive, digest, here

if os.name == "nt":
    from windows_build import temporary_directory
else:
    temporary_directory = tempfile.TemporaryDirectory

REVISION = "2dbf4a96a139011949c7c57d096c4302482131f5"
RELEASE = "v20261225.195847"
BASE_URL = f"https://github.com/google/dawn/releases/download/{RELEASE}"

ARTIFACTS = {
    "macos-arm64": {
        "name": f"Dawn-{REVISION}-macos-latest-Release",
        "url": f"{BASE_URL}/Dawn-{REVISION}-macos-latest-Release.tar.gz",
        "sha256": "bf50b43a5d7cc0d0b3323d0e2ebc284a6643a5658dd88c5ce09109411b377751",
        "arch": "arm64",
        "dawn_lib": "lib/libwebgpu_dawn.a",
        "output": "libpe_wgpu.a",
    },
    "macos-x64": {
        "name": f"Dawn-{REVISION}-macos-15-intel-Release",
        "url": f"{BASE_URL}/Dawn-{REVISION}-macos-15-intel-Release.tar.gz",
        "sha256": "b6c639b2e1facf0da823b572fb17d702d0a7379d35acb17c21ee677db7941c4d",
        "arch": "x86_64",
        "dawn_lib": "lib/libwebgpu_dawn.a",
        "output": "libpe_wgpu.a",
    },
    "linux-x64": {
        "name": f"Dawn-{REVISION}-ubuntu-latest-Release",
        "url": f"{BASE_URL}/Dawn-{REVISION}-ubuntu-latest-Release.tar.gz",
        "sha256": "97e5aa81472450534f95624d8fe9ad416fdd0b3524849cb9371b258170095742",
        "dawn_lib": "lib/libwebgpu_dawn.a",
        "output": "libpe_wgpu.a",
    },
    "windows-x64": {
        "name": f"Dawn-{REVISION}-windows-latest-Release",
        "url": f"{BASE_URL}/Dawn-{REVISION}-windows-latest-Release.tar.gz",
        "sha256": "a986598d238df113ccbce2101ba32a7106398a98bcecb7457f4e4f05bf127359",
        "dawn_lib": "lib/webgpu_dawn.lib",
        "output": "pe_wgpu.lib",
    },
}

SURFACE_SHIM = {
    "macos": "surface_apple.mm",
    "linux": "surface_linux.cpp",
    "windows": "surface_win32.cpp",
}

RT_SHIM = {
    "macos": "rt_apple.mm",
    "linux": "rt_linux.cpp",
    "windows": "rt_win32.cpp",
}

VIDEO_SHIM = {
    "macos": "video_apple.mm",
    "linux": "video_linux.cpp",
    "windows": "video_win32.cpp",
}

SOURCE = ROOT / "ffi/wgpu/dawn"
OUTPUT_DIR = ROOT / "ffi/wgpu/lib"

# Upstream SDK archives can omit the two public Platform declarations.
# The fallback headers are unmodified from https://github.com/google/dawn/tree/
# 2dbf4a96a139011949c7c57d096c4302482131f5/include/dawn/platform
# and retain their upstream BSD notices. Keep them in step with the library.
PLATFORM_HEADERS = {
    "DawnPlatform.h": "e40a208fde1c27520d15515655ad48a0fc7f84e6cd344644b9debf0cb32277e7",
    "dawn_platform_export.h": "8a4572e603a646777c230d25ba4141bc2112ed80ab37cf5f00c5b48b370a8f53",
}


def platform_family(target):
    return target.split("-", 1)[0]


def sources_for(target, source=SOURCE):
    family = platform_family(target)
    if family not in SURFACE_SHIM or family not in RT_SHIM or family not in VIDEO_SHIM:
        raise ValueError(f"Unsupported WebGPU target platform: {target}")
    shared = sorted(
        p for p in source.glob("*.cpp")
        if not p.name.startswith(("surface_", "rt_", "video_"))
    )
    if not shared:
        raise ValueError(f"No shared Dawn C++ sources found in {source}")
    shim = source / SURFACE_SHIM[family]
    if not shim.is_file():
        raise ValueError(f"Missing platform surface shim: {shim}")
    rt_shim = source / RT_SHIM[family]
    if not rt_shim.is_file():
        raise ValueError(f"Missing platform RT shim: {rt_shim}")
    video_shim = source / VIDEO_SHIM[family]
    if not video_shim.is_file():
        raise ValueError(f"Missing platform video shim: {video_shim}")
    return [*shared, shim, rt_shim, video_shim]


def platform_headers(includes, source=SOURCE):
    for name, expected in PLATFORM_HEADERS.items():
        relative = Path("dawn/platform") / name
        header = includes / relative
        if not header.is_file():
            header = source / "include" / relative
        if not header.is_file() or digest(header) != expected:
            raise ValueError(f"{header} does not match the Dawn platform API for {REVISION}")


def kit(target=None, artifact=None):
    target = target or here()
    entry = artifact or ARTIFACTS.get(target)
    if not entry:
        raise ValueError(f"No Dawn release archive is pinned for {target}")
    explicit = os.environ.get("PSYCHOENGINE_DAWN_ARCHIVE")
    if explicit:
        path = Path(explicit)
        if not path.is_file() or digest(path) != entry["sha256"]:
            raise ValueError(f"{path} does not match {entry['name']}")
        return path
    library = os.environ.get("PSYCHOENGINE_LIBRARIES")
    return archive(entry, Path(library) if library else None, os.environ.get("PE_OFFLINE") == "1")


def run(*args, cwd=None, env=None, input_text=None):
    base = dict(os.environ if env is None else env)
    base["ZERO_AR_DATE"] = "1"
    subprocess.run(args, cwd=cwd, env=base, input=input_text, text=input_text is not None, check=True)


def extract(archive_path, work, name, dawn_lib):
    members = (f"{name}/include", f"{name}/{dawn_lib}")
    if shutil.which("tar"):
        run("tar", "-xzf", str(archive_path), "-C", str(work), *members)
        return
    inc_prefix = f"{name}/include/"
    lib_member = f"{name}/{dawn_lib}"
    with tarfile.open(archive_path, "r:gz") as box:
        selected = [
            m for m in box.getmembers()
            if m.name == lib_member or m.name == f"{name}/include" or m.name.startswith(inc_prefix)
        ]
        for m in selected:
            if ".." in Path(m.name).parts or m.name.startswith("/"):
                raise ValueError(f"Unsafe path in Dawn archive: {m.name}")
        kwargs = {"filter": "data"} if sys.version_info >= (3, 12) else {}
        box.extractall(work, members=selected, **kwargs)


def _prefix_pairs(root, work, sdk, env=None):
    e = os.environ if env is None else env
    pairs = []
    seen = set()

    def add(raw, mapped):
        if not raw:
            return
        for item in (Path(raw).absolute(), Path(raw).resolve()):
            if item.parent == item:
                continue
            key = str(item)
            if key not in seen:
                seen.add(key)
                pairs.append((key, mapped))

    add(sdk, "/dawn")
    add(work, "/dawn")
    add(root, "/psychoengine")
    for home_key in ("HOME", "USERPROFILE"):
        if e.get(home_key):
            add(e[home_key], "/user")
    # Longest prefixes first so more specific mappings win over HOME.
    pairs.sort(key=lambda pair: len(pair[0]), reverse=True)
    return pairs


def local_path_needles(root, work, env=None):
    e = os.environ if env is None else env
    needles = set()

    def add_dir(raw, require_slash=False):
        if not raw:
            return
        for item in (Path(raw).absolute(), Path(raw).resolve()):
            if item.parent == item:
                continue
            forms = {str(item), item.as_posix()}
            for form in forms:
                if require_slash:
                    needles.add(os.fsencode(form + "/"))
                    needles.add(os.fsencode(form + "\\"))
                else:
                    needles.add(os.fsencode(form))

    add_dir(root, require_slash=False)
    add_dir(work, require_slash=False)
    for home_key in ("HOME", "USERPROFILE"):
        if e.get(home_key):
            add_dir(e[home_key], require_slash=True)
    return sorted(needles)


def check_no_local_paths(path, needles, *, case_insensitive=False):
    if not needles:
        return
    targets = [n.lower() for n in needles] if case_insensitive else list(needles)
    overlap = max(len(n) for n in targets) + 16
    prev = b""
    with open(path, "rb") as stream:
        while chunk := stream.read(4 << 20):
            buf = prev + chunk
            haystack = buf.lower() if case_insensitive else buf
            for needle in targets:
                if needle in haystack:
                    raise ValueError(f"WebGPU library {path.name} embeds a local machine path")
            prev = chunk[-overlap:]


def _env_get(env, name):
    target = name.upper()
    for k, v in env.items():
        if k.upper() == target:
            return v
    return ""


def _find_vcvars64():
    candidates = []
    for pf_var in ("ProgramFiles(x86)", "ProgramFiles"):
        pf = os.environ.get(pf_var)
        if not pf:
            continue
        vswhere = Path(pf) / "Microsoft Visual Studio/Installer/vswhere.exe"
        if vswhere.is_file():
            try:
                found = subprocess.check_output(
                    [
                        str(vswhere),
                        "-latest",
                        "-products",
                        "*",
                        "-requires",
                        "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                        "-property",
                        "installationPath",
                    ],
                    text=True,
                ).strip()
                if found:
                    candidates.append(Path(found) / "VC/Auxiliary/Build/vcvars64.bat")
            except (OSError, subprocess.CalledProcessError):
                pass
    for year in ("2022", "2019"):
        for edition in ("Enterprise", "Professional", "Community", "BuildTools"):
            candidates.append(
                Path(os.environ.get("ProgramFiles", r"C:\Program Files"))
                / f"Microsoft Visual Studio/{year}/{edition}/VC/Auxiliary/Build/vcvars64.bat"
            )
    for path in candidates:
        if path.is_file():
            return path
    return None


def discover_msvc(env=None):
    base = dict(os.environ if env is None else env)
    path_val = _env_get(base, "PATH")
    include_val = _env_get(base, "INCLUDE")
    cl = shutil.which("cl.exe", path=path_val)
    lib = shutil.which("lib.exe", path=path_val)
    if cl and lib and include_val:
        return cl, lib, base
    vcvars = _find_vcvars64()
    if not vcvars:
        raise ValueError(
            "Windows WebGPU build requires Visual Studio C++ x64 build tools (cl.exe and lib.exe)"
        )
    # With /u the list comes as UTF-16, else in a code page that has not every letter of a name or a folder.
    raw = subprocess.check_output(
        f'cmd /u /s /c ""{vcvars}" >nul 2>&1 && set"',
        shell=True,
        env=base,
    )
    vc_env = {}
    for line in raw.decode("utf-16-le", "surrogatepass").splitlines():
        if "=" in line:
            k, v = line.split("=", 1)
            vc_env[k] = v
    vc_path = _env_get(vc_env, "PATH")
    cl = shutil.which("cl.exe", path=vc_path)
    lib = shutil.which("lib.exe", path=vc_path)
    if not cl or not lib:
        raise ValueError(f"vcvars64.bat at {vcvars} did not provide cl.exe and lib.exe")
    return cl, lib, vc_env


def discover_linux_toolchain(env=None):
    e = os.environ if env is None else env
    path_val = e.get("PATH")
    cxx = shutil.which(e["CXX"], path=path_val) if e.get("CXX") else (
        shutil.which("clang++", path=path_val)
        or shutil.which("c++", path=path_val)
        or shutil.which("g++", path=path_val)
    )
    if not cxx:
        raise ValueError("Linux WebGPU build requires clang++ or c++ (or set CXX)")
    ar = shutil.which(e["AR"], path=path_val) if e.get("AR") else None
    if not ar:
        for name in ("llvm-ar", "ar"):
            beside = Path(cxx).with_name(name)
            if beside.is_file():
                ar = str(beside)
                break
            found = shutil.which(name, path=path_val)
            if found:
                ar = found
                break
    if not ar:
        raise ValueError("Linux WebGPU build requires ar or llvm-ar (or set AR)")
    return cxx, ar


def _build_macos(artifact, sources, root, source, sdk, includes, work, result):
    prefix_flags = [f"-ffile-prefix-map={src}={dst}" for src, dst in _prefix_pairs(root, work, sdk)]

    def compile_one(src):
        obj = work / f"{src.stem}.o"
        cmd = [
            "xcrun", "clang++", "-std=c++20", "-fno-rtti",
            "-arch", artifact["arch"], "-mmacosx-version-min=26.0",
        ]
        if src.suffix == ".mm":
            cmd.append("-fobjc-arc")
        cmd += [
            "-fvisibility=hidden", "-O2", "-DNDEBUG", "-Wall", "-Wextra",
            *prefix_flags,
            "-DDAWN_HAVE_UTILS_BUILD_CONFIG=1",
            "-I", str(source),
            "-I", str(includes),
            "-I", str(includes / "src/tint"),
            "-I", str(source / "include"),
            "-c", str(src), "-o", str(obj),
        ]
        run(*cmd)
        return obj

    workers = min(len(sources), os.cpu_count() or 4)
    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        objects = list(pool.map(compile_one, sources))
    dawn_lib = sdk / artifact["dawn_lib"]
    if not dawn_lib.is_file():
        raise ValueError(f"Missing Dawn library in archive: {dawn_lib}")
    run("xcrun", "libtool", "-static", "-no_warning_for_no_symbols",
        *(str(o) for o in objects), str(dawn_lib), "-o", str(result))


def _build_linux(artifact, sources, root, source, sdk, includes, work, result):
    cxx, ar = discover_linux_toolchain()
    prefix_flags = [f"-ffile-prefix-map={src}={dst}" for src, dst in _prefix_pairs(root, work, sdk)]

    def compile_one(src):
        obj = work / f"{src.stem}.o"
        run(
            cxx, "-std=c++20", "-fno-rtti", "-fPIC", "-fvisibility=hidden",
            "-O2", "-DNDEBUG", "-Wall", "-Wextra",
            *prefix_flags,
            "-DDAWN_HAVE_UTILS_BUILD_CONFIG=1",
            "-I", str(source),
            "-I", str(includes),
            "-I", str(includes / "src/tint"),
            "-I", str(source / "include"),
            "-c", str(src), "-o", str(obj),
        )
        return obj

    workers = min(len(sources), os.cpu_count() or 4)
    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        objects = list(pool.map(compile_one, sources))
    dawn_lib = sdk / artifact["dawn_lib"]
    if not dawn_lib.is_file():
        raise ValueError(f"Missing Dawn library in archive: {dawn_lib}")
    rel_dawn_lib = dawn_lib.relative_to(work).as_posix()
    mri = [f"CREATE {result.name}", f"ADDLIB {rel_dawn_lib}"]
    mri += [f"ADDMOD {obj.name}" for obj in objects]
    mri += ["SAVE", "END", ""]
    run(ar, "-M", cwd=work, input_text="\n".join(mri))


def _build_windows(artifact, sources, root, source, sdk, includes, work, result):
    cl, lib_exe, vc_env = discover_msvc()
    pathmaps = [f"/pathmap:{src}={dst}" for src, dst in _prefix_pairs(root, work, sdk, vc_env)]

    def compile_one(src):
        obj = work / f"{src.stem}.obj"
        run(
            cl, "/nologo", "/c", "/std:c++20", "/Zc:preprocessor", "/O2", "/MD", "/EHsc",
            "/DNDEBUG", "/utf-8", "/W4", "/wd4100", "/external:W0",
            "/DNOMINMAX", "/DWIN32_LEAN_AND_MEAN", "/DDAWN_HAVE_UTILS_BUILD_CONFIG=1",
            "/experimental:deterministic", *pathmaps,
            f"/I{source}",
            f"/external:I{includes}",
            f"/external:I{includes / 'src/tint'}",
            f"/external:I{source / 'include'}",
            f"/Fo{obj.name}",
            str(src),
            cwd=work,
            env=vc_env,
        )
        return obj

    workers = min(len(sources), os.cpu_count() or 4)
    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        objects = list(pool.map(compile_one, sources))
    dawn_lib = sdk / artifact["dawn_lib"]
    if not dawn_lib.is_file():
        raise ValueError(f"Missing Dawn library in archive: {dawn_lib}")
    rel_dawn_lib = str(dawn_lib.relative_to(work))
    run(
        lib_exe, "/nologo", "/Brepro", "/IGNORE:4221",
        f"/OUT:{result.name}",
        *(obj.name for obj in objects),
        rel_dawn_lib,
        cwd=work,
        env=vc_env,
    )


def _input_digest(target, entry, source):
    """Deterministic SHA-256 over Dawn artifact spec, build script, and ffi/wgpu/dawn sources."""
    state = hashlib.sha256()
    state.update(b"pe-dawn-stamp-v1\n")
    for k in ("name", "sha256", "arch", "dawn_lib", "output"):
        state.update(f"{k}:{entry.get(k, '')}\n".encode())
    state.update(f"target:{target}\nrevision:{REVISION}\n".encode())
    script_path = Path(__file__)
    if script_path.is_file():
        state.update(f"script:{digest(script_path)}\n".encode())
    for folder, dirs, files in os.walk(source):
        dirs[:] = sorted(d for d in dirs if not d.startswith("."))
        here_dir = Path(folder)
        for name in sorted(files):
            if name.startswith("."):
                continue
            p = here_dir / name
            rel = p.relative_to(source).as_posix()
            state.update(f"src:{rel}:{digest(p)}\n".encode())
    return state.hexdigest()


def _stamp_matches(output, stamp_path, expected_digest):
    if not output.is_file() or not stamp_path.is_file():
        return False
    try:
        meta = json.loads(stamp_path.read_text(encoding="utf-8"))
        st = output.stat()
    except (OSError, ValueError):
        return False
    return (
        isinstance(meta, dict)
        and meta.get("inputDigest") == expected_digest
        and meta.get("size") == st.st_size
        and meta.get("mtimeNs") == st.st_mtime_ns
    )


def _write_stamp(output, stamp_path, input_digest):
    st = output.stat()
    payload = json.dumps(
        {"inputDigest": input_digest, "size": st.st_size, "mtimeNs": st.st_mtime_ns},
        sort_keys=True,
    ) + "\n"
    tmp = stamp_path.with_name(stamp_path.name + ".tmp")
    tmp.write_text(payload, encoding="utf-8")
    os.replace(tmp, stamp_path)


def build(target=None, *, root=ROOT, source=None, output_dir=None, artifact=None, force=False):
    host = here()
    target = target or host
    if target not in ARTIFACTS:
        raise ValueError(f"Unsupported WebGPU target {target} (supported: {', '.join(sorted(ARTIFACTS))})")
    if target != host:
        raise ValueError(f"The {target} WebGPU library must be built on a {target} host (this host is {host})")
    entry = artifact or ARTIFACTS[target]
    root = Path(root)
    source = Path(source) if source is not None else (root / "ffi/wgpu/dawn")
    output_dir = Path(output_dir) if output_dir is not None else (root / "ffi/wgpu/lib")
    output = output_dir / entry["output"]
    stamp_path = output.with_name(output.name + ".stamp")
    force = force or os.environ.get("PE_FORCE_DAWN", "0") == "1"

    sources = sources_for(target, source)
    input_digest = _input_digest(target, entry, source)
    if not force and _stamp_matches(output, stamp_path, input_digest):
        return output

    archive_path = kit(target, entry)
    output_dir.mkdir(parents=True, exist_ok=True)

    with temporary_directory(prefix=".dawn-", dir=output_dir) as temp:
        work = Path(temp)
        extract(archive_path, work, entry["name"], entry["dawn_lib"])
        sdk = work / entry["name"]
        includes = sdk / "include"
        platform_headers(includes, source=source)
        result = work / output.name
        family = platform_family(target)
        if family == "macos":
            _build_macos(entry, sources, root, source, sdk, includes, work, result)
        elif family == "linux":
            _build_linux(entry, sources, root, source, sdk, includes, work, result)
        elif family == "windows":
            _build_windows(entry, sources, root, source, sdk, includes, work, result)
        else:
            raise ValueError(f"Unsupported WebGPU target family: {family}")

        check_no_local_paths(
            result,
            local_path_needles(root, work),
            case_insensitive=(family == "windows"),
        )
        if not output.is_file() or digest(output) != digest(result):
            result.replace(output)
    _write_stamp(output, stamp_path, input_digest)
    return output


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--platform",
        choices=sorted(ARTIFACTS),
        default=None,
        help="Target platform (defaults to current host)",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Rebuild even when input sources and Dawn revision stamp already match",
    )
    args = parser.parse_args(argv)
    build(args.platform, force=args.force)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f"WebGPU build failed: {exc}")
