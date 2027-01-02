"""Unified Pure-Venom release driver for PsychoEngine."""
import argparse
from concurrent.futures import ThreadPoolExecutor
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

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from assemble import build_assets
from product import (
    ACCEPTED_TRIPLES,
    MAC_DYLIB_RE,
    ROOT,
    TRIPLES,
    encode,
    require,
    sha,
    venom_pin,
    verify_wasm_zero_imports,
    workspace_digest,
    write,
)
from signing import check, fixture_key, openssl
import stage_host
import trial

REPO = "JackShort/PsychoEngine"
REPO_PATTERN = re.compile(r"[a-zA-Z0-9-]{1,39}/[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,99}")
SUBCOMMANDS = ("engine",)
TRUST = ROOT / "scripts/release/signing-public.pem"
VERSION_FILE = Path("packages/engine/src/lib.blood")
ENGINE_VERSION_RE = re.compile(r'^(pub\s+const\s+ENGINE_VERSION\s*:\s*str\s*=\s*")([^"]+)(")', re.M)
PY = [sys.executable, "-B"]
SEMVER = r"(?:0|[1-9][0-9]*)"
IDENT = r"(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][a-zA-Z0-9-]*)"
VERSION = re.compile(rf"{SEMVER}\.{SEMVER}\.{SEMVER}(?:-{IDENT}(?:\.{IDENT})*)?")
STABLE_TAG = re.compile(rf"^v({SEMVER})\.({SEMVER})\.({SEMVER})$")
# Locked shipping host matrix (macOS Intel x86_64 and Linux musl retired).
HOSTS = {"arm64": "macos-arm64"}
HOST_MATRIX = {
    ("Darwin", "arm64"): "macos-arm64",
    ("Linux", "x86_64"): "linux-x64",
}


def validate_repo(repo):
    require(isinstance(repo, str) and REPO_PATTERN.fullmatch(repo), "Supply --repo as OWNER/REPO")
    return repo


def validate_version_text(text, prerelease=False):
    require(
        isinstance(text, str) and "\n" not in text and "\r" not in text
        and VERSION.fullmatch(text) and len(text) <= 80,
        "Pass a version such as 0.1.0 without a v prefix",
    )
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
    parser.add_argument(
        "version",
        nargs="?",
        default=None,
        help="Optional explicit release version (e.g. 0.3.0); omit to use --bump or interactive prompt",
    )
    parser.add_argument(
        "--bump",
        choices=("patch", "minor", "major"),
        help="Compute next version from origin's latest vX.Y.Z tag (or packages/engine/src/lib.blood before first tag)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Rehearse end-to-end with disposable key, isolated staging and zero git/GitHub writes",
    )
    parser.add_argument(
        "--prerelease",
        action="store_true",
        help="Mark a prerelease and keep latest unchanged",
    )
    parser.add_argument(
        "--target",
        choices=tuple(TRIPLES),
        action="append",
        help="Limit packaging to specified target(s) from the locked matrix (macos-arm64, linux-x64, windows-x64)",
    )
    parser.add_argument(
        "--allow-partial-targets",
        action="store_true",
        help="Explicitly authorize publishing a verified subset of targets (e.g. macos-arm64 + windows-x64)",
    )
    parser.add_argument(
        "--prebuilt-target",
        action="append",
        default=[],
        metavar="TARGET=PATH",
        help="Supply a verified host-native stage folder or .zip built on another platform (e.g. windows-x64=/path/stage.zip)",
    )
    parser.add_argument("--output", type=Path, help="New folder for artifacts and local evidence")
    parser.add_argument("--jobs", type=int, choices=(1, 2), default=2)
    parser.add_argument(
        "--bootstrap",
        action="store_true",
        help="Accepted for CLI compatibility; Venom uses sealed BLOOD_STD_STORE from scripts/venom.pin",
    )
    parser.add_argument(
        "--use-prebuilt",
        action="store_true",
        help="Dry-run only: stage existing target/release/engine, target/native/psychoengine-player & target/client/*",
    )
    parser.add_argument(
        "--confirm-tag",
        default=None,
        metavar="vX.Y.Z",
        help="Non-interactive CI confirmation matching the resolved release tag (e.g. v0.5.1)",
    )
    parser.add_argument("--repo", default=REPO, help=f"GitHub repository OWNER/REPO (default: {REPO})")


