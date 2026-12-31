#!/usr/bin/env python3
"""Build and package one host-native PsychoEngine release stage (macOS, Linux, or Windows).

Pure-Venom + Dawn native targets (pe CLI, shipping player-desktop, authoring worker, and
host-specific runtime libraries) are built on their own OS/architecture and then assembled
and signed together by `scripts/release/driver.py --prebuilt-target <target>=<stage.zip>`.

Usage:
  python scripts/release/stage_host.py --output releases/psychoengine-0.5.0-windows-x64-stage.zip
  python scripts/release/stage_host.py --verify releases/psychoengine-0.5.0-windows-x64-stage.zip
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
SCRIPTS_DIR = ROOT / "scripts"
RELEASE_DIR = Path(__file__).resolve().parent
for _p in (str(SCRIPTS_DIR), str(RELEASE_DIR)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import player_sources
import release_env
import release_licenses

SCHEMA = "psychoengine.host-stage.v1"
VERSION_FILE = Path("packages/engine/src/lib.blood")
ENGINE_VERSION_RE = re.compile(r'^(pub\s+const\s+ENGINE_VERSION\s*:\s*str\s*=\s*")([^"]+)(")', re.M)
ACCEPTED_TRIPLES = {
    "macos-arm64": ("aarch64-apple-darwin",),
    "linux-x64": ("x86_64-unknown-linux-gnu",),
    "windows-x64": ("x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"),
}
MAC_DYLIB_RE = re.compile(r"lib(?:SDL3|crypto|ssl|brotli(?:dec|enc|common))(?:\.[0-9]+)*\.dylib")
SAFE_REL_RE = re.compile(r"[A-Za-z0-9_.+/@-]+")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha256_file(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def host_target_and_triple():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}.get(sys.platform)
    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(
        platform.machine().lower()
    )
    target = f"{system}-{machine}" if system and machine else None
    triples = {
        "macos-arm64": "aarch64-apple-darwin",
        "linux-x64": "x86_64-unknown-linux-gnu",
        "windows-x64": "x86_64-pc-windows-msvc",
    }
    require(
        target in triples,
        f"Unsupported host platform {sys.platform}/{platform.machine()} "
        "(expected macos-arm64, linux-x64, or windows-x64)",
    )
    return target, triples[target]


def workspace_version(root=ROOT):
    path = Path(root) / VERSION_FILE
    require(path.is_file(), f"Missing {VERSION_FILE}")
    m = ENGINE_VERSION_RE.search(path.read_text(encoding="utf-8"))
    require(m is not None, f"Missing ENGINE_VERSION in {VERSION_FILE}")
    return m.group(2)


def git_read(*args, root=ROOT):
    return subprocess.check_output(["git", *args], cwd=root, text=True).strip()


def resolve_venom_bin(venom):
    if os.name == "nt" and not Path(venom).is_file() and Path(venom + ".exe").is_file():
        return venom + ".exe"
    return venom


def build_host_cli(root, env, *, target):
    """Build native `target/release/engine(.exe)` cleanly without needing POSIX sh on Windows."""
    venom = resolve_venom_bin(env["VENOM_BIN"])
    store = env["BLOOD_STD_STORE"]
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(store).is_dir(), f"Venom std-store not found at BLOOD_STD_STORE={store}")

    exe = ".exe" if target == "windows-x64" else ""
    db_dir = Path(env.get("VENOM_DB") or root / "target/venom-db")
    out_dir = root / "target/release"
    out_dir.mkdir(parents=True, exist_ok=True)
    db_dir.mkdir(parents=True, exist_ok=True)

    out_bin = out_dir / f"engine{exe}"
    tmp_bin = out_dir / f"engine.new{exe}"
    tmp_bin.unlink(missing_ok=True)

    sources = player_sources.digests(root)
    print(f"==> [stage-host] Building Pure-Venom CLI ({out_bin.name}, --release --fp-strict --lto thin)...",
          file=sys.stderr, flush=True)
    subprocess.run(
        [venom, "build", "pe.main", "--release", "--fp-strict", "--lto", "thin",
         "--db", str(db_dir), "-o", str(tmp_bin)],
        cwd=root,
        env=env,
        check=True,
        stdout=sys.stderr,
    )
    player_sources.mark(tmp_bin, sources, root)
    release_env.host(tmp_bin)
    if os.name == "nt":
        import shader_compiler
        shader_compiler.make_way(out_bin)
    os.replace(tmp_bin, out_bin)
    if os.name != "nt":
        out_bin.chmod(0o755)
    return out_bin


def _copy_if_file(src, dst, *, executable=False):
    require(src.is_file() and not src.is_symlink(), f"Missing regular file: {src}")
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)
    if os.name != "nt":
        dst.chmod(0o755 if executable else 0o644)


def _check_rel_path(rel):
    require(
        isinstance(rel, str) and bool(rel) and not rel.startswith("/")
        and SAFE_REL_RE.fullmatch(rel)
        and ".." not in rel.split("/") and "." not in rel.split("/")
        and "//" not in rel,
        f"Unsafe stage path: {rel!r}",
    )
    return rel


def _inspect_binary(target, path, env):
    out = subprocess.check_output(
        [sys.executable, "-B", str(ROOT / "tests/unit/cross_build.py"), "--inspect", target, str(path)],
        cwd=ROOT,
        env=env,
        text=True,
    )
    return json.loads(out)


def _write_stage_zip(stage_dir, zip_path):
    zip_path = Path(zip_path)
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = zip_path.with_name(zip_path.name + ".part")
    tmp_zip.unlink(missing_ok=True)
    with zipfile.ZipFile(tmp_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for path in sorted(stage_dir.rglob("*")):
            if path.is_dir():
                continue
            require(not path.is_symlink(), f"Unexpected symlink in stage: {path}")
            rel = path.relative_to(stage_dir).as_posix()
            info = zipfile.ZipInfo(rel, date_time=(2026, 1, 1, 0, 0, 0))
            mode = 0o755 if (os.name != "nt" and path.stat().st_mode & 0o111) else 0o644
            info.external_attr = (stat.S_IFREG | mode) << 16
            zf.writestr(info, path.read_bytes())
    os.replace(tmp_zip, zip_path)


def stage_current_host(output, *, root=ROOT, skip_tests=False, allow_dirty=False, reuse_built=False):
    root = Path(root).resolve()
    target, triple = host_target_and_triple()
    output = Path(output).absolute()
    require(not output.exists() and not output.is_symlink(), f"Output already exists: {output}")

    status = git_read("status", "--porcelain", "--untracked-files=normal", root=root)
    if not allow_dirty:
        require(not status, "Commit or clean working tree before staging a release host build")
    revision = git_read("rev-parse", "HEAD", root=root)
    version = workspace_version(root)
    ws_sha = release_licenses.inspect_workspace(root)["workspaceSha256"]

    env = release_env.tool_environment(os.environ)
    env["ENGINE_HOME"] = str(root)
    env.pop("ENGINE_SOCKET", None)

    exe = ".exe" if target == "windows-x64" else ""
    cli_src = root / "target/release" / f"engine{exe}"
    native_dir = root / "target/native"
    player_src = native_dir / f"psychoengine-player{exe}"

    if not reuse_built:
        print(f"==> [stage-host] Preparing native libraries and Dawn for {target}...", file=sys.stderr, flush=True)
        subprocess.run([sys.executable, "-B", str(root / "scripts/native_libraries.py")],
                       cwd=root, env=env, check=True, stdout=sys.stderr)
        subprocess.run([sys.executable, "-B", str(root / "scripts/dawn_build.py")],
                       cwd=root, env=env, check=True, stdout=sys.stderr)
        if not skip_tests:
            venom = resolve_venom_bin(env["VENOM_BIN"])
            db_dir = Path(env.get("VENOM_DB") or root / "target/venom-db")
            db_dir.mkdir(parents=True, exist_ok=True)
            print("==> [stage-host] Running venom check --all-errors...", file=sys.stderr, flush=True)
            subprocess.run(
                [venom, "check", "--all-errors", "--db", str(db_dir),
                 "packages/", "plugins/", "ffi/", "targets/"],
                cwd=root, env=env, check=True, stdout=sys.stderr,
            )
        cli_src = build_host_cli(root, env, target=target)
        print(f"==> [stage-host] Building native desktop + authoring players ({target})...",
              file=sys.stderr, flush=True)
        subprocess.run(
            [sys.executable, "-B", str(root / "scripts/native_player.py"),
             "--target", target, "--force", "--self-test"],
            cwd=root, env=env, check=True, stdout=sys.stderr,
        )
        if target == "windows-x64":
            print("==> [stage-host] Enforcing strict cleared DXC shader compiler check...",
                  file=sys.stderr, flush=True)
            subprocess.run(
                [sys.executable, "-B", str(root / "scripts/shader_compiler.py"),
                 "--strict", "--arch", "x64",
                 "--output", str(native_dir),
                 "--notices", str(native_dir / "NATIVE-THIRD-PARTY-NOTICES.txt")],
                cwd=root, env=env, check=True, stdout=sys.stderr,
            )

    require(cli_src.is_file(), f"Missing built CLI binary: {cli_src}")
    require(player_src.is_file(), f"Missing built desktop player binary: {player_src}")

    with tempfile.TemporaryDirectory(prefix=f"pe-stage-{target}-") as td:
        stage = Path(td) / "stage"
        bin_dir = stage / "bin"
        nat_dir = stage / "native"
        bin_dir.mkdir(parents=True)
        nat_dir.mkdir(parents=True)

        cli_dst = bin_dir / f"pe{exe}"
        _copy_if_file(cli_src, cli_dst, executable=True)
        release_env.verify(cli_dst)

        cli_runtime_dlls = {}
        if target == "windows-x64":
            import vc_runtime
            vc_cli = vc_runtime.stage(cli_dst, bin_dir, arch="x64")
            cli_runtime_dlls = vc_cli.get("runtimeDlls") or {}

        ver_out = json.loads(subprocess.check_output([str(cli_dst), "version"], cwd=root, env=env, text=True))
        require(ver_out.get("version") == version, f"CLI reported {ver_out.get('version')!r}, expected {version!r}")
        doc_out = json.loads(subprocess.check_output([str(cli_dst), "doctor"], cwd=root, env=env, text=True))
        require(doc_out.get("ready") is True, f"pe doctor reported ready=false: {doc_out}")

        player_dst = nat_dir / f"psychoengine-player{exe}"
        _copy_if_file(player_src, player_dst, executable=True)
        release_env.verify(player_dst)
        release_env.for_game(player_dst)

        receipt_src = native_dir / "psychoengine-player.json"
        require(receipt_src.is_file() and not receipt_src.is_symlink(), f"Missing {receipt_src}")
        receipt = json.loads(receipt_src.read_bytes())
        require(receipt.get("sha256") == sha256_file(player_dst), "psychoengine-player.json sha256 mismatch")
        require(receipt.get("triple") == triple, f"Receipt triple {receipt.get('triple')!r} != {triple!r}")
        _copy_if_file(receipt_src, nat_dir / "psychoengine-player.json")

        notices_src = native_dir / "NATIVE-THIRD-PARTY-NOTICES.txt"
        require(notices_src.is_file() and not notices_src.is_symlink(), f"Missing {notices_src}")
        require(receipt.get("noticesSha256") == sha256_file(notices_src), "NATIVE-THIRD-PARTY-NOTICES.txt sha256 mismatch")
        _copy_if_file(notices_src, nat_dir / "NATIVE-THIRD-PARTY-NOTICES.txt")

        if target == "macos-arm64":
            for lib_name, expected_sha in sorted((receipt.get("dylibs") or {}).items()):
                require(MAC_DYLIB_RE.fullmatch(lib_name), f"Unreviewed macOS dylib: {lib_name}")
                lib_src = native_dir / lib_name
                require(sha256_file(lib_src) == expected_sha, f"Modified macOS dylib: {lib_name}")
                _copy_if_file(lib_src, nat_dir / lib_name, executable=True)
        elif target == "windows-x64":
            import vc_runtime
            for lib_name, expected_sha in sorted((receipt.get("runtimeDlls") or {}).items()):
                require(lib_name.lower() in vc_runtime.ALLOWED_DLLS, f"Unreviewed VC++ DLL: {lib_name}")
                lib_src = native_dir / lib_name
                require(sha256_file(lib_src) == expected_sha, f"Modified VC++ DLL: {lib_name}")
                _copy_if_file(lib_src, nat_dir / lib_name)
            for optional_dll in ("SDL3.dll", "dxcompiler.dll"):
                dll_src = native_dir / optional_dll
                if dll_src.is_file():
                    _copy_if_file(dll_src, nat_dir / optional_dll)

        # Stage authoring GPU worker (`target/native/authoring/psychoengine-player(.exe)`) when built.
        auth_src = native_dir / "authoring" / f"psychoengine-player{exe}"
        auth_info = None
        if auth_src.is_file() and not auth_src.is_symlink():
            auth_dir = nat_dir / "authoring"
            auth_dir.mkdir(parents=True, exist_ok=True)
            auth_dst = auth_dir / f"psychoengine-player{exe}"
            _copy_if_file(auth_src, auth_dst, executable=True)
            release_env.verify(auth_dst)
            if target == "macos-arm64":
                for p in sorted((native_dir / "authoring").iterdir()):
                    if p.is_file() and not p.is_symlink() and MAC_DYLIB_RE.fullmatch(p.name):
                        _copy_if_file(p, auth_dir / p.name, executable=True)
            elif target == "windows-x64":
                import vc_runtime
                vc_runtime.stage(auth_dst, auth_dir, arch="x64")
                for optional_dll in ("SDL3.dll", "dxcompiler.dll"):
                    dll_src = (native_dir / "authoring" / optional_dll)
                    if not dll_src.is_file():
                        dll_src = native_dir / optional_dll
                    if dll_src.is_file():
                        _copy_if_file(dll_src, auth_dir / optional_dll)
            auth_info = _inspect_binary(target, auth_dst, env)

        cli_info = _inspect_binary(target, cli_dst, env)
        player_info = _inspect_binary(target, player_dst, env)

        files = {}
        for path in sorted(stage.rglob("*")):
            if path.is_dir():
                continue
            rel = _check_rel_path(path.relative_to(stage).as_posix())
            files[rel] = {"bytes": path.stat().st_size, "sha256": sha256_file(path)}

        meta = {
            "schema": SCHEMA,
            "toolchain": "venom",
            "target": target,
            "triple": triple,
            "version": version,
            "revision": revision,
            "dirty": bool(status),
            "workspaceSha256": ws_sha,
            "cliRuntimeDlls": cli_runtime_dlls,
            "cli": cli_info,
            "desktopPlayer": player_info,
            "authoringPlayer": auth_info,
            "files": files,
        }
        (stage / "host-stage.json").write_bytes((json.dumps(meta, indent=2, sort_keys=True) + "\n").encode("utf-8"))

        if output.suffix.lower() == ".zip":
            _write_stage_zip(stage, output)
        else:
            output.parent.mkdir(parents=True, exist_ok=True)
            shutil.copytree(stage, output)

    return meta


def load_and_verify_stage(
    source,
    extract_dir,
    *,
    expected_target=None,
    expected_version=None,
    expected_revision=None,
    expected_workspace_sha=None,
    allow_dirty=False,
):
    """Unpack (if .zip) and verify a host-native stage bundle from another build machine."""
    source = Path(source)
    extract_dir = Path(extract_dir)
    require(not source.is_symlink() and source.exists(), f"Missing host stage: {source}")
    require(not extract_dir.exists(), f"Extract destination already exists: {extract_dir}")
    extract_dir.mkdir(parents=True)

    if source.is_file() and source.suffix.lower() == ".zip":
        with zipfile.ZipFile(source, "r") as zf:
            seen = set()
            for info in zf.infolist():
                if info.is_dir():
                    continue
                require(not stat.S_ISLNK(info.external_attr >> 16), f"Symlink in stage zip: {info.filename}")
                rel = _check_rel_path(info.filename)
                require(rel not in seen, f"Duplicate entry in stage zip: {rel}")
                seen.add(rel)
                dst = extract_dir / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes(zf.read(info))
                mode = (info.external_attr >> 16) & 0o777
                if os.name != "nt" and (mode & 0o111):
                    dst.chmod(0o755)
    elif source.is_dir():
        for p in sorted(source.rglob("*")):
            require(not p.is_symlink(), f"Symlink in stage dir: {p}")
            if p.is_dir():
                continue
            rel = _check_rel_path(p.relative_to(source).as_posix())
            dst = extract_dir / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(p, dst)
    else:
        raise ValueError(f"Expected a stage directory or .zip archive: {source}")

    meta_path = extract_dir / "host-stage.json"
    require(meta_path.is_file() and not meta_path.is_symlink(), "Missing host-stage.json in stage bundle")
    meta = json.loads(meta_path.read_bytes())
    require(meta.get("schema") == SCHEMA and meta.get("toolchain") == "venom", "Unsupported host stage schema")
    target = meta.get("target")
    triple = meta.get("triple")
    require(target in ACCEPTED_TRIPLES and triple in ACCEPTED_TRIPLES[target],
            f"Unsupported target/triple in stage: {target}/{triple}")
    if expected_target is not None:
        require(target == expected_target, f"Stage target {target!r} != expected {expected_target!r}")
    if expected_version is not None:
        require(meta.get("version") == expected_version,
                f"Stage version {meta.get('version')!r} != expected {expected_version!r}")
    if expected_revision is not None:
        require(meta.get("revision") == expected_revision,
                f"Stage revision {meta.get('revision')!r} != expected {expected_revision!r}")
    if expected_workspace_sha is not None:
        require(meta.get("workspaceSha256") == expected_workspace_sha,
                "Stage workspaceSha256 does not match this checkout")
    if not allow_dirty:
        require(not meta.get("dirty"), "Refusing stage built from a dirty working tree")

    declared = meta.get("files")
    require(isinstance(declared, dict) and declared, "Missing files table in host-stage.json")
    actual = {}
    for p in sorted(extract_dir.rglob("*")):
        if p.is_dir():
            continue
        rel = _check_rel_path(p.relative_to(extract_dir).as_posix())
        if rel == "host-stage.json":
            continue
        actual[rel] = {"bytes": p.stat().st_size, "sha256": sha256_file(p)}
    require(actual == declared, "Stage files do not match host-stage.json checksums")

    exe = ".exe" if target == "windows-x64" else ""
    cli_path = extract_dir / "bin" / f"pe{exe}"
    player_path = extract_dir / "native" / f"psychoengine-player{exe}"
    require(cli_path.is_file(), f"Stage missing {cli_path.name}")
    require(player_path.is_file(), f"Stage missing {player_path.name}")
    release_env.verify(cli_path)
    release_env.verify(player_path)
    release_env.for_game(player_path)

    return meta, extract_dir


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path, help="New output folder or .zip path for this host's release stage")
    mode.add_argument("--verify", type=Path, help="Verify an existing host stage folder or .zip archive")
    parser.add_argument("--skip-tests", action="store_true", help="Skip `venom check` before building")
    parser.add_argument("--allow-dirty", action="store_true", help="Allow staging from a modified checkout (rehearsal only)")
    parser.add_argument("--reuse-built", action="store_true", help="Package already-built target/release and target/native binaries")
    args = parser.parse_args(argv)

    if args.verify is not None:
        with tempfile.TemporaryDirectory(prefix="pe-verify-stage-") as td:
            meta, _ = load_and_verify_stage(args.verify, Path(td) / "unpacked", allow_dirty=args.allow_dirty)
        print(json.dumps({"verified": True, **{k: meta[k] for k in ("target", "triple", "version", "revision", "workspaceSha256")}}, indent=2))
        return 0

    meta = stage_current_host(
        args.output,
        skip_tests=args.skip_tests,
        allow_dirty=args.allow_dirty,
        reuse_built=args.reuse_built,
    )
    print(json.dumps({
        "staged": str(args.output.absolute()),
        "target": meta["target"],
        "triple": meta["triple"],
        "version": meta["version"],
        "revision": meta["revision"],
        "workspaceSha256": meta["workspaceSha256"],
        "files": len(meta["files"]),
    }, indent=2))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit("Host stage failed: " + str(error))
