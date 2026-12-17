#!/usr/bin/env python3
"""Collect or verify the local PsychoEngine binary distribution's third-party notices."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import struct
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[1]
WEB = "wasm32-unknown-unknown"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
WORKSPACE = {"engine", "player", "interface", "world", "art"}
FONTS = {"Hack-Regular.ttf": ("Hack-Regular.txt", "hack-font.txt"),
         "Ubuntu-Light.ttf": ("UFL.txt", "ubuntu-font.txt")}
LEGAL = re.compile(r"(?i)^(licen[cs]es?|copying|copyright|unlicense|notices?|authors|credits|patents)(?:[-_. ]|$)")
PRIMARY = re.compile(r"(?i)^(licen[cs]e|copying|unlicense)(?:[-_. ]|$)")
PRIVATE = re.compile(rb"(?i)(?:file://|/(?:Users|home|private/tmp|var/folders|tmp)/|[a-z]:\\(?:Users|Documents)\\)")
ISSUES = {
    "missingText": "Find the upstream license and copyright notices for the exact locked release.",
    "missingTerms": "Confirm the grant. No SPDX expression was found.",
    "reviewTerms": "Review the declared grant, conditions and applicable alternatives.",
    "sourceReview": "Confirm the corresponding source, its availability and the source notice before redistribution.",
    "nativeRuntime": "Inspect the final executable and cross-linker's runtime inputs for additional CRT, system or static library notices.",
    "rustNotices": "Supply the standard library notices from the exact Rust toolchain.",
    "embeddedNotice": "Review the bundled native library notice in the indicated crate.",
}
# This is a filter for unfamiliar declarations, never a choice of license.
KNOWN = set("""MIT MIT-0 Apache-2.0 ISC BSD-2-Clause BSD-3-Clause 0BSD Zlib
Unicode-3.0 Unlicense LLVM-exception CC0-1.0 OFL-1.1 Ubuntu-font-1.0
CDLA-Permissive-2.0 AND OR WITH""".split())


class InventoryError(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise InventoryError(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encoded(obj):
    return (json.dumps(obj, sort_keys=True, ensure_ascii=False, indent=2) + "\n").encode()


def portable(path):
    parts = path.split("/")
    require(all(re.fullmatch(r"[\w.+ -]+", part) and not part.endswith((" ", "."))
                and not re.fullmatch(r"(?i)(con|prn|aux|nul|com\d|lpt\d)(?:\..*)?", part)
                for part in parts), "nonportable notice path")
    return path


def locked(data):
    """Only consume scalar package fields in Cargo-generated v3/v4 lockfiles."""
    records = {}
    for section in data.decode().split("[[package]]")[1:]:
        fields = dict(re.findall(r'(?m)^(name|version|source|checksum) = "([^"\\]+)"$', section))
        key = fields["name"], fields["version"]
        require(key not in records, "ambiguous locked package identity")
        records[key] = fields
    return records


def command(root, env, *args):
    proc = subprocess.run(args, capture_output=True, cwd=root, env=env, timeout=90)
    require(proc.returncode == 0, "offline " + args[0] + " failed. Check toolchain and locked Cargo cache")
    return proc.stdout.decode()


def environment():
    env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_TERM_COLOR="never")
    local = ROOT.parent / "work" / "cargo"
    if (local / "registry").is_dir():
        env.setdefault("CARGO_HOME", str(local))
    if not shutil.which("cargo") and shutil.which("rustup"):
        binary = command(ROOT, env, "rustup", "which", "--toolchain", "stable", "cargo").strip()
        env["PATH"] = str(Path(binary).parent) + os.pathsep + env.get("PATH", "")
    return env


def graph(root, env, target, lock):
    """Use Cargo's target/feature resolver separately for the two actual release roots."""
    meta = json.loads(command(root, env, "cargo", "metadata", "--format-version", "1", "--locked", "--offline"))
    packages = {(p["name"], p["version"]): p for p in meta["packages"]}
    require(len(packages) == len(meta["packages"]), "multiple sources for one package version")
    roles = {}
    for name, platform, role in [("engine", target, "native"), ("player", WEB, "web")]:
        for edges, usage in [("normal,build", role + "-build"), ("normal,no-proc-macro", role)]:
            text = command(root, env, "cargo", "tree", "--locked", "--offline", "-p", name,
                           "--target", platform, "--edges", edges, "--prefix", "none", "--format", "{p}")
            seen = set()
            for line in text.splitlines():
                match = re.fullmatch(r"([\w-]+) v([\w.+-]+)(?: .*)?", line)
                require(match and match.groups() in packages, "unresolved Cargo graph row")
                key = match.groups()
                seen.add(key[0])
                pkg = packages[key]
                record = lock.get(key)
                require(record and record.get("source") == pkg["source"], "Cargo.lock source mismatch")
                if pkg["source"] is None:
                    require(key[0] in WORKSPACE and pkg["id"] in meta["workspace_members"]
                            and Path(pkg["manifest_path"]).resolve() == (root / "crates" / key[0] / "Cargo.toml").resolve(),
                            "unreviewed local dependency")
                    continue
                require(pkg["source"] == REGISTRY and re.fullmatch(r"[0-9a-f]{64}", record.get("checksum", "")),
                        "unreviewed dependency source or missing package checksum")
                uses = roles.setdefault(key, set())
                uses.discard(role + "-build")
                uses.add(usage)
            require(name in seen and "psychoscript" in seen, "incomplete " + role + " dependency graph")
    return [(packages[key], lock[key]["checksum"], sorted(roles[key])) for key in sorted(roles)]


