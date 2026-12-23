"""Unified release driver for PsychoEngine."""
import argparse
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

REPO = "JackShort/PsychoEngine"
REPO_PATTERN = re.compile(r"[a-zA-Z0-9-]{1,39}/[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,99}")
SUBCOMMANDS = ("engine",)
TRUST = ROOT / "scripts/release/signing-public.pem"
PY = [sys.executable, "-B"]
SEMVER = r"(?:0|[1-9][0-9]*)"
IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][a-zA-Z0-9-]*)"
VERSION = re.compile(rf"{SEMVER}\.{SEMVER}\.{SEMVER}(?:-{IDENT}(?:\.{IDENT})*)?")
STABLE_TAG = re.compile(rf"^v({SEMVER})\.({SEMVER})\.({SEMVER})$")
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


def options(argv):
    argv = list(argv)
    if not argv:
        argv = ["engine"]
    elif argv[0] not in SUBCOMMANDS and argv[0] not in ("-h", "--help"):
        argv = ["engine", *argv]

    cli = argparse.ArgumentParser(
        prog="release.sh",
        description="Verified release CLI for PsychoEngine. Omitting the subcommand defaults to `engine`.",
    )
    sub = cli.add_subparsers(dest="command", required=True)

    p_engine = sub.add_parser("engine", help="Verify, build, sign and publish engine binaries")
    _add_engine_flags(p_engine)

    args = cli.parse_args(argv)
    try:
        validate_repo(args.repo)
    except ValueError as err:
        cli.error(str(err))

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


def require_default_target_dir():
    override = os.environ.get("CARGO_TARGET_DIR")
    if override and Path(override).resolve() != (ROOT / "target").resolve():
        require(False, "The build scripts use the checkout's target directory")


def execute_engine(args, *, resolved=None, confirmed=False, out_override=None):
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


def execute(args):
    cmd = getattr(args, "command", "engine")
    if cmd == "engine":
        return execute_engine(args)
    raise ValueError(f"Unknown release subcommand {cmd!r}")


if __name__ == "__main__":
    try:
        execute(options(sys.argv[1:]))
    except (ValueError, OSError, sp.CalledProcessError) as error:
        raise SystemExit(f"Release stopped. {error}") from None
