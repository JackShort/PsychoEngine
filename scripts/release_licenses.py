#!/usr/bin/env python3
"""Collect or verify the local PsychoEngine binary distribution's third-party notices."""

import argparse
from datetime import date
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
# Packages from git, pinned by commit: address, and where the package is in it. Git names the
# contents of a commit by their hash, so it stands in for the checksum that Cargo.lock has for others.
PINNED = {
    "psychoscript": ("https://github.com/JackShort/psychoscript", "rust/crates/psychoscript"),
    "regress": ("https://github.com/ridiculousfish/regress", ""),
}
WORKSPACE_MANIFESTS = {
    "engine": "crates/engine/Cargo.toml",
    "pe": "crates/pe/Cargo.toml",
    "player": "crates/player/Cargo.toml",
    "pe-transfer": "crates/pe-transfer/Cargo.toml",
    "interface": "crates/interface/Cargo.toml",
    "world": "crates/world/Cargo.toml",
    "art": "crates/art/Cargo.toml",
    "render": "crates/render/Cargo.toml",
    "desktop": "crates/desktop/Cargo.toml",
    "pe-macros": "crates/pe-macros/Cargo.toml",
    "unwrap": "crates/unwrap/Cargo.toml",
    "card-turn": "crates/card-turn/Cargo.toml",
    "pe-modeler": "plugins/modeler/Cargo.toml",
    "pe-fluid-studio": "plugins/fluid-studio/Cargo.toml",
    "pe-ocean": "plugins/ocean/Cargo.toml",
    "pe-atmosphere": "plugins/atmosphere/Cargo.toml",
    "pe-vfx": "plugins/vfx/Cargo.toml",
    "pe-cloth": "plugins/cloth/Cargo.toml",
    "pe-light-baker": "plugins/light-baker/Cargo.toml",
    "pe-fluids": "plugins/fluids/Cargo.toml",
    "pe-vegetation": "plugins/vegetation/Cargo.toml",
    "pe-audio": "plugins/audio/Cargo.toml",
    "pe-animation": "plugins/character-animation/Cargo.toml",
    "pe-vehicles": "plugins/vehicles/Cargo.toml",
    "pe-destruction": "plugins/destruction/Cargo.toml",
    "pe-crowds": "plugins/crowds/Cargo.toml",
    "pe-network": "plugins/network/Cargo.toml",
    "pe-cinema": "plugins/cinema/Cargo.toml",
    "pe-navigation": "plugins/navigation/Cargo.toml",
    "pe-npc": "plugins/npc/Cargo.toml",
    "pe-pcg": "plugins/pcg/Cargo.toml",
    "pe-ui": "plugins/ui/Cargo.toml",
    "pe-importers": "plugins/importers/Cargo.toml",
    "pe-terrain": "plugins/terrain/Cargo.toml",
}
WORKSPACE = set(WORKSPACE_MANIFESTS)
REVIEW = "PSYCHOENGINE_NOTICE_SUPPLEMENT"
PIN = REVIEW + "_SHA256"
PLATFORMS = {
    "x86_64-unknown-linux-musl": ("linux-x64", "ELF64-static", ".a"),
    "x86_64-pc-windows-gnu": ("windows-x64", "PE32+", ".lib"),
}
FONTS = {"Hack-Regular.ttf": ("Hack-Regular.txt", "hack-font.txt"),
         "Ubuntu-Light.ttf": ("UFL.txt", "ubuntu-font.txt")}
