#!/usr/bin/env python3
"""Stage official Microsoft Visual C++ Redistributable CRT DLLs beside a Windows desktop player.

Native Windows MSVC builds link against the dynamic release C++ runtime (/MD) required by
Google's prebuilt Dawn library (webgpu_dawn.lib) and Venom's Windows MSVC target. To let
exported games start on clean Windows 10/11 PCs without installing vc_redist.x64.exe, this
script inspects the player's PE32+ import table, resolves the transitive closure of required
Microsoft Visual C++ 14.x runtime DLLs, verifies each DLL's PE32+ architecture, version, and
Microsoft Authenticode signature from Visual Studio's official Redistributable folder
(`VC/Redist/MSVC/<version>/<arch>/Microsoft.VC*.CRT`, never System32 or debug `*d.dll`),
stages them app-locally beside the player, and records them in `NATIVE-THIRD-PARTY-NOTICES.txt`.

Cross-built MinGW-w64 players (`x86_64-pc-windows-gnu`) that import zero VC++ runtime DLLs
stage nothing and clear any stale CRT DLLs from the output folder.
"""
import argparse
from collections import deque
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys

if __package__:
    from . import shader_compiler
else:
    import shader_compiler

ROOT = Path(__file__).resolve().parents[1]
MACHINES = {"x64": 0x8664, "arm64": 0xAA64}
HEADING = "Microsoft Visual C++ Redistributable Runtime"
DXC_HEADING = shader_compiler.HEADING

# Official Microsoft Visual C++ 14.x non-debug redistributable CRT DLLs eligible for app-local staging.
ALLOWED_DLLS = frozenset({
    "concrt140.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
    "msvcp140_2.dll",
    "msvcp140_atomic_wait.dll",
    "msvcp140_codecvt_ids.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "vcruntime140_threads.dll",
})

# Any import matching these prefixes outside ALLOWED_DLLS (e.g. debug *d.dll) is refused loudly.
VC_FAMILY_PREFIXES = ("msvcp", "vcruntime", "concrt", "vccorlib", "ucrtbased")

# Windows 10/11 OS built-in DLLs (plus api-ms-win-* / ext-ms-win-* API sets) that never need staging.
WINDOWS_BUILTIN_DLLS = frozenset({
    "advapi32.dll",
    "avrt.dll",
    "bcrypt.dll",
    "bcryptprimitives.dll",
    "cfgmgr32.dll",
    "combase.dll",
    "crypt32.dll",
    "d3d11.dll",
    "d3d12.dll",
    "dbghelp.dll",
    "dnsapi.dll",
    "dwmapi.dll",
    "dxgi.dll",
    "gdi32.dll",
    "glu32.dll",
    "hid.dll",
    "imm32.dll",
    "iphlpapi.dll",
    "kernel32.dll",
    "kernelbase.dll",
    "mmdevapi.dll",
    "msvcrt.dll",
    "netapi32.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "powrprof.dll",
    "psapi.dll",
    "rpcrt4.dll",
    "sechost.dll",
    "setupapi.dll",
    "shcore.dll",
    "shell32.dll",
    "shlwapi.dll",
    "ucrtbase.dll",
    "user32.dll",
    "userenv.dll",
    "uxtheme.dll",
    "version.dll",
    "winhttp.dll",
    "winmm.dll",
    "ws2_32.dll",
    "xinput1_4.dll",
})


class Refused(ValueError):
    pass


def require(ok, message):
    if not ok:
        raise Refused(message)


def is_windows_builtin(dll_name):
    low = dll_name.lower()
    if low in WINDOWS_BUILTIN_DLLS:
        return True
    return low.startswith(("api-ms-win-crt-", "api-ms-win-core-", "ext-ms-win-"))


def is_vc_family(dll_name):
    return dll_name.lower().startswith(VC_FAMILY_PREFIXES)


def _read_pe_sections(raw):
    require(len(raw) >= 0x80 and raw[:2] == b"MZ", "not a Windows PE binary")
    pe = struct.unpack_from("<I", raw, 0x3C)[0]
    require(pe + 24 <= len(raw) and raw[pe:pe + 4] == b"PE\0\0", "damaged Windows PE header")
    num_sections = struct.unpack_from("<H", raw, pe + 6)[0]
    opt_size = struct.unpack_from("<H", raw, pe + 20)[0]
    opt = pe + 24
    require(opt + opt_size <= len(raw) and opt_size >= 112, "truncated PE optional header")
    require(struct.unpack_from("<H", raw, opt)[0] == 0x20B, "expected a 64-bit PE32+ binary")
    num_dirs = struct.unpack_from("<I", raw, opt + 108)[0]
    sec_table = opt + opt_size
    require(sec_table + 40 * num_sections <= len(raw), "truncated PE section table")
    sections = []
    for i in range(num_sections):
        at = sec_table + 40 * i
        vsize, vaddr, rsize, rptr = struct.unpack_from("<4I", raw, at + 8)
        sections.append((vaddr, vsize, rptr, rsize))
    return pe, opt, num_dirs, sections