def options(argv):
    argv = list(argv)
    if not argv:
        argv = ["engine"]
    elif argv[0] not in SUBCOMMANDS and argv[0] not in ("-h", "--help"):
        argv = ["engine", *argv]

    cli = argparse.ArgumentParser(
        prog="release.sh",
        description="Verified Pure-Venom release CLI for PsychoEngine. Omitting the subcommand defaults to `engine`.",
    )
    sub = cli.add_subparsers(dest="command", required=True)

    p_engine = sub.add_parser("engine", help="Verify, build, sign and publish Pure-Venom engine releases")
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
    if args.target and not args.dry_run and not args.allow_partial_targets:
        cli.error("Single-platform packaging is for --dry-run only (pass --allow-partial-targets for an explicit multi-host subset)")
    if args.use_prebuilt and not args.dry_run:
        cli.error("--use-prebuilt is for --dry-run rehearsals only")
    prebuilt = {}
    for spec in args.prebuilt_target:
        if "=" not in spec:
            cli.error(f"Expected TARGET=PATH for --prebuilt-target, got {spec!r}")
        tgt, raw_path = spec.split("=", 1)
        if tgt not in TRIPLES or not raw_path.strip():
            cli.error(f"Invalid --prebuilt-target {spec!r}")
        if tgt in prebuilt:
            cli.error(f"Duplicate --prebuilt-target for {tgt}")
        prebuilt[tgt] = Path(raw_path).expanduser().absolute()
    args.prebuilt_targets = prebuilt
    args.targets = sorted(set(args.target or TRIPLES))
    for tgt in prebuilt:
        if tgt not in args.targets:
            cli.error(f"--prebuilt-target {tgt} is not included in selected targets {args.targets}")
    args.tag = ("v" + args.version) if args.version is not None else None
    return args


def read(*cmd, root=ROOT, env=None):
    return sp.check_output(cmd, cwd=root, text=True, env=env).strip()


def run(*cmd, env=None, root=ROOT):
    sp.run(cmd, cwd=root, check=True, env=env)


def workspace_version(root=ROOT):
    """Read `ENGINE_VERSION` from Pure-Venom `packages/engine/src/lib.blood`."""
    manifest = Path(root) / VERSION_FILE
    require(manifest.is_file(), f"Missing Venom version file {VERSION_FILE.as_posix()}")
    text = manifest.read_text(encoding="utf-8")
    match = ENGINE_VERSION_RE.search(text)
    require(match is not None, f"Missing ENGINE_VERSION constant in {VERSION_FILE.as_posix()}")
    return match.group(2)


def update_workspace_version_text(lib_blood_text, new_version):
    """Update only `pub const ENGINE_VERSION: str = \"...\"` in `packages/engine/src/lib.blood`."""
    validate_version_text(new_version, prerelease="-" in new_version)
    updated, count = ENGINE_VERSION_RE.subn(rf'\g<1>{new_version}\g<3>', lib_blood_text, count=2)
    require(count == 1, f"Expected exactly one ENGINE_VERSION constant in {VERSION_FILE.as_posix()}")
    return updated


def resolve_host_target():
    sys_name = platform.system()
    machine = platform.machine()
    host = HOST_MATRIX.get((sys_name, machine))
    if sys_name == "Darwin" and machine == "x86_64":
        raise ValueError("Intel macOS (x86_64) is retired; run on Apple Silicon macOS (arm64)")
    require(host is not None, f"Unsupported release host {sys_name}/{machine} (expected macOS arm64 or Linux x86_64)")
    return host


def repo_status(root=ROOT):
    """Inspect working tree cleanliness without mutating git."""
    status = read("git", "status", "--porcelain", "--untracked-files=normal", root=root)
    dirty_files = [line for line in status.splitlines() if line.strip()]
    head = read("git", "rev-parse", "HEAD", root=root)
    return {"clean": not dirty_files, "dirtyFiles": dirty_files, "head": head}