LEGAL = re.compile(r"(?i)^(licen[cs]es?|copying|copyright|unlicense|notices?|authors|credits|patents)(?:[-_. ]|$)")
PRIMARY = re.compile(r"(?i)^(licen[cs]e|copying|unlicense)(?:[-_. ]|$)")
PRIVATE = re.compile(rb"(?i)(?:file://|/(?:Users|home|private/tmp|var/folders|tmp)/|[a-z]:\\(?:Users|Documents)\\)")
ISSUES = {
    "missingText": "Check the upstream license and copyright notices against the exact locked release.",
    "missingTerms": "Confirm the grant. No SPDX expression was found.",
    "reviewTerms": "Review the declared grant, conditions and applicable alternatives.",
    "sourceReview": "Confirm the corresponding source, its availability and the source notice before redistribution.",
    "nativeRuntime": "Inspect the final executable and cross-linker's runtime inputs for additional CRT, system or static library notices.",
    "rustNotices": "Supply the standard library notices from the exact Rust toolchain.",
    "embeddedNotice": "Review the bundled native library notice in the indicated crate.",
}
# This is a filter for unfamiliar declarations, never a choice of license.
KNOWN = set("""MIT MIT-0 Apache-2.0 ISC BSD-2-Clause BSD-3-Clause 0BSD BSL-1.0 Zlib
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
    require(isinstance(path, str), "nonportable notice path")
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


def pinned_commit(name, source):
    """The commit of a package from git, or None."""
    if name not in PINNED:
        return None
    match = re.fullmatch(re.escape("git+" + PINNED[name][0]) + r"\?rev=([0-9a-f]{40})#([0-9a-f]{40})", source or "")
    return match[1] if match and match[1] == match[2] else None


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
    """Use Cargo's target/feature resolver separately for each actual release root."""
    meta = json.loads(command(root, env, "cargo", "metadata", "--format-version", "1", "--locked", "--offline"))
    packages = {(p["name"], p["version"]): p for p in meta["packages"]}
    require(len(packages) == len(meta["packages"]), "multiple sources for one package version")
    roles = {}
    for name, platform, role in [("pe", target, "native"), ("player", WEB, "web"), ("pe-transfer", WEB, "web"), ("desktop", target, "desktop")]:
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
                    require(key[0] in WORKSPACE_MANIFESTS and pkg["id"] in meta["workspace_members"]
                            and Path(pkg["manifest_path"]).resolve() == (root / WORKSPACE_MANIFESTS[key[0]]).resolve()
                            and pkg.get("license") == "MIT",
                            "unreviewed local dependency")
                    continue
                require(pinned_commit(key[0], pkg["source"]) or
                        pkg["source"] == REGISTRY and re.fullmatch(r"[0-9a-f]{64}", record.get("checksum", "")),
                        "unreviewed dependency source or missing package checksum")
                uses = roles.setdefault(key, set())
                uses.discard(role + "-build")
                uses.add(usage)
            anchor = "brotli-decompressor" if name == "pe-transfer" else "psychoscript"
            require(name in seen and anchor in seen, "incomplete " + role + " dependency graph")
    return [(packages[key], lock[key].get("checksum"), sorted(roles[key])) for key in sorted(roles)]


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


def sources(pkg, checksum, *, full=False, archive_bytes=False):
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
    if name.startswith("symphonia"):
        wanted.add("src/lib.rs")
    license_file = pkg.get("license_file")
    if license_file:
        license_file = (folder / license_file).resolve().relative_to(folder.resolve()).as_posix()
        wanted.add(license_file)
    files, notices = {}, set()
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r|gz") as stream:
        for info in stream:
            if not info.isfile():
                require(not full or info.isdir(), "non-regular entry in corresponding source")
                continue
            base, slash, rel = info.name.partition("/")
            require(base == identity and slash and ".." not in rel.split("/") and "\\" not in rel
                    and not rel.startswith("/"), "unsafe Cargo archive entry")
            path = PurePosixPath(rel)
            legal = LEGAL.match(path.name) or path.parts[0] == "licenses" or rel == license_file
            if not full and rel not in wanted and not legal:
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
    if full:
        # A link to the unmodified archive cannot account for local additions.
        require(not folder.is_symlink(), "linked corresponding source")
        for path in folder.rglob("*"):
            require(not path.is_symlink(), "symlink in corresponding source")
            key = path.relative_to(folder).as_posix()
            require(path.is_dir() or path.is_file() and (key in files or key == ".cargo-ok"),
                    "untracked file in corresponding source")
    if archive_bytes:
        require(full, "corresponding source requires a complete archive comparison")
        return raw
    return files, sorted(notices)


def pinned_sources(pkg, commit):
    """The same for a package from git: the files of the pinned commit, and one hash of them all."""
    name = pkg["name"]
    inside = PINNED[name][1]
    folder = Path(pkg["manifest_path"]).parent
    top = [folder, *folder.parents][len(PurePosixPath(inside).parts)]

    def git(*args):
        proc = subprocess.run(["git", "-C", str(top), *args], capture_output=True, timeout=90)
        require(proc.returncode == 0, "missing pinned commit of " + name)
        return proc.stdout

    # The license is at the top of the repository. A package further inside only links to it.
    legal = sorted(n for n in git("ls-tree", "--name-only", commit).decode().splitlines() if LEGAL.match(n))
    archive = git("archive", "--format=tar", commit, *legal, inside or ".")
    files, state = {}, hashlib.sha256()
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r|") as stream:
        for info in stream:
            if not info.isfile():
                continue
            rel = info.name.removeprefix(inside + "/") if inside else info.name
            data = stream.extractfile(info).read()
            require((top / info.name).read_bytes() == data, "checked out source differs from the commit of " + name)
            state.update(f"{digest(data)}  {rel}\n".encode())
            if rel == "Cargo.toml" or rel in legal:
                files[rel] = data
    require(legal and {"Cargo.toml", *legal} <= set(files), "missing source manifest or license of " + name)
    return files, legal, state.hexdigest()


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
        self.inputs = {}  # Local paths never enter the public or private manifests.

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

    def corresponding_source(self, identity, pkg):
        """Only the exact, unmodified Symphonia source packages can use this binary path."""
        require(re.fullmatch(r"symphonia(?:-[a-z0-9]+)*-\d+\.\d+\.\d+", identity)
                and pkg["license"] == "MPL-2.0", "unsupported offline source package")
        raw = sources(self.inputs[identity], pkg["sourceSha256"], full=True, archive_bytes=True)
        name = portable(f"sources/symphonia/{identity}.crate")
        require(name.casefold() not in self.paths, "duplicate source archive")
        self.paths.add(name.casefold())
        self.files[name] = raw
        pkg["sourceArchive"] = name

    def package(self, pkg, checksum, roles):
        name, version = pkg["name"], pkg["version"]
        identity = name + "-" + version
        self.inputs[identity] = pkg
        prefix = "cargo/" + identity + "/"
        license_id = pkg.get("license")
        commit = pinned_commit(name, pkg.get("source"))
        source = f"https://static.crates.io/crates/{name}/{identity}.crate"
        if commit:
            files, legal, checksum = pinned_sources(pkg, commit)
            source = f"{PINNED[name][0]}/tree/{commit}/{PINNED[name][1]}".rstrip("/")
        else:
            files, legal = sources(pkg, checksum)
        item = {
            "name": name, "version": version, "license": license_id, "uses": roles,
            "source": source, "sourceSha256": checksum, "notices": [], "embedded": [],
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
        if commit:
            item.update(repository=PINNED[name][0], commit=commit, dirty=False, sourceTree=f"{PINNED[name][0]}/tree/{commit}")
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


def exact(row, *keys):
    require(isinstance(row, dict) and set(row) == set(keys), "missing or unexpected review fields")
    return row


def sha(value):
    require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value), "expected lowercase SHA-256")
    return value