def _rva_to_offset(sections, rva, total_len):
    for vaddr, vsize, rptr, rsize in sections:
        span = max(vsize, rsize)
        if vaddr <= rva < vaddr + span:
            delta = rva - vaddr
            if delta < rsize and rptr + delta < total_len:
                return rptr + delta
    return None


def _read_cstr(raw, off):
    if off is None or off >= len(raw):
        return None
    end = raw.find(b"\0", off, min(len(raw), off + 260))
    if end <= off:
        return None
    try:
        return raw[off:end].decode("ascii").lower()
    except UnicodeDecodeError:
        return None


def pe_imports(source, *, include_delay=True):
    """Return sorted lowercase DLL names imported by a PE32+ executable or DLL."""
    raw = source.read_bytes() if isinstance(source, Path) else bytes(source)
    _, opt, num_dirs, sections = _read_pe_sections(raw)
    dlls = set()

    # Data directory 1: standard Import Table (20-byte IMAGE_IMPORT_DESCRIPTOR entries).
    if num_dirs > 1 and opt + 112 + 16 <= len(raw):
        imp_rva, imp_sz = struct.unpack_from("<II", raw, opt + 112 + 8)
        if imp_rva and imp_sz:
            base = _rva_to_offset(sections, imp_rva, len(raw))
            require(base is not None, "unmapped PE import directory")
            pos = base
            limit = min(len(raw), base + max(imp_sz, 20))
            while pos + 20 <= limit:
                ilt, ts, fwd, name_rva, iat = struct.unpack_from("<5I", raw, pos)
                if not (ilt or ts or fwd or name_rva or iat):
                    break
                if name_rva:
                    name = _read_cstr(raw, _rva_to_offset(sections, name_rva, len(raw)))
                    require(name is not None, "unmapped PE import DLL name")
                    dlls.add(name)
                pos += 20

    # Data directory 13: Delay-Load Import Table (32-byte ImgDelayDescr entries).
    if include_delay and num_dirs > 13 and opt + 112 + 14 * 8 <= len(raw):
        dimp_rva, dimp_sz = struct.unpack_from("<II", raw, opt + 112 + 13 * 8)
        if dimp_rva and dimp_sz:
            base = _rva_to_offset(sections, dimp_rva, len(raw))
            require(base is not None, "unmapped PE delay-import directory")
            pos = base
            limit = min(len(raw), base + max(dimp_sz, 32))
            while pos + 32 <= limit:
                attrs, name_rva = struct.unpack_from("<II", raw, pos)
                if not name_rva:
                    break
                if attrs & 1:
                    name = _read_cstr(raw, _rva_to_offset(sections, name_rva, len(raw)))
                    require(name is not None, "unmapped PE delay-import DLL name")
                    dlls.add(name)
                pos += 32

    return sorted(dlls)


