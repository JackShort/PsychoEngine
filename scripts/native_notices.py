#!/usr/bin/env python3
"""Build or verify the native PsychoEngine (pe CLI + player-desktop) offline third-party notices."""
import argparse
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from . import browser_notices as common, release_licenses as licenses
else:
    import browser_notices as common
    import release_licenses as licenses

ROOT = Path(__file__).resolve().parents[1]
NAME = "NATIVE-THIRD-PARTY-NOTICES.txt"
DEFAULT_REL = "licenses/native/" + NAME
require = licenses.require


def _recorded_target(path):
    if not path.is_file() or path.is_symlink():
        return None
    head = path.read_text(encoding="utf-8", errors="replace").splitlines()[:2]
    if not head:
        return None
    match = re.match(r"^PsychoEngine desktop player for ([a-z0-9_-]+)$", head[0].strip())
    return match.group(1) if match else None


def zig_runtime(prefix=None):
    """Notices of the C runtime that Zig links into a windows-gnu player.

    The linker map is not read. Every notice in the runtime's source that names
    a copyright holder is kept, linked or not.
    """
    if prefix is None:
        try:
            text = subprocess.run(["zig", "env"], capture_output=True, text=True, check=True).stdout
        except (OSError, subprocess.CalledProcessError):
            raise licenses.InventoryError("Zig is required for the notices of a windows-gnu player")
        found = re.search(r'"?lib_dir"?\s*[=:]\s*"([^"]+)"', text)
        require(found, "could not locate Zig's library folder")
        prefix = Path(found[1])
    grant = next((p for p in (prefix.parent / "LICENSE", prefix.parent.parent / "LICENSE") if p.is_file()), None)
    require(grant, "missing Zig license")
    rows = [("Zig compiler runtime", grant.read_bytes())]
    for name, title in [("libcxx", "LLVM C++ library"), ("libcxxabi", "LLVM C++ ABI library"), ("libunwind", "LLVM unwinder")]:
        rows.append((title, (prefix / name / "LICENSE.TXT").read_bytes()))
    mingw = prefix / "libc/mingw"
    rows.append(("MinGW-w64 runtime", (mingw / "COPYING").read_bytes()))
    seen = {}
    for path in sorted(p for p in mingw.rglob("*") if p.suffix in (".c", ".h", ".S") and p.is_file()):
        for comment in re.findall(rb"/\*.*?\*/", path.read_bytes(), re.S):
            if re.search(rb"(?i)copyright\s*(?:\(c\)|\d{4})", comment):
                seen.setdefault(comment, path.relative_to(mingw).as_posix())
    require(len(seen) > 5, "incomplete MinGW-w64 source notices")
    return rows + [("MinGW-w64 " + name, comment) for comment, name in seen.items()]


