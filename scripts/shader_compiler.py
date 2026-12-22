#!/usr/bin/env python3
"""Put Microsoft's shader compiler (DXC) beside a Windows desktop player.

Direct3D 12 needs dxcompiler.dll beside the player. The files come from --from or
PSYCHOENGINE_DXC_DIR, a folder of an unpacked DXC release or NuGet package, else from
an installed Windows SDK. Nothing is downloaded. It reads the files without running them,
so it works on any host. licenses/shader-compiler.json lists files whose origin and terms
were looked up, and whether Microsoft lets a game include them. Any other file is reported
as notForDistribution, and --strict refuses it.

Exit status: 0 staged or, without --strict, none found. 1 invalid files. 2 refused by --strict.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import uuid

ROOT = Path(__file__).resolve().parents[1]
RECORD = ROOT / "licenses/shader-compiler.json"
COMPILER, VALIDATOR = "dxcompiler.dll", "dxil.dll"
# IID_IDxcCompiler3, which wgpu asks for. DXC has it from version 1.6. The SDK also holds 1.5.
INTERFACE = uuid.UUID("228b4687-5a6a-4730-900c-9702b2203f54").bytes_le
MACHINES = {"x64": 0x8664, "arm64": 0xAA64}
HEADING = "Direct3D 12 shader compiler"
# The first DXC release that signs shaders by itself. Older ones load dxil.dll for that,
# and Direct3D 12 refuses a shader without a signature.
SELF_SIGNING = (1, 8, 2505)


class Refused(ValueError):
    pass


def require(ok, message):
    if not ok:
        raise Refused(message)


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
    fixed = raw.rfind(struct.pack("<II", 0xFEEF04BD, 0x10000))
    require(fixed >= 0, f"{path.name} has no version")
    high, low = struct.unpack_from("<II", raw, fixed + 8)
    return dict(name=path.name, version=[high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF],
                bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())


def usable(path):
    return path.is_file() and INTERFACE in path.read_bytes()


def sdk_folders(arch):
    """The SDK folder that Microsoft lists as redistributable, then its tools, newest first."""
    roots = [os.environ.get("WindowsSdkDir")]
    roots += [str(Path(base) / "Windows Kits/10") for base in (os.environ.get("ProgramFiles(x86)"), os.environ.get("ProgramFiles")) if base]
    number = lambda folder: [int(n) if n.isdigit() else 0 for n in folder.name.split(".")]
    for root in (Path(root) for root in roots if root):
        yield root / "Redist/D3D" / arch
        for version in sorted(root.glob("bin/10.*"), key=number, reverse=True):
            yield version / arch


def locate(given, arch):
    if given:
        # A release archive keeps each architecture in bin/<arch>, a NuGet package in build/native/bin/<arch>.
        folders = [given / inner for inner in ("", f"bin/{arch}", f"build/native/bin/{arch}")]
        found = next((f for f in folders if (f / COMPILER).is_file()), None)
        require(found, f"no {COMPILER} for {arch} in {given.name}")
        return found
    return next((f for f in sdk_folders(arch) if usable(f / COMPILER)), None)


def collect(folder, arch):
    compiler = inspect(folder / COMPILER, arch)
    require(usable(folder / COMPILER), f"{COMPILER} {dotted(compiler)} is too old. Use DXC 1.6 or newer")
    version = tuple(compiler["version"])
    if version[0] == 1 and version[:3] >= SELF_SIGNING:
        return [compiler]
    require((folder / VALIDATOR).is_file(), f"{COMPILER} {dotted(compiler)} needs {VALIDATOR} beside it to sign shaders")
    return [compiler, inspect(folder / VALIDATOR, arch)]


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
    # License texts that came with a release package, at its top.
    near = [folder, *list(folder.parents)[:4]]
    texts = next(([(p.name, p.read_text(encoding="utf-8", errors="replace")) for p in found]
                  for found in (sorted(f.glob("LICENSE*.txt")) for f in near) if found), [])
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
    args = parser.parse_args()
    folder = locate(args.source and Path(args.source), args.arch)
    if not folder:
        clear(args.output)
        print(json.dumps(dict(found=False)))
        print(f"No {COMPILER} from DXC 1.6 or newer. Set PSYCHOENGINE_DXC_DIR to an unpacked DXC release or, on Windows, install the "
              "Windows SDK. Without it a 3D game cannot run on Direct3D 12. See docs/native-player.md.", file=sys.stderr)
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
