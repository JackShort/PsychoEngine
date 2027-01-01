#!/usr/bin/env python3
"""Collect, regenerate, or verify PsychoEngine's Venom + curated C-FFI third-party notices."""

import argparse
from datetime import date
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import shutil
import sys

ROOT = Path(__file__).resolve().parents[1]
WEB = "wasm32-unknown-unknown"

# Compatibility stubs for legacy callers that previously imported git-pin helpers.
PINNED = {}


def pinned_commit(name, source):
    """Legacy compatibility stub; Venom workspace has no Cargo git dependencies."""
    return None


REVIEW = "PSYCHOENGINE_NOTICE_SUPPLEMENT"
PIN = REVIEW + "_SHA256"

# Supported Venom shipping targets (and legacy triple aliases for compatibility).
TARGET_ALIASES = {
    "macos-arm64": "aarch64-apple-darwin",
    "macos-x64": "x86_64-apple-darwin",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-msvc",
}
PLATFORMS = {
    "aarch64-apple-darwin": ("macos-arm64", "Mach-O-arm64", "macos"),
    "x86_64-apple-darwin": ("macos-x64", "Mach-O-x64", "macos"),
    "x86_64-unknown-linux-gnu": ("linux-x64", "ELF64-x64", "linux"),
    "aarch64-unknown-linux-gnu": ("linux-arm64", "ELF64-arm64", "linux"),
    "x86_64-unknown-linux-musl": ("linux-x64", "ELF64-static", "linux"),
    "x86_64-pc-windows-msvc": ("windows-x64", "PE32+", "windows"),
    "x86_64-pc-windows-gnu": ("windows-x64", "PE32+", "windows"),
}
PRIVATE = re.compile(
    rb"(?i)(?:file://|/(?:Users|home|private/tmp|var/folders|tmp)/|[a-z]:\\(?:Users|Documents)\\)"
)
ISSUES = {
    "missingText": "Supply and verify the full upstream license text for this component.",
    "missingTerms": "Confirm the license grant. No SPDX expression was declared.",
    "reviewTerms": "Review the declared license grant, conditions, and alternatives.",
    "nativeRuntime": "Inspect the final executable and linked native libraries before redistribution.",
}
# Known permissive / reviewed SPDX tokens (never an automatic license choice).
KNOWN = set(
    """MIT MIT-0 Apache-2.0 ISC BSD-2-Clause BSD-3-Clause 0BSD BSL-1.0 Zlib
    Unicode-3.0 Unlicense LLVM-exception CC0-1.0 OFL-1.1 Ubuntu-font-1.0
    CDLA-Permissive-2.0 LicenseRef-FDLIBM Bitstream-Vera OpenSSL IJG
    AND OR WITH""".split()
)

# First-party packages allowed to declare or bridge native FFI outside ffi/*.
PURE_FFI_BRIDGE_PACKAGES = {
    "pe-script": {"c_sources_allowed": True, "allow_ffi_deps": set()},
    "engine": {"c_sources_allowed": False, "allow_ffi_deps": {"pe-script", "pe.ffi.codecs", "pe.ffi.net-tls", "pe.ffi.sqlite"}},
}

# Repo-tracked generated artifacts owned by the licensing pipeline.
REPO_GENERATED = (
    ("THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt"),
    ("licenses/NOTICE.md", "NOTICE.md"),
    ("licenses/manifest.json", "manifest.json"),
    ("licenses/web/THIRD-PARTY-NOTICES.txt", "web/THIRD-PARTY-NOTICES.txt"),
    ("web/THIRD-PARTY-NOTICES.txt", "web/THIRD-PARTY-NOTICES.txt"),
    ("licenses/native/NATIVE-THIRD-PARTY-NOTICES.txt", "native/NATIVE-THIRD-PARTY-NOTICES.txt"),
)