def copyright_lines(data):
    """Read just the copyright field of a bundled sfnt name table."""
    u16 = lambda offset: struct.unpack_from(">H", data, offset)[0]
    for index in range(u16(4)):
        record = 12 + index * 16
        if data[record:record + 4] != b"name":
            continue
        base = struct.unpack_from(">I", data, record + 8)[0]
        strings = base + u16(base + 4)
        names = set()
        for i in range(u16(base + 2)):
            platform, _, _, name, n, offset = struct.unpack_from(">6H", data, base + 6 + i * 12)
            if name == 0 and platform in (0, 1, 3):
                value = data[strings + offset:strings + offset + n]
                names.add(value.decode("mac_roman" if platform == 1 else "utf-16-be").strip())
        return sorted(names)
    return []


def sources(pkg, checksum):
    """Read notices inside the pinned .crate without ever extracting a tar path."""
    name, version = pkg["name"], pkg["version"]
    identity = name + "-" + version
    folder = Path(pkg["manifest_path"]).parent
    archive = folder.parent.parent.parent / "cache" / folder.parent.name / (identity + ".crate")
    raw = archive.read_bytes()
    require(digest(raw) == checksum, "locked archive checksum mismatch for " + identity)
    wanted = {"Cargo.toml", ".cargo_vcs_info.json"}
    if name == "epaint_default_fonts":
        wanted.update("fonts/" + n for face, (notice, _) in FONTS.items() for n in (face, notice))
    if name == "meshopt":
        wanted.add("vendor/src/meshoptimizer.h")
    if name == "libsqlite3-sys":
        wanted.add("sqlite3/sqlite3.c")
    if name.startswith("symphonia") or name == "wasmparser":
        wanted.add("src/lib.rs")
    license_file = pkg.get("license_file")
    if license_file:
        license_file = (folder / license_file).resolve().relative_to(folder.resolve()).as_posix()
        wanted.add(license_file)
    files, notices = {}, set()
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r|gz") as stream:
        for info in stream:
            if not info.isfile():
                continue
            base, slash, rel = info.name.partition("/")
            require(base == identity and slash and ".." not in rel.split("/") and "\\" not in rel
                    and not rel.startswith("/"), "unsafe Cargo archive entry")
            path = PurePosixPath(rel)
            legal = LEGAL.match(path.name) or path.parts[0] == "licenses" or rel == license_file
            if rel not in wanted and not legal:
                continue
            require(rel not in files and info.size <= 32 * 1024 * 1024, "invalid notice source")
            data = stream.extractfile(info).read()
            local = folder / rel
            require(local.resolve().is_relative_to(folder.resolve()) and local.read_bytes() == data,
                    "unpacked source differs from locked archive for " + identity)
            files[rel] = data
            if legal:
                notices.add(rel)
    require("Cargo.toml" in files, "missing source manifest")
    return files, sorted(notices)

