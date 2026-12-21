"""Unified release driver for PsychoEngine (all | engine | plugins | plugin)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess as sp
import sys
import tempfile

from assemble import build_assets
from product import ROOT, TRIPLES, encode, require, sha, write
from signing import check, fixture_key, openssl
import private_documents as privacy

REPO = "JackShort/PsychoEngine"
REPO_PATTERN = re.compile(r"[a-zA-Z0-9-]{1,39}/[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,99}")
PLUGIN_ID = re.compile(r"[a-z][a-z0-9_-]{0,62}")
SUBCOMMANDS = ("all", "engine", "plugins", "plugin")
TRUST = ROOT / "scripts/release/signing-public.pem"
CATALOG_RS = ROOT / "crates/engine/src/packages/catalog.rs"
PY = [sys.executable, "-B"]
SEMVER = r"(?:0|[1-9][0-9]*)"
IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][a-zA-Z0-9-]*)"
VERSION = re.compile(rf"{SEMVER}\.{SEMVER}\.{SEMVER}(?:-{IDENT}(?:\.{IDENT})*)?")
STABLE_TAG = re.compile(rf"^v({SEMVER})\.({SEMVER})\.({SEMVER})$")
HEX40 = re.compile(r"^[0-9a-f]{40}$")
HEX64 = re.compile(r"^[0-9a-f]{64}$")
HOSTS = {"arm64": "macos-arm64", "x86_64": "macos-x64"}


def validate_repo(repo):
    require(isinstance(repo, str) and REPO_PATTERN.fullmatch(repo), "Supply --repo as OWNER/REPO")
    return repo


def validate_version_text(text, prerelease=False):
    require(isinstance(text, str) and "\n" not in text and "\r" not in text
            and VERSION.fullmatch(text) and len(text) <= 80,
            "Pass a version such as 0.1.0 without a v prefix")
    if "-" in text and not prerelease:
        raise ValueError("Use --prerelease for a pre-release version")
    return text


def semver_key(text):
    """SemVer 2.0.0 precedence key for comparing release versions."""
    core, _, pre = text.partition("-")
    major, minor, patch = (int(part) for part in core.split("."))
    if not pre:
        return (major, minor, patch, 1, ())
    parts = tuple((0, int(tok)) if tok.isdigit() else (1, tok) for tok in pre.split("."))
    return (major, minor, patch, 0, parts)


def bump_version(base, kind):
    """Compute the next patch, minor or major release from a base X.Y.Z version."""
    core = base.partition("-")[0]
    match = re.fullmatch(rf"({SEMVER})\.({SEMVER})\.({SEMVER})", core)
    require(match is not None, f"Cannot bump invalid base version {base!r}")
    major, minor, patch = (int(match[1]), int(match[2]), int(match[3]))
    if kind == "patch":
        return f"{major}.{minor}.{patch + 1}"
    if kind == "minor":
        return f"{major}.{minor + 1}.0"
    if kind == "major":
        return f"{major + 1}.0.0"
    raise ValueError(f"Unknown bump kind {kind!r}; choose patch, minor or major")


def latest_stable_tag(tags):
    """Return the highest stable X.Y.Z version among vX.Y.Z tags, or None."""
    best = None
    for tag in tags:
        m = STABLE_TAG.fullmatch(tag)
        if not m:
            continue
        ver = f"{m[1]}.{m[2]}.{m[3]}"
        if best is None or semver_key(ver) > semver_key(best):
            best = ver
    return best


def _add_engine_flags(parser):
    parser.add_argument("version", nargs="?", default=None,
                        help="Optional explicit release version (e.g. 0.3.0); omit to use --bump or interactive prompt")
    parser.add_argument("--bump", choices=("patch", "minor", "major"),
                        help="Compute next version from origin's latest vX.Y.Z tag (or Cargo.toml before first tag)")
    parser.add_argument("--dry-run", action="store_true",
                        help="Rehearse end-to-end with disposable key, PSYCHOENGINE_BUILD_VERSION and zero git/GitHub writes")
    parser.add_argument("--prerelease", action="store_true",
                        help="Mark a prerelease and keep latest unchanged")
    parser.add_argument("--target", choices=tuple(TRIPLES), action="append",
                        help="Limit a rehearsal to specified target(s)")
    parser.add_argument("--output", type=Path, help="New folder for artifacts and local evidence")
    parser.add_argument("--jobs", type=int, choices=(1, 2), default=2)
    parser.add_argument("--bootstrap", action="store_true",
                        help="Fetch missing rustup-pinned standard libraries for cross-compilation")
    parser.add_argument("--repo", default=REPO, help=f"GitHub repository OWNER/REPO (default: {REPO})")


def _add_plugin_flags(parser, require_id=False):
    if require_id:
        parser.add_argument("--id", required=True, help="First-party plugin ID under plugins/<id>")
    parser.add_argument("--dry-run", action="store_true",
                        help="Validate, stage and print exact release plan without mutating git or GitHub")
    parser.add_argument("--output", type=Path, help="New folder for staged archives and receipts")
    parser.add_argument("--repo", default=REPO, help=f"GitHub repository OWNER/REPO (default: {REPO})")
    parser.add_argument("--engine", type=Path, help="Path to built engine binary (default: target/release/engine)")
    parser.add_argument("--bump-patch", action="store_true",
                        help="Automatically bump patch version in plugin.json when contents changed at an indexed version")


def options(argv):
    argv = list(argv)
    if not argv:
        argv = ["engine"]
    elif argv[0] not in SUBCOMMANDS and argv[0] not in ("-h", "--help"):
        argv = ["engine", *argv]

    cli = argparse.ArgumentParser(
        prog="release.sh",
        description="Unified verified release CLI for PsychoEngine. Omitting the subcommand defaults to `engine`.",
    )
    sub = cli.add_subparsers(dest="command", required=True)

    p_all = sub.add_parser("all", help="Publish changed plugins + pin catalog::OFFICIAL, then release engine binaries")
    _add_engine_flags(p_all)
    p_all.add_argument("--engine", type=Path, help="Existing engine binary for Phase 1 plugin staging (default: target/release/engine)")
    p_all.add_argument("--bump-patch", action="store_true",
                       help="Automatically bump patch version for plugins changed at an indexed version")

    p_engine = sub.add_parser("engine", help="Verify, build, sign and publish engine binaries")
    _add_engine_flags(p_engine)

    p_plugins = sub.add_parser("plugins", help="Verify, catalog, upload unpublished plugins and pin catalog::OFFICIAL")
    _add_plugin_flags(p_plugins, require_id=False)

    p_plugin = sub.add_parser("plugin", help="Verify, catalog, upload one plugin (--id) and pin catalog::OFFICIAL")
    _add_plugin_flags(p_plugin, require_id=True)

    args = cli.parse_args(argv)
    try:
        validate_repo(args.repo)
    except ValueError as err:
        cli.error(str(err))

    if args.command == "plugin":
        if not PLUGIN_ID.fullmatch(args.id):
            cli.error(f"Invalid plugin ID {args.id!r}; expected [a-z][a-z0-9_-]{{0,62}}")

    if args.command in ("engine", "all"):
        if args.version is not None and args.bump is not None:
            cli.error("Pass either an explicit version or --bump, not both")
        if args.bump is not None and args.prerelease:
            cli.error("Pass an explicit prerelease version (e.g. 0.3.0-rc.1) instead of --bump")
        if args.version is not None:
            try:
                validate_version_text(args.version, prerelease=args.prerelease)
            except ValueError as err:
                cli.error(str(err))
        if args.target and not args.dry_run:
            cli.error("Single-platform packaging is for --dry-run only")
        args.targets = sorted(set(args.target or TRIPLES))
        args.tag = ("v" + args.version) if args.version is not None else None
    return args


def read(*cmd, root=ROOT):
    return sp.check_output(cmd, cwd=root, text=True).strip()


def run(*cmd, env=None, root=ROOT):
    sp.run(cmd, cwd=root, check=True, env=env)


def workspace_version(root=ROOT):
    workspace = (Path(root) / "Cargo.toml").read_text(encoding="utf-8")
    section = workspace.split("[workspace.package]", 1)[1].split("\n[", 1)[0]
    match = re.search(r'^version\s*=\s*"([^"]+)"', section, re.M)
    require(match is not None, "Missing [workspace.package] version in Cargo.toml")
    return match[1]


def update_workspace_version_text(cargo_toml_text, new_version):
    """Update only `[workspace.package].version` in Cargo.toml text."""
    validate_version_text(new_version, prerelease="-" in new_version)
    head, sep, rest = cargo_toml_text.partition("[workspace.package]")
    require(bool(sep), "Missing [workspace.package] section in Cargo.toml")
    section, sep2, tail = rest.partition("\n[")
    updated, count = re.subn(
        r'(?m)^version\s*=\s*"[^"]+"',
        f'version = "{new_version}"',
        section,
        count=2,
    )
    require(count == 1, "Expected exactly one version field in [workspace.package]")
    return head + sep + updated + (sep2 + tail if sep2 else "")


def read_official_pin(catalog_rs_text):
    """Extract id, source, commit and sha256 from `pub const OFFICIAL` in catalog.rs."""
    match = re.search(
        r"pub const OFFICIAL:\s*PinnedRegistry<'static>\s*=\s*PinnedRegistry\s*\{(?P<body>.*?)\};",
        catalog_rs_text,
        re.S,
    )
    require(match is not None, "Could not locate `pub const OFFICIAL` in catalog.rs")
    body = match.group("body")
    fields = {}
    for key in ("id", "source", "commit", "sha256"):
        m = re.search(rf'\b{key}\s*:\s*"([^"]*)"', body)
        require(m is not None, f"Missing `{key}` field in catalog::OFFICIAL")
        fields[key] = m.group(1)
    return fields


def update_official_pin_text(catalog_rs_text, commit, sha256):
    """Return `(updated_text, changed)` after pinning OFFICIAL.commit and OFFICIAL.sha256."""
    require(HEX40.fullmatch(commit), "OFFICIAL.commit must be a 40-character lowercase hex commit")
    require(HEX64.fullmatch(sha256), "OFFICIAL.sha256 must be a 64-character lowercase hex SHA-256")
    pattern = re.compile(
        r"(pub const OFFICIAL:\s*PinnedRegistry<'static>\s*=\s*PinnedRegistry\s*\{)(?P<body>.*?)(\};)",
        re.S,
    )
    matches = list(pattern.finditer(catalog_rs_text))
    require(len(matches) == 1, "Expected a unique `pub const OFFICIAL` definition in catalog.rs")
    match = matches[0]
    body = match.group("body")
    body, c_n = re.subn(r'(\bcommit\s*:\s*")[0-9a-f]{40}(")', rf"\g<1>{commit}\g<2>", body, count=2)
    require(c_n == 1, "Expected a unique `commit` field in catalog::OFFICIAL")
    body, s_n = re.subn(r'(\bsha256\s*:\s*")[0-9a-f]{64}(")', rf"\g<1>{sha256}\g<2>", body, count=2)
    require(s_n == 1, "Expected a unique `sha256` field in catalog::OFFICIAL")
    updated = catalog_rs_text[:match.start()] + match.group(1) + body + match.group(3) + catalog_rs_text[match.end():]
    return updated, updated != catalog_rs_text


def list_checkout_plugins(root=ROOT):
    plugins_dir = Path(root) / "plugins"
    if not plugins_dir.is_dir():
        return []
    found = []
    for entry in sorted(plugins_dir.iterdir()):
        if entry.is_symlink() or not entry.is_dir():
            continue
        manifest = entry / "plugin.json"
        if manifest.is_file() and not manifest.is_symlink():
            found.append(entry.name)
    return found


def validate_plugin_id(plugin_id, root=ROOT):
    require(isinstance(plugin_id, str) and PLUGIN_ID.fullmatch(plugin_id),
            f"Invalid plugin ID {plugin_id!r}")
    available = list_checkout_plugins(root)
    manifest_path = Path(root) / "plugins" / plugin_id / "plugin.json"
    if plugin_id not in available or manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(
            f"Unknown plugin ID {plugin_id!r}. Available plugins: {', '.join(available) or '(none)'}"
        )
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    require(data.get("id") == plugin_id, f"Manifest id mismatch in {manifest_path}")
    return manifest_path


def bump_plugin_manifest_patch(manifest_path):
    """Increment patch version in both top-level `version` and `wasm.manifest.version`."""
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    old = data["version"]
    new = bump_version(old, "patch")
    data["version"] = new
    if isinstance(data.get("wasm"), dict) and isinstance(data["wasm"].get("manifest"), dict):
        data["wasm"]["manifest"]["version"] = new
    manifest_path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return old, new


def repo_status(root=ROOT):
    """Inspect working tree cleanliness without mutating git."""
    status = read("git", "status", "--porcelain", "--untracked-files=normal", root=root)
    dirty_files = [line for line in status.splitlines() if line.strip()]
    head = read("git", "rev-parse", "HEAD", root=root)
    return {"clean": not dirty_files, "dirtyFiles": dirty_files, "head": head}


def validate_source(repo=REPO, root=ROOT):
    root = Path(root).resolve()
    require(Path(read("git", "rev-parse", "--show-toplevel", root=root)).resolve() == root,
            "Run from the PsychoEngine Git checkout")
    remote = read("git", "remote", "get-url", "--push", "--all", "origin", root=root)
    require(remote in {f"https://github.com/{repo}.git", f"https://github.com/{repo}", f"git@github.com:{repo}.git"},
            "The release remote must be " + repo)
    require(not read("git", "status", "--porcelain", "--untracked-files=normal", root=root),
            "Commit the exact release source first")
    revision = read("git", "rev-parse", "HEAD", root=root)
    upstream = read("git", "ls-remote", "--exit-code", "origin", "refs/heads/main", root=root)
    require(upstream.split() == [revision, "refs/heads/main"], "HEAD must match the remote main branch")
    return revision


def origin_tags(dry_run=False, root=ROOT):
    """Query tags from `origin` (falling back to local tags on offline --dry-run)."""
    try:
        raw = read("git", "ls-remote", "--tags", "origin", root=root)
        tags = set()
        for line in raw.splitlines():
            parts = line.split()
            if len(parts) < 2:
                continue
            ref = parts[1]
            if ref.startswith("refs/tags/") and not ref.endswith("^{}"):
                tags.add(ref[len("refs/tags/"):])
        return tags, "origin"
    except (OSError, sp.CalledProcessError) as err:
        if not dry_run:
            raise ValueError(f"Could not query tags from origin: {err}") from None
        raw = read("git", "tag", "-l", root=root)
        tags = {line.strip() for line in raw.splitlines() if line.strip()}
        return tags, "local-fallback"


def resolve_engine_version(args, *, current_workspace=None, tag_source=None, prompt_fn=None, is_tty=None):
    """Resolve target release version from explicit arg, --bump, or interactive prompt."""
    cargo_ver = current_workspace if current_workspace is not None else workspace_version()
    if args.version is not None:
        chosen = validate_version_text(args.version, prerelease=args.prerelease)
        source = "explicit"
        latest_tag = None
        tag_origin = None
    else:
        tags, tag_origin = tag_source() if tag_source is not None else origin_tags(dry_run=args.dry_run)
        latest_tag = latest_stable_tag(tags)
        base = latest_tag or cargo_ver
        base_source = f"tag:v{latest_tag}" if latest_tag else "Cargo.toml"
        if args.bump:
            chosen = bump_version(base, args.bump)
            source = f"bump:{args.bump}:{base_source}"
        else:
            tty = sys.stdin.isatty() if is_tty is None else is_tty
            require(tty, "Specify a version or --bump patch|minor|major (or run in an interactive TTY to choose)")
            patch_v = bump_version(base, "patch")
            minor_v = bump_version(base, "minor")
            major_v = bump_version(base, "major")
            prompt_text = (
                f"Current Cargo.toml version: {cargo_ver}\n"
                f"Latest {tag_origin} tag: {'v' + latest_tag if latest_tag else '(none)'}\n"
                f"  [1] patch   -> {patch_v} (default)\n"
                f"  [2] minor   -> {minor_v}\n"
                f"  [3] major   -> {major_v}\n"
                f"  [c] current -> {cargo_ver}\n"
                f"Choose next version [1/2/3/c or X.Y.Z] (default {patch_v}): "
            )
            answer = (prompt_fn or input)(prompt_text).strip()
            mapping = {
                "": patch_v,
                "1": patch_v,
                "patch": patch_v,
                "2": minor_v,
                "minor": minor_v,
                "3": major_v,
                "major": major_v,
                "c": cargo_ver,
                "current": cargo_ver,
            }
            if answer.lower() in mapping:
                chosen = mapping[answer.lower()]
            else:
                chosen = validate_version_text(answer, prerelease=args.prerelease or ("-" in answer))
            source = f"prompt:{base_source}"

    needs_bump = semver_key(chosen) > semver_key(cargo_ver)
    if not args.dry_run and semver_key(chosen) < semver_key(cargo_ver):
        raise ValueError(f"Target version {chosen} is older than Cargo.toml version {cargo_ver}")
    return {
        "version": chosen,
        "tag": "v" + chosen,
        "cargoVersion": cargo_ver,
        "latestTag": ("v" + latest_tag) if latest_tag else None,
        "tagOrigin": tag_origin,
        "needsBump": needs_bump,
        "source": source,
    }


def bump_workspace_version(new_version, root=ROOT):
    """Update Cargo.toml [workspace.package].version, refresh Cargo.lock offline, commit and push."""
    cargo_toml = Path(root) / "Cargo.toml"
    updated = update_workspace_version_text(cargo_toml.read_text(encoding="utf-8"), new_version)
    cargo_toml.write_text(updated, encoding="utf-8")
    sp.run(["cargo", "metadata", "--format-version", "1", "--offline"],
           cwd=root, stdout=sp.DEVNULL, check=True)
    sp.run(["cargo", "metadata", "--format-version", "1", "--locked", "--offline"],
           cwd=root, stdout=sp.DEVNULL, check=True)
    changed = {line[3:].strip() for line in read("git", "status", "--porcelain", root=root).splitlines() if line.strip()}
    require(changed <= {"Cargo.toml", "Cargo.lock"} and "Cargo.toml" in changed,
            f"Unexpected files changed during version bump: {sorted(changed)}")
    to_add = [f for f in ("Cargo.toml", "Cargo.lock") if f in changed]
    run("git", "add", *to_add, root=root)
    run("git", "commit", "-m", f"Release v{new_version}: bump workspace version", root=root)
    run("git", "-c", "push.followTags=false", "push", "origin", "HEAD:refs/heads/main", root=root)
    return read("git", "rev-parse", "HEAD", root=root)


def signing_key():
    value = os.environ.get("PSYCHOENGINE_SIGNING_KEY", "")
    require(value, "Set PSYCHOENGINE_SIGNING_KEY to the approved external key or use --dry-run")
    raw = Path(value)
    require(raw.is_absolute() and raw.is_file() and not raw.is_symlink(), "Expected an absolute signing key file")
    path = raw.resolve()
    require(ROOT not in path.parents and not stat.S_IMODE(path.stat().st_mode) & 0o077,
            "The private key must live outside the repository and be readable by its owner only")
    require(TRUST.is_file() and not TRUST.is_symlink() and openssl("rsa", "-in", path, "-pubout") == TRUST.read_bytes(),
            "No matching reviewed signing-public.pem")
    return path


def publication_commands(tag, assets, destination, prerelease, repo=REPO):
    create = ["gh", "release", "create", tag, "--repo", repo, "--verify-tag",
              "--title", "PsychoEngine " + tag, "--generate-notes"]
    if prerelease:
        create += ["--prerelease", "--latest=false"]
    return create + [str(p) for p in sorted(assets.iterdir())], [
        "gh", "release", "download", tag, "--repo", repo, "--dir", str(destination)]


def publish(args, revision, assets, expected):
    """The only mutating remote engine release path. Dry runs never enter this function."""
    repo = getattr(args, "repo", REPO)
    require(not args.dry_run and set(args.targets) == set(TRIPLES) and args.version and args.tag,
            "Ineligible for release")
    require(validate_source(repo=repo) == revision, "Source changed during build")
    require(check(assets, TRUST) == expected, "Signed asset set changed")
    tag = args.tag
    ref = "refs/tags/" + tag
    require(not read("git", "ls-remote", "--tags", "origin", ref), "The remote tag already exists")
    run("git", "tag", "-a", tag, revision, "-m", "PsychoEngine " + tag)
    run("git", "-c", "push.followTags=false", "push", "origin", ref + ":" + ref)
    destination = assets.parent / "downloaded"
    destination.mkdir()
    create, download = publication_commands(tag, assets, destination, args.prerelease, repo=repo)
    gh_env = {**os.environ, "GODEBUG": "http2client=0"}
    run(*create, env=gh_env)
    run(*download, env=gh_env)
    require(check(destination, TRUST) == expected, "GitHub release contents differ from the local signed files")
    return read("gh", "release", "view", tag, "--repo", repo, "--json", "url", "--jq", ".url")


def tests(out, build_env=None):
    print("Testing Rust, browser logic, packaging and toolchains", flush=True)
    import release_env
    run(*PY, "scripts/check-privacy.py", "--all")
    env = release_env.tool_environment(build_env if build_env is not None else os.environ)
    run("cargo", "test", "--locked", "--workspace", "--", "--test-threads=2", env=env)
    suite = json.loads((ROOT / "package.json").read_bytes())["scripts"]["test"].split()
    require(suite[:2] == ["node", "--test"], "Review the web test command")
    run(*suite)
    for test in ["cross_build", "release_licenses", "release_driver"]:
        run(*PY, "tests/unit/" + test + ".py")
    write(out / "checked.json", encode({"workspace": True, "web": suite[2:],
                                        "tests": ["cross_build", "release_licenses", "release_driver"]}))


def compile_targets(out, args, host, build_env=None):
    env = dict(build_env if build_env is not None else os.environ)
    run("scripts/build.sh", env=env)
    binaries = {}
    inspections = {}
    native = ROOT / "target/release/engine"
    require(json.loads(read(native, "version"))["version"] == args.version, "Unexpected host version")
    for target in args.targets:
        binary = out / "bin" / target / ("pe.exe" if target == "windows-x64" else "pe")
        binary.parent.mkdir(parents=True)
        if target == host:
            shutil.copy2(native, binary)
        else:
            cmd = [*PY, "scripts/cross_build.py", "--target", target, "--output", binary, "--jobs", str(args.jobs)]
            if args.bootstrap:
                cmd.append("--bootstrap")
            result = json.loads(sp.check_output(cmd, cwd=ROOT, text=True, env=env).strip())
            require(result["sha256"] == sha(binary) and result["triple"] == TRIPLES[target],
                    "Cross-build receipt and native file disagree")
        info = json.loads(read(*PY, "tests/unit/cross_build.py", "--inspect", target, binary))
        info["ran"] = target == host
        if info["ran"]:
            require(json.loads(read(binary, "version"))["version"] == args.version, "Wrong native version")
        inspections[target] = info
        binaries[target] = binary
    write(out / "binaries.json", encode(inspections))
    return native, binaries, inspections


def test_plugins(out, binary, *, preview_only=False):
    env = dict(os.environ, ENGINE_HOME=str(ROOT), ENGINE_BINARY=str(binary))
    for k in ["BASE_INDEX", "CHANGED_FILES", "PLAYER_DIGEST", "ENGINE_DIGEST", "ENGINE_SOCKET"]:
        env.pop(k, None)
    if preview_only:
        reg = out / "registry"
        reg.mkdir()
        run(*PY, "scripts/check-privacy.py", "--plugins")
        host_sha = sha(binary)
        player_sha = sha(ROOT / "target/client/player_bg.wasm")
        cmd = [*PY, "tools/catalog.py", "--require-examples", "--preview", "--targets",
               "--engine", str(binary), "--engine-sha256", host_sha,
               "--player-sha256", player_sha, "--output", str(reg / "staged")]
        report_raw = sp.check_output(cmd, cwd=ROOT, env=env, text=True)
        (reg / "package-report.json").write_text(report_raw, encoding="utf-8")
        run(*PY, "scripts/check-privacy.py", "--artifacts", str(reg / "staged"))
        report = json.loads(report_raw)
        if "capacitor" in report["tested"]:
            c_raw = sp.check_output([*PY, "tools/compile_guest.py", "--engine", str(binary)],
                                    cwd=ROOT, env=env, text=True)
            (reg / "c-guest.json").write_text(c_raw, encoding="utf-8")
    else:
        with (out / "plugin-tests.log").open("w") as stream:
            sp.run(["scripts/verify-plugins.sh", out / "registry"], cwd=ROOT, env=env, stdout=stream, check=True)
        report = json.loads((out / "registry/package-report.json").read_bytes())
    require(report["tested"] and report["uploaded"] is False, "Incomplete independent plugin verification")
    files = sorted((out / "registry/staged/archives").glob("*.zip"))
    ordered = {p.name: privacy.check(p.name, p.read_bytes()) for p in files}
    require(len(ordered) >= len(report["tested"]) and all(ordered.values()),
            "Incomplete plugin archive inspection")
    write(out / "registry/checked-members.json", encode(ordered))
    licenses = out / "registry/host-licenses"
    run(*PY, "scripts/release_licenses.py", licenses, "--check-browser", "--binary", binary.resolve())
    notices = out / "registry/package-notices"
    argv = [*PY, "scripts/plugin_notices.py", "--licenses", licenses,
            "--first-party", ROOT / "LICENSE", "--output", notices]
    if not preview_only:
        argv += ["--registry", out / "registry/staged"]
    run(*argv)
    run(*argv, "--verify")
    receipts = json.loads((notices / "plugin-notices.json").read_bytes())["packages"]
    if preview_only:
        require({row["id"] for row in receipts} == set(report["tested"])
                and all(row["license"] == "MIT" for row in receipts),
                "Incomplete first-party license coverage")
    else:
        require({row["id"] for row in receipts} == set(report["tested"])
                and all(row["license"] == "MIT" and row["embedded"] for row in receipts),
                "Incomplete first-party license coverage")
    return report["tested"]


def install_local(assets, version, out):
    home = out / "verification home"
    home.mkdir()
    env = dict(HOME=str(home), PATH="/usr/bin:/bin:/usr/sbin:/sbin", PSYCHOENGINE_NO_PATH="1",
               PSYCHOENGINE_BROWSER_OFFLINE="1", PSYCHOENGINE_RELEASE_DIR=str(out))
    sp.run(["/bin/sh", assets / "install.sh", version], check=True, cwd=home, env=env)
    exe = home / ".local/share/psychoengine/bin/pe"
    env["PATH"] = str(exe.parent)

    def installed(*args):
        return json.loads(sp.check_output([exe, *args], env=env, cwd=home))

    doctor = installed("doctor")
    require(doctor["ready"] and doctor["inventory"]["verified"] and doctor["version"] == version,
            "Local installation failed")
    require(installed("api")["schema"] == doctor["schema"], "Installed schema mismatch")
    return doctor["inventory"]


def inspect_plugin_release(engine_binary, state_dir, plugin_dir, root=ROOT):
    env = {k: v for k, v in os.environ.items() if k != "ENGINE_SOCKET"}
    env.update(ENGINE_HOME=str(root), ENGINE_STATE=str(state_dir))
    proc = sp.run(
        [str(engine_binary), "plugin", "inspect", "--path", str(plugin_dir)],
        cwd=root,
        env=env,
        text=True,
        capture_output=True,
        timeout=120,
    )
    require(proc.returncode == 0, f"plugin inspect failed for {plugin_dir.name}: {proc.stdout or proc.stderr}")
    return json.loads(proc.stdout)["release"]


def detect_plugin_releases(inspected_releases, index_data, existing_tags):
    """Classify each inspected plugin release against committed index.json and remote tags."""
    existing = {(row["id"], row["version"]): row for row in index_data.get("packages", [])}
    new_in_index = []
    missing_tag = []
    changed_same_version = []
    up_to_date = []
    for pid in sorted(inspected_releases):
        row = inspected_releases[pid]
        key = (row["id"], row["version"])
        tag = row["tag"]
        entry = {"id": row["id"], "version": row["version"], "tag": tag,
                 "archive": row["archive"], "sha256": row["sha256"]}
        if key not in existing:
            new_in_index.append(entry)
        elif row != existing[key]:
            changed_same_version.append({
                **entry,
                "indexedSha256": existing[key]["sha256"],
                "indexedEngine": existing[key].get("engine"),
                "currentEngine": row.get("engine"),
                "suggestedVersion": bump_version(row["version"], "patch"),
            })
        elif tag not in existing_tags:
            missing_tag.append(entry)
        else:
            up_to_date.append(entry)
    return {
        "newInIndex": new_in_index,
        "missingReleaseTag": missing_tag,
        "changedSameVersion": changed_same_version,
        "upToDate": up_to_date,
    }


def make_output_dir(output_arg, prefix):
    if output_arg:
        out = Path(output_arg).absolute()
        out.mkdir(parents=True)
        return out
    folder = ROOT / "releases"
    folder.mkdir(exist_ok=True)
    return Path(tempfile.mkdtemp(dir=folder, prefix=prefix))


def confirm_action(prompt_text, expected_token, *, prompt_fn=None, is_tty=None):
    tty = sys.stdin.isatty() if is_tty is None else is_tty
    require(tty and (prompt_fn or input)(prompt_text) == expected_token,
            "Publication not confirmed. For a rehearsal use --dry-run")


def execute_plugins(args, *, confirmed=False, out_override=None, root=ROOT):
    """Run the verified plugin release pipeline for `plugins` or `plugin --id <id>`."""
    root = Path(root).resolve()
    repo = getattr(args, "repo", REPO)
    validate_repo(repo)
    only_id = getattr(args, "id", None)
    if only_id is not None:
        validate_plugin_id(only_id, root=root)
        target_ids = [only_id]
    else:
        target_ids = list_checkout_plugins(root)
        require(bool(target_ids), "No first-party plugins found under plugins/")

    status = repo_status(root=root)
    revision = None
    if not args.dry_run:
        revision = validate_source(repo=repo, root=root)
    else:
        revision = status["head"]

    binary = Path(args.engine).resolve() if getattr(args, "engine", None) else (root / "target/release/engine")
    player = root / "target/client/player_bg.wasm"
    require(binary.is_file() and os.access(binary, os.X_OK) and player.is_file(),
            "Build the CLI and WebGPU player first with ./scripts/build.sh (or pass --engine)")

    run(*PY, "scripts/check-privacy.py", "--plugins", root=root)

    tags, tag_origin = origin_tags(dry_run=args.dry_run, root=root)
    index_path = root / "index.json"
    current_index_bytes = index_path.read_bytes() if index_path.is_file() else b'{"packages":[],"schema":1}\n'
    current_index = json.loads(current_index_bytes)
    current_index_sha = hashlib.sha256(current_index_bytes).hexdigest()

    inspected = {}
    with tempfile.TemporaryDirectory(prefix="pe-plugin-inspect-") as tmp:
        state = Path(tmp) / "state"
        for pid in target_ids:
            inspected[pid] = inspect_plugin_release(binary, state, root / "plugins" / pid, root=root)

    detected = detect_plugin_releases(inspected, current_index, tags)
    changed_same = detected["changedSameVersion"]
    bump_patch = bool(getattr(args, "bump_patch", False))

    if changed_same and not bump_patch:
        summary = ", ".join(f"{r['id']}@{r['version']} -> {r['suggestedVersion']}" for r in changed_same)
        raise ValueError(
            f"Published plugin contents changed without a version bump: {summary}. "
            "Increment version (and wasm.manifest.version) in plugin.json or pass --bump-patch."
        )

    catalog_rs_path = root / "crates/engine/src/packages/catalog.rs"
    current_pin = read_official_pin(catalog_rs_path.read_text(encoding="utf-8"))

    scope_label = f"plugin-{only_id}" if only_id else "plugins"
    prefix = ("dry-" if args.dry_run else "release-") + scope_label + "-"
    out = out_override if out_override is not None else make_output_dir(getattr(args, "output", None), prefix)
    out.mkdir(parents=True, exist_ok=True)

    # On dry-run with --bump-patch and changed_same, we cannot run catalog.py without modifying plugin.json,
    # so report the exact non-mutating bump plan cleanly.
    if args.dry_run and changed_same and bump_patch:
        planned_bumps = [
            {"id": r["id"], "from": r["version"], "to": r["suggestedVersion"],
             "tag": f"{r['id']}-v{r['suggestedVersion']}"}
            for r in changed_same
        ]
        result = {
            "command": args.command,
            "scope": only_id or "all",
            "dryRun": True,
            "repository": repo,
            "repoClean": status["clean"],
            "dirtyFiles": status["dirtyFiles"],
            "tagOrigin": tag_origin,
            "plannedVersionBumps": planned_bumps,
            "detected": detected,
            "toUpload": [
                *[{**r, "reason": "new_in_index"} for r in detected["newInIndex"]],
                *[{**r, "reason": "missing_release_tag"} for r in detected["missingReleaseTag"]],
                *[{"id": b["id"], "version": b["to"], "tag": b["tag"], "reason": "bump_patch"} for b in planned_bumps],
            ],
            "catalogUpdate": {"indexChanged": True, "currentIndexSha256": current_index_sha},
            "officialPin": {"current": current_pin, "wouldUpdate": True},
            "uploaded": [],
        }
        write(out / "result.json", encode(result))
        print(json.dumps(result, indent=2))
        return result

    to_upload = [
        *[{**r, "reason": "new_in_index"} for r in detected["newInIndex"]],
        *[{**r, "reason": "missing_release_tag"} for r in detected["missingReleaseTag"]],
    ]

    # Confirm BEFORE mutating plugin.json on --bump-patch + real release.
    if not args.dry_run and changed_same and bump_patch and not confirmed:
        token = f"{only_id}:bump" if only_id else f"plugins:{repo}"
        planned_str = ", ".join(f"{r['id']} {r['version']}->{r['suggestedVersion']}" for r in changed_same)
        confirm_action(
            f"Will bump [{planned_str}], update catalog, upload to {repo}, and pin catalog::OFFICIAL.\n"
            f"Type {token} to continue: ",
            token,
        )
        confirmed = True

    bumped_manifests = []
    if not args.dry_run and changed_same and bump_patch:
        for row in changed_same:
            mpath = root / "plugins" / row["id"] / "plugin.json"
            old_v, new_v = bump_plugin_manifest_patch(mpath)
            bumped_manifests.append({"id": row["id"], "from": old_v, "to": new_v, "path": f"plugins/{row['id']}/plugin.json"})
        with tempfile.TemporaryDirectory(prefix="pe-plugin-inspect-bumped-") as tmp:
            state = Path(tmp) / "state"
            for pid in target_ids:
                inspected[pid] = inspect_plugin_release(binary, state, root / "plugins" / pid, root=root)
        detected = detect_plugin_releases(inspected, current_index, tags)
        require(not detected["changedSameVersion"], "Unexpected unchanged version after --bump-patch")
        to_upload = [
            *[{**r, "reason": "new_in_index"} for r in detected["newInIndex"]],
            *[{**r, "reason": "missing_release_tag"} for r in detected["missingReleaseTag"]],
        ]

    # Stage & verify all selected plugins (and impacted dependents + target exports) via tools/catalog.py --preview.
    staged_dir = out / "staged"
    host_sha = sha(binary)
    player_sha = sha(player)
    catalog_cmd = [
        *PY, "tools/catalog.py", "--require-examples", "--preview", "--targets",
        "--engine", str(binary), "--engine-sha256", host_sha,
        "--player-sha256", player_sha, "--output", str(staged_dir),
    ]
    if only_id is not None:
        catalog_cmd += ["--plugin", only_id]
    env = dict(os.environ, ENGINE_HOME=str(root))
    env.pop("ENGINE_SOCKET", None)
    catalog_raw = sp.check_output(catalog_cmd, cwd=root, env=env, text=True)
    catalog_report = json.loads(catalog_raw)
    write(out / "package-report.json", encode(catalog_report))
    run(*PY, "scripts/check-privacy.py", "--artifacts", str(staged_dir), root=root)
    if "capacitor" in catalog_report.get("tested", {}):
        c_raw = sp.check_output([*PY, "tools/compile_guest.py", "--engine", str(binary)], cwd=root, env=env, text=True)
        (out / "c-guest.json").write_text(c_raw, encoding="utf-8")

    next_index_sha = catalog_report["indexSha256"]
    index_changed = bool(catalog_report.get("indexChanged"))
    pin_needs_update = (
        index_changed
        or current_pin["sha256"] != next_index_sha
        or (bool(to_upload) and current_pin["commit"] != revision)
    )

    # Validate offline upload plans with tools/release.py (no --upload yet).
    preview_index = Path(catalog_report["preview"]["index.json"])
    upload_plans = []
    for item in to_upload:
        plan_cmd = [
            *PY, "tools/release.py",
            "--folder", str(staged_dir),
            "--id", item["id"],
            "--version", item["version"],
            "--repository", repo,
            "--commit", revision,
            "--index", str(preview_index),
        ]
        plan_json = json.loads(sp.check_output(plan_cmd, cwd=root, env=env, text=True))
        require(plan_json["uploaded"] is False and plan_json["sha256"] == item["sha256"],
                f"Release plan mismatch for {item['id']}@{item['version']}")
        upload_plans.append({**plan_json, "id": item["id"], "version": item["version"], "reason": item["reason"]})

    # Validate catalog.rs pin update regex in memory before any mutation.
    _, pin_would_change = update_official_pin_text(
        catalog_rs_path.read_text(encoding="utf-8"),
        revision,
        next_index_sha,
    )

    if args.dry_run:
        result = {
            "command": args.command,
            "scope": only_id or "all",
            "dryRun": True,
            "repository": repo,
            "repoClean": status["clean"],
            "dirtyFiles": status["dirtyFiles"],
            "revision": revision,
            "tagOrigin": tag_origin,
            "detected": detected,
            "tested": catalog_report["tested"],
            "staged": catalog_report["staged"],
            "catalogUpdate": {
                "indexChanged": index_changed,
                "currentIndexSha256": current_index_sha,
                "nextIndexSha256": next_index_sha,
                "files": ["index.json", "CATALOG.md"] if index_changed else [],
            },
            "uploadPlans": upload_plans,
            "officialPin": {
                "current": current_pin,
                "nextSha256": next_index_sha,
                "nextCommit": "<new-catalog-commit>" if index_changed else revision,
                "wouldUpdate": pin_needs_update or pin_would_change,
            },
            "uploaded": [],
        }
        write(out / "result.json", encode(result))
        print(json.dumps(result, indent=2))
        return result

    # Real plugin publication path.
    if not index_changed and not to_upload and not pin_needs_update:
        result = {
            "command": args.command,
            "scope": only_id or "all",
            "dryRun": False,
            "repository": repo,
            "revision": revision,
            "upToDate": True,
            "catalogCommit": current_pin["commit"],
            "indexSha256": current_index_sha,
            "uploaded": [],
            "officialPin": current_pin,
        }
        write(out / "result.json", encode(result))
        print(json.dumps(result, indent=2))
        return result

    if not confirmed:
        token = f"{only_id}-v{inspected[only_id]['version']}" if only_id else f"plugins:{repo}"
        upload_summary = ", ".join(p["tag"] for p in upload_plans) or "(none; pin update only)"
        confirm_action(
            f"Plugin release plan for {repo}:\n"
            f"  Catalog updated: {index_changed} (index SHA-256: {next_index_sha})\n"
            f"  Uploads:         {upload_summary}\n"
            f"  Pin update:      catalog::OFFICIAL -> {next_index_sha}\n"
            f"Type {token} to publish: ",
            token,
        )

    # Step 3: Update index.json + CATALOG.md, commit and push.
    if index_changed or bumped_manifests:
        preview_catalog_md = Path(catalog_report["preview"]["CATALOG.md"])
        (root / "index.json").write_bytes(preview_index.read_bytes())
        (root / "CATALOG.md").write_bytes(preview_catalog_md.read_bytes())
        require(sha(root / "index.json") == next_index_sha, "Written index.json digest mismatch")
        files_to_stage = ["index.json", "CATALOG.md", *[b["path"] for b in bumped_manifests]]
        run("git", "add", *files_to_stage, root=root)
        label = f"{only_id}@{inspected[only_id]['version']}" if only_id else f"{len(to_upload)} plugin release(s)"
        run("git", "commit", "-m", f"Update plugin catalog for {label}", root=root)
        run("git", "-c", "push.followTags=false", "push", "origin", "HEAD:refs/heads/main", root=root)

    catalog_commit = read("git", "rev-parse", "HEAD", root=root)
    require(sha(root / "index.json") == next_index_sha, "index.json changed before upload")

    # Step 4: Upload every unpublished plugin archive matching catalog_commit.
    uploaded = []
    for item in to_upload:
        upload_cmd = [
            *PY, "tools/release.py",
            "--folder", str(staged_dir),
            "--id", item["id"],
            "--version", item["version"],
            "--repository", repo,
            "--commit", catalog_commit,
            "--upload",
        ]
        receipt = json.loads(sp.check_output(upload_cmd, cwd=root, env=env, text=True))
        require(receipt["uploaded"] is True and receipt["sha256"] == item["sha256"]
                and receipt["indexSha256"] == next_index_sha,
                f"Upload verification failed for {item['id']}@{item['version']}")
        uploaded.append(receipt)

    # Step 5: Automatically update OFFICIAL.commit and OFFICIAL.sha256 in catalog.rs, test, commit and push.
    import release_env
    updated_rs, rs_changed = update_official_pin_text(
        catalog_rs_path.read_text(encoding="utf-8"),
        catalog_commit,
        next_index_sha,
    )
    pin_commit = catalog_commit
    if rs_changed:
        catalog_rs_path.write_text(updated_rs, encoding="utf-8")
        run("cargo", "test", "--locked", "-p", "engine", "--lib", "packages::tests",
            env=release_env.tool_environment(os.environ), root=root)
        run("git", "add", "crates/engine/src/packages/catalog.rs", root=root)
        run("git", "commit", "-m", f"Pin catalog::OFFICIAL to {catalog_commit[:12]}", root=root)
        run("git", "-c", "push.followTags=false", "push", "origin", "HEAD:refs/heads/main", root=root)
        pin_commit = read("git", "rev-parse", "HEAD", root=root)
    else:
        run("cargo", "test", "--locked", "-p", "engine", "--lib", "packages::tests",
            env=release_env.tool_environment(os.environ), root=root)

    result = {
        "command": args.command,
        "scope": only_id or "all",
        "dryRun": False,
        "repository": repo,
        "catalogCommit": catalog_commit,
        "pinCommit": pin_commit,
        "indexSha256": next_index_sha,
        "tested": catalog_report["tested"],
        "uploaded": uploaded,
        "officialPin": {"commit": catalog_commit, "sha256": next_index_sha, "updated": rs_changed},
    }
    write(out / "result.json", encode(result))
    print(json.dumps(result, indent=2))
    return result


def require_default_target_dir():
    override = os.environ.get("CARGO_TARGET_DIR")
    if override and Path(override).resolve() != (ROOT / "target").resolve():
        require(False, "The build scripts use the checkout's target directory")


def execute_engine(args, *, resolved=None, confirmed=False, out_override=None, preview_plugins=False):
    require(platform.system() == "Darwin" and platform.machine() in HOSTS, "Run on the release Mac")
    require_default_target_dir()
    repo = getattr(args, "repo", REPO)
    validate_repo(repo)
    host = HOSTS[platform.machine()]

    version_info = resolved if resolved is not None else resolve_engine_version(args)
    args.version = version_info["version"]
    args.tag = version_info["tag"]
    if "-" in args.version and not args.prerelease:
        args.prerelease = True

    production = None
    revision = None
    if not args.dry_run:
        production = signing_key()
        revision = validate_source(repo=repo)
        require(not read("git", "ls-remote", "--tags", "origin", "refs/tags/" + args.tag),
                f"The remote tag {args.tag} already exists")
        if not confirmed:
            bump_note = (
                f" (will bump Cargo.toml {version_info['cargoVersion']} -> {args.version}, commit & push first)"
                if version_info["needsBump"] else ""
            )
            confirm_action(
                f"Type {args.tag} to publish this release to {repo}{bump_note}: ",
                args.tag,
            )
        if version_info["needsBump"]:
            revision = bump_workspace_version(args.version)

    out = out_override if out_override is not None else make_output_dir(
        getattr(args, "output", None),
        ("dry-" if args.dry_run else "release-") + args.tag + "-",
    )
    out.mkdir(parents=True, exist_ok=True)
    print("Local output", out, flush=True)
    assets = out / args.tag

    os.environ.update(CARGO_BUILD_JOBS=str(args.jobs), ENGINE_HOME=str(ROOT),
                      ENGINE_STATE=str(out / "test-state"), PYTHONDONTWRITEBYTECODE="1")
    for name in ["ENGINE_SOCKET", "PSYCHOENGINE_VERSION", "PSYCHOENGINE_HOME",
                 "PSYCHOENGINE_SIGNING_KEY", "PSYCHOENGINE_BUILD_VERSION"]:
        os.environ.pop(name, None)

    build_env = dict(os.environ)
    if args.dry_run and args.version != workspace_version():
        build_env["PSYCHOENGINE_BUILD_VERSION"] = args.version

    tests(out, build_env=build_env)
    native, binaries, inspected = compile_targets(out, args, host, build_env=build_env)
    verified = test_plugins(out, native, preview_only=preview_plugins)
    with tempfile.TemporaryDirectory() as tmp:
        key = fixture_key(Path(tmp)) if args.dry_run else production
        receipt = build_assets(ROOT, assets, args.version, native, ROOT / "target/client",
                               binaries, key, fixture=args.dry_run)
        signed = receipt["signed"]
        trusted = assets / "signing-public.pem" if args.dry_run else TRUST
        require(check(assets, trusted) == signed, "Asset verification failed")
    local = install_local(assets, args.version, out) if host in binaries else None
    if not args.prerelease:
        write(out / "latest", (args.tag + "\n").encode())
    result = dict(
        command="engine",
        version=args.version,
        versionResolution=version_info,
        prerelease=args.prerelease,
        dryRun=args.dry_run,
        repository=repo,
        binaries=inspected,
        localInstallation=local,
        plugins=verified,
        checksums=signed["checksums"],
        revision=revision,
        publication=None,
        licenseReview={name: value["notices"]["issues"] for name, value in receipt["packages"].items()},
    )
    if not args.dry_run:
        result["publication"] = publish(args, revision, assets, signed)
    write(out / "result.json", encode(result))
    print(json.dumps(result, indent=2))
    return result


def execute_all(args):
    """Publish plugins + pin catalog::OFFICIAL first, then release engine binaries on that commit."""
    require(platform.system() == "Darwin" and platform.machine() in HOSTS, "Run on the release Mac")
    require_default_target_dir()
    repo = getattr(args, "repo", REPO)
    validate_repo(repo)
    version_info = resolve_engine_version(args)
    args.version = version_info["version"]
    args.tag = version_info["tag"]
    if "-" in args.version and not args.prerelease:
        args.prerelease = True

    if not args.dry_run:
        signing_key()
        validate_source(repo=repo)
        require(not read("git", "ls-remote", "--tags", "origin", "refs/tags/" + args.tag),
                f"The remote tag {args.tag} already exists")
        bump_note = (
            f"bump Cargo.toml {version_info['cargoVersion']} -> {args.version}, "
            if version_info["needsBump"] else ""
        )
        confirm_action(
            f"Combined release plan for {repo}:\n"
            f"  Phase 1 (plugins): validate, publish any unpublished plugins, pin catalog::OFFICIAL\n"
            f"  Phase 2 (engine):  {bump_note}build, sign and publish PsychoEngine {args.tag}\n"
            f"Type {args.tag} to execute both phases: ",
            args.tag,
        )

    out = make_output_dir(
        getattr(args, "output", None),
        ("dry-" if args.dry_run else "release-") + "all-" + args.tag + "-",
    )
    print("Local output", out, flush=True)

    plugins_out = out / "plugins"
    engine_out = out / "engine"

    plugin_args = argparse.Namespace(
        command="plugins",
        dry_run=args.dry_run,
        output=plugins_out,
        repo=repo,
        engine=getattr(args, "engine", None),
        bump_patch=bool(getattr(args, "bump_patch", False)),
    )
    plugin_result = execute_plugins(plugin_args, confirmed=True, out_override=plugins_out)

    # On dry-run, Phase 1 intentionally did not mutate index.json; rehearse Phase 2 with preview plugin verification
    # if Phase 1 reported pending index changes or planned bumps.
    preview_plugins = bool(
        args.dry_run and (
            plugin_result.get("catalogUpdate", {}).get("indexChanged")
            or plugin_result.get("plannedVersionBumps")
        )
    )
    engine_result = execute_engine(
        args,
        resolved=version_info,
        confirmed=True,
        out_override=engine_out,
        preview_plugins=preview_plugins,
    )

    combined = {
        "command": "all",
        "dryRun": args.dry_run,
        "repository": repo,
        "version": args.version,
        "tag": args.tag,
        "versionResolution": version_info,
        "plugins": plugin_result,
        "engine": engine_result,
    }
    write(out / "result.json", encode(combined))
    print(json.dumps(combined, indent=2))
    return combined


def execute(args):
    cmd = getattr(args, "command", "engine")
    if cmd == "engine":
        return execute_engine(args)
    if cmd in ("plugins", "plugin"):
        return execute_plugins(args)
    if cmd == "all":
        return execute_all(args)
    raise ValueError(f"Unknown release subcommand {cmd!r}")


if __name__ == "__main__":
    try:
        execute(options(sys.argv[1:]))
    except (ValueError, OSError, sp.CalledProcessError) as error:
        raise SystemExit(f"Release stopped. {error}") from None