def read_local(path, limit=16 << 20):
    require(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= limit,
            "missing, linked or oversized review input")
    return path.read_bytes()


def document(raw):
    def unique(items):
        value = dict(items)
        require(len(value) == len(items), "duplicate JSON key in review evidence")
        return value
    def reject_constant(_):
        raise InventoryError("invalid JSON number in review evidence")

    value = json.loads(raw.decode("utf-8"), object_pairs_hook=unique, parse_constant=reject_constant)
    require(isinstance(value, dict), "expected a JSON review object")
    return value


def binary_pin(path, target):
    require(path and path.is_file() and not path.is_symlink(), "review requires the actual native binary")
    size, state = 0, hashlib.sha256()
    with path.open("rb") as stream:
        # File identity and architecture are necessary even with a reviewed
        # inspection report. Never execute a candidate to identify it.
        head = stream.read(64)
        if target.endswith("-musl"):
            valid = head[:6] == b"\x7fELF\x02\x01" and head[18:20] == b"\x3e\x00"
        else:
            offset = int.from_bytes(head[60:64], "little")
            stream.seek(offset)
            pe = stream.read(26)
            valid = (head[:2] == b"MZ" and offset >= 64 and pe[:6] == b"PE\0\0\x64\x86"
                     and pe[24:26] == b"\x0b\x02")
        require(valid, "reviewed binary architecture mismatch")
        stream.seek(0)
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            state.update(block)
            size += len(block)
    require(size > 0, "empty reviewed binary")
    return {"bytes": size, "sha256": state.hexdigest()}


def packages(data):
    return {p["name"] + "-" + p["version"]: p for p in data["packages"]}


def subject(issue, pkg, data):
    result = {"component": issue["component"], "code": issue["code"]}
    if pkg:
        result.update(archiveSha256=pkg["sourceSha256"], commit=pkg.get("commit"),
                      sourceTree=pkg.get("sourceTree"), license=pkg["license"])
    else:
        result.update(rustCommit=data["rust"]["commit"])
    return result