def validate_source(repo=REPO, root=ROOT):
    root = Path(root).resolve()
    require(
        Path(read("git", "rev-parse", "--show-toplevel", root=root)).resolve() == root,
        "Run from the PsychoEngine Git checkout",
    )
    remote = read("git", "remote", "get-url", "--push", "--all", "origin", root=root)
    require(
        remote in {f"https://github.com/{repo}.git", f"https://github.com/{repo}", f"git@github.com:{repo}.git"},
        "The release remote must be " + repo,
    )
    require(
        not read("git", "status", "--porcelain", "--untracked-files=normal", root=root),
        "Commit the exact release source first",
    )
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
    ws_ver = current_workspace if current_workspace is not None else workspace_version()
    if args.version is not None:
        chosen = validate_version_text(args.version, prerelease=args.prerelease)
        source = "explicit"
        latest_tag = None
        tag_origin = None
    else:
        tags, tag_origin = tag_source() if tag_source is not None else origin_tags(dry_run=args.dry_run)
        latest_tag = latest_stable_tag(tags)
        base = latest_tag or ws_ver
        base_source = f"tag:v{latest_tag}" if latest_tag else VERSION_FILE.as_posix()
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
                f"Current {VERSION_FILE.as_posix()} version: {ws_ver}\n"
                f"Latest {tag_origin} tag: {'v' + latest_tag if latest_tag else '(none)'}\n"
                f"  [1] patch   -> {patch_v} (default)\n"
                f"  [2] minor   -> {minor_v}\n"
                f"  [3] major   -> {major_v}\n"
                f"  [c] current -> {ws_ver}\n"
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
                "c": ws_ver,
                "current": ws_ver,
            }
            if answer.lower() in mapping:
                chosen = mapping[answer.lower()]
            else:
                chosen = validate_version_text(answer, prerelease=args.prerelease or ("-" in answer))
            source = f"prompt:{base_source}"

    needs_bump = semver_key(chosen) > semver_key(ws_ver)
    if not args.dry_run and semver_key(chosen) < semver_key(ws_ver):
        raise ValueError(f"Target version {chosen} is older than {VERSION_FILE.as_posix()} version {ws_ver}")
    return {
        "version": chosen,
        "tag": "v" + chosen,
        "workspaceVersion": ws_ver,
        "latestTag": ("v" + latest_tag) if latest_tag else None,
        "tagOrigin": tag_origin,
        "needsBump": needs_bump,
        "source": source,
    }


def bump_workspace_version(new_version, root=ROOT):
    """Update `packages/engine/src/lib.blood` ENGINE_VERSION, check with Venom, commit and push."""
    import release_env
    root = Path(root).resolve()
    version_path = root / VERSION_FILE
    updated = update_workspace_version_text(version_path.read_text(encoding="utf-8"), new_version)
    version_path.write_text(updated, encoding="utf-8")
    env = stage_host.configure_release_cache(release_env.tool_environment(os.environ), root=root)
    venom = env["VENOM_BIN"]
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    test_store_args = release_env.venom_store_args(env, slot="test")
    run(venom, "check", "--all-errors", *test_store_args, "packages/engine", "targets/pe", env=env, root=root)
    changed = {
        line[3:].strip()
        for line in read("git", "status", "--porcelain", root=root).splitlines()
        if line.strip()
    }
    require(
        changed == {VERSION_FILE.as_posix()},
        f"Unexpected files changed during version bump: {sorted(changed)}",
    )
    run("git", "add", VERSION_FILE.as_posix(), root=root)
    run("git", "commit", "-m", f"Release v{new_version}: bump workspace ENGINE_VERSION", root=root)
    run("git", "-c", "push.followTags=false", "push", "origin", "HEAD:refs/heads/main", root=root)
    return read("git", "rev-parse", "HEAD", root=root)


def signing_key():
    value = os.environ.get("PSYCHOENGINE_SIGNING_KEY", "")
    require(value, "Set PSYCHOENGINE_SIGNING_KEY to the approved external key or use --dry-run")
    raw = Path(value)
    require(raw.is_absolute() and raw.is_file() and not raw.is_symlink(), "Expected an absolute signing key file")
    path = raw.resolve()
    require(
        ROOT not in path.parents and not stat.S_IMODE(path.stat().st_mode) & 0o077,
        "The private key must live outside the repository and be readable by its owner only",
    )
    require(
        TRUST.is_file() and not TRUST.is_symlink() and openssl("rsa", "-in", path, "-pubout") == TRUST.read_bytes(),
        "No matching reviewed signing-public.pem",
    )
    return path


def publication_commands(tag, assets, destination, prerelease, repo=REPO):
    create = [
        "gh", "release", "create", tag, "--repo", repo, "--verify-tag",
        "--title", "PsychoEngine " + tag, "--generate-notes",
    ]
    if prerelease:
        create += ["--prerelease", "--latest=false"]
    return create + [str(p) for p in sorted(assets.iterdir())], [
        "gh", "release", "download", tag, "--repo", repo, "--dir", str(destination),
    ]


def _gh_env(base_env=None):
    """Build environment for `gh` CLI calls using default HTTP/2 unless PE_RELEASE_GODEBUG overrides GODEBUG."""
    env = dict(os.environ if base_env is None else base_env)
    override = (env.get("PE_RELEASE_GODEBUG") or "").strip()
    if override:
        env["GODEBUG"] = override
    return env


def _verify_remote_release_digests(release_payload, expected):
    """Return True iff GitHub API assets[].digest matches every locally verified signed asset."""
    if not isinstance(release_payload, dict):
        return False
    remote_assets = release_payload.get("assets")
    if not isinstance(remote_assets, list):
        return False
    expected_digests = {
        **expected["files"],
        "SHA256SUMS": expected["checksums"],
        "SHA256SUMS.sig": expected["signature"],
    }
    remote_digests = {}
    for item in remote_assets:
        if not isinstance(item, dict):
            return False
        name = item.get("name")
        digest = item.get("digest")
        if not isinstance(name, str) or name in remote_digests or not isinstance(digest, str):
            return False
        if not digest.startswith("sha256:"):
            return False
        hex_digest = digest[len("sha256:"):].lower()
        if not re.fullmatch(r"[0-9a-f]{64}", hex_digest):
            return False
        remote_digests[name] = hex_digest
    return remote_digests == expected_digests