def render(book, root=ROOT, runtime=()):
    first = common.read(root, "LICENSE")
    require(
        first.startswith(b"MIT License\n") and b"Copyright (c) 2026 John Osman-Short\n" in first,
        "review the first-party license change",
    )

    data = book.data
    target = data["target"]
    plat = data["platform"]
    desk_t = data["workspace"]["targets"]["desktop"]
    pe_t = data["workspace"]["targets"]["native"]

    ffi_libs = [lib for lib in data["ffiLibraries"] if lib.get("activeForTarget", True)]
    ffi_ids = {lib["id"] for lib in ffi_libs}
    require("dawn" in ffi_ids and "wgpu" not in ffi_ids, "wrong WebGPU driver inventory for " + target)
    require(
        {"sdl3", "dawn", "openssl", "libbrotli", "meshoptimizer", "ufbx", "miniaudio"} <= ffi_ids,
        "incomplete native C-FFI library inventory",
    )

    native_vendored = [
        p
        for p in data["vendoredPackages"]
        if ({"native", "desktop"} & set(p["uses"])) and p.get("activeForTarget", True)
    ]
    require({"abi", "brotli", "gpu"} <= {p["name"] for p in native_vendored}, "incomplete Venom vendored pkg/* set")

    title = "PsychoEngine desktop player for " + target
    lines = [
        title,
        "=" * len(title),
        "",
        "This notice covers the native PsychoEngine executables (pe CLI / MCP host and",
        "player-desktop) built from the Venom workspace (workspace.blood).",
        "WebGPU and WGSL use Dawn and Tint.",
        f"  Target: {target} ({data['targetLabel']}, {data['targetFormat']})",
        f"  Workspace digest (SHA-256): {data['workspaceSha256']}",
        f"  player-desktop: {desk_t['totalPackages']} packages ({desk_t['corePackages']} core, "
        f"{desk_t['pluginCount']} runtime plugins, {desk_t['ffiPackages']} isolated ffi/* shims)",
        f"  pe CLI / MCP:   {pe_t['totalPackages']} packages ({pe_t['corePackages']} core, "
        f"{pe_t['pluginCount']} plugins, {pe_t['ffiPackages']} isolated ffi/* shims + pe-script loader)",
        "",
        "Game content, third-party plugins, and imported assets keep their own terms.",
        "First-party engine core, all 22 Tier 1 plugins, C23 shims under ffi/*/c/*,",
        "pe-script dynamic loader, and web/*.mjs runtime scripts use the MIT license below.",
    ]
    common.append_text(lines, "PsychoEngine and First-Party Native & Web Code", first)

    texts = {}

    def ref(key):
        raw = book.files[key]
        return texts.setdefault(raw, "N%03d" % (1 + len(texts)))

    venom = data["venom"]
    lines += [
        "",
        "Venom Compiler Runtime, Standard Library & Vendored pkg/*",
        "=========================================================",
        f"{venom['name']}  ({venom['license']})",
        f"  {venom['upstream']}",
        f"  {venom['copyright']}",
    ]
    for path in venom["notices"]:
        lines.append(f"  [{ref(path)}] licenses/{path}")

    lines += ["", f"Vendored Venom packages active for {target}:"]
    for pkg in sorted(native_vendored, key=lambda item: item["name"]):
        uses = ", ".join(r for r in pkg["uses"] if r in ("native", "desktop"))
        lines += [
            f"  {pkg['workspacePath']} ({pkg['name']})  ({pkg['license']})  uses: {uses}",
            f"    {pkg['upstream']}",
            f"    manifest SHA-256 {pkg['manifestSha256']}",
        ]
        for path in pkg["notices"]:
            lines.append(f"    [{ref(path)}] licenses/{path}")

    lines += licenses.ported_lines(book, ref, ["native", "desktop"])

    lines += ["", "Venom standard library upstream attributions:"]
    for attr in data["stdlibAttributions"]:
        lines += [
            f"  {attr['name']}  ({attr['license']})",
            f"    {attr['source']}",
            f"    {attr['copyright']}",
            f"    Scope: {attr['scope']}",
        ]
        for path in attr["notices"]:
            lines.append(f"    [{ref(path)}] licenses/{path}")

    lines += [
        "",
        "Curated Native C-FFI Libraries (ffi/*)",
        "======================================",
        "Isolated behind allow_ffi: true boundaries under ffi/*.",
        "Optional author-only codecs and optional TLS/QUIC backends are included for full attribution.",
        "",
    ]
    for lib in ffi_libs:
        req = "optional" if lib["optional"] else "required"
        lines += [
            f"{lib['name']} {lib['version']}  ({lib['license']})  [{req}]  shim: {lib['ffiPackage']}  uses: {', '.join(lib['uses'])}",
            f"  {lib['source']}",
            f"  {lib['copyright']}",
        ]
        for path in lib["notices"]:
            lines.append(f"  [{ref(path)}] licenses/{path}")

    sys_info = data["systemLibraries"]
    lines += [
        "",
        f"OS System Libraries & Frameworks ({plat} — Provided by Host OS)",
        "---------------------------------------------------------------",
    ]
    if sys_info["libs"]:
        lines.append("  Libraries:  " + ", ".join(sys_info["libs"]))
    if sys_info["frameworks"]:
        lines.append("  Frameworks: " + ", ".join(sys_info["frameworks"]))
    if plat == "windows":
        lines += [
            "  Direct3D 12 shader compiler (dxcompiler.dll): optional Microsoft redistributable",
            "  tracked in licenses/shader-compiler.json and staged via scripts/shader_compiler.py.",
        ]
        if target.endswith("-windows-msvc") and "ffi/msvc-redist.txt" in book.files:
            lines += [
                "  Microsoft Visual C++ Redistributable Runtime (msvcp140.dll,",
                "  msvcp140_atomic_wait.dll, vcruntime140.dll, vcruntime140_1.dll):",
                "  unmodified Microsoft redistributable DLLs staged app-locally via scripts/vc_runtime.py.",
                f"  [{ref('ffi/msvc-redist.txt')}] licenses/ffi/msvc-redist.txt",
            ]

    lines += [
        "",
        "Bundled Browser Runtime Notices (web/*.mjs)",
        "===========================================",
        "The native CLI packages PsychoEngine's pure-Venom browser player (player-web.wasm,",
        "0 Rust crates, 0 C libraries, 0 wasm-bindgen, 0 host imports) alongside first-party",
        "MIT ES modules (0 third-party JS bundles):",
    ]
    for pattern in data["webRuntime"]["globs"]:
        lines.append(f"  {pattern}  ({data['webRuntime']['license']}, {data['webRuntime']['copyright']})")

    lines += ["", "Interface Fonts", "==============="]
    for font in sorted(data["fonts"], key=lambda item: item["face"]):
        lines += [
            f"{font['face']}  ({font['license']})  [{ref(font['notice'])}] licenses/{font['notice']}",
            *("  " + line for line in font["copyright"]),
        ]

    if runtime:
        lines += ["", "C and C++ Runtime", "Linked into the program from Zig's distribution of MinGW-w64 and LLVM."]
        for rt_title, raw in runtime:
            lines.append(f"  [{texts.setdefault(raw, 'N%03d' % (1 + len(texts)))}] {rt_title}")

    lines += ["", "License and Attribution Texts", "============================="]
    for raw, label in texts.items():
        common.append_text(lines, f"[{label}]", raw)

    body = ("\n".join(lines) + "\n").encode("utf-8")
    require(not licenses.PRIVATE.search(body), "private machine path in native notices")
    open_review = sorted({b["component"] for b in data["blockers"]})
    return body, open_review