class InventoryError(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise InventoryError(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encoded(obj):
    return (json.dumps(obj, sort_keys=True, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def portable(path):
    require(isinstance(path, str) and bool(path), "nonportable notice path")
    parts = path.split("/")
    require(
        all(
            re.fullmatch(r"[\w.+ -]+", part)
            and not part.endswith((" ", "."))
            and not re.fullmatch(r"(?i)(con|prn|aux|nul|com\d|lpt\d)(?:\..*)?", part)
            for part in parts
        ),
        "nonportable notice path: " + path,
    )
    return path


def sha(value):
    require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value), "expected lowercase SHA-256")
    return value


def exact(row, *keys):
    require(isinstance(row, dict) and set(row) == set(keys), "missing or unexpected review fields")
    return row


def read_local(path, limit=16 << 20):
    require(
        not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= limit,
        "missing, linked or oversized input: " + path.name,
    )
    return path.read_bytes()


def safe_read(root, rel):
    path = Path(root)
    require(path.is_dir() and not path.is_symlink(), "invalid root directory")
    for part in portable(rel).split("/"):
        path /= part
        require(not path.is_symlink(), "symlink in " + rel)
    require(path.is_file(), "missing input " + rel)
    return path.read_bytes()


def document(raw):
    def unique(items):
        value = dict(items)
        require(len(value) == len(items), "duplicate JSON key in manifest")
        return value

    def reject_constant(_):
        raise InventoryError("invalid JSON number in manifest")

    value = json.loads(raw.decode("utf-8"), object_pairs_hook=unique, parse_constant=reject_constant)
    require(isinstance(value, dict), "expected a JSON object")
    return value


def host_target():
    system = {"darwin": "darwin", "linux": "linux", "win32": "windows"}.get(sys.platform)
    machine = platform.machine().lower()
    if system == "darwin":
        return "aarch64-apple-darwin" if machine in ("arm64", "aarch64") else "x86_64-apple-darwin"
    if system == "linux":
        return "aarch64-unknown-linux-gnu" if machine in ("arm64", "aarch64") else "x86_64-unknown-linux-gnu"
    if system == "windows":
        return "x86_64-pc-windows-msvc"
    raise InventoryError("unsupported host platform: " + sys.platform)


def normalize_target(target=None):
    if target in (None, "", "native"):
        target = host_target()
    target = TARGET_ALIASES.get(target, target)
    require(target in PLATFORMS, "unsupported Venom target: " + str(target))
    return target


def target_platform(target):
    return PLATFORMS[normalize_target(target)][2]


def _strip_comments(text):
    return re.sub(r"//[^\n]*", "", text)


def _extract_delimited(text, key, open_ch, close_ch, allow_type_name=False):
    pattern = (
        rf"\b{re.escape(key)}\s*:\s*(?:[A-Za-z_]\w*\s*)?{re.escape(open_ch)}"
        if allow_type_name
        else rf"\b{re.escape(key)}\s*:\s*{re.escape(open_ch)}"
    )
    match = re.search(pattern, text)
    if not match:
        return None
    idx = match.end()
    depth = 1
    in_str = False
    escaped = False
    out = []
    while idx < len(text) and depth > 0:
        ch = text[idx]
        if in_str:
            out.append(ch)
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == '"':
                in_str = False
        else:
            if ch == '"':
                in_str = True
                out.append(ch)
            elif ch == open_ch:
                depth += 1
                out.append(ch)
            elif ch == close_ch:
                depth -= 1
                if depth > 0:
                    out.append(ch)
            else:
                out.append(ch)
        idx += 1
    require(depth == 0, "unbalanced delimiters while parsing " + key)
    return "".join(out)


def _parse_string_list(text, key):
    raw = _extract_delimited(text, key, "[", "]")
    if raw is None:
        return []
    return re.findall(r'"([^"]+)"', raw)


def _parse_package_blood(rel_dir, raw_bytes):
    text = _strip_comments(raw_bytes.decode("utf-8"))
    name_match = re.search(r'\bname\s*:\s*"([^"]+)"', text)
    require(name_match, "missing package name in blood/" + rel_dir + "/package.blood")
    name = name_match.group(1)

    caps_raw = _extract_delimited(text, "caps", "[", "]") or ""
    caps = re.findall(r"\.[A-Za-z_]\w*", caps_raw)

    deps_raw = _extract_delimited(text, "deps", "[", "]") or ""
    deps = []
    for m in re.finditer(r"Dep\s*\{([^}]*)\}", deps_raw):
        body = m.group(1)
        dname_m = re.search(r'\bname\s*:\s*"([^"]+)"', body)
        require(dname_m, "malformed Dep entry in " + name)
        allow_ffi = bool(re.search(r"\ballow_ffi\s*:\s*true\b", body))
        deps.append({"name": dname_m.group(1), "allowFfi": allow_ffi})

    test_deps_raw = _extract_delimited(text, "test_deps", "[", "]") or ""
    test_deps = [
        m.group(1)
        for m in re.finditer(r'Dep\s*\{[^}]*\bname\s*:\s*"([^"]+)"', test_deps_raw)
    ]

    ffi_raw = _extract_delimited(text, "ffi", "{", "}", allow_type_name=True)
    ffi_links = {}
    if ffi_raw is not None:
        for plat in ("common", "macos", "linux", "windows", "wasm"):
            blk = _extract_delimited(ffi_raw, plat, "{", "}", allow_type_name=True)
            if blk is not None:
                ffi_links[plat] = {
                    "cSources": _parse_string_list(blk, "c_sources"),
                    "libs": _parse_string_list(blk, "libs"),
                    "frameworks": _parse_string_list(blk, "frameworks"),
                    "ldFlags": _parse_string_list(blk, "ld_flags"),
                }

    category = rel_dir.split("/", 1)[0]
    return {
        "name": name,
        "path": rel_dir,
        "category": category,
        "manifestSha256": digest(raw_bytes),
        "caps": caps,
        "deps": deps,
        "testDeps": sorted(set(test_deps)),
        # An empty block names no symbols. It only lets a package have a layer that calls another's.
        "hasFfi": ffi_raw is not None and bool(re.sub(r"//[^\n]*", "", ffi_raw).strip("{} \t\r\n")),
        "ffiLinks": ffi_links,
    }


def inspect_workspace(root=ROOT):
    """Parse workspace.blood and every member package.blood cleanly without Cargo."""
    ws_path = root / "workspace.blood"
    require(ws_path.is_file() and not ws_path.is_symlink(), "missing root workspace.blood Venom workspace")
    ws_bytes = read_local(ws_path)
    ws_clean = _strip_comments(ws_bytes.decode("utf-8"))
    members = _parse_string_list(ws_clean, "members")
    require(members, "no workspace members in workspace.blood")

    manifests = {}
    for pattern in members:
        require(".." not in pattern.split("/") and not pattern.startswith("/"), "unsafe workspace member pattern")
        for member_dir in sorted(root.glob(pattern)):
            if not member_dir.is_dir():
                continue
            require(not member_dir.is_symlink(), "symlink workspace member: " + member_dir.name)
            pkg_file = member_dir / "package.blood"
            if not pkg_file.is_file():
                continue
            rel_dir = member_dir.relative_to(root).as_posix()
            raw = read_local(pkg_file)
            pkg = _parse_package_blood(rel_dir, raw)
            require(pkg["name"] not in manifests, "duplicate Venom package name: " + pkg["name"])
            manifests[pkg["name"]] = pkg

    require(manifests, "no package.blood manifests found in Venom workspace")

    # Compute deterministic workspace digest over workspace.blood + every member package.blood.
    state = hashlib.sha256()
    state.update(f"workspace.blood\0{digest(ws_bytes)}\n".encode("utf-8"))
    for pkg in sorted(manifests.values(), key=lambda item: item["path"]):
        state.update(f"{pkg['path']}/package.blood\0{pkg['manifestSha256']}\n".encode("utf-8"))
    ws_sha = state.hexdigest()

    # Validate every C source file declared in FFI sections exists and is non-symlink.
    for pkg in manifests.values():
        pkg_dir = root / pkg["path"]
        for link in pkg["ffiLinks"].values():
            for c_rel in link["cSources"]:
                c_path = pkg_dir
                for part in portable(c_rel).split("/"):
                    c_path /= part
                    require(not c_path.is_symlink(), "symlink C source in " + pkg["name"])
                require(c_path.is_file(), f"missing C source {c_rel} in {pkg['name']}")

    # Compute transitive closures for all three shipping targets.
    for required_target in ("player-web", "player-desktop", "pe"):
        require(required_target in manifests, "missing shipping target package: " + required_target)

    def closure(entry):
        seen = set()
        stack = [entry]
        while stack:
            cur = stack.pop()
            if cur in seen:
                continue
            require(cur in manifests, f"unresolved Venom dependency {cur} reachable from {entry}")
            seen.add(cur)
            for dep in manifests[cur]["deps"]:
                stack.append(dep["name"])
        return sorted(seen)

    closures = {
        "web": closure("player-web"),
        "desktop": closure("player-desktop"),
        "native": closure("pe"),
    }

    # Enforce hard pure-Venom architectural invariants.
    web_pkg = manifests["player-web"]
    require(web_pkg["caps"] == [], "player-web must have empty capabilities (caps: [])")
    for name in closures["web"]:
        pkg = manifests[name]
        require(pkg["category"] != "ffi", "player-web must never depend on ffi/*: " + name)
        require(name not in ("engine", "pe-script"), "player-web must not link authoring package: " + name)
        require(not any(d["allowFfi"] for d in pkg["deps"]), "player-web must have zero allow_ffi deps: " + name)
        for link in pkg["ffiLinks"].values():
            require(
                not link["cSources"] and not link["libs"] and not link["frameworks"],
                "player-web must link zero C sources, libraries, or frameworks: " + name,
            )
    web_vendored = sorted(n for n in closures["web"] if manifests[n]["category"] == "pkg")
    require(web_vendored == ["abi", "brotli", "gpu"], "player-web vendored pkg/* mismatch: " + ", ".join(web_vendored))

    for pkg in manifests.values():
        cat = pkg["category"]
        if cat == "plugins":
            require(not pkg["hasFfi"] and not any(d["allowFfi"] for d in pkg["deps"]),
                    "plugin must stay pure Venom with zero FFI: " + pkg["name"])
        elif cat == "packages":
            rule = PURE_FFI_BRIDGE_PACKAGES.get(pkg["name"])
            if rule is None:
                require(not pkg["hasFfi"] and not any(d["allowFfi"] for d in pkg["deps"]),
                        "core package must stay pure Venom with zero FFI: " + pkg["name"])
            else:
                if not rule["c_sources_allowed"]:
                    require(not pkg["hasFfi"], "unexpected ffi block in " + pkg["name"])
                actual_allow = {d["name"] for d in pkg["deps"] if d["allowFfi"]}
                require(actual_allow <= rule["allow_ffi_deps"],
                        "unexpected allow_ffi dependency in " + pkg["name"])

    return {
        "members": members,
        "workspaceSha256": ws_sha,
        "packages": manifests,
        "closures": closures,
    }


def inspect_web_runtime(root=ROOT):
    """Validate first-party browser runtime directories (read-only; never pins mutable first-party JS bytes)."""
    web_dir = root / "web"
    require(web_dir.is_dir() and not web_dir.is_symlink(), "missing web/ runtime directory")
    mjs_count = 0
    for path in sorted(web_dir.rglob("*.mjs")):
        require(not path.is_symlink(), "symlink in web/ runtime: " + path.name)
        require("node_modules" not in path.parts, "unexpected vendored node_modules in web/")
        mjs_count += 1
    require(mjs_count > 0, "no web/*.mjs runtime modules found")

    globs = ["web/*.mjs", "web/network/*.mjs"]
    player_js = root / "web" / "player.mjs"
    require(player_js.is_file() and not player_js.is_symlink(), "missing or symlink web/player.mjs")

    return {
        "license": "MIT",
        "copyright": "Copyright (c) 2026 John Osman-Short",
        "globs": globs,
        "thirdPartyBundles": 0,
    }


def load_catalog(root=ROOT):
    """Load and cryptographically verify licenses/third-party.json and all pinned license texts."""
    lic_dir = root / "licenses"
    require(lic_dir.is_dir() and not lic_dir.is_symlink(), "missing licenses/ directory")
    raw_catalog = read_local(lic_dir / "third-party.json")
    catalog = exact(
        document(raw_catalog),
        "schema",
        "toolchain",
        "vendoredPackages",
        "portedPackages",
        "stdlibAttributions",
        "ffiLibraries",
        "systemLibraries",
        "fonts",
        "files",
    )
    require(catalog["schema"] == 2, "unsupported licenses/third-party.json schema (expected 2)")
    file_bytes = {}
    for rel, pin in sorted(catalog["files"].items()):
        portable(rel)
        exact(pin, "bytes", "sha256")
        path = lic_dir
        for part in rel.split("/"):
            path /= part
            require(not path.is_symlink(), "symlink in licenses/" + rel)
        raw = read_local(path)
        require(not PRIVATE.search(raw), "private machine path in licenses/" + rel)
        require(b"\0" not in raw and raw.strip(), "binary or empty license text: " + rel)
        raw.decode("utf-8")
        require(
            len(raw) == pin["bytes"] and digest(raw) == sha(pin["sha256"]),
            "licenses/third-party.json SHA-256 mismatch for " + rel,
        )
        file_bytes[rel] = raw
    return catalog, raw_catalog, file_bytes


def _check_spdx(expr):
    if not expr:
        return "missingTerms"
    tokens = set(re.findall(r"[A-Za-z0-9.+_-]+", expr))
    if tokens - KNOWN:
        return "reviewTerms"
    return None


class Collection:
    def __init__(self, target):
        target = normalize_target(target)
        label, fmt, plat = PLATFORMS[target]
        self.data = {
            "schema": 2,
            "toolchain": "venom",
            "target": target,
            "targetLabel": label,
            "targetFormat": fmt,
            "platform": plat,
            "playerTarget": WEB,
            "workspaceSha256": "",
            "lockSha256": "",
            "workspace": {},
            "venom": {},
            "vendoredPackages": [],
            "portedPackages": [],
            "stdlibAttributions": [],
            "ffiLibraries": [],
            "systemLibraries": {},
            "webRuntime": [],
            "fonts": [],
            "blockers": [],
            "separatelyProvisioned": ["Node.js", "Playwright Core", "Chromium"],
            "excluded": ["demo projects and their assets", "external third-party plugins", "user game content"],
        }
        self.files = {}
        self.paths = set()

    def put(self, relative, data):
        key = portable(relative).casefold()
        require(key not in self.paths, "duplicate notice path: " + relative)
        require(not PRIVATE.search(data), "private machine path in notice: " + relative)
        require(data.strip() and b"\0" not in data, "empty or binary notice: " + relative)
        data.decode("utf-8")
        self.paths.add(key)
        self.files[relative] = data
        return relative

    def issue(self, component, code):
        self.data["blockers"].append({"component": component, "code": code, "action": ISSUES[code]})

    def finish(self, root=ROOT):
        if __package__:
            from . import browser_notices, native_notices
        else:
            import browser_notices
            import native_notices

        data = self.data
        web_summary = data["workspace"]["targets"]["web"]
        require(web_summary["ffiPackages"] == 0 and web_summary["rustCrates"] == 0,
                "browser player must stay 100% pure Venom")
        require(len(data["fonts"]) >= 1, "missing interface font records")

        web_txt = browser_notices.render(self, root)
        self.put("web/THIRD-PARTY-NOTICES.txt", web_txt)

        native_txt, _ = native_notices.render(self, root)
        self.put("native/NATIVE-THIRD-PARTY-NOTICES.txt", native_txt)

        root_txt = render_root_notices(self, root)
        self.put("THIRD-PARTY-NOTICES.txt", root_txt)

        data["status"] = "review_required" if data["blockers"] else "inventoried"
        self.put("NOTICE.md", render_notice_markdown(data).encode("utf-8"))

        data["files"] = {
            key: {"sha256": digest(value), "bytes": len(value)}
            for key, value in sorted(self.files.items())
        }
        self.put("manifest.json", encoded(data))


def collect(target=None, root=ROOT):
    target = normalize_target(target)
    plat = target_platform(target)
    first_party = safe_read(root, "LICENSE")
    require(
        first_party.startswith(b"MIT License\n") and b"Copyright (c) 2026 John Osman-Short\n" in first_party,
        "review first-party root LICENSE change",
    )

    ws = inspect_workspace(root)
    web_runtime = inspect_web_runtime(root)
    catalog, raw_catalog, catalog_files = load_catalog(root)

    book = Collection(target)
    book.data["workspaceSha256"] = ws["workspaceSha256"]
    book.data["lockSha256"] = ws["workspaceSha256"]

    book.put("LICENSE", first_party)
    book.put("third-party.json", raw_catalog)
    shader_json = root / "licenses" / "shader-compiler.json"
    if shader_json.is_file():
        book.put("shader-compiler.json", read_local(shader_json))

    # Copy every pinned license text from licenses/ into the inventory.
    for rel, raw in sorted(catalog_files.items()):
        book.put(rel, raw)

    # Validate pkg/* completeness against catalog["vendoredPackages"].
    pkgs = ws["packages"]
    ws_vendored = sorted(p["name"] for p in pkgs.values() if p["category"] == "pkg")
    cat_vendored = {row["name"]: row for row in catalog["vendoredPackages"]}
    require(
        set(ws_vendored) == set(cat_vendored),
        "mismatch between pkg/* and licenses/third-party.json vendoredPackages",
    )

    # Validate ffi/* link library completeness against catalog["ffiLibraries"] + systemLibraries.
    ffi_pkgs = sorted(p["name"] for p in pkgs.values() if p["category"] == "ffi")
    cat_ffi_by_pkg = {}
    for lib in catalog["ffiLibraries"]:
        cat_ffi_by_pkg.setdefault(lib["ffiPackage"], []).append(lib)
    sys_libs_all = {k: set(v) for k, v in catalog["systemLibraries"].items()}

    discovered_ffi_summary = {}
    for ffi_name in ffi_pkgs:
        pkg = pkgs[ffi_name]
        declared_for_pkg = cat_ffi_by_pkg.get(ffi_name, [])
        declared_link_names = {lname for entry in declared_for_pkg for lname in entry["linkLibs"]}
        c_sources = []
        os_libs = {}
        frameworks = {}
        for link_plat, link in sorted(pkg["ffiLinks"].items()):
            c_sources.extend(link["cSources"])
            if link["frameworks"]:
                frameworks[link_plat] = sorted(link["frameworks"])
            cleaned_libs = []
            for raw_lib in link["libs"]:
                opt = raw_lib.startswith("optional=")
                lname = raw_lib.removeprefix("optional=")
                cleaned_libs.append({"name": lname, "optional": opt})
                is_sys = lname in sys_libs_all.get(link_plat, set())
                is_third_party = lname in declared_link_names
                require(
                    is_sys or is_third_party,
                    f"undocumented native library '{lname}' in {pkg['path']}/package.blood ({link_plat})",
                )
            if cleaned_libs:
                os_libs[link_plat] = cleaned_libs
        discovered_ffi_summary[ffi_name] = {
            "path": pkg["path"],
            "cSources": sorted(set(c_sources)),
            "libs": os_libs,
            "frameworks": frameworks,
        }

    # Summarize workspace packages and target closures.
    by_cat = {}
    for p in pkgs.values():
        by_cat[p["category"]] = by_cat.get(p["category"], 0) + 1

    target_summaries = {}
    for role, closure_names in ws["closures"].items():
        closure_pkgs = [pkgs[n] for n in closure_names]
        target_summaries[role] = {
            "totalPackages": len(closure_pkgs),
            "corePackages": sum(1 for p in closure_pkgs if p["category"] == "packages"),
            "plugins": sorted(p["name"] for p in closure_pkgs if p["category"] == "plugins"),
            "pluginCount": sum(1 for p in closure_pkgs if p["category"] == "plugins"),
            "vendoredPackages": sorted(p["name"] for p in closure_pkgs if p["category"] == "pkg"),
            "ffiPackages": sum(1 for p in closure_pkgs if p["category"] == "ffi"),
            "ffiPackageNames": sorted(p["name"] for p in closure_pkgs if p["category"] == "ffi"),
            "rustCrates": 0,
            "wasmBindgen": False,
        }

    book.data["workspace"] = {
        "totalPackages": len(pkgs),
        "categories": dict(sorted(by_cat.items())),
        "targets": target_summaries,
        "ffiBoundaries": discovered_ffi_summary,
    }

    # Populate Venom toolchain, vendored packages, stdlib attributions, FFI libs, web runtime, fonts.
    tc = catalog["toolchain"]
    for rel in tc["notices"]:
        require(rel in book.files, "missing Venom toolchain notice: " + rel)
    book.data["venom"] = {
        "name": tc["name"],
        "upstream": tc["upstream"],
        "license": tc["license"],
        "copyright": tc["copyright"],
        "notices": list(tc["notices"]),
    }

    for name in ws_vendored:
        row = dict(cat_vendored[name])
        pkg = pkgs[name]
        row["manifestSha256"] = pkg["manifestSha256"]
        row["activeForTarget"] = plat in row.get("platforms", ["macos", "linux", "windows", "wasm"])
        for rel in row["notices"]:
            require(rel in book.files, "missing vendored package notice: " + rel)
        spdx_issue = _check_spdx(row.get("license"))
        if spdx_issue:
            book.issue("venom-pkg/" + name, spdx_issue)
        if not any(len(book.files[rel].strip()) >= 200 for rel in row["notices"]):
            book.issue("venom-pkg/" + name, "missingText")
        book.data["vendoredPackages"].append(row)

    # Packages of the workspace that follow another project's code and keep its license.
    for ported in catalog["portedPackages"]:
        row = dict(ported)
        pkg = pkgs.get(row["name"])
        require(
            pkg is not None and pkg["path"] == row["workspacePath"],
            "unknown ported package in catalog: " + row["name"],
        )
        row["uses"] = [role for role, names in sorted(ws["closures"].items()) if row["name"] in names]
        own = [safe_read(root, f"{row['workspacePath']}/{name}") for name in ("NOTICE", "LICENSE")]
        for rel in row["notices"]:
            require(rel in book.files, "missing ported package notice: " + rel)
        require(
            any(book.files[rel] == own[0] + b"\n" + own[1] for rel in row["notices"]),
            "licenses/ and the NOTICE and LICENSE of the package differ: " + row["name"],
        )
        spdx_issue = _check_spdx(row.get("license"))
        if spdx_issue:
            book.issue("ported/" + row["name"], spdx_issue)
        book.data["portedPackages"].append(row)

    for attr in catalog["stdlibAttributions"]:
        row = dict(attr)
        for rel in row["notices"]:
            require(rel in book.files, "missing stdlib attribution notice: " + rel)
        spdx_issue = _check_spdx(row.get("license"))
        if spdx_issue:
            book.issue("venom-stdlib/" + row["name"], spdx_issue)
        book.data["stdlibAttributions"].append(row)

    for lib in catalog["ffiLibraries"]:
        row = dict(lib)
        require(row["ffiPackage"] in pkgs, "unknown ffiPackage in catalog: " + row["ffiPackage"])
        row["activeForTarget"] = plat in row.get("platforms", [])
        for rel in row["notices"]:
            require(rel in book.files, "missing FFI library notice: " + rel)
        spdx_issue = _check_spdx(row.get("license"))
        if spdx_issue:
            book.issue(row["id"], spdx_issue)
        if not any(len(book.files[rel].strip()) >= 200 for rel in row["notices"]):
            book.issue(row["id"], "missingText")
        book.data["ffiLibraries"].append(row)

    book.data["systemLibraries"] = {
        "platform": plat,
        "libs": sorted(catalog["systemLibraries"].get(plat, [])),
        "frameworks": sorted(
            {
                fw
                for p in pkgs.values()
                for fw in p["ffiLinks"].get(plat, {}).get("frameworks", [])
            }
        ),
    }
    book.data["webRuntime"] = web_runtime

    for font in catalog["fonts"]:
        row = dict(font)
        require(row["notice"] in book.files, "missing font notice: " + row["notice"])
        row["noticeSha256"] = digest(book.files[row["notice"]])
        spdx_issue = _check_spdx(row.get("license"))
        if spdx_issue:
            book.issue(row["face"], spdx_issue)
        book.data["fonts"].append(row)

    book.finish(root)
    return book


def render_notice_markdown(data):
    web_t = data["workspace"]["targets"]["web"]
    desk_t = data["workspace"]["targets"]["desktop"]
    pe_t = data["workspace"]["targets"]["native"]

    lines = [
        "# PsychoEngine Third-Party Notices",
        "",
        f"Native target `{data['target']}` (`{data['targetLabel']}`) and pure-Venom WebGPU player `{WEB}`.",
        "PsychoEngine, its core packages (`packages/*`, except the ported ones listed below), its 22 compiled plugins (`plugins/*`), its first-party C23 FFI shims (`ffi/*/c/*`), and its browser host scripts (`web/*.mjs`) use the [MIT License](LICENSE).",
        "Each third-party component retains its own license terms and copyright notices.",
        "The [manifest](manifest.json) pins the Venom workspace digest, curated C-FFI manifest, and SHA-256 of every notice file.",
        "Node.js, Playwright Core, and Chromium are provisioned separately. Demo games, external plugins, and imported marketplace assets are outside this inventory.",
        "",
        "## Architecture Summary",
        "",
        f"- **Venom Workspace (`workspace.blood`):** {data['workspace']['totalPackages']} packages (zero `wasm-bindgen`). Desktop and CLI targets use Dawn and Tint for WebGPU and WGSL.",
        f"- **Browser WebGPU Player (`player-web`, `{WEB}`):** {web_t['totalPackages']} packages ({web_t['corePackages']} core, {web_t['pluginCount']} runtime plugins, vendored `pkg/{{abi,brotli,gpu}}`), `0` C-FFI packages, `0` Rust crates, `0` host imports. See [web/THIRD-PARTY-NOTICES.txt](web/THIRD-PARTY-NOTICES.txt).",
        f"- **Desktop Player (`player-desktop`):** {desk_t['totalPackages']} packages ({desk_t['corePackages']} core, {desk_t['pluginCount']} runtime plugins, vendored `pkg/*`, {desk_t['ffiPackages']} isolated `ffi/*` shims). See [native/NATIVE-THIRD-PARTY-NOTICES.txt](native/NATIVE-THIRD-PARTY-NOTICES.txt).",
        f"- **Native CLI & MCP Daemon (`pe`):** {pe_t['totalPackages']} packages ({pe_t['corePackages']} core, {pe_t['pluginCount']} plugins, vendored `pkg/{{abi,brotli,gpu}}`, {pe_t['ffiPackages']} isolated `ffi/*` shims + `pe-script` dynamic loader).",
        "- **Complete Combined Notice:** [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).",
        "",
        "## Review Status",
        "",
    ]
    if data["blockers"]:
        lines += ["Review is required before redistribution for the following items:", ""]
        for b in data["blockers"]:
            lines.append(f"- `{b['component']}` (`{b['code']}`): {b['action']}")
    else:
        lines += [
            "All Venom standard library, vendored `pkg/*`, curated native C-FFI libraries, and bundled font notices are inventoried with full verbatim license texts (`0` open blockers).",
            "For Windows releases shipping `dxcompiler.dll`, also verify Microsoft's shader compiler with `scripts/shader_compiler.py --strict` against [shader-compiler.json](shader-compiler.json).",
        ]

    lines += [
        "",
        "## Venom Toolchain & Standard Library (`anomalyco/blood`)",
        "",
        f"- **{data['venom']['name']}** (`{data['venom']['license']}`) — {data['venom']['copyright']} · "
        + " · ".join(f"[{Path(n).name}]({n})" for n in data["venom"]["notices"]),
        "",
        "| Vendored Package (`pkg/*`) | Uses | Declared License | Notices |",
        "|---|---|---|---|",
    ]
    for pkg in data["vendoredPackages"]:
        refs = " · ".join(f"[{Path(n).name}]({n})" for n in pkg["notices"])
        lines.append(f"| [`{pkg['name']}`]({pkg['upstream']}) | {', '.join(pkg['uses'])} | {pkg['license']} | {refs} |")

    lines += [
        "",
        "## Ported Packages (`packages/*` With Their Own License)",
        "",
        "| Package | Changed port of | Uses | License | Notices |",
        "|---|---|---|---|---|",
    ]
    for pkg in data["portedPackages"]:
        refs = " · ".join(f"[{Path(n).name}]({n})" for n in pkg["notices"])
        lines.append(
            f"| `{pkg['workspacePath']}` | [{pkg['original']}]({pkg['source']}) | {', '.join(pkg['uses']) or 'tools'} "
            f"| {pkg['license']} | {refs} |"
        )

    lines += [
        "",
        "### Venom Standard Library Upstream Attributions",
        "",
        "| Component | Scope | License | Notice |",
        "|---|---|---|---|",
    ]
    for attr in data["stdlibAttributions"]:
        refs = " · ".join(f"[{Path(n).name}]({n})" for n in attr["notices"])
        lines.append(f"| [{attr['name']}]({attr['source']}) | {attr['scope']} | {attr['license']} | {refs} |")

    lines += [
        "",
        "## Curated Native C-FFI Libraries (`ffi/*` — Native Only, Zero in Browser Wasm)",
        "",
        "| Library | FFI Shim | Requirement | Uses | License | Notices |",
        "|---|---|---|---|---|---|",
    ]
    for lib in data["ffiLibraries"]:
        req = "Optional" if lib["optional"] else "Required"
        refs = " · ".join(f"[{Path(n).name}]({n})" for n in lib["notices"])
        lines.append(
            f"| [{lib['name']} {lib['version']}]({lib['source']}) | `{lib['ffiPackage']}` | {req} "
            f"| {', '.join(lib['uses'])} | {lib['license']} | {refs} |"
        )

    lines += [
        "",
        "## Bundled Interface Fonts",
        "",
    ]
    for font in data["fonts"]:
        lines.append(
            f"- [{font['face']}]({font['notice']}) (`{font['license']}`) — " + "; ".join(font["copyright"])
        )

    lines += [
        "",
        "## First-Party Browser Runtime (`web/`)",
        "",
        "First-party JavaScript ES modules ("
        + ", ".join(f"`{g}`" for g in data["webRuntime"]["globs"])
        + ") are licensed under PsychoEngine's root [MIT License](LICENSE) (`0` bundled third-party JS dependencies).",
        "",
    ]
    return "\n".join(lines) + "\n"


def ported_lines(book, ref, roles):
    """The plain text entries of the ported packages that a player or tool with one of `roles` holds."""
    lines = []
    for pkg in book.data["portedPackages"]:
        if roles is not None and not set(roles) & set(pkg["uses"]):
            continue
        lines += [
            f"  {pkg['workspacePath']} ({pkg['name']})  ({pkg['license']})  uses: {', '.join(pkg['uses']) or 'tools'}",
            f"    Changed port of {pkg['original']}",
            f"    {pkg['source']}",
            f"    {pkg['upstream']}",
            f"    {pkg['copyright']}",
        ]
        for path in pkg["notices"]:
            lines.append(f"    [{ref(path)}] licenses/{path}")
    if not lines:
        return []
    return ["", "Ported packages (packages/* with their own license):"] + lines


def render_root_notices(book, root=ROOT):
    """Render the complete root THIRD-PARTY-NOTICES.txt covering the entire PsychoEngine distribution."""
    first = safe_read(root, "LICENSE")
    data = book.data
    texts = {}

    def ref(key):
        raw = book.files[key]
        return texts.setdefault(raw, "N%03d" % (1 + len(texts)))

    web_t = data["workspace"]["targets"]["web"]
    desk_t = data["workspace"]["targets"]["desktop"]
    pe_t = data["workspace"]["targets"]["native"]

    lines = [
        "PsychoEngine — Third-Party Notices",
        "==================================",
        "",
        "This notice covers the PsychoEngine software distribution built from the",
        f"{data['workspace']['totalPackages']}-package Venom workspace (workspace.blood).",
        "Desktop and CLI targets use Dawn and Tint for WebGPU and WGSL.",
        "",
        f"  Workspace digest (SHA-256): {data['workspaceSha256']}",
        f"  Browser target ({WEB}): {web_t['totalPackages']} packages (pure Venom, caps: [], 0 C-FFI, 0 Rust crates, 0 host imports)",
        f"  Desktop player (player-desktop): {desk_t['totalPackages']} packages ({desk_t['ffiPackages']} isolated native C-FFI shims)",
        f"  Native CLI / MCP host (pe):      {pe_t['totalPackages']} packages ({pe_t['ffiPackages']} isolated native C-FFI shims + pe-script loader)",
        "",
        "Game content, third-party plugins, and imported marketplace assets keep their own terms.",
        "Node.js, Playwright Core, and Chromium are provisioned separately and excluded here.",
        "",
        "PsychoEngine and First-Party Code",
        "---------------------------------",
        first.decode("utf-8").rstrip(),
        "",
        "Venom Compiler Runtime, Standard Library & Vendored pkg/*",
        "=========================================================",
        f"{data['venom']['name']}  ({data['venom']['license']})",
        f"  {data['venom']['upstream']}",
        f"  {data['venom']['copyright']}",
    ]
    for path in data["venom"]["notices"]:
        lines.append(f"  [{ref(path)}] licenses/{path}")

    lines += ["", "Vendored Venom Packages (pkg/*):"]
    for pkg in data["vendoredPackages"]:
        lines += [
            f"  {pkg['workspacePath']} ({pkg['name']})  ({pkg['license']})  uses: {', '.join(pkg['uses'])}",
            f"    {pkg['upstream']}",
            f"    manifest SHA-256 {pkg['manifestSha256']}",
        ]
        for path in pkg["notices"]:
            lines.append(f"    [{ref(path)}] licenses/{path}")

    lines += ported_lines(book, ref, None)

    lines += ["", "Venom Standard Library Upstream Attributions:"]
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
        "Curated Native C-FFI Libraries (ffi/* — Native Builds Only)",
        "===========================================================",
        "None of the native C/C++ libraries below are linked into player-web.wasm.",
        "First-party C23 wrapper shims under ffi/*/c/* and packages/pe-script/c/*",
        "are licensed under PsychoEngine's root MIT License above.",
        "",
    ]
    for lib in data["ffiLibraries"]:
        kind = "optional" if lib["optional"] else "required"
        lines += [
            f"{lib['name']} {lib['version']}  ({lib['license']})  [{kind}]  shim: {lib['ffiPackage']}  uses: {', '.join(lib['uses'])}",
            f"  {lib['source']}",
            f"  {lib['copyright']}",
        ]
        for path in lib["notices"]:
            lines.append(f"  [{ref(path)}] licenses/{path}")

    lines += [
        "",
        "Platform OS System Libraries & Frameworks (Provided by Host OS, Not Redistributed)",
        "----------------------------------------------------------------------------------",
        "  macOS:   AppKit, Foundation, QuartzCore, Metal, CoreGraphics, IOKit, IOSurface,",
        "           GameController, CoreHaptics, CoreAudio, AudioToolbox, libc++, libobjc, libcompression",
        "  Linux:   libdl, libpthread",
        "  Windows: advapi32, d3d12, dxgi, gdi32, kernel32, ntdll, ole32, user32, ws2_32",
        "  Windows Direct3D 12 optional shader compiler (dxcompiler.dll): tracked in",
        "           licenses/shader-compiler.json and verified via scripts/shader_compiler.py.",
        "",
        "First-Party Browser Host Runtime (web/*.mjs)",
        "============================================",
        "First-party ES modules covered by PsychoEngine's MIT License above (0 third-party JS bundles):",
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
        text = raw.decode("utf-8").rstrip("\n")
        lines += ["", f"[{label}]", "-" * (len(label) + 2), text]

    body = ("\n".join(lines) + "\n").encode("utf-8")
    require(not PRIVATE.search(body), "private machine path in THIRD-PARTY-NOTICES.txt")
    return body


def binary_pin(path, target):
    require(path and path.is_file() and not path.is_symlink(), "review requires the actual native binary")
    target = normalize_target(target)
    size, state = 0, hashlib.sha256()
    with path.open("rb") as stream:
        head = stream.read(64)
        if target.endswith("-apple-darwin"):
            cpu = b"\x0c\0\0\1" if target.startswith("aarch64") else b"\x07\0\0\1"
            valid = head[:4] == b"\xcf\xfa\xed\xfe" and head[4:8] == cpu
        elif "linux" in target:
            cpu = b"\xb7\0" if target.startswith("aarch64") else b"\x3e\0"
            valid = head[:5] == b"\x7fELF\x02" and head[18:20] == cpu
        else:
            offset = int.from_bytes(head[60:64], "little") if len(head) >= 64 else 0
            stream.seek(offset)
            pe = stream.read(26)
            valid = head[:2] == b"MZ" and offset >= 64 and pe[:6] == b"PE\0\0\x64\x86" and pe[24:26] == b"\x0b\x02"
        require(valid, "reviewed binary architecture mismatch for " + target)
        stream.seek(0)
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            state.update(block)
            size += len(block)
    require(size > 0, "empty reviewed binary")
    return {"bytes": size, "sha256": state.hexdigest()}


def worklist(book, binary=None):
    """Unsigned observations of any open review items for a human reviewer."""
    data = book.data
    rows = []
    for issue in data["blockers"]:
        row = {
            "subject": {"component": issue["component"], "code": issue["code"]},
            "action": issue["action"],
        }
        if issue["code"] == "nativeRuntime" and binary:
            row["candidateBinary"] = binary
        rows.append(row)
    return {
        "schema": 2,
        "kind": "worklist",
        "target": data["target"],
        "workspaceSha256": data["workspaceSha256"],
        "lockSha256": data["lockSha256"],
        "baseManifestSha256": digest(book.files["manifest.json"]),
        "unresolved": len(rows),
        "issues": rows,
    }


class Supplement:
    """Apply a separately pinned external review supplement when blockers exist."""

    def __init__(self, book, folder, pin):
        self.book, self.folder = book, folder
        self.output = Collection(book.data["target"])
        self.output.data = document(book.files["manifest.json"])
        self.output.files = {
            k: v
            for k, v in book.files.items()
            if k not in (
                "manifest.json",
                "NOTICE.md",
                "THIRD-PARTY-NOTICES.txt",
                "web/THIRD-PARTY-NOTICES.txt",
                "native/NATIVE-THIRD-PARTY-NOTICES.txt",
            )
        }
        self.output.paths = {k.casefold() for k in self.output.files}
        require(folder.is_dir() and not folder.is_symlink(), "expected a local supplement directory")
        raw = read_local(folder / "supplement.json")
        require(digest(raw) == sha(pin), "supplement review pin mismatch")
        review = exact(document(raw), "schema", "lockSha256", "reviewedBy", "reviewedOn", "targets")
        data = book.data
        require(
            review["schema"] in (1, 2) and review["lockSha256"] == data["lockSha256"],
            "supplement schema or workspace digest mismatch",
        )
        require(isinstance(review["reviewedBy"], str) and 0 < len(review["reviewedBy"].strip()) <= 160,
                "reviewer identification required")
        when = date.fromisoformat(review["reviewedOn"])
        require(when.isoformat() == review["reviewedOn"] and when <= date.today(), "invalid review date")
        targets = review["targets"]
        require(isinstance(targets, dict) and data["target"] in targets, "no review for this target")
        selected = exact(targets[data["target"]], "baseManifestSha256", "records")
        base = digest(book.files["manifest.json"])
        require(selected["baseManifestSha256"] == base, "review was made against another inventory")
        self.records = selected["records"]
        require(isinstance(self.records, list) and len(self.records) <= len(data["blockers"]),
                "excessive review records")
        self.output.data["supplement"] = {
            "sha256": pin,
            "baseManifestSha256": base,
            "reviewedOn": when.isoformat(),
            "resolved": [],
        }

    def apply(self, root=ROOT):
        data = self.output.data
        pending = {(item["component"], item["code"]): item for item in data["blockers"]}
        for row in self.records:
            exact(row, "subject", "decision", "evidence")
            pin = row["subject"]
            key = (pin["component"], pin["code"])
            issue = pending.pop(key, None)
            require(row["decision"] == "approved" and issue is not None, "invalid or duplicate review record")
            data["supplement"]["resolved"].append({"subject": pin, "evidence": row["evidence"]})
        data["blockers"] = list(pending.values())
        self.output.finish(root)
        return self.output


def write_dir(dest, files):
    dest.mkdir()
    try:
        for key, data in sorted(files.items()):
            path = dest / portable(key)
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as handle:
                handle.write(data)
    except BaseException:
        shutil.rmtree(dest)
        raise


def verify_dir(dest, files):
    require(not dest.is_symlink() and dest.is_dir(), "invalid inventory directory")
    found = set()
    dirs = {p.as_posix() for key in files for p in PurePosixPath(key).parents}
    for path in dest.rglob("*"):
        rel = path.relative_to(dest).as_posix()
        require(not path.is_symlink(), "symlink in inventory: " + rel)
        if path.is_dir():
            require(rel in dirs, "unexpected inventory directory: " + rel)
            continue
        require(rel in files and path.is_file(), "unexpected inventory entry: " + rel)
        require(
            path.stat().st_size == len(files[rel]) and path.read_bytes() == files[rel],
            "inventory content differs for " + rel,
        )
        found.add(rel)
    require(found == files.keys(), "missing inventory entries")


def sync_repo(book, root=ROOT, *, write_files=False):
    """Regenerate or verify repo-root THIRD-PARTY-NOTICES.txt and licenses/ outputs."""
    for repo_rel, bundle_key in REPO_GENERATED:
        dest = root / portable(repo_rel)
        expected = book.files[bundle_key]
        if write_files:
            dest.parent.mkdir(parents=True, exist_ok=True)
            require(not dest.is_symlink(), "refusing to overwrite symlink: " + repo_rel)
            dest.write_bytes(expected)
        actual = safe_read(root, repo_rel)
        require(
            actual == expected,
            f"{repo_rel} differs from Venom workspace inventory. Run scripts/release_licenses.py --write",
        )

    # Confirm no stale untracked Rust-only license directories remain inside licenses/.
    lic_dir = root / "licenses"
    allowed_files = {
        "README.md",
        "third-party.json",
        "shader-compiler.json",
        "NOTICE.md",
        "manifest.json",
        "web/THIRD-PARTY-NOTICES.txt",
        "native/NATIVE-THIRD-PARTY-NOTICES.txt",
        *book.data["files"].keys(),
    }
    # Keys in book.data["files"] include top-level LICENSE and THIRD-PARTY-NOTICES.txt; strip those when checking licenses/.
    allowed_in_licenses = {
        k for k in allowed_files if k not in ("LICENSE", "THIRD-PARTY-NOTICES.txt")
    }
    for path in sorted(lic_dir.rglob("*")):
        rel = path.relative_to(lic_dir).as_posix()
        require(not path.is_symlink(), "symlink in licenses/: " + rel)
        if path.is_file():
            require(rel in allowed_in_licenses, "unexpected stale file in licenses/: " + rel)


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("dest", type=Path, nargs="?", help="optional new output directory for a release bundle")
    cli.add_argument("--target", help="native (default) or a Venom target triple / alias")
    cli.add_argument("--strict", action="store_true", help="return 2 if review items remain")
    cli.add_argument("--write", action="store_true", help="regenerate repo THIRD-PARTY-NOTICES.txt and licenses/ outputs")
    cli.add_argument("--check", action="store_true", help="verify repo THIRD-PARTY-NOTICES.txt and licenses/ outputs")
    cli.add_argument("--verify", action="store_true", help="rebuild in memory and compare every entry")
    cli.add_argument("--check-browser", action="store_true", help="check the browser player notice")
    cli.add_argument("--worklist", type=Path, help="write open review items to a new private JSON file")
    cli.add_argument("--supplement", type=Path, help="directory with a reviewed supplement.json")
    cli.add_argument("--supplement-sha256", help="independently trusted SHA-256 of supplement.json")
    cli.add_argument("--binary", type=Path, help="packaged executable: refused if it is not one for the target, else its size and SHA-256 are reported")
    args = cli.parse_args(argv)
    dest = args.dest

    try:
        if args.worklist:
            require(
                not dest and not args.verify and not args.write and not args.check
                and not args.supplement and not args.supplement_sha256,
                "worklist mode takes no destination, write, verify, or supplement",
            )
            require(
                not os.path.lexists(args.worklist) and args.worklist.parent.is_dir(),
                "choose a new private worklist path",
            )
        elif dest is not None:
            require(not args.write, "--write updates repo notices; omit dest when using --write")
            if args.verify or args.check:
                marker = dest / "manifest.json"
                require(
                    not dest.is_symlink() and not marker.is_symlink() and marker.is_file()
                    and marker.stat().st_size < 16 * 1024 * 1024,
                    "missing or invalid inventory manifest",
                )
                if args.target is None:
                    args.target = json.loads(marker.read_bytes())["target"]
            else:
                require(
                    not os.path.lexists(dest) and dest.parent.is_dir(),
                    "destination must be absent with an existing parent",
                )
        else:
            # Repo-mode: default (no flags), --check, --verify, or --write.
            if not args.write and args.target is None:
                repo_manifest = ROOT / "licenses" / "manifest.json"
                if repo_manifest.is_file() and not repo_manifest.is_symlink():
                    args.target = json.loads(repo_manifest.read_bytes()).get("target")

        inventory = collect(args.target)

        binary = binary_pin(args.binary, inventory.data["target"]) if args.binary else None

        if args.check_browser:
            if __package__:
                from . import browser_notices
            else:
                import browser_notices
            browser_notices.check(ROOT, inventory)

        if args.worklist:
            todo = encoded(worklist(inventory, binary))
            require(not PRIVATE.search(todo), "private machine path in worklist")
            with os.fdopen(os.open(args.worklist, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as handle:
                handle.write(todo)
        elif dest is not None:
            folder = args.supplement or os.environ.get(REVIEW)
            pin = args.supplement_sha256 or os.environ.get(PIN)
            if folder or pin:
                require(folder and pin, "supply both review directory and independent SHA-256")
                inventory = Supplement(inventory, Path(folder), pin).apply()
            if not (args.verify or args.check):
                write_dir(dest, inventory.files)
            verify_dir(dest, inventory.files)
        else:
            sync_repo(inventory, ROOT, write_files=args.write)

        info = inventory.data
        counts = {code: sum(1 for issue in info["blockers"] if issue["code"] == code) for code in ISSUES}
        summary = {
            "status": info["status"],
            "verified": not args.worklist,
            "toolchain": info["toolchain"],
            "target": info["target"],
            "playerTarget": WEB,
            "workspacePackages": info["workspace"]["totalPackages"],
            "vendoredPackages": len(info["vendoredPackages"]),
            "ffiLibraries": len(info["ffiLibraries"]),
            "webRuntimeThirdParty": info["webRuntime"]["thirdPartyBundles"],
            "fonts": len(info["fonts"]),
            "files": len(inventory.files),
            "blockers": len(info["blockers"]),
            "issues": {k: n for k, n in counts.items() if n},
            "manifestSha256": digest(inventory.files["manifest.json"]),
            "rootNoticeSha256": digest(inventory.files["THIRD-PARTY-NOTICES.txt"]),
            "workspaceSha256": info["workspaceSha256"],
            "lockSha256": info["lockSha256"],
        }
        if binary:
            summary["binary"] = binary
        if args.worklist:
            summary["worklistSha256"] = digest(todo)
        if "supplement" in info:
            summary["reviewed"] = len(info["supplement"]["resolved"])
            summary["supplementSha256"] = info["supplement"]["sha256"]
        print(json.dumps(summary, sort_keys=True))
        return 2 if args.strict and info["blockers"] else 0
    except (OSError, InventoryError, ValueError, KeyError, TypeError, AttributeError, RecursionError) as err:
        reason = str(err) if isinstance(err, InventoryError) else f"{type(err).__name__}: {err}"
        print(json.dumps({"status": "error", "error": reason, "verified": False}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