def worklist(book, binary=None, runtime=None):
    """Unsigned observations for a human. No decisions or notice bytes."""
    data = book.data
    target = data["target"]
    index = packages(data)
    rows = []
    for issue in data["blockers"]:
        pkg = index.get(issue["component"])
        row = {"subject": subject(issue, pkg, data), "action": issue["action"]}
        if pkg:
            row.update(source=pkg["source"], uses=pkg["uses"],
                       existingNotices=[{"path": n, **data["files"][n]} for n in pkg["notices"]])
        if issue["code"] == "nativeRuntime":
            if binary:
                row["candidateBinary"] = binary_pin(binary, target)
            if runtime:
                raw = read_local(runtime)
                inventory = document(raw)
                archives, texts = runtime_inputs(inventory, data)
                row["candidateInventory"] = {
                    "sha256": digest(raw), "scope": inventory.get("scope"),
                    "zig": inventory["zig"]["version"], "archives": sorted(archives),
                    "noticeCandidates": sorted(texts),
                }
        rows.append(row)
    return {"schema": 1, "kind": "worklist", "target": target, "lockSha256": data["lockSha256"],
            "baseManifestSha256": digest(book.files["manifest.json"]), "unresolved": len(rows), "issues": rows}


def runtime_inputs(inv, data):
    """Candidate cache objects are input evidence, never proof of linkage."""
    target = data["target"]
    require(target in PLATFORMS and inv["lockSha256"] == data["lockSha256"],
            "mismatched runtime inventory target or lock")
    rust = data["rust"]
    require(inv["rust"]["revision"].startswith("rustc " + rust["version"] + " (" + rust["commit"][:9] + " "),
            "runtime toolchain mismatch")
    for item in inv["rust"]["notices"]:
        require(data["files"].get("rust/" + item["path"]) ==
                {"sha256": item["sha256"], "bytes": item["bytes"]}, "runtime Rust notice mismatch")
    require({r["path"] for r in inv["rust"]["notices"]} == {p[5:] for p in rust["notices"]},
            "incomplete runtime Rust notices")
    zig = inv["zig"]
    require(isinstance(zig["version"], str) and re.fullmatch(r"\d+\.\d+\.\d+[\w.+-]*", zig["version"]),
            "missing or invalid runtime version")
    archives = {sha(a["sha256"]) for a in zig["runtimeArchives"] if a["path"].endswith(PLATFORMS[target][2])}
    require(archives, "no candidate runtime archives for the selected target")
    candidates = list(zig["notices"])
    candidates.extend(zig.get("sourceNoticeCandidates", []))
    if target.endswith("-windows-gnu"):
        candidates.extend(zig["mingwSourceCheck"]["noticeCandidates"])
    texts = {}
    for entry in candidates:
        path = portable(entry["path"])
        require(path not in texts and entry["bytes"] > 0, "ambiguous runtime source")
        texts[path] = {"sha256": sha(entry["sha256"]), "bytes": entry["bytes"]}
    require(texts, "runtime inventory has no source notices")
    return archives, texts