def check(root, book, rel=DEFAULT_REL, runtime=()):
    body, review = render(book, root, runtime=runtime)
    if isinstance(rel, Path) and rel.is_absolute():
        require(not rel.is_symlink() and rel.is_file(), "missing native notice file: " + str(rel))
        actual = rel.read_bytes()
    else:
        actual = common.read(root, str(rel))
    require(
        actual == body,
        f"Native notices differ at {rel}. Review then run scripts/native_notices.py --write",
    )
    return body, review


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Venom target triple or alias (defaults to host or recorded target)")
    parser.add_argument("--output", type=Path, help=f"output or verified notice path (default: {DEFAULT_REL})")
    parser.add_argument("--write", action="store_true", help="refresh the tracked native notice file")
    parser.add_argument("--check", action="store_true", help="verify the native notice file")
    parser.add_argument("--verify", action="store_true", help="alias for --check")
    args = parser.parse_args(argv)

    check_mode = args.check or args.verify or (not args.write and args.output is None)
    write_mode = args.write or (args.output is not None and not check_mode)
    require(not (args.write and (args.check or args.verify)), "cannot combine --write with --check/--verify")

    target_path = args.output if args.output is not None else (ROOT / DEFAULT_REL)
    target = args.target
    if check_mode and target is None:
        target = _recorded_target(target_path)

    book = licenses.collect(target)
    runtime = zig_runtime() if book.data["target"].endswith("-windows-gnu") else ()
    if write_mode:
        target_path.parent.mkdir(parents=True, exist_ok=True)
        require(not target_path.is_symlink(), "refusing to overwrite symlink native notice")
        body, review = render(book, ROOT, runtime=runtime)
        target_path.write_bytes(body)
        # Re-verify written bytes immediately.
        rel = target_path.resolve() if args.output is not None else DEFAULT_REL
        body, review = check(ROOT, book, rel=rel, runtime=runtime)
    else:
        rel = target_path.resolve() if args.output is not None else DEFAULT_REL
        body, review = check(ROOT, book, rel=rel, runtime=runtime)

    print(
        licenses.encoded(
            {
                "bytes": len(body),
                "sha256": licenses.digest(body),
                "target": book.data["target"],
                "ffiLibraries": sum(1 for lib in book.data["ffiLibraries"] if lib.get("activeForTarget", True)),
                "reviewRequired": review,
                "verified": True,
            }
        ).decode("utf-8"),
        end="",
    )


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, licenses.InventoryError) as error:
        sys.exit(str(error))