def verify_authenticode_win32(path):
    """Verify the Windows Authenticode signature of `path` offline via WinVerifyTrust."""
    if os.name != "nt":
        return
    import ctypes.wintypes as wt

    class GUID(ctypes.Structure):
        _fields_ = [
            ("Data1", wt.DWORD),
            ("Data2", wt.WORD),
            ("Data3", wt.WORD),
            ("Data4", ctypes.c_ubyte * 8),
        ]

    class WINTRUST_FILE_INFO(ctypes.Structure):
        _fields_ = [
            ("cbStruct", wt.DWORD),
            ("pcwszFilePath", wt.LPCWSTR),
            ("hFile", wt.HANDLE),
            ("pgKnownSubject", ctypes.c_void_p),
        ]

    class WINTRUST_DATA(ctypes.Structure):
        _fields_ = [
            ("cbStruct", wt.DWORD),
            ("pPolicyCallbackData", ctypes.c_void_p),
            ("pSIPClientData", ctypes.c_void_p),
            ("dwUIChoice", wt.DWORD),
            ("fdwRevocationChecks", wt.DWORD),
            ("dwUnionChoice", wt.DWORD),
            ("pFile", ctypes.POINTER(WINTRUST_FILE_INFO)),
            ("dwStateAction", wt.DWORD),
            ("hWVTStateData", wt.HANDLE),
            ("pwszURLReference", wt.LPCWSTR),
            ("dwProvFlags", wt.DWORD),
            ("dwUIContext", wt.DWORD),
            ("pSignatureSettings", ctypes.c_void_p),
        ]

    wintrust = ctypes.WinDLL("wintrust", use_last_error=True)
    action = GUID(
        0x00AAC56B,
        0xCD44,
        0x11D0,
        (ctypes.c_ubyte * 8)(0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE),
    )
    file_info = WINTRUST_FILE_INFO(ctypes.sizeof(WINTRUST_FILE_INFO), str(path), None, None)
    data = WINTRUST_DATA(
        cbStruct=ctypes.sizeof(WINTRUST_DATA),
        dwUIChoice=2,            # WTD_UI_NONE
        fdwRevocationChecks=0,   # WTD_REVOKE_NONE
        dwUnionChoice=1,         # WTD_CHOICE_FILE
        pFile=ctypes.pointer(file_info),
        dwStateAction=1,         # WTD_STATEACTION_VERIFY
        dwProvFlags=0x00001000,  # WTD_CACHE_ONLY_URL_RETRIEVAL
    )
    status = wintrust.WinVerifyTrust(None, ctypes.byref(action), ctypes.byref(data)) & 0xFFFFFFFF
    data.dwStateAction = 2  # WTD_STATEACTION_CLOSE
    wintrust.WinVerifyTrust(None, ctypes.byref(action), ctypes.byref(data))
    require(
        status == 0,
        f"{path.name} failed Windows Authenticode signature verification (WinVerifyTrust=0x{status:08x})",
    )


def dotted(version):
    return ".".join(map(str, version))


def inspect(path, arch, *, verify_signature=True):
    """Validate that `path` is an official signed VC++ 14.x redistributable DLL for `arch`."""
    path = Path(path)
    low = path.name.lower()
    require(low in ALLOWED_DLLS, f"{path.name} is not an approved Visual C++ redistributable runtime DLL")
    require(not path.is_symlink() and path.is_file(), f"missing Visual C++ runtime DLL: {path.name}")
    raw = path.read_bytes()
    require(len(raw) > 0x100 and raw[:2] == b"MZ", f"{path.name} is not a DLL")
    pe = struct.unpack_from("<I", raw, 0x3C)[0]
    require(len(raw) > pe + 0xB0 and raw[pe:pe + 4] == b"PE\0\0", f"{path.name} is not a DLL")
    machine, = struct.unpack_from("<H", raw, pe + 4)
    flags, = struct.unpack_from("<H", raw, pe + 22)
    require(machine == MACHINES[arch] and (flags & 0x2000), f"{path.name} is not a DLL for {arch}")
    require(struct.unpack_from("<H", raw, pe + 24)[0] == 0x20B, f"{path.name} is not a 64-bit DLL")

    # Data directory 4: Attribute Certificate Table (file offset + size).
    cert_offset, cert_size = struct.unpack_from("<II", raw, pe + 24 + 112 + 4 * 8)
    require(cert_size and cert_offset + cert_size <= len(raw), f"{path.name} carries no Microsoft signature")
    cert_blob = raw[cert_offset:cert_offset + cert_size]
    require(b"Microsoft Corporation" in cert_blob, f"{path.name} is not signed by Microsoft Corporation")
    if verify_signature:
        verify_authenticode_win32(path)

    version = shader_compiler.read_version(raw)
    require(version is not None and version[0] == 14, f"{path.name} does not carry a VC++ 14.x file version")
    imports = pe_imports(raw)
    return {
        "name": low,
        "version": version,
        "bytes": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
        "imports": imports,
    }


def _is_system_dir(path):
    parts = {p.lower() for p in path.resolve().parts}
    return bool(parts & {"system32", "syswow64", "winsxs"})