class Supplement:
    """Accept a separately pinned review. Never trust the output as its own approval."""

    def __init__(self, book, folder, pin, binary=None):
        self.book, self.folder, self.binary = book, folder, binary
        self.output = Collection(book.data["target"])
        self.output.data = document(book.files["manifest.json"])
        self.output.files = {key: data for key, data in book.files.items() if key not in ("manifest.json", "NOTICE.md")}
        self.output.paths = {key.casefold() for key in self.output.files}
        self.origins = {}
        require(folder.is_dir() and not folder.is_symlink(), "expected a local supplement directory")
        raw = read_local(folder / "supplement.json")
        require(digest(raw) == sha(pin), "supplement review pin mismatch")
        review = exact(document(raw), "schema", "lockSha256", "reviewedBy", "reviewedOn", "targets")
        data = book.data
        require(type(review["schema"]) is int and review["schema"] == 1 and review["lockSha256"] == data["lockSha256"],
                "supplement version or Cargo.lock mismatch")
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
        require(isinstance(self.records, list) and 0 < len(self.records) <= len(data["blockers"]),
                "empty or excessive review")
        self.output.data["supplement"] = {"sha256": pin, "baseManifestSha256": base,
                                          "reviewedOn": when.isoformat(), "resolved": []}

    def read(self, ref):
        exact(ref, "file", "sha256")
        path = self.folder
        for part in portable(ref["file"]).split("/"):
            path /= part
            require(not path.is_symlink(), "symlink in review evidence")
        require(path != self.folder / "supplement.json", "review cannot be its own evidence")
        raw = read_local(path)
        require(digest(raw) == sha(ref["sha256"]), "changed review evidence")
        return raw

    def text(self, raw):
        # Keep the public human-readable path if the exact reviewed text
        # has already been supplied in the checked-in notice bundle.
        for key, value in self.book.files.items():
            if key.startswith(("upstream/", "sources/symphonia/NOTICE.")) and value == raw:
                return key
        path = "supplement/" + digest(raw) + ".txt"
        if path not in self.output.files:
            self.output.put(path, raw)
        return path

    def notices(self, refs, tree=None, candidates=None, whole=None):
        require(isinstance(refs, list) and refs, "missing supplementary notices")
        items, origins = [], set()
        for ref in refs:
            path = portable(ref["sourcePath"])
            require(path not in origins, "duplicate notice source")
            origins.add(path)
            fields = ["file", "sha256", "sourcePath"]
            if tree is None and path not in whole:
                fields.append("excerpt")
            exact(ref, *fields)
            raw = self.read({"file": ref["file"], "sha256": ref["sha256"]})
            item = {"sourcePath": path, "sourceSha256": digest(raw)}
            if tree:
                previous = self.origins.setdefault((tree, path), digest(raw))
                require(previous == digest(raw), "conflicting notice text for one source commit")
            else:
                require(candidates.get(path) == {"sha256": digest(raw), "bytes": len(raw)},
                        "runtime notice does not match its source")
                if "excerpt" in ref:
                    excerpt = exact(ref["excerpt"], "offset", "bytes", "sha256")
                    offset, size = excerpt["offset"], excerpt["bytes"]
                    require(type(offset) is int and type(size) is int and 0 <= offset < offset + size <= len(raw),
                            "invalid notice excerpt")
                    raw = raw[offset:offset + size]
                    require(digest(raw) == sha(excerpt["sha256"]), "runtime notice excerpt changed")
                    item["excerpt"] = excerpt
            item["notice"] = self.text(raw)
            items.append(item)
        if tree:
            require(any(PRIMARY.match(PurePosixPath(n["sourcePath"]).name)
                        and len(self.output.files[n["notice"]].strip()) >= 200 for n in items),
                    "review requires a full upstream license file")
        return items

    def runtime(self, evidence):
        exact(evidence, "inventory", "inspection", "assessment", "notices")
        data = self.book.data
        binary = binary_pin(self.binary, data["target"])
        inv = document(self.read(evidence["inventory"]))
        inspect = document(self.read(evidence["inspection"]))
        assessment = exact(document(self.read(evidence["assessment"])), "target", "binarySha256", "inspectionSha256",
                           "inventorySha256", "libraries", "archives", "sourceNoticesReviewed")
        archives, texts = runtime_inputs(inv, data)
        label, fmt, _ = PLATFORMS[data["target"]]
        require(inspect["target"] == label and inspect["format"] == fmt and inspect["sha256"] == binary["sha256"]
                and inspect["bytes"] == binary["bytes"], "inspection does not identify the final binary")
        libs = inspect["libraries"]
        require(isinstance(libs, list) and all(isinstance(name, str) and re.fullmatch(r"[\w.-]+", name) for name in libs)
                and (fmt != "ELF64-static" or not libs and inspect["interpreter"] is False),
                "unexpected runtime inspection")
        require(assessment["target"] == data["target"] and assessment["binarySha256"] == binary["sha256"]
                and assessment["libraries"] == libs and assessment["sourceNoticesReviewed"] is True
                and all(assessment[k + "Sha256"] == evidence[k]["sha256"] for k in ("inspection", "inventory")),
                "linkage review does not match the inspected runtime")
        choices = assessment["archives"]
        require(isinstance(choices, dict) and choices.keys() == archives, "incomplete runtime archive review")
        whole = {n["path"] for n in inv["zig"]["notices"]}
        notices = self.notices(evidence["notices"], candidates=texts, whole=whole)
        included = {digest(self.output.files[n["notice"]]) for n in notices}
        for decision in choices.values():
            exact(decision, "linked", "basis", "notices")
            require(type(decision["linked"]) is bool and isinstance(decision["basis"], str)
                    and decision["basis"].strip() and isinstance(decision["notices"], list)
                    and bool(decision["notices"]) == decision["linked"]
                    and set(decision["notices"]) <= included, "missing linkage rationale or required runtime text")
        return {"binary": binary, "zig": inv["zig"]["version"], "libraries": libs, "notices": notices,
                "pins": {k: evidence[k]["sha256"] for k in ("inspection", "inventory", "assessment")}}

    def resolve(self, code, pkg, identity, evidence):
        if code == "nativeRuntime":
            return self.runtime(evidence)
        require(pkg, "unsupported review item")
        if code == "missingText":
            exact(evidence, "notices")
            require(pkg.get("sourceTree") and not pkg.get("dirty"), "no clean commit for supplemental license")
            return {"notices": self.notices(evidence["notices"], tree=pkg["sourceTree"])}
        if code == "sourceReview":
            exact(evidence, "url", "sha256", "available", "modified", "notice")
            require(evidence["url"] == pkg["source"] and evidence["sha256"] == pkg["sourceSha256"]
                    and evidence["available"] is True and evidence["modified"] is False,
                    "source availability must cover the unchanged locked archive")
            sources(self.book.inputs[identity], pkg["sourceSha256"], full=True)
            raw = self.read(evidence["notice"])
            require(pkg["source"].encode() in raw, "source notice must identify the exact archive")
            return {"url": pkg["source"], "sha256": pkg["sourceSha256"], "modified": False,
                    "notices": [{"notice": self.text(raw)}]}
        if code == "reviewTerms":
            exact(evidence, "selectedLicense", "notice", "noticeSha256")
            selected, path = evidence["selectedLicense"], evidence["notice"]
            # Only a simple declared alternative with matching packaged text
            # is supported. No automatic license choice or inferred exception.
            signatures = {"Apache-2.0": rb"Apache License\s+Version 2\.0",
                          "MIT": rb"Permission is hereby granted, free of charge"}
            require(selected in signatures and selected in pkg["license"].split(" OR ")
                    and path in pkg["notices"] and digest(self.book.files[path]) == sha(evidence["noticeSha256"])
                    and re.search(signatures[selected], self.book.files[path]), "grant or notice mismatch")
            return {"selectedLicense": selected, "notices": [{"notice": path}]}
        raise InventoryError("unsupported review item")

    def apply(self):
        data = self.output.data
        index = packages(data)
        pending = {(item["component"], item["code"]): item for item in data["blockers"]}
        for row in self.records:
            exact(row, "subject", "decision", "evidence")
            pin = row["subject"]
            identity, code = pin["component"], pin["code"]
            issue = pending.pop((identity, code), None)
            pkg = index.get(identity)
            require(row["decision"] == "approved" and issue and pin == subject(issue, pkg, data),
                    "duplicate, mismatched or unapproved review")
            proof = self.resolve(code, pkg, identity, row["evidence"])
            data["supplement"]["resolved"].append({"subject": pin, **proof})
        data["blockers"] = list(pending.values())
        self.output.finish()
        return self.output