def publish(args, revision, assets, expected):
    """The only mutating remote engine release path. Dry runs never enter this function."""
    repo = getattr(args, "repo", REPO)
    partial_ok = bool(getattr(args, "allow_partial_targets", False)) and bool(args.targets) and set(args.targets) <= set(TRIPLES)
    require(
        not args.dry_run and (set(args.targets) == set(TRIPLES) or partial_ok) and args.version and args.tag,
        "Ineligible for release",
    )
    require(validate_source(repo=repo) == revision, "Source changed during build")
    require(check(assets, TRUST) == expected, "Signed asset set changed")
    tag = args.tag
    ref = "refs/tags/" + tag
    require(not read("git", "ls-remote", "--tags", "origin", ref), "The remote tag already exists")
    run("git", "tag", "-a", tag, revision, "-m", "PsychoEngine " + tag)
    run("git", "-c", "push.followTags=false", "push", "origin", ref + ":" + ref)
    destination = assets.parent / "downloaded"
    create, download = publication_commands(tag, assets, destination, args.prerelease, repo=repo)
    gh_env = _gh_env()
    run(*create, env=gh_env)

    release_url = None
    verified_via_api = False
    try:
        api_payload = json.loads(read("gh", "api", f"repos/{repo}/releases/tags/{tag}", env=gh_env))
        if _verify_remote_release_digests(api_payload, expected):
            verified_via_api = True
            html_url = api_payload.get("html_url")
            if isinstance(html_url, str) and html_url.strip():
                release_url = html_url.strip()
    except (OSError, ValueError, sp.CalledProcessError):
        verified_via_api = False

    if not verified_via_api:
        destination.mkdir(parents=True, exist_ok=True)
        run(*download, env=gh_env)
        require(check(destination, TRUST) == expected, "GitHub release contents differ from the local signed files")

    if release_url:
        return release_url
    return read("gh", "release", "view", tag, "--repo", repo, "--json", "url", "--jq", ".url", env=gh_env)


def _prepared_wasm_player_state(root=ROOT):
    """Return verified release Wasm player metadata iff target/client matches current sources."""
    import player_sources
    root = Path(root)
    target = root / "target/client"
    binary = target / "player_bg.wasm"
    adapter = target / "player.js"
    video = target / "video.mjs"
    decoder = target / "transfer.wasm"
    recorder = target / ("psychoengine-recorder.exe" if os.name == "nt" else "psychoengine-recorder")
    if not all(p.is_file() and not p.is_symlink() for p in (binary, adapter, video, decoder, recorder)):
        return None
    built = binary.stat().st_mtime_ns
    others = [root / "scripts" / n for n in ("venom.pin", "wasm.sh", "wasm_stage.py", "transfer.py")]
    others += [root / "web/transfer.mjs", *(root / "tools/transfer").rglob("*.blood"), *(root / "targets/player-recorder").rglob("*.blood")]
    if any(p.is_file() and p.stat().st_mtime_ns > built for p in others):
        return None
    if adapter.read_bytes() != (root / "web/player.mjs").read_bytes():
        return None
    if video.read_bytes() != (root / "web/video.mjs").read_bytes():
        return None
    if player_sources.compare(binary, root=root) != "same":
        return None
    try:
        info = verify_wasm_zero_imports(binary, require_zero_names=True)
    except ValueError:
        return None
    return {
        "sha256": info["sha256"],
        "bytes": info["bytes"],
        "sourceDigest": player_sources.digest(root, player_sources.WEB_PLAYER),
    }


def _can_reuse_prepared_wasm(out, root=ROOT):
    """True iff tests() in this run already built and verified target/client/player_bg.wasm at the exact same digest."""
    checked_path = Path(out) / "checked.json"
    if not checked_path.is_file():
        return False
    try:
        checked = json.loads(checked_path.read_bytes())
    except (OSError, ValueError):
        return False
    recorded = checked.get("wasmPlayer")
    if not isinstance(recorded, dict) or not recorded.get("sha256") or not recorded.get("sourceDigest"):
        return False
    current = _prepared_wasm_player_state(root)
    if current is None:
        return False
    return (
        current["sha256"] == recorded["sha256"]
        and current["sourceDigest"] == recorded["sourceDigest"]
    )