def _crt_dirs_under(base, arch):
    """Yield `(crt_dir, version_label)` from a Visual Studio `VC/Redist/MSVC` or version folder."""
    base = Path(base)
    if not base.is_dir():
        return
    # Direct CRT folder (e.g. `--from .../x64/Microsoft.VC143.CRT` or flat test fixture).
    if any((base / dll).is_file() for dll in ("vcruntime140.dll", "msvcp140.dll")):
        label = base.parent.parent.name if base.parent.name.lower() == arch else base.name
        yield base, label
        return

    # `<base>/<arch>/Microsoft.VC*.CRT` (e.g. VCToolsRedistDir or a specific version folder).
    arch_dir = base / arch
    if arch_dir.is_dir():
        for crt in sorted(arch_dir.glob("Microsoft.VC*.CRT"), reverse=True):
            if crt.is_dir():
                yield crt, base.name

    # `<base>/<version>/<arch>/Microsoft.VC*.CRT` (e.g. `VC/Redist/MSVC`).
    def ver_key(folder):
        parts = folder.name.split(".")
        if all(p.isdigit() for p in parts):
            return (1, [int(p) for p in parts])
        return (0, [0])

    candidates = [
        d for d in base.iterdir()
        if d.is_dir() and d.name.lower() not in ("debug_nonredist", "onecore")
    ]
    for ver_dir in sorted(candidates, key=ver_key, reverse=True):
        arch_sub = ver_dir / arch
        if arch_sub.is_dir():
            for crt in sorted(arch_sub.glob("Microsoft.VC*.CRT"), reverse=True):
                if crt.is_dir():
                    yield crt, ver_dir.name


def _vs_install_roots():
    roots = []
    seen = set()

    def add(p):
        p = Path(p)
        key = str(p).lower()
        if key not in seen and p.is_dir():
            seen.add(key)
            roots.append(p)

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
                    add(found)
            except (OSError, subprocess.CalledProcessError):
                pass
    for pf_var in ("ProgramFiles", "ProgramFiles(x86)"):
        pf = os.environ.get(pf_var)
        if not pf:
            continue
        for year in ("2022", "2019"):
            for edition in ("Enterprise", "Professional", "Community", "BuildTools"):
                add(Path(pf) / f"Microsoft Visual Studio/{year}/{edition}")
    return roots


def locate(given, arch):
    """Find the official Visual Studio Redistributable MSVC CRT folder (never System32)."""
    if given is not None:
        given = Path(given)
        require(given.is_dir(), f"Visual C++ redistributable directory not found: {given}")
        require(not _is_system_dir(given), "refusing to copy Visual C++ runtime DLLs from Windows system directories")
        found = next(_crt_dirs_under(given, arch), None)
        require(found is not None, f"no Microsoft Visual C++ {arch} CRT redistributable DLLs in {given}")
        return found

    env_redist = os.environ.get("VCToolsRedistDir")
    if env_redist:
        p = Path(env_redist)
        if p.is_dir() and not _is_system_dir(p):
            found = next(_crt_dirs_under(p, arch), None)
            if found is not None:
                return found

    for vs_root in _vs_install_roots():
        msvc_redist = vs_root / "VC/Redist/MSVC"
        found = next(_crt_dirs_under(msvc_redist, arch), None)
        if found is not None:
            return found
    return None


def _find_dll_case_insensitive(folder, lower_name):
    direct = folder / lower_name
    if direct.is_file():
        return direct
    for entry in folder.iterdir():
        if entry.name.lower() == lower_name and entry.is_file():
            return entry
    return None


def clear(output):
    output = Path(output)
    if not output.is_dir():
        return
    for entry in list(output.iterdir()):
        if entry.is_file() and entry.name.lower() in ALLOWED_DLLS:
            shader_compiler.make_way(entry)


def render_notice(files, redist_label, arch, crt_folder_name):
    lines = [
        "",
        HEADING,
        "=" * len(HEADING),
        "These files are unmodified Microsoft Visual C++ Redistributable runtime DLLs.",
        "They are copyright Microsoft Corporation and are not under PsychoEngine's MIT license.",
    ]
    source_desc = f"Microsoft Visual Studio Redistributable (VC/Redist/MSVC/{redist_label}/{arch}/{crt_folder_name})"
    for item in files:
        lines += [
            f"{item['name']} {dotted(item['version'])}",
            f"  SHA-256 {item['sha256']}",
            f"  Source: {source_desc}",
            "  Terms: Microsoft Visual Studio License Terms (Redistributable Code, https://aka.ms/vs/17/redist.txt)",
        ]
    return "\n".join(lines) + "\n"


def _strip_heading_section(text, heading):
    marker = "\n" + heading + "\n"
    if marker not in text:
        return text
    before, rest = text.split(marker, 1)
    dxc_marker = "\n" + DXC_HEADING + "\n"
    if dxc_marker in rest:
        _, tail = rest.split(dxc_marker, 1)
        return before.rstrip("\n") + "\n" + dxc_marker + tail
    return before.rstrip("\n") + "\n"