def notice(data):
    lines = ["# PsychoEngine third-party notices", "",
             f"Native target `{data['target']}` and WebGPU player `{WEB}`.",
             "PsychoEngine and its first-party plugins use the MIT license in the distribution root.",
             "Each third-party component keeps its own terms and copyright notices.",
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
        lines += ["This inventory records the technical review. It does not certify legal clearance.", ""]
    if "third-party.json" in data.get("bundled", []):
        lines += ["## Corresponding source and attribution", "",
                  "The [Symphonia source notice](sources/symphonia/NOTICE.txt) lists all ten original source archives.",
                  "They are included here unmodified under the [Mozilla Public License 2.0](sources/symphonia/LICENSE).",
                  "Open the `.crate` files locally as gzip-compressed tar archives.",
                  "The [additional credits](attributions/README.md) identify material included in source packages.",
                  "The [package pins](third-party.json) connect each upstream file to the locked source.",
                  "For `self_cell` 1.3.0 this distribution uses Apache-2.0. The source also offers a GPL alternative.", ""]
    lines += ["## Standard library and generated web runtime", "",
              "Rust " + data["rust"]["version"] + ". " + " · ".join(
                  f"[{Path(n).name}]({n})" for n in data["rust"]["notices"]),
              "Generated WebAssembly JavaScript bindings use the wasm-bindgen package below.", "",
              "## Bundled interface fonts", ""]
    for font in data["fonts"]:
        lines += [f"- [{font['face']}]({font['notice']}) " + " ".join(font["copyright"])]
    if "supplement" in data:
        lines += ["", "## Supplementary notices", "",
                  "The manifest identifies the source pins and corresponding review records.", ""]
        for row in data["supplement"]["resolved"]:
            refs = [f"[{item.get('sourcePath', 'Notice')}]({item['notice'].replace(' ', '%20')})"
                    for item in row["notices"]]
            if "url" in row:
                refs.append("[Corresponding source](" + row["url"] + ")")
            if "selectedLicense" in row:
                refs.append("Reviewed alternative " + row["selectedLicense"])
            lines.append(f"- {row['subject']['component']} · " + " · ".join(refs))
    lines += ["", "## Cargo packages", "",
              "The source links identify the exact original archives by version. Their SHA-256 checksums are in the manifest.",
              "A source link in the evidence column opens an included copy offline.", "",
              "| Package | Role | Declared license | Evidence |", "|---|---|---|---|"]
    for p in data["packages"]:
        paths = (p["notices"] + [r["notice"] for r in p["embedded"]]
                 + p.get("upstream", []) + p.get("attributions", []))
        refs = [f"[{Path(n).name}]({n.replace(' ', '%20')})" for n in paths]
        if "sourceArchive" in p:
            refs.append("[source](" + p["sourceArchive"] + ")")
        if p.get("sourceTree"):
            refs.append("[commit](" + p["sourceTree"] + ")")
        lines.append(f"| [{p['name']} {p['version']}]({p['source']}) | {', '.join(p['uses'])} "
                     f"| {p['license'] or 'Undeclared'} | {' · '.join(refs) or 'Review required'} |")
    return "\n".join(lines) + "\n"


def bundled_notices(book, root):
    """Include public evidence offline even for an unsigned worklist build.

    Package identities and every supplied file are pinned by the source
    tree. These files alone never change an external review decision.
    """
    directory = root / "licenses"
    catalog = read_local(directory / "third-party.json")
    require(not directory.is_symlink() and
            digest(catalog) == "51552a241b68fc83a500d0b446a0bcc71ecdb7416628cd1e62acd4a1d40314eb",
            "review third-party.json and its source pins")
    inputs = exact(document(catalog), "schema", "records", "related")
    book.put("third-party.json", catalog)
    book.data["bundled"] = ["third-party.json", *inputs["related"]]
    index = packages(book.data)
    covered = set()

    def include(key, expected):
        path = directory
        for part in portable(key).split("/"):
            path /= part
            require(not path.is_symlink(), "linked bundled notice")
        if key not in book.files:
            book.put(key, read_local(path))
        require(digest(book.files[key]) == sha(expected), "bundled notice changed for " + key)
        return key

    for key, pin in inputs["related"].items():
        include(key, pin)
    for row in inputs["records"]:
        pin, evidence = row["subject"], row["evidence"]
        identity, code = pin["component"], pin["code"]
        pkg = index.get(identity)
        require(pkg and pin == subject(pin, pkg, book.data) and not pkg.get("dirty")
                and (identity, code) not in covered, "stale or duplicate bundled notice for " + identity)
        covered.add((identity, code))
        if code == "missingText":
            pkg["upstream"] = [include(ref["file"], ref["sha256"]) for ref in evidence["notices"]]
            require(any(PRIMARY.match(PurePosixPath(n).name) and len(book.files[n].strip()) >= 200
                        for n in pkg["upstream"]), "no full upstream text for " + identity)
        elif code == "sourceReview":
            ref = evidence["notice"]
            note = include(ref["file"], ref["sha256"])
            require(pkg["source"] == evidence["url"] and pkg["sourceSha256"] == evidence["sha256"]
                    and pkg["source"].encode() in book.files[note]
                    and pkg["sourceSha256"].encode() in book.files[note], "source notice changed for " + identity)
            pkg["sourceNotice"] = note
            book.corresponding_source(identity, pkg)
        elif code == "reviewTerms":
            path = evidence["notice"]
            require(identity == "self_cell-1.3.0" and evidence["selectedLicense"] == "Apache-2.0"
                    and "Apache-2.0" in pkg["license"].split(" OR ") and path in pkg["notices"]
                    and digest(book.files[path]) == evidence["noticeSha256"], "unavailable license option")
            pkg["selectedLicense"] = evidence["selectedLicense"]
        else:
            raise InventoryError("unrecognized bundled notice")
    for row in document(book.files["attributions/inventory.json"])["files"]:
        key = include("attributions/" + row["file"], row["sha256"])
        require(len(book.files[key]) == row["bytes"], "invalid attribution length")
        for identity in sorted({item["component"] for item in row["appliesTo"]}):
            require((identity, "missingText") in covered, "unbound attribution " + identity)
            index[identity].setdefault("attributions", []).append(key)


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
    bundled_notices(inventory, root)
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
    cli.add_argument("dest", type=Path, nargs="?")
    cli.add_argument("--target", help="native (default) or the native release triple")
    cli.add_argument("--strict", action="store_true", help="return 2 if review items remain")
    cli.add_argument("--verify", action="store_true", help="rebuild in memory and compare every entry")
    cli.add_argument("--check-browser", action="store_true", help="check the bundled browser player notice")
    cli.add_argument("--worklist", type=Path, help="write only the unresolved source pins to a new private JSON file")
    cli.add_argument("--supplement", type=Path, help="directory with a reviewed supplement.json and local evidence")
    cli.add_argument("--supplement-sha256", help="independently trusted SHA-256 of the exact supplement.json bytes")
    cli.add_argument("--binary", type=Path, help="actual packaged executable for a platform review")
    cli.add_argument("--runtime-inventory", type=Path, help="candidate input inventory for --worklist only")
    args = cli.parse_args(argv)
    dest = args.dest
    try:
        if args.worklist:
            require(not dest and not args.verify and not args.supplement and not args.supplement_sha256,
                    "worklist mode takes no destination, verification or review")
            require(not os.path.lexists(args.worklist) and args.worklist.parent.is_dir(),
                    "choose a new private worklist path")
        elif args.verify:
            require(dest, "verification needs a destination")
            marker = dest / "manifest.json"
            require(not dest.is_symlink() and not marker.is_symlink() and marker.is_file()
                    and marker.stat().st_size < 16 * 1024 * 1024, "missing or invalid inventory manifest")
            if args.target is None:
                args.target = json.loads(marker.read_bytes())["target"]
        else:
            require(dest and not os.path.lexists(dest) and dest.parent.is_dir(),
                    "destination must be absent with an existing parent")
        require(args.worklist or not args.runtime_inventory, "runtime inventory is a worklist input")
        inventory = collect(args.target)
        if args.check_browser:
            if __package__:
                from . import browser_notices
            else:
                import browser_notices
            browser_notices.check(ROOT, inventory)
        if args.worklist:
            todo = encoded(worklist(inventory, args.binary, args.runtime_inventory))
            require(not PRIVATE.search(todo), "private machine path in worklist")
            with os.fdopen(os.open(args.worklist, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as file:
                file.write(todo)
        else:
            folder = args.supplement or os.environ.get(REVIEW)
            pin = args.supplement_sha256 or os.environ.get(PIN)
            if folder or pin:
                require(folder and pin, "supply both review directory and independent SHA-256")
                inventory = Supplement(inventory, Path(folder), pin, args.binary).apply()
            if not args.verify:
                write(dest, inventory.files)
            verify(dest, inventory.files)
        info = inventory.data
        counts = {code: sum(1 for issue in info["blockers"] if issue["code"] == code) for code in ISSUES}
        summary = {
            "status": info["status"], "verified": not args.worklist, "target": info["target"], "playerTarget": WEB,
            "packages": len(info["packages"]), "fonts": len(info["fonts"]), "files": len(inventory.files),
            "blockers": len(info["blockers"]), "issues": {k: n for k, n in counts.items() if n},
            "manifestSha256": digest(inventory.files["manifest.json"]), "lockSha256": info["lockSha256"],
        }
        if args.worklist:
            summary["worklistSha256"] = digest(todo)
        if "supplement" in info:
            summary["reviewed"] = len(info["supplement"]["resolved"])
            summary["supplementSha256"] = info["supplement"]["sha256"]
        print(json.dumps(summary, sort_keys=True))
        return 2 if args.strict and info["blockers"] else 0
    except (OSError, InventoryError, ValueError, KeyError, TypeError, AttributeError, RecursionError, tarfile.TarError,
            struct.error, subprocess.SubprocessError) as err:
        reason = str(err) if isinstance(err, InventoryError) else f"{type(err).__name__} while processing local evidence"
        print(json.dumps({"status": "error", "error": reason, "verified": False}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
