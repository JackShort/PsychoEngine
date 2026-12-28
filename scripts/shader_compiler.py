#!/usr/bin/env python3
"""Put Microsoft's shader compiler (DXC) beside a Windows desktop player.

Direct3D 12 with Dawn needs self-signing dxcompiler.dll (>= 1.8.2505) beside the player;
older SDK DXC 1.6 fails shader compilation with E_FAIL under Dawn. The files come from --from
or PSYCHOENGINE_DXC_DIR (an unpacked DXC release, NuGet package, or .zip archive), else from
the pinned official Microsoft DirectXShaderCompiler release cached in ffi/.archives/ (downloaded
when not --offline / PE_OFFLINE=1), else from an installed Windows SDK with DXC >= 1.8.2505.
It reads the files without running them, so it works on any host. licenses/shader-compiler.json
lists files whose origin and terms were looked up, and whether Microsoft lets a game include
them. Any other file is reported as notForDistribution, and --strict refuses it.

Exit status: 0 staged or, without --strict, none found. 1 invalid files. 2 refused by --strict.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import urllib.request
import uuid
import zipfile

ROOT = Path(__file__).resolve().parents[1]
RECORD = ROOT / "licenses/shader-compiler.json"
COMPILER, VALIDATOR = "dxcompiler.dll", "dxil.dll"
# IID_IDxcCompiler3, which Dawn/wgpu asks for. DXC has it from version 1.6, while Dawn D3D12
# requires >= 1.7 and self-signing DXC starts at 1.8.2505 (no separate dxil.dll needed).
INTERFACE = uuid.UUID("228b4687-5a6a-4730-900c-9702b2203f54").bytes_le
MACHINES = {"x64": 0x8664, "arm64": 0xAA64}
HEADING = "Direct3D 12 shader compiler"
# The first DXC release that signs shaders by itself and works cleanly under Dawn D3D12.
SELF_SIGNING = (1, 8, 2505)
RELEASE = "v1.10.2611"
ARCHIVE = {
    "name": "dxc_2026_11_26.zip",
    "url": f"https://github.com/microsoft/DirectXShaderCompiler/releases/download/{RELEASE}/dxc_2026_11_26.zip",
    "sha256": "c3a3a2ae487b80907671eb2b141749a875fe316f50de228d1bf20eb96374f113",
    "files": {
        "x64": ("bin/x64/dxcompiler.dll", "518cca724267f5d89e1ab5610b70cdcb29311ed65bb9f20ce956f451e7245238"),
        "arm64": ("bin/arm64/dxcompiler.dll", "679d7e3c1e47d52f7c15937e764f33bfeb10b871e4d42a188dc460ef57346d0b"),
    },
    "licenses": ("LICENCE-MIT.txt", "LICENSE-LLVM.txt", "LICENSE-MS.txt"),
}


class Refused(ValueError):
    pass


def require(ok, message):
    if not ok:
        raise Refused(message)


def sha256_file(path):
    state = hashlib.sha256()
    with open(path, "rb") as file:
        while chunk := file.read(1 << 20):
            state.update(chunk)
    return state.hexdigest()


def supports_dawn(version):
    """True for self-signing DXC >= 1.8.2505 (excluding Windows SDK 10.0.* versioned DXC 1.5)."""
    v = tuple(version)
    return (v[0] == 1 and v[:3] >= SELF_SIGNING) or (2 <= v[0] < 10)


def read_version(raw):
    fixed = raw.rfind(struct.pack("<II", 0xFEEF04BD, 0x10000))
    if fixed < 0 or fixed + 16 > len(raw):
        return None
    high, low = struct.unpack_from("<II", raw, fixed + 8)
    return [high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF]


def inspect(path, arch):
    """Check that a file is a signed DLL for `arch`, and read its version."""
    raw = path.read_bytes()
    require(len(raw) > 0x100 and raw[:2] == b"MZ", f"{path.name} is not a DLL")
    pe = struct.unpack_from("<I", raw, 0x3C)[0]
    require(len(raw) > pe + 0xB0 and raw[pe:pe + 4] == b"PE\0\0", f"{path.name} is not a DLL")
    machine, = struct.unpack_from("<H", raw, pe + 4)
    flags, = struct.unpack_from("<H", raw, pe + 22)
    require(machine == MACHINES[arch] and flags & 0x2000, f"{path.name} is not a DLL for {arch}")
    require(struct.unpack_from("<H", raw, pe + 24)[0] == 0x20B, f"{path.name} is not a 64-bit DLL")
    # The certificate table is the fifth data directory. Its first field is a file offset.
    offset, size = struct.unpack_from("<II", raw, pe + 24 + 112 + 4 * 8)
    require(size and offset + size <= len(raw), f"{path.name} carries no Microsoft signature")
    require(b"DxcCreateInstance\0" in raw, f"{path.name} is not part of the shader compiler")
    version = read_version(raw)
    require(version is not None, f"{path.name} has no version")
    return dict(name=path.name, version=version, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())


def usable(path):
    if not path.is_file():
        return False
    raw = path.read_bytes()
    if INTERFACE not in raw:
        return False
    version = read_version(raw)
    return version is not None and supports_dawn(version)


def tools_beside_checkout():
    try:
        git = subprocess.run(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return ROOT.parent / "PsychoEngine-tools"
    return Path(git).parent.parent / "PsychoEngine-tools"


def unpack_archive(zip_path, dest_dir, arch, expected_sha=None):
    """Verify and unpack dxcompiler.dll + upstream license files from a DXC release zip."""
    member, member_sha = ARCHIVE["files"][arch]
    if expected_sha is None:
        member_sha = None
    target_dll = dest_dir / member
    if member_sha and target_dll.is_file() and sha256_file(target_dll) == member_sha:
        if all((dest_dir / lic).is_file() for lic in ARCHIVE["licenses"]):
            return target_dll.parent
    if expected_sha:
        require(sha256_file(zip_path) == expected_sha, f"{zip_path.name} has another SHA-256 than the pinned DXC release")
    with zipfile.ZipFile(zip_path) as box:
        names = set(box.namelist())
        if member not in names:
            alt = next((n for n in names if n.lower().endswith(f"/{arch}/{COMPILER}") or n.lower() == f"{arch}/{COMPILER}"), None)
            require(alt is not None, f"no {COMPILER} for {arch} in {zip_path.name}")
            member = alt
        raw_dll = box.read(member)
        if member_sha:
            require(
                hashlib.sha256(raw_dll).hexdigest() == member_sha,
                f"{member} in {zip_path.name} has another SHA-256 than expected",
            )
        target_dll = dest_dir / f"bin/{arch}/{COMPILER}"
        target_dll.parent.mkdir(parents=True, exist_ok=True)
        part = target_dll.with_name(target_dll.name + ".part")
        part.write_bytes(raw_dll)
        part.replace(target_dll)
        for name in sorted(names):
            base = Path(name).name
            if "/" not in name and (base.startswith("LICENSE") or base.startswith("LICENCE")) and base.endswith(".txt"):
                raw_lic = box.read(name).replace(b"\r\n", b"\n")
                lic_dst = dest_dir / base
                lic_part = lic_dst.with_name(lic_dst.name + ".part")
                lic_part.write_bytes(raw_lic)
                lic_part.replace(lic_dst)
    return target_dll.parent


def cached_release(arch, offline=False, cache_root=None):
    """Resolve the pinned self-signing DXC release from local cache or download it into ffi/.archives."""
    env_cache = os.environ.get("PSYCHOENGINE_DXC_CACHE")
    if cache_root is None and env_cache:
        cache_root = Path(env_cache)
    offline = offline or os.environ.get("PE_OFFLINE") == "1"
    name = ARCHIVE["name"]
    expected = ARCHIVE["sha256"]
    kept = cache_root if cache_root is not None else (ROOT / "ffi/.archives")
    if cache_root is not None:
        search_dirs = [cache_root]
    else:
        lib_dir = os.environ.get("PSYCHOENGINE_LIBRARIES")
        search_dirs = ([Path(lib_dir)] if lib_dir else []) + [tools_beside_checkout(), kept]

    zip_path = None
    for folder in search_dirs:
        if not folder.is_dir():
            continue
        for candidate in sorted(folder.rglob(name)):
            if sha256_file(candidate) == expected:
                zip_path = candidate
                break
            print(f"{candidate} has another SHA-256 than pinned DXC {RELEASE}, skipping", file=sys.stderr)
        if zip_path is not None:
            break

    if zip_path is None:
        if offline:
            return None
        kept.mkdir(parents=True, exist_ok=True)
        print(f"downloading {ARCHIVE['url']}", file=sys.stderr)
        part = kept / (name + ".part")
        with urllib.request.urlopen(ARCHIVE["url"], timeout=120) as answer, open(part, "wb") as file:
            shutil.copyfileobj(answer, file)
        if sha256_file(part) != expected:
            part.unlink(missing_ok=True)
            raise Refused(f"{name} from the net has another SHA-256 than pinned DXC {RELEASE}")
        zip_path = kept / name
        part.replace(zip_path)

    return unpack_archive(zip_path, kept / f"dxc-{RELEASE}", arch, expected_sha=expected)


def sdk_folders(arch):
    """The SDK folder that Microsoft lists as redistributable, then its tools, newest first."""
    roots = [os.environ.get("WindowsSdkDir")]
    roots += [str(Path(base) / "Windows Kits/10") for base in (os.environ.get("ProgramFiles(x86)"), os.environ.get("ProgramFiles")) if base]
    number = lambda folder: [int(n) if n.isdigit() else 0 for n in folder.name.split(".")]
    for root in (Path(root) for root in roots if root):
        yield root / "Redist/D3D" / arch
        for version in sorted(root.glob("bin/10.*"), key=number, reverse=True):
            yield version / arch


def locate(given, arch, offline=False, cache_root=None):
    if given:
        if given.is_file() and given.suffix.lower() == ".zip":
            dest = (cache_root or (ROOT / "ffi/.archives")) / ("unpacked-" + sha256_file(given)[:16])
            expected = ARCHIVE["sha256"] if sha256_file(given) == ARCHIVE["sha256"] else None
            return unpack_archive(given, dest, arch, expected_sha=expected)
        # A release archive keeps each architecture in bin/<arch>, a NuGet package in build/native/bin/<arch>.
        folders = [given / inner for inner in ("", f"bin/{arch}", f"build/native/bin/{arch}")]
        found = next((f for f in folders if (f / COMPILER).is_file()), None)
        require(found, f"no {COMPILER} for {arch} in {given.name}")
        return found
    pinned = cached_release(arch, offline=offline, cache_root=cache_root)
    if pinned is not None:
        return pinned
    return next((f for f in sdk_folders(arch) if usable(f / COMPILER)), None)


def collect(folder, arch):
    compiler = inspect(folder / COMPILER, arch)
    require(
        usable(folder / COMPILER),
        f"{COMPILER} {dotted(compiler)} is too old for Dawn Direct3D 12. Use self-signing DXC 1.8.2505 or newer",
    )
    return [compiler]


def dotted(item):
    return ".".join(map(str, item["version"]))


def notice(files, reviewed, texts):
    lines = ["", HEADING, "=" * len(HEADING),
             "These files are Microsoft's and unmodified. They are not under the engine's license."]
    for item in files:
        known = reviewed.get(item["sha256"])
        lines += [f"{item['name']} {dotted(item)}", f"  SHA-256 {item['sha256']}"]
        if known:
            lines += ["  Source: " + known["source"], "  Terms: " + known["terms"]]
        if not known or not known["distribute"]:
            lines.append("  Not cleared for distribution. See docs/native-player.md.")
    for name, text in texts:
        lines += ["", name, "-" * len(name), text.rstrip()]
    return "\n".join(lines) + "\n"


def stage(folder, output, arch, notices=None, record=RECORD):
    files = collect(folder, arch)
    reviewed = {f["sha256"]: f for f in json.loads(record.read_text(encoding="utf-8"))["files"]}
    # License texts that came with a release package, at its top (includes LICENCE-MIT.txt, LICENSE-LLVM.txt, LICENSE-MS.txt).
    near = [folder, *list(folder.parents)[:4]]
    texts = next(
        (
            [(p.name, p.read_text(encoding="utf-8", errors="replace")) for p in found]
            for found in (sorted({*f.glob("LICENSE*.txt"), *f.glob("LICENCE*.txt")}) for f in near)
            if found
        ),
        [],
    )
    output.mkdir(parents=True, exist_ok=True)
    clear(output)
    for item in files:
        shutil.copyfile(folder / item["name"], output / item["name"])
    if notices:
        kept = notices.read_text(encoding="utf-8").split("\n" + HEADING + "\n")[0].rstrip("\n") + "\n"
        text = (kept + notice(files, reviewed, texts)).encode()
        notices.write_bytes(text)
        # native_player.py's receipt vouches for the notices, so it follows a change made by hand.
        receipt = notices.with_name("psychoengine-player.json")
        if receipt.is_file():
            record = dict(json.loads(receipt.read_text(encoding="utf-8")), noticesSha256=hashlib.sha256(text).hexdigest())
            receipt.write_bytes((json.dumps(record, indent=2) + "\n").encode())
    return dict(found=True, files=[dict(f, version=dotted(f)) for f in files],
                notForDistribution=[f["name"] for f in files if not reviewed.get(f["sha256"], {}).get("distribute")])


def make_way(path):
    """Free a name, also while a program uses the file. Windows does not delete such a file, but renames it."""
    for old in path.parent.glob(path.name + ".old-*"):
        try:
            old.unlink()
        except PermissionError:
            pass
    try:
        path.unlink(missing_ok=True)
    except PermissionError:
        path.rename(path.with_name(f"{path.name}.old-{uuid.uuid4().hex[:8]}"))


def clear(output):
    for name in (COMPILER, VALIDATOR):
        make_way(output / name)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", type=Path, required=True, help="the player's folder")
    parser.add_argument("--from", dest="source", type=Path, default=os.environ.get("PSYCHOENGINE_DXC_DIR") or None)
    parser.add_argument("--arch", choices=sorted(MACHINES), default="x64")
    parser.add_argument("--notices", type=Path, help="the player's notice file, to add these files to")
    parser.add_argument("--strict", action="store_true", help="for a release: refuse missing files, and files not cleared for distribution")
    parser.add_argument("--offline", action="store_true", help="never download the pinned DXC release archive")
    args = parser.parse_args()
    folder = locate(args.source and Path(args.source), args.arch, offline=args.offline)
    if not folder:
        clear(args.output)
        print(json.dumps(dict(found=False)))
        print(f"No {COMPILER} from self-signing DXC 1.8.2505 or newer. Set PSYCHOENGINE_DXC_DIR to an unpacked DXC release or let "
              "shader_compiler.py fetch the pinned release. Without it a 3D game cannot run on Direct3D 12. See docs/native-player.md.", file=sys.stderr)
        return 2 if args.strict else 0
    if args.strict:
        reviewed = {f["sha256"] for f in json.loads(RECORD.read_text(encoding="utf-8"))["files"] if f["distribute"]}
        open_items = [f["name"] for f in collect(folder, args.arch) if f["sha256"] not in reviewed]
        if open_items:
            print("Not cleared for distribution in licenses/shader-compiler.json: " + ", ".join(open_items), file=sys.stderr)
            return 2
    print(json.dumps(stage(folder, args.output, args.arch, args.notices)))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