def tests(out, build_env=None):
    print("Testing Pure-Venom workspace, browser logic, packaging and toolchains", flush=True)
    import release_env
    env = stage_host.configure_release_cache(
        release_env.tool_environment(build_env if build_env is not None else os.environ),
        root=ROOT,
    )
    venom = env["VENOM_BIN"]
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(env["BLOOD_STD_STORE"]).is_dir(),
            f"Venom std-store not found at BLOOD_STD_STORE={env['BLOOD_STD_STORE']}")
    test_store_args = release_env.venom_store_args(env, slot="test")

    # Overlap the read-only git privacy scan with Dawn preparation + Venom type-checking.
    with ThreadPoolExecutor(max_workers=2) as pool:
        privacy_future = pool.submit(run, *PY, "scripts/check-privacy.py", "--all")
        privacy_err = None
        try:
            run("sh", "scripts/wgpu.sh", env=env)
            if privacy_future.done():
                privacy_future.result()
            run(venom, "check", "--all-errors", *test_store_args, "packages/", "plugins/", "ffi/", "targets/", env=env)
        finally:
            try:
                privacy_future.result()
            except BaseException as err:
                privacy_err = err
        if privacy_err is not None:
            raise privacy_err

    run(
        venom, "test", "--release", "--read-only-store", *test_store_args,
        "--timeout", "360",
        "--timeout=pe.every recipe gives the document that it always gave=400",
        "packages/", "plugins/", "targets/pe", "targets/player-desktop", "targets/player-web", "targets/kernel-yard",
        "targets/author-worker",
        env=env,
    )
    # `packages/card-turn` (`card_turn.Shared` / `card_turn.Alone`, enforced by Guard 12)
    # already serializes exclusive GPU benchmarks cleanly without forcing LLVM compilation
    # of 35+ packages to 1 core via `BLOOD_JOBS=1`.
    run(
        venom, "test", "--release", "--read-only-store", *test_store_args,
        "--timeout", "360",
        "ffi/",
        env=env,
    )
    wasm_env = stage_host.apply_target_cpu(env, "wasm32")
    run(*PY, "scripts/run-tests.py", "--prepare-player", env=wasm_env)
    wasm_state = _prepared_wasm_player_state(ROOT)
    if wasm_state is None:
        run("sh", "scripts/wasm.sh", "web", env={**wasm_env, "PE_WEB_THREADS": "0"})
        wasm_state = _prepared_wasm_player_state(ROOT)
    suite = json.loads((ROOT / "package.json").read_bytes())["scripts"]["test"].split()
    require(suite[:2] == ["node", "--test"], "Review the web test command")
    run(*suite, env=env)
    unit_tests = ["cross_build", "release_licenses", "release_driver"]
    if (ROOT / "tests/unit/release_venom.py").is_file():
        unit_tests.append("release_venom")
    with ThreadPoolExecutor(max_workers=min(len(unit_tests), os.cpu_count() or 4)) as pool:
        futures = {
            test: pool.submit(run, *PY, "tests/unit/" + test + ".py", env=env)
            for test in unit_tests
        }
        first_err = None
        for test in unit_tests:
            try:
                futures[test].result()
            except BaseException as err:
                if first_err is None:
                    first_err = err
        if first_err is not None:
            raise first_err
    write(out / "checked.json", encode({
        "toolchain": "venom",
        "workspace": True,
        "web": suite[2:],
        "tests": unit_tests,
        "wasmPlayer": wasm_state,
    }))