class Collection:
    def __init__(self, target):
        self.data = {
            "schema": 1, "target": target, "playerTarget": WEB,
            "packages": [], "fonts": [], "blockers": [],
            "separatelyProvisioned": ["Node.js", "Playwright Core", "Chromium"],
            "excluded": ["demo projects and their assets", "external plugins", "engine-owned code and templates"],
        }
        self.files = {}
        self.paths = set()

    def put(self, relative, data):
        key = portable(relative).casefold()
        require(key not in self.paths and not PRIVATE.search(data), "duplicate path or private machine path in notice")
        require(data.strip() and b"\0" not in data, "empty or binary notice")
        data.decode("utf-8")
        self.paths.add(key)
        self.files[relative] = data
        return relative

    def issue(self, identity, code):
        self.data["blockers"].append({"component": identity, "code": code, "action": ISSUES[code]})

    def package(self, pkg, checksum, roles):
        name, version = pkg["name"], pkg["version"]
        identity = name + "-" + version
        prefix = "cargo/" + identity + "/"
        license_id = pkg.get("license")
        files, legal = sources(pkg, checksum)
        item = {
            "name": name, "version": version, "license": license_id, "uses": roles,
            "source": f"https://static.crates.io/crates/{name}/{identity}.crate",
            "sourceSha256": checksum, "notices": [], "embedded": [],
        }
        self.data["packages"].append(item)
        repo = pkg.get("repository") or ""
        if re.fullmatch(r"https?://[\w./%~+-]+", repo):
            item["repository"] = repo
        vcs = json.loads(files.get(".cargo_vcs_info.json", b"{}")).get("git", {})
        sha = vcs.get("sha1", "")
        if re.fullmatch(r"[0-9a-f]{40}", sha):
            item["commit"] = sha
            item["dirty"] = bool(vcs.get("dirty"))
            github = re.fullmatch(r"https?://github.com/([\w.-]+/[\w.-]+)(?:/tree/.*)?/?", repo)
            if github and not item["dirty"]:
                pair = github[1].removesuffix(".git")
                item["sourceTree"] = f"https://github.com/{pair}/tree/{sha}"
        for rel in legal:
            item["notices"].append(self.put(prefix + rel, files[rel]))

        def excerpt(source, pattern, out):
            data = files.get(source, b"")
            match = re.search(pattern, data)
            if not match:
                self.issue(identity, "embeddedNotice")
                return
            item["embedded"].append({
                "source": source, "sourceSha256": digest(data),
                "offset": match.start(), "notice": self.put(prefix + out + ".txt", match[0]),
            })

        if name == "libsqlite3-sys":
            excerpt("sqlite3/sqlite3.c", rb"/\*\r?\n\*\* [^\n]*\n\*\*\r?\n\*\* The author disclaims copyright[^/]+/",
                    "SQLite-blessing")
        if name == "meshopt":
            excerpt("vendor/src/meshoptimizer.h", rb"/\*\*\s*\* Copyright [^/]+?Permission is hereby granted[\s\S]{1,3000}?\*/",
                    "meshoptimizer-MIT")
        if name.startswith("symphonia"):
            excerpt("src/lib.rs", rb"\A(?://[^\n]*\n)+", "source-notice")
        if name == "wasmparser":
            excerpt("src/lib.rs", rb"\A/\* Copyright [\s\S]{1,2000}?\*/", "source-notice")
        if name == "epaint_default_fonts":
            for face, (notice, bundled) in FONTS.items():
                data = files["fonts/" + face]
                text = (ROOT / "licenses" / bundled).read_bytes()
                require(text == files["fonts/" + notice], "bundled font notice differs from locked source")
                self.data["fonts"].append({
                    "face": face, "fontSha256": digest(data), "package": identity,
                    "copyright": copyright_lines(data), "sourceNotice": "fonts/" + notice,
                    "notice": self.put("fonts/" + bundled, text),
                })
        if not any("/" not in f and PRIMARY.match(f) and len(files[f]) >= 200 for f in legal):
            self.issue(identity, "missingText")
        if not license_id:
            self.issue(identity, "missingTerms")
        elif "MPL-2.0" in license_id:
            self.issue(identity, "sourceReview")
        elif set(re.findall(r"[A-Za-z0-9.+_-]+", license_id)) - KNOWN:
            self.issue(identity, "reviewTerms")

    def toolchain(self, root, env, rust):
        std = self.data["rust"] = {"version": rust["release"], "commit": rust["commit-hash"], "notices": []}
        folder = Path(command(root, env, "rustc", "--print", "sysroot").strip()) / "share/doc/rust"
        for rel in ("COPYRIGHT-library.html", "licenses/Apache-2.0.txt", "licenses/MIT.txt"):
            source = folder / rel
            if not source.is_file():
                if not any(b["code"] == "rustNotices" for b in self.data["blockers"]):
                    self.issue("Rust standard library", "rustNotices")
                continue
            std["notices"].append(self.put("rust/" + rel, source.read_bytes()))
        if self.data["target"].endswith(("-musl", "-windows-gnu")):
            self.issue(self.data["target"], "nativeRuntime")

    def finish(self):
        data = self.data
        require(len(data["fonts"]) == len(FONTS), "missing built-in font package")
        require(any(p["name"] == "wasm-bindgen" and "web" in p["uses"] for p in data["packages"]),
                "missing web glue package")
        data["status"] = "review_required" if data["blockers"] else "inventoried"
        self.put("NOTICE.md", notice(data).encode())
        data["files"] = {key: {"sha256": digest(value), "bytes": len(value)}
                         for key, value in sorted(self.files.items())}
        self.put("manifest.json", encoded(data))


