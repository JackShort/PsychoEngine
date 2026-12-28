#!/usr/bin/env python3
"""Build or verify the pure-Venom browser player's offline third-party notices."""
import argparse
from pathlib import Path
import sys

if __package__:
    from . import release_licenses as licenses
else:
    import release_licenses as licenses

ROOT = Path(__file__).resolve().parents[1]
NAME = "THIRD-PARTY-NOTICES.txt"
DEFAULT_REL = "licenses/web/" + NAME
require = licenses.require


def read(root, name):
    return licenses.safe_read(root, name)


def append_text(lines, title, raw):
    """Preserve original UTF-8 license text verbatim."""
    text = raw.decode("utf-8")
    require(text.strip() and "\0" not in text, "invalid text for " + title)
    lines.extend(["", title, "-" * len(title), text.rstrip("\n")])


def render(book, root=ROOT):
    first = read(root, "LICENSE")
    require(
        first.startswith(b"MIT License\n") and b"Copyright (c) 2026 John Osman-Short\n" in first,
        "review the first-party license change",
    )

    data = book.data
    web_target = data["workspace"]["targets"]["web"]
    require(
        web_target["ffiPackages"] == 0
        and web_target["rustCrates"] == 0
        and web_target["wasmBindgen"] is False
        and web_target["vendoredPackages"] == ["abi", "brotli", "gpu"],
        "browser player must be 100% pure Venom (zero Rust crates, zero C FFI, zero wasm-bindgen)",
    )

    web_vendored = [p for p in data["vendoredPackages"] if "web" in p["uses"]]
    require(
        {p["name"] for p in web_vendored} == {"abi", "brotli", "gpu"},
        "unexpected browser vendored package set",
    )
    web_stdlib = [a for a in data["stdlibAttributions"] if "web" in a["uses"]]
    require(bool(web_stdlib), "missing Venom standard library attributions")
    require(
        bool(data["webRuntime"]["globs"]) and data["webRuntime"]["thirdPartyBundles"] == 0,
        "unexpected third-party JS bundle in web/ runtime",
    )

    lines = [
        "PsychoEngine WebGPU Browser Player",
        "==================================",
        "",
        "This notice covers the engine software supplied with a web game export.",
        "The WebAssembly player (targets/player-web, wasm32-unknown-unknown) is 100% pure Venom:",
        "  - caps: [] (zero ambient capabilities)",
        "  - 0 Rust crates, 0 Rust staticlibs, 0 wasm-bindgen",
        "  - 0 native C/C++ libraries, 0 ffi/* packages, 0 host imports",
        f"  - Workspace digest (SHA-256): {data['workspaceSha256']}",
        f"  - Compiled packages: {web_target['totalPackages']} ({web_target['corePackages']} core, "
        f"{web_target['pluginCount']} runtime plugins, vendored pkg/{{abi,brotli,gpu}})",
        "",
        "Game content, third-party plugins, and imported assets keep their own terms.",
        "First-party engine core, 15 runtime plugins, and web/*.mjs host modules use the MIT license below.",
    ]
    append_text(lines, "PsychoEngine and First-Party Web Runtime", first)

    texts = {}

    def ref(key):
        raw = book.files[key]
        return texts.setdefault(raw, "N%03d" % (1 + len(texts)))

    venom = data["venom"]
    lines += [
        "",
        "Venom Compiler Runtime, Standard Library & Vendored Packages",
        "============================================================",
        f"{venom['name']}  ({venom['license']})",
        f"  {venom['upstream']}",
        f"  {venom['copyright']}",
    ]
    for path in venom["notices"]:
        lines.append(f"  [{ref(path)}] licenses/{path}")

    lines += ["", "Vendored Venom packages linked into player-web.wasm:"]
    for pkg in sorted(web_vendored, key=lambda item: item["name"]):
        lines += [
            f"  {pkg['workspacePath']} ({pkg['name']})  ({pkg['license']})  web",
            f"    {pkg['upstream']}",
            f"    manifest SHA-256 {pkg['manifestSha256']}",
        ]
        for path in pkg["notices"]:
            lines.append(f"    [{ref(path)}] licenses/{path}")

    lines += licenses.ported_lines(book, ref, ["web"])

    lines += ["", "Venom standard library upstream attributions:"]
    for attr in web_stdlib:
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
        "First-Party Browser Host Runtime (web/*.mjs)",
        "============================================",
        "Covered by PsychoEngine's MIT License reproduced above (0 third-party JS bundles):",
    ]
    for pattern in data["webRuntime"]["globs"]:
        lines.append(f"  {pattern}  ({data['webRuntime']['license']}, {data['webRuntime']['copyright']})")

    lines += ["", "Interface Fonts", "==============="]
    for font in sorted(data["fonts"], key=lambda item: item["face"]):
        lines += [
            f"{font['face']}  ({font['license']})  [{ref(font['notice'])}] licenses/{font['notice']}",
            *("  " + line for line in font["copyright"]),
        ]

    lines += ["", "License and Attribution Texts", "============================="]
    for raw, label in texts.items():
        append_text(lines, f"[{label}]", raw)

    body = ("\n".join(lines) + "\n").encode("utf-8")
    require(not licenses.PRIVATE.search(body), "private machine path in browser notices")
    return body


def check(root, book, rel=DEFAULT_REL):
    body = render(book, root)
    if isinstance(rel, Path) and rel.is_absolute():
        require(not rel.is_symlink() and rel.is_file(), "missing browser notice file: " + str(rel))
        actual = rel.read_bytes()
    else:
        actual = read(root, str(rel))
    require(
        actual == body,
        f"Browser notices differ at {rel}. Review then run scripts/browser_notices.py --write",
    )
    return body


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh the tracked browser notice file")
    parser.add_argument("--check", action="store_true", help="verify the browser notice file (default)")
    parser.add_argument("--verify", action="store_true", help="alias for --check")
    parser.add_argument("--output", type=Path, help=f"notice file path (default: {DEFAULT_REL})")
    args = parser.parse_args(argv)

    book = licenses.collect()
    target_path = args.output if args.output is not None else (ROOT / DEFAULT_REL)
    if args.write:
        require(not args.check and not args.verify, "cannot combine --write with --check/--verify")
        target_path.parent.mkdir(parents=True, exist_ok=True)
        require(not target_path.is_symlink(), "refusing to overwrite symlink browser notice")
        target_path.write_bytes(render(book, ROOT))

    rel = target_path.resolve() if args.output is not None else DEFAULT_REL
    body = check(ROOT, book, rel=rel)
    print(
        licenses.encoded(
            {
                "bytes": len(body),
                "sha256": licenses.digest(body),
                "target": licenses.WEB,
                "pureVenom": True,
                "rustCrates": 0,
                "ffiLibraries": 0,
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