def compile_targets(out, args, host, build_env=None):
    import release_env
    env = stage_host.configure_release_cache(
        release_env.tool_environment(build_env if build_env is not None else os.environ),
        root=ROOT,
    )
    host_env = stage_host.apply_target_cpu(env, host)
    wasm_env = stage_host.apply_target_cpu(env, "wasm32")

    use_prebuilt = bool(getattr(args, "use_prebuilt", False) and args.dry_run)
    prebuilt_targets = getattr(args, "prebuilt_targets", {}) or {}
    build_root = ROOT
    if use_prebuilt:
        native = ROOT / "target/release/engine"
        player_dir = ROOT / "target/client"
        native_desktop = ROOT / "target/native" / ("psychoengine-player.exe" if host == "windows-x64" else "psychoengine-player")
        require(native.is_file(), f"Missing prebuilt CLI at {native}; run ./scripts/build.sh first")
        require((player_dir / "player_bg.wasm").is_file() and (player_dir / "player.js").is_file(),
                f"Missing prebuilt Wasm player under {player_dir}; run ./scripts/wasm.sh web first")
        verify_wasm_zero_imports(player_dir / "player_bg.wasm", require_zero_names=False)
    elif args.dry_run and args.version != workspace_version():
        # Stamp the dry-run version in an isolated workspace copy without mutating ROOT.
        # Each target uses its own `--slot` inside shared `BLOOD_CACHE_DIR` (Venom keys
        # slots per checkout root automatically while sharing warm `v1/objs`).
        build_root = trial.prepare(out / "staged-source", version=args.version, root=ROOT)
        staged_host_env = dict(
            host_env,
            ENGINE_HOME=str(build_root),
            PE_BUILD_LTO="thin",
            PE_FORCE_CLI="1",
            PE_FORCE_WASM="1",
            PE_FORCE_NATIVE="1",
        )
        staged_host_env.pop("VENOM_DB", None)
        staged_host_env.pop("PE_WASM_DB", None)
        staged_native_env = dict(
            staged_host_env,
            PE_BUILD_LTO=host_env.get("PE_NATIVE_LTO", "off"),
            PE_NATIVE_SYMBOLS=host_env.get("PE_NATIVE_SYMBOLS", "1"),
        )
        staged_wasm_env = stage_host.apply_target_cpu(staged_host_env, "wasm32")
        native = build_root / "target/release/engine"
        native.parent.mkdir(parents=True, exist_ok=True)
        run("sh", str(build_root / "scripts/build.sh"), "--no-wasm", env=staged_host_env, root=build_root)
        run("sh", str(build_root / "scripts/wasm.sh"), "web", env={**staged_wasm_env, "PE_WEB_THREADS": "0"}, root=build_root)
        player_dir = build_root / "target/client"
        native_desktop = None
        if host in args.targets and host not in prebuilt_targets:
            run("sh", str(ROOT / "scripts/wgpu.sh"), env=host_env, root=ROOT)
            run("sh", str(build_root / "scripts/native.sh"), env=staged_native_env, root=build_root)
            native_desktop = build_root / "target/native/psychoengine-player"
    else:
        reuse_wasm = _can_reuse_prepared_wasm(out, ROOT)
        rel_host_env = dict(
            host_env,
            PE_BUILD_LTO="thin",
            PE_FORCE_CLI="1",
            PE_FORCE_WASM="0" if reuse_wasm else "1",
            PE_FORCE_NATIVE="1",
        )
        rel_native_env = dict(
            rel_host_env,
            PE_BUILD_LTO=host_env.get("PE_NATIVE_LTO", "off"),
            PE_NATIVE_SYMBOLS=host_env.get("PE_NATIVE_SYMBOLS", "1"),
        )
        run("sh", "scripts/build.sh", "--no-wasm", env=rel_host_env)
        if reuse_wasm:
            print("Reusing verified target/client/player_bg.wasm built during release tests", flush=True)
        else:
            rel_wasm_env = dict(wasm_env, PE_WEB_THREADS="0")
            run("sh", "scripts/wasm.sh", "web", env=rel_wasm_env)
        native = ROOT / "target/release/engine"
        player_dir = ROOT / "target/client"
        native_desktop = None
        if host in args.targets and host not in prebuilt_targets:
            run("sh", "scripts/wgpu.sh", env=host_env)
            run("sh", "scripts/native.sh", env=rel_native_env)
            native_desktop = ROOT / "target/native" / ("psychoengine-player.exe" if host == "windows-x64" else "psychoengine-player")

    require(json.loads(read(native, "version", env=host_env))["version"] == args.version, "Unexpected host version")
    binaries = {}
    desktop_players = {}
    inspections = {}
    triples = {}
    expected_revision = None if args.dry_run else read("git", "rev-parse", "HEAD")
    expected_ws_sha = workspace_digest(ROOT)
    for target in args.targets:
        binary = out / "bin" / target / ("pe.exe" if target == "windows-x64" else "pe")
        binary.parent.mkdir(parents=True)
        if target in prebuilt_targets:
            stage_meta, stage_dir = stage_host.load_and_verify_stage(
                prebuilt_targets[target],
                out / "prebuilt-stage" / target,
                expected_target=target,
                expected_version=args.version,
                expected_revision=expected_revision,
                expected_workspace_sha=expected_ws_sha,
                allow_dirty=args.dry_run,
            )
            triples[target] = stage_meta["triple"]
            src_bin_dir = stage_dir / "bin"
            for entry in sorted(src_bin_dir.iterdir()):
                if entry.is_file() and not entry.is_symlink():
                    shutil.copy2(entry, binary.parent / entry.name)
            info = json.loads(read(*PY, "tests/unit/cross_build.py", "--inspect", target, str(binary)))
            info["ran"] = False
            info["prebuiltStage"] = str(prebuilt_targets[target])
            info["triple"] = stage_meta["triple"]
            player_bin = out / "player" / target / ("psychoengine-player.exe" if target == "windows-x64" else "psychoengine-player")
            shutil.copytree(stage_dir / "native", player_bin.parent)
            desktop_players[target] = player_bin
            info["desktopPlayer"] = json.loads(
                read(*PY, "tests/unit/cross_build.py", "--inspect", target, str(player_bin))
            )
            inspections[target] = info
            binaries[target] = binary
            continue
        target_env = stage_host.apply_target_cpu(env, target)
        if target == host:
            shutil.copy2(native, binary)
        else:
            cmd = [
                *PY, "scripts/cross_build.py", "--package", "engine",
                "--target", target, "--output", str(binary), "--jobs", str(args.jobs),
            ]
            if args.bootstrap:
                cmd.append("--bootstrap")
            result = json.loads(sp.check_output(cmd, cwd=build_root, text=True, env=target_env).strip())
            require(
                result["sha256"] == sha(binary) and result["triple"] in ACCEPTED_TRIPLES[target],
                "Cross-build receipt and native file disagree",
            )
            triples[target] = result["triple"]
        info = json.loads(read(*PY, "tests/unit/cross_build.py", "--inspect", target, str(binary)))
        info["ran"] = target == host
        if info["ran"]:
            require(json.loads(read(binary, "version", env=host_env))["version"] == args.version, "Wrong native version")

        # Stage matching target desktop player (`psychoengine-player`) when available / built.
        player_bin = out / "player" / target / ("psychoengine-player.exe" if target == "windows-x64" else "psychoengine-player")
        if target == host and native_desktop is not None and native_desktop.is_file():
            player_bin.parent.mkdir(parents=True)
            shutil.copy2(native_desktop, player_bin)
            receipt_src = native_desktop.parent / "psychoengine-player.json"
            if receipt_src.is_file() and not receipt_src.is_symlink():
                shutil.copy2(receipt_src, player_bin.parent / receipt_src.name)
                receipt_data = json.loads(receipt_src.read_bytes())
                for lib_name in (receipt_data.get("dylibs") or {}):
                    lib_src = native_desktop.parent / lib_name
                    if lib_src.is_file() and not lib_src.is_symlink():
                        shutil.copy2(lib_src, player_bin.parent / lib_name)
            auth_src_dir = native_desktop.parent / "authoring"
            auth_src_bin = auth_src_dir / player_bin.name
            if auth_src_bin.is_file() and not auth_src_bin.is_symlink():
                auth_dst_dir = player_bin.parent / "authoring"
                auth_dst_dir.mkdir(parents=True, exist_ok=True)
                shutil.copy2(auth_src_bin, auth_dst_dir / auth_src_bin.name)
                for p in sorted(auth_src_dir.iterdir()):
                    if p.is_file() and not p.is_symlink() and MAC_DYLIB_RE.fullmatch(p.name):
                        shutil.copy2(p, auth_dst_dir / p.name)
            desktop_players[target] = player_bin
            info["desktopPlayer"] = json.loads(
                read(*PY, "tests/unit/cross_build.py", "--inspect", target, str(player_bin))
            )
        elif target != host and not use_prebuilt:
            player_bin.parent.mkdir(parents=True)
            pcmd = [
                *PY, "scripts/cross_build.py", "--package", "desktop",
                "--target", target, "--output", str(player_bin), "--jobs", str(args.jobs),
            ]
            presult = json.loads(sp.check_output(pcmd, cwd=build_root, text=True, env=target_env).strip())
            require(
                presult["sha256"] == sha(player_bin) and presult["triple"] in ACCEPTED_TRIPLES[target],
                "Desktop player cross-build receipt and file disagree",
            )
            desktop_players[target] = player_bin
            info["desktopPlayer"] = json.loads(
                read(*PY, "tests/unit/cross_build.py", "--inspect", target, str(player_bin))
            )
        inspections[target] = info
        binaries[target] = binary
    write(out / "binaries.json", encode(inspections))
    return native, binaries, inspections, desktop_players, player_dir, triples