def notice(data):
    lines = ["# PsychoEngine third-party notices", "",
             f"Native target `{data['target']}` and WebGPU player `{WEB}`.",
             "These notices apply to the listed third-party components. They grant no rights to the engine itself.",
             "The [manifest](manifest.json) records source package digests, commit evidence and notice hashes.",
             "Cargo roles describe the resolved dependency graph before linker pruning. Build-only packages appear separately in the roles.",
             "Node.js, Playwright Core and Chromium are provisioned separately. Demo assets and external plugins are outside this inventory.",
             "", "## Before redistribution", ""]
    if data["blockers"]:
        lines += ["Review is required. A verified inventory does not resolve these items.", ""]
        for code, action in ISSUES.items():
            affected = [b["component"] for b in data["blockers"] if b["code"] == code]
            if affected:
                lines += [action, "", ", ".join(affected), ""]
    else:
        lines += ["This inventory records evidence only. Review licensing terms and final runtime linkage before redistribution.", ""]
    lines += ["## Standard library and generated web runtime", "",
              "Rust " + data["rust"]["version"] + ". " + " · ".join(
                  f"[{Path(n).name}]({n})" for n in data["rust"]["notices"]),
              "Generated WebAssembly JavaScript bindings use the wasm-bindgen package below.", "",
              "## Bundled interface fonts", ""]
    for font in data["fonts"]:
        lines += [f"- [{font['face']}]({font['notice']}) " + " ".join(font["copyright"])]
    lines += ["", "## Cargo packages", "",
              "The source links identify the exact original archives by version. Their SHA-256 checksums are in the manifest.",
              "For Symphonia, the archive link identifies the corresponding upstream source of each locked package.",
              "Confirm source availability and any local changes before release.", "",
              "| Package | Role | Declared license | Evidence |", "|---|---|---|---|"]
    for p in data["packages"]:
        paths = p["notices"] + [r["notice"] for r in p["embedded"]]
        refs = [f"[{Path(n).name}]({n.replace(' ', '%20')})" for n in paths]
        if p.get("sourceTree"):
            refs.append("[commit](" + p["sourceTree"] + ")")
        lines.append(f"| [{p['name']} {p['version']}]({p['source']}) | {', '.join(p['uses'])} "
                     f"| {p['license'] or 'Undeclared'} | {' · '.join(refs) or 'Review required'} |")
    return "\n".join(lines) + "\n"