def update_notices(notices_path, section_text):
    """Insert or replace the VC++ Runtime section before any trailing DXC section."""
    notices_path = Path(notices_path)
    original = notices_path.read_text(encoding="utf-8")
    cleaned = _strip_heading_section(original, HEADING)
    if section_text:
        dxc_marker = "\n" + DXC_HEADING + "\n"
        if dxc_marker in cleaned:
            head, tail = cleaned.split(dxc_marker, 1)
            updated = head.rstrip("\n") + "\n" + section_text.rstrip("\n") + "\n" + dxc_marker + tail
        else:
            updated = cleaned.rstrip("\n") + "\n" + section_text
    else:
        updated = cleaned
    encoded = updated.encode("utf-8")
    notices_path.write_bytes(encoded)
    receipt = notices_path.with_name("psychoengine-player.json")
    if receipt.is_file():
        rec = dict(json.loads(receipt.read_text(encoding="utf-8")), noticesSha256=hashlib.sha256(encoded).hexdigest())
        receipt.write_bytes((json.dumps(rec, indent=2) + "\n").encode("utf-8"))


def stage(binary, output, arch="x64", *, source=None, notices=None, verify_signature=True):
    """Inspect `binary`, stage its transitive VC++ CRT DLL dependencies into `output`, and update notices."""
    binary = Path(binary)
    output = Path(output)
    imports = pe_imports(binary)

    disallowed = [dll for dll in imports if is_vc_family(dll) and dll not in ALLOWED_DLLS]
    require(
        not disallowed,
        f"{binary.name} imports unsupported or debug Visual C++ runtime DLL(s): {', '.join(disallowed)}",
    )
    direct_vc = sorted(dll for dll in imports if dll in ALLOWED_DLLS)

    if not direct_vc:
        clear(output)
        if notices and Path(notices).is_file():
            update_notices(notices, "")
        return {"found": True, "required": [], "files": [], "runtimeDlls": {}}

    located = locate(source, arch)
    require(
        located is not None,
        f"{binary.name} imports {', '.join(direct_vc)}, but no Visual Studio Redistributable MSVC {arch} CRT "
        "directory was found. Install Visual Studio 2022 C++ Build Tools or set PSYCHOENGINE_VC_REDIST_DIR.",
    )
    crt_dir, redist_label = located

    queue = deque(direct_vc)
    seen = set(direct_vc)
    collected = {}
    while queue:
        dll_name = queue.popleft()
        src_path = _find_dll_case_insensitive(crt_dir, dll_name)
        require(src_path is not None, f"missing required Visual C++ runtime DLL '{dll_name}' in {crt_dir}")
        info = inspect(src_path, arch, verify_signature=verify_signature)
        for imp in info["imports"]:
            if imp in ALLOWED_DLLS:
                if imp not in seen:
                    seen.add(imp)
                    queue.append(imp)
            elif is_vc_family(imp):
                raise Refused(f"{dll_name} imports unsupported Visual C++ runtime DLL: {imp}")
            elif not is_windows_builtin(imp):
                raise Refused(f"{dll_name} imports unexpected non-system DLL: {imp}")
        collected[dll_name] = (src_path, info)

    output.mkdir(parents=True, exist_ok=True)
    clear(output)
    files_out = []
    runtime_map = {}
    for dll_name in sorted(collected):
        src_path, info = collected[dll_name]
        dst = output / dll_name
        if os.name == "nt":
            shader_compiler.make_way(dst)
        shutil.copyfile(src_path, dst)
        files_out.append({
            "name": dll_name,
            "version": dotted(info["version"]),
            "bytes": info["bytes"],
            "sha256": info["sha256"],
        })
        runtime_map[dll_name] = info["sha256"]

    if notices:
        section = render_notice(
            [collected[n][1] for n in sorted(collected)],
            redist_label,
            arch,
            crt_dir.name,
        )
        update_notices(notices, section)

    return {
        "found": True,
        "redistVersion": redist_label,
        "required": sorted(collected),
        "files": files_out,
        "runtimeDlls": runtime_map,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=Path, required=True, help="PE32+ player executable to inspect")
    parser.add_argument("--output", type=Path, required=True, help="destination folder beside the player")
    parser.add_argument("--from", dest="source", type=Path, default=os.environ.get("PSYCHOENGINE_VC_REDIST_DIR") or None)
    parser.add_argument("--arch", choices=sorted(MACHINES), default="x64")
    parser.add_argument("--notices", type=Path, help="player NATIVE-THIRD-PARTY-NOTICES.txt to update")
    args = parser.parse_args(argv)
    result = stage(args.binary, args.output, args.arch, source=args.source, notices=args.notices)
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