def install_local(assets, version, out):
    home = out / "verification home"
    home.mkdir()
    env = dict(
        HOME=str(home),
        PATH="/usr/bin:/bin:/usr/sbin:/sbin",
        PSYCHOENGINE_NO_PATH="1",
        PSYCHOENGINE_BROWSER_OFFLINE="1",
        PSYCHOENGINE_RELEASE_DIR=str(out),
    )
    sp.run(["/bin/sh", assets / "install.sh", version], check=True, cwd=home, env=env)
    prefix = home / ".local/share/psychoengine"
    exe = prefix / "bin/pe"
    version_home = prefix / "versions" / version
    env["PATH"] = str(exe.parent)

    def installed(*args, extra_env=None):
        call_env = dict(env, **(extra_env or {}))
        return json.loads(sp.check_output([exe, *args], env=call_env, cwd=home))

    ver_info = installed("version")
    require(ver_info["version"] == version, f"Installed pe version mismatch: {ver_info}")
    doctor = installed("doctor")
    if doctor.get("mode") != "distribution":
        # Pre-dispatcher CLI fallback: explicitly point ENGINE_HOME at the installed release dir
        # so the native CLI still verifies every file in distribution.json.
        doctor = installed("doctor", extra_env={"ENGINE_HOME": str(version_home)})
    inv = doctor.get("inventory") or {}
    require(
        doctor.get("mode") == "distribution"
        and inv.get("verified") is True
        and doctor.get("version") == version,
        "Local installation inventory verification failed",
    )
    require(installed("api")["schema"] == doctor["schema"], "Installed schema mismatch")
    return inv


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
    require(
        tty and (prompt_fn or input)(prompt_text) == expected_token,
        "Publication not confirmed. For a rehearsal use --dry-run",
    )