def collect(target=None, root=ROOT):
    env = environment()
    rust = dict(line.split(": ", 1) for line in command(root, env, "rustc", "-vV").splitlines() if ": " in line)
    if target in (None, "native"):
        target = rust["host"]
    require(re.fullmatch(r"[a-z0-9_]+(?:-[a-z0-9_]+){2,}", target), "invalid native target")
    inventory = Collection(target)
    raw = (root / "Cargo.lock").read_bytes()
    inventory.data["lockSha256"] = digest(raw)
    for pkg, checksum, roles in graph(root, env, target, locked(raw)):
        inventory.package(pkg, checksum, roles)
    inventory.toolchain(root, env, rust)
    require((root / "Cargo.lock").read_bytes() == raw, "Cargo.lock changed during collection")
    inventory.finish()
    return inventory

def write(dest, files):
    dest.mkdir()
    try:
        for key, data in files.items():
            path = dest / portable(key)
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as handle:
                handle.write(data)
    except BaseException:
        shutil.rmtree(dest)
        raise


def verify(dest, files):
    require(not dest.is_symlink() and dest.is_dir(), "invalid inventory directory")
    found = set()
    dirs = {p.as_posix() for key in files for p in PurePosixPath(key).parents}
    for path in dest.rglob("*"):
        rel = path.relative_to(dest).as_posix()
        require(not path.is_symlink(), "symlink in inventory")
        if path.is_dir():
            require(rel in dirs, "unexpected inventory directory")
            continue
        require(rel in files and path.is_file(), "unexpected inventory entry")
        require(path.stat().st_size == len(files[rel]) and path.read_bytes() == files[rel],
                "inventory content differs for " + rel)
        found.add(rel)
    require(found == files.keys(), "missing inventory entries")


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("dest", type=Path)
    cli.add_argument("--target", help="native (default) or the native release triple")
    cli.add_argument("--strict", action="store_true", help="return 2 if review items remain")
    cli.add_argument("--verify", action="store_true", help="rebuild in memory and compare every entry")
    args = cli.parse_args(argv)
    dest = args.dest
    try:
        if args.verify:
            marker = dest / "manifest.json"
            require(not dest.is_symlink() and not marker.is_symlink() and marker.is_file()
                    and marker.stat().st_size < 16 * 1024 * 1024, "missing or invalid inventory manifest")
            if args.target is None:
                args.target = json.loads(marker.read_bytes())["target"]
        else:
            require(not os.path.lexists(dest) and dest.parent.is_dir(), "destination must be absent with an existing parent")
        inventory = collect(args.target)
        if not args.verify:
            write(dest, inventory.files)
        verify(dest, inventory.files)
        info = inventory.data
        counts = {code: sum(1 for issue in info["blockers"] if issue["code"] == code) for code in ISSUES}
        print(json.dumps({
            "status": info["status"], "verified": True, "target": info["target"], "playerTarget": WEB,
            "packages": len(info["packages"]), "fonts": len(info["fonts"]), "files": len(inventory.files),
            "blockers": len(info["blockers"]), "issues": {k: n for k, n in counts.items() if n},
            "manifestSha256": digest(inventory.files["manifest.json"]), "lockSha256": info["lockSha256"],
        }, sort_keys=True))
        return 2 if args.strict and info["blockers"] else 0
    except (OSError, InventoryError, ValueError, KeyError, TypeError, UnicodeError, tarfile.TarError,
            struct.error, subprocess.SubprocessError) as err:
        reason = str(err) if isinstance(err, InventoryError) else f"{type(err).__name__} while processing local evidence"
        print(json.dumps({"status": "error", "error": reason, "verified": False}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