def require_default_target_dir():
    override = os.environ.get("PE_TARGET_DIR")
    if override and Path(override).resolve() != (ROOT / "target").resolve():
        require(False, "The build scripts use the checkout's target directory")


def execute_engine(args, *, resolved=None, confirmed=False, out_override=None):
    host = resolve_host_target()
    require_default_target_dir()
    repo = getattr(args, "repo", REPO)
    validate_repo(repo)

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
        require(
            not read("git", "ls-remote", "--tags", "origin", "refs/tags/" + args.tag),
            f"The remote tag {args.tag} already exists",
        )
        confirm_tag = getattr(args, "confirm_tag", None)
        if confirm_tag is not None:
            require(
                confirm_tag == args.tag,
                f"--confirm-tag {confirm_tag!r} does not match target release tag {args.tag!r}",
            )
            confirmed = True
        if not confirmed:
            bump_note = (
                f" (will bump {VERSION_FILE.as_posix()} {version_info['workspaceVersion']} -> {args.version}, commit & push first)"
                if version_info["needsBump"] else ""
            )
            confirm_action(
                f"Type {args.tag} to publish this release to {repo}{bump_note}: ",
                args.tag,
            )
        if version_info["needsBump"]:
            require(
                not getattr(args, "prebuilt_targets", None),
                "Bump and push ENGINE_VERSION before building --prebuilt-target host stages",
            )
            revision = bump_workspace_version(args.version)

    out = out_override if out_override is not None else make_output_dir(
        getattr(args, "output", None),
        ("dry-" if args.dry_run else "release-") + args.tag + "-",
    )
    out.mkdir(parents=True, exist_ok=True)
    print("Local output", out, flush=True)
    assets = out / args.tag

    os.environ.update(
        ENGINE_HOME=str(ROOT),
        ENGINE_STATE=str(out / "test-state"),
        PYTHONDONTWRITEBYTECODE="1",
    )
    for name in [
        "ENGINE_SOCKET",
        "PSYCHOENGINE_VERSION",
        "PSYCHOENGINE_HOME",
        "PSYCHOENGINE_SIGNING_KEY",
        "PSYCHOENGINE_BUILD_VERSION",
    ]:
        os.environ.pop(name, None)

    build_env = dict(os.environ)
    if args.dry_run and args.version != workspace_version():
        build_env["PSYCHOENGINE_BUILD_VERSION"] = args.version

    if not getattr(args, "use_prebuilt", False):
        tests(out, build_env=build_env)
    compiled = compile_targets(out, args, host, build_env=build_env)
    triples = None
    if len(compiled) == 6:
        native, binaries, inspected, desktop_players, player_dir, triples = compiled
    elif len(compiled) == 5:
        native, binaries, inspected, desktop_players, player_dir = compiled
    else:
        native, binaries, inspected = compiled
        desktop_players = None
        player_dir = ROOT / "target/client"

    with tempfile.TemporaryDirectory() as tmp:
        key = fixture_key(Path(tmp)) if args.dry_run else production
        build_kwargs = dict(fixture=args.dry_run, include_runtime=True)
        if desktop_players:
            build_kwargs["desktop_players"] = desktop_players
        if triples:
            build_kwargs["triples"] = triples
        receipt = build_assets(
            ROOT, assets, args.version, native, player_dir,
            binaries, key, **build_kwargs,
        )
        signed = receipt["signed"]
        trusted = assets / "signing-public.pem" if args.dry_run else TRUST
        require(check(assets, trusted) == signed, "Asset verification failed")
    local = install_local(assets, args.version, out) if host in binaries else None
    if not args.prerelease:
        write(out / "latest", (args.tag + "\n").encode())
    result = dict(
        command="engine",
        toolchain="venom",
        venomPin=venom_pin(ROOT),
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
