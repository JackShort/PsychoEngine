#!/usr/bin/env python3
"""Build the Venom desktop player (`targets/player-desktop`) that export.native packs beside a game.

Locked platform matrix (macOS Intel and Linux musl retired):
  - macos-arm64  (aarch64-apple-darwin)
  - linux-x64    (x86_64-unknown-linux-gnu)
  - linux-arm64  (aarch64-unknown-linux-gnu)
  - windows-x64  (x86_64-pc-windows-gnu)
  - wasm32       (wasm32-unknown-unknown, via scripts/wasm.sh)

Without --target the player is built for this host in `target/native/psychoengine-player`.
Cross-targets are written under `target/native/<target>/`. Each desktop player carries its
notices and a JSON receipt (`psychoengine-player.json`). Stdout is one JSON record.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
import crash_symbols
import release_env
import link_game
import player_sources
import shader_compiler

ROOT = Path(__file__).resolve().parents[1]
NAME = "psychoengine-player"
RECEIPT = NAME + ".json"
NOTICES = "NATIVE-THIRD-PARTY-NOTICES.txt"
ENTRY = "pe_player_desktop.main"
AUTHORING_ENTRY = "pe_player_authoring.main"
# Hot runtime/render/sim packages kept at -O3 during fast local tiered builds (`--opt 1 --lto off`).
LOCAL_HOT_PKGS = "world=3,art=3,render=3,pe-math=3,pe-sdf=3,pe-ocean=3,pe-ocean-render=3,sound=3,pe-audio=3,pe-codec=3,pe-gpu-abi=3"

# Locked shipping platform matrix (Intel Mac & Linux musl dropped).
# Native Windows builds use `x86_64-pc-windows-msvc` (see `target_triple()`);
# macOS/Linux cross-builds to Windows use `x86_64-pc-windows-gnu`.
TARGETS = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-gnu",
    "wasm32": "wasm32-unknown-unknown",
}


def target_triple(target, here=None):
    here = host() if here is None else here
    if target == "windows-x64" and here == "windows-x64":
        return "x86_64-pc-windows-msvc"
    return TARGETS[target]


def sources(root=ROOT, package=player_sources.PLAYER):
    """What the copy of the workspace holds that a linked game is built in: the player (or
    authoring worker), every plugin and native library that the game may name, and all that
    these link by their own manifests."""
    folders = player_sources.linked(root, package, ("pkg", "plugins", "ffi"))
    # A package inside the folder of another comes with that one.
    tops = [folder for folder in folders if not any(other in folder.parents for other in folders)]
    return ["workspace.blood", *(folder.relative_to(root).as_posix() for folder in tops)]


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def host():
    system = {"darwin": "macos", "win32": "windows", "linux": "linux"}.get(sys.platform)
    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "amd64": "x64"}.get(
        platform.machine().lower()
    )
    key = f"{system}-{machine}" if system and machine else None
    require(
        key in TARGETS and key != "wasm32",
        f"Unsupported desktop player host: {sys.platform} on {platform.machine()} "
        "(supported hosts: macos-arm64, linux-x64, linux-arm64, windows-x64)",
    )
    return key


def folder(target):
    return ROOT / "target/native" / ("" if target == host() else target)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def source_digest(root=ROOT):
    """The digest the player is marked with, together with the game that is linked into it."""
    sources = player_sources.digest(root)
    link = link_game.configured()
    return sha(f"linked:{link.player_key}\n{sources}\n".encode()) if link else sources


def version(root=ROOT):
    stamped = os.environ.get("PSYCHOENGINE_BUILD_VERSION", "").strip()
    if stamped:
        return stamped
    lib_blood = root / "packages/engine/src/lib.blood"
    if lib_blood.is_file():
        text = lib_blood.read_text(encoding="utf-8")
        if m := re.search(r'^pub\s+const\s+ENGINE_VERSION\s*:\s*str\s*=\s*"([^"]+)"', text, re.M):
            return m[1]
    return "0.2.0-venom"


def receipt(target, triple, player, notices, source):
    return {
        "schema": 1,
        "toolchain": "venom",
        "target": target,
        "triple": triple,
        "version": version(),
        "bytes": len(player),
        "sha256": sha(player),
        "noticesSha256": sha(notices),
        "sourceSha256": source,
    }


def write_notices(triple, out_path):
    """Generate third-party notices via scripts/native_notices.py (with offline fallback)."""
    notices_script = ROOT / "scripts/native_notices.py"
    if notices_script.is_file():
        proc = subprocess.run(
            [sys.executable, "-B", str(notices_script), "--target", triple, "--output", str(out_path)],
            cwd=ROOT,
            stdout=sys.stderr,
            stderr=subprocess.PIPE,
            text=True,
        )
        if proc.returncode == 0 and out_path.is_file():
            return
        if proc.stderr:
            print(f"note: native_notices.py fallback ({proc.stderr.strip()})", file=sys.stderr)

    parts = [
        f"PsychoEngine Venom desktop player for {triple}",
        "=" * (37 + len(triple)),
        "",
        "Pure-Venom desktop player (targets/player-desktop) with isolated C-FFI shims",
        "(SDL3, wgpu, codecs, OpenSSL/net-tls, POSIX/Win32 crash handler).",
        "",
    ]
    for candidate in (ROOT / "LICENSE", ROOT / "THIRD-PARTY-NOTICES.txt"):
        if candidate.is_file():
            parts.append(candidate.read_text(encoding="utf-8", errors="replace").rstrip())
            parts.append("")
    out_path.write_text("\n".join(parts) + "\n", encoding="utf-8")


def resolve_venom_bin(venom):
    if os.name == "nt" and not Path(venom).is_file() and Path(venom + ".exe").is_file():
        return venom + ".exe"
    return venom


def posix_sh():
    found = shutil.which("sh")
    if found:
        return found
    if os.name == "nt":
        for candidate in (
            r"C:\Program Files\Git\bin\sh.exe",
            r"C:\Program Files\Git\usr\bin\sh.exe",
        ):
            if Path(candidate).is_file():
                return candidate
    return "sh"


def _effective_lto(lto=None, *, dev=False):
    if dev:
        return "off"
    raw = (lto if lto is not None else os.environ.get("PE_BUILD_LTO", "")).strip() or "off"
    require(raw in ("off", "thin", "full"), f"Invalid LTO mode: {raw} (expected off, thin, or full)")
    return raw


def _effective_opt(*, dev=False, lto="off", env=None, link=None, release=False):
    """Select optimization flags and a stable profile key for receipts.

    - `--dev`: true `EmitPurpose.Dev` (`--dev`, -O0).
    - `--release`, `PE_RELEASE_BUILD=1`, `PE_NATIVE_OPT=3`, `PE_BUILD_OPT=3`, or non-off LTO (`thin`/`full`): full `--release` (-O3).
    - Explicit `PE_NATIVE_OPT` or `PE_BUILD_OPT`: `--opt <level>`.
    - Default local (`--lto off`): tiered `--opt 1 --pkg-opt <LOCAL_HOT_PKGS>` matching `scripts/build.sh`
      (appending `,{link.package}=3` when a linked game is present so hot game code compiles at `-O3`
      while all engine packages hit the stock `native.sh` cache).
    """
    if dev:
        return ["--dev"], "dev"
    e = os.environ if env is None else env
    explicit_opt = e.get("PE_NATIVE_OPT", "").strip() or e.get("PE_BUILD_OPT", "").strip()
    if release or e.get("PE_RELEASE_BUILD") == "1" or explicit_opt == "3" or lto != "off":
        return ["--release"], "release:O3"
    if explicit_opt:
        require(
            explicit_opt in ("0", "1", "2", "3", "s", "z"),
            f"Invalid opt level: {explicit_opt} (expected 0, 1, 2, 3, s, or z)",
        )
        return ["--opt", explicit_opt], f"opt={explicit_opt}"
    pkg_opt = LOCAL_HOT_PKGS
    pkg_name = getattr(link, "package", None) if link is not None else None
    if isinstance(pkg_name, str) and pkg_name:
        existing_pkgs = {item.split("=", 1)[0] for item in pkg_opt.split(",") if item}
        if pkg_name not in existing_pkgs:
            pkg_opt = f"{pkg_opt},{pkg_name}=3"
    return ["--opt", "1", "--pkg-opt", pkg_opt], "local:opt=1:hot"


def _want_symbols(is_authoring, *, symbols=None):
    if sys.platform != "darwin":
        return False
    if symbols is not None and not is_authoring:
        return bool(symbols)
    if is_authoring:
        return os.environ.get("PE_AUTHORING_SYMBOLS", "0") == "1"
    return os.environ.get("PE_NATIVE_SYMBOLS", "0") == "1"


def native(binary, jobs=None, entry=ENTRY, *, dev=False, lto=None, symbols=None, release=False):
    env = release_env.tool_environment(os.environ)
    venom = resolve_venom_bin(env["VENOM_BIN"])
    env["VENOM_BIN"] = venom
    require(Path(venom).is_file(), f"Venom compiler not found at VENOM_BIN={venom}")
    require(Path(env["BLOOD_STD_STORE"]).is_dir(), f"Venom std-store not found at BLOOD_STD_STORE={env['BLOOD_STD_STORE']}")

    # A Venom database records its source checkout. Reusing a stock
    # database can build that checkout instead of the staged game, even
    # when the compiler's working directory points at the linked sources.
    link = link_game.configured()
    mac = sys.platform == "darwin"
    is_authoring = entry == AUTHORING_ENTRY
    want_symbols = _want_symbols(is_authoring, symbols=symbols)
    eff_lto = _effective_lto(lto, dev=dev)

    # Preserve a persistent un-mutated `.raw` `-o` path for stock builds so Venom's
    # `build_product_hit` fires in ~0.15 s on 0-edit rebuilds instead of missing on output.
    if link:
        built = binary.with_name(binary.stem + ".unstripped" + binary.suffix)
        built.unlink(missing_ok=True)
    else:
        built = binary.with_name(binary.stem + ".raw" + binary.suffix)
    dsym = built.with_name(built.name + ".dSYM")
    if dsym.exists():
        shutil.rmtree(dsym, ignore_errors=True)

    opt_flags, _ = _effective_opt(dev=dev, lto=eff_lto, link=link, release=release)
    cmd = [
        venom,
        "build",
        entry,
        *opt_flags,
        "--fp-strict",
        "--lto",
        eff_lto,
        "-o",
        str(built),
    ]
    if want_symbols:
        # The compiler drops the names of functions unless asked. crash_symbols.py and samples of
        # a running player read them from the copy kept below, and the player itself is stripped.
        cmd.append("--symbols")
    # A linked game is built from a staged copy. The mark names the checkout it was copied from.
    package = "author-worker" if is_authoring else player_sources.DESKTOP_ENTRY
    if isinstance(link, link_game.Link):
        digests = link.player_sources(ROOT, player_sources.PLAYER)
    else:
        digests = player_sources.digests(ROOT, [player_sources.PLAYER])
    sym_note = " --symbols" if want_symbols else ""
    slot_name = "authoring" if is_authoring else "player"
    print(
        f"==> [native] Building Venom {package} ({entry} {' '.join(opt_flags)} --fp-strict --lto {eff_lto}{sym_note})...",
        file=sys.stderr,
    )
    with link_game.native_workspace(ROOT, sources(ROOT, package), slot_name, link=link) as workspace:
        if link:
            db_dir = workspace / "target/linked-player-db"
            db_dir.mkdir(parents=True, exist_ok=True)
            store_args = ["--db", str(db_dir)]
        else:
            store_args = release_env.venom_store_args(env, slot=slot_name)
        subprocess.run([*cmd, *store_args], cwd=workspace, check=True, stdout=sys.stderr, env=env)
    release_env.cleanup_publish_locks(built, binary)
    require(built.is_file(), f"Venom build did not produce {built}")
    if link and entry == ENTRY:
        link.verify_player(built)

    fresh = binary.with_name(binary.stem + ".new" + binary.suffix)
    release_env.clone_file(built, fresh)
    player_sources.mark(fresh, digests, ROOT)

    if fresh.suffix == ".exe":
        release_env.windows_stack(fresh)
        release_env.windowed(fresh)
    if os.name == "nt":
        shader_compiler.make_way(binary)

    libraries = {}
    if mac:
        import macos_runtime
        subprocess.run(["strip", "-S", "-x", str(fresh)], check=True, stdout=sys.stderr)
        libraries = macos_runtime.relocate(fresh)
        sym_file = binary.with_name(binary.name + ".symbols")
        if want_symbols:
            release_env.clone_file(built, sym_file)
            crash_symbols.keep(sym_file)
        else:
            sym_file.unlink(missing_ok=True)
    if link:
        built.unlink(missing_ok=True)
    if dsym.exists():
        shutil.rmtree(dsym, ignore_errors=True)
    release_env.cleanup_publish_locks(built, fresh, binary)
    os.chmod(fresh, 0o755)
    os.replace(fresh, binary)
    return libraries


def cross(target, binary, jobs):
    subprocess.run(
        [
            sys.executable,
            "-B",
            str(ROOT / "scripts/cross_build.py"),
            "--package",
            "desktop",
            "--target",
            target,
            "--output",
            str(binary),
            "--jobs",
            str(jobs or 2),
            "--replace",
        ],
        cwd=ROOT,
        check=True,
        stdout=sys.stderr,
    )


def build_wasm():
    source = source_digest()
    cmd = ["sh", str(ROOT / "scripts/wasm.sh"), "web"]
    try:
        subprocess.run(cmd, cwd=ROOT, check=True, stdout=sys.stderr)
    except FileNotFoundError:
        sh_bin = posix_sh()
        if sh_bin == "sh":
            raise
        subprocess.run([sh_bin, *cmd[1:]], cwd=ROOT, check=True, stdout=sys.stderr)
    wasm_path = ROOT / "target/client/player_bg.wasm"
    require(wasm_path.is_file(), f"Wasm build did not produce {wasm_path}")
    raw = wasm_path.read_bytes()
    return {
        "schema": 1,
        "toolchain": "venom",
        "target": "wasm32",
        "triple": TARGETS["wasm32"],
        "version": version(),
        "bytes": len(raw),
        "sha256": sha(raw),
        "sourceSha256": source,
        "player": str(wasm_path),
        "loader": str(ROOT / "target/client/player.js"),
    }


def _compiler_pin_digest(root=ROOT):
    pin = Path(root) / "scripts/venom.pin"
    return sha(pin.read_bytes()) if pin.is_file() else ""


def _read_existing_receipt(out):
    path = out / RECEIPT
    if not path.is_file():
        return None
    try:
        data = json.loads(path.read_bytes())
        return data if isinstance(data, dict) else None
    except (OSError, ValueError):
        return None


def _native_up_to_date(
    binary, existing, *, expected_source, expected_version, expected_pin, want_symbols, target,
    expected_lto="off", expected_dev=False, expected_opt_profile=None,
):
    if not existing or not binary.is_file():
        return False
    if existing.get("linkedGame"):
        return False
    if existing.get("target") != target or existing.get("version") != expected_version:
        return False
    if existing.get("compilerPinSha256") != expected_pin:
        return False
    if existing.get("sourceSha256") != expected_source:
        return False
    if existing.get("symbols", False) != want_symbols:
        return False
    if existing.get("lto", "off") != expected_lto or existing.get("dev", False) != expected_dev:
        return False
    if expected_opt_profile is not None and existing.get("optProfile") != expected_opt_profile:
        return False
    if want_symbols and sys.platform == "darwin" and not binary.with_name(binary.name + ".symbols").is_file():
        return False
    if not (binary.parent / NOTICES).is_file():
        return False
    if player_sources.compare(binary) != "same":
        return False
    if sha(binary.read_bytes()) != existing.get("sha256"):
        return False
    for lib_name in (existing.get("dylibs") or {}):
        if not (binary.parent / lib_name).is_file():
            return False
    for dll_name in (existing.get("runtimeDlls") or {}):
        if not (binary.parent / dll_name).is_file():
            return False
    return True


def _authoring_up_to_date(
    authoring_binary, existing, *, expected_source, expected_version, expected_pin, want_symbols, target,
    expected_lto="off", expected_dev=False, expected_opt_profile=None,
):
    if not existing or not authoring_binary.is_file():
        return False
    if existing.get("linkedGame"):
        return False
    if existing.get("target") != target or existing.get("version") != expected_version:
        return False
    if existing.get("compilerPinSha256") != expected_pin:
        return False
    if existing.get("authoringSourceSha256") != expected_source:
        return False
    if existing.get("authoringSymbols", False) != want_symbols:
        return False
    if existing.get("lto", "off") != expected_lto or existing.get("dev", False) != expected_dev:
        return False
    if expected_opt_profile is not None and existing.get("optProfile") != expected_opt_profile:
        return False
    if want_symbols and sys.platform == "darwin" and not authoring_binary.with_name(authoring_binary.name + ".symbols").is_file():
        return False
    if player_sources.compare(authoring_binary) != "same":
        return False
    if sha(authoring_binary.read_bytes()) != existing.get("authoringSha256"):
        return False
    for lib_name in (existing.get("authoringDylibs") or {}):
        if not (authoring_binary.parent / lib_name).is_file():
            return False
    return True


@link_game.build_snapshot()
def build(target, jobs=None, self_test=False, game_only=False, force=False, *, dev=False, lto=None, symbols=None, release=False):
    require(
        target in TARGETS,
        f"Unsupported target '{target}'. Locked platform matrix: {', '.join(TARGETS)}",
    )
    if target == "wasm32":
        return build_wasm()

    here = host()
    triple = target_triple(target, here)
    out = Path(os.environ.get("PE_PLAYER_OUT") or folder(target))
    out.mkdir(parents=True, exist_ok=True)
    binary = out / (NAME + (".exe" if target.startswith("windows-") else ""))
    force = force or os.environ.get("PE_FORCE_NATIVE", "0") == "1"

    source = source_digest()
    link = link_game.configured()
    require(not link or target == here, "Build a linked native player on the target host")
    existing = None if (force or link or target != here) else _read_existing_receipt(out)
    ver = version()
    pin_sha = _compiler_pin_digest()
    eff_lto = _effective_lto(lto, dev=dev)
    _, eff_opt_profile = _effective_opt(dev=dev, lto=eff_lto, link=link, release=release)
    want_player_symbols = _want_symbols(False, symbols=symbols)
    want_author_symbols = _want_symbols(True)
    (out / RECEIPT).unlink(missing_ok=True)

    # Pass extra kwargs to `native()` only when explicitly non-default so 3-arg test mocks keep working.
    native_extra = {}
    if dev:
        native_extra["dev"] = True
    if release:
        native_extra["release"] = True
    if lto is not None:
        native_extra["lto"] = lto
    if symbols is not None:
        native_extra["symbols"] = symbols

    libraries = {}
    runtime_dlls = {}
    reused_player = False
    if target == here and _native_up_to_date(
        binary,
        existing,
        expected_source=source,
        expected_version=ver,
        expected_pin=pin_sha,
        want_symbols=want_player_symbols,
        target=target,
        expected_lto=eff_lto,
        expected_dev=dev,
        expected_opt_profile=eff_opt_profile,
    ):
        reused_player = True
        libraries = existing.get("dylibs") or {}
        runtime_dlls = existing.get("runtimeDlls") or {}
        print("==> [native] Reusing up-to-date psychoengine-player (pass --force or PE_FORCE_NATIVE=1 to rebuild)", file=sys.stderr)
    else:
        if target == here:
            libraries = native(binary, jobs, entry=ENTRY, **native_extra)
        else:
            cross(target, binary, jobs)

        release_env.verify(binary)
        release_env.for_game(binary)
        write_notices(triple, out / NOTICES)

        if target.startswith("windows-"):
            arch = target.split("-")[1]
            sdl_dll = ROOT / "ffi/sdl3/vendor" / target / "lib/SDL3.dll"
            if sdl_dll.is_file():
                dst_sdl = out / "SDL3.dll"
                if os.name == "nt":
                    shader_compiler.make_way(dst_sdl)
                shutil.copy2(sdl_dll, dst_sdl)
            vc_proc = subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(ROOT / "scripts/vc_runtime.py"),
                    "--binary",
                    str(binary),
                    "--output",
                    str(out),
                    "--arch",
                    arch,
                    "--notices",
                    str(out / NOTICES),
                ],
                cwd=ROOT,
                check=True,
                stdout=subprocess.PIPE,
                text=True,
            )
            vc_out = vc_proc.stdout if isinstance(getattr(vc_proc, "stdout", None), str) else ""
            if vc_out.strip():
                runtime_dlls = json.loads(vc_out).get("runtimeDlls") or {}
            subprocess.run(
                [
                    sys.executable,
                    "-B",
                    str(ROOT / "scripts/shader_compiler.py"),
                    "--output",
                    str(out),
                    "--arch",
                    arch,
                    "--notices",
                    str(out / NOTICES),
                ],
                cwd=ROOT,
                check=True,
                stdout=sys.stderr,
            )

    authoring_binary = None
    authoring_source = None
    authoring_libraries = {}
    if target == here and not game_only:
        authoring_dir = out / "authoring"
        authoring_dir.mkdir(parents=True, exist_ok=True)
        authoring_binary = authoring_dir / (NAME + (".exe" if target.startswith("windows-") else ""))
        authoring_source = sha(f"{source}\n{player_sources.digest(ROOT, 'author-worker')}\n".encode())
        if not force and not link and _authoring_up_to_date(
            authoring_binary,
            existing,
            expected_source=authoring_source,
            expected_version=ver,
            expected_pin=pin_sha,
            want_symbols=want_author_symbols,
            target=target,
            expected_lto=eff_lto,
            expected_dev=dev,
            expected_opt_profile=eff_opt_profile,
        ):
            authoring_libraries = existing.get("authoringDylibs") or {}
            print("==> [native] Reusing up-to-date authoring/psychoengine-player (pass --force or PE_FORCE_NATIVE=1 to rebuild)", file=sys.stderr)
        else:
            if target.startswith("windows-"):
                sdl_dll = ROOT / "ffi/sdl3/vendor" / target / "lib/SDL3.dll"
                if sdl_dll.is_file():
                    dst_sdl = authoring_dir / "SDL3.dll"
                    if os.name == "nt":
                        shader_compiler.make_way(dst_sdl)
                    shutil.copy2(sdl_dll, dst_sdl)
            authoring_extra = {k: v for k, v in native_extra.items() if k != "symbols"}
            authoring_libraries = native(authoring_binary, jobs, entry=AUTHORING_ENTRY, **authoring_extra)
            release_env.verify(authoring_binary)
            if target.startswith("windows-"):
                subprocess.run(
                    [
                        sys.executable,
                        "-B",
                        str(ROOT / "scripts/vc_runtime.py"),
                        "--binary",
                        str(authoring_binary),
                        "--output",
                        str(authoring_dir),
                        "--arch",
                        target.split("-")[1],
                    ],
                    cwd=ROOT,
                    check=True,
                    stdout=sys.stderr,
                )

    link_game.recheck_sources()
    require(source_digest() == source, "The player's source changed during the build. Run it again")
    record = receipt(target, triple, binary.read_bytes(), (out / NOTICES).read_bytes(), source)
    record["compilerPinSha256"] = pin_sha
    record["symbols"] = want_player_symbols
    record["lto"] = eff_lto
    record["dev"] = bool(dev)
    record["optProfile"] = eff_opt_profile
    if authoring_binary is not None and authoring_source is not None:
        record["authoringSourceSha256"] = authoring_source
        record["authoringSha256"] = sha(authoring_binary.read_bytes())
        record["authoringSymbols"] = want_author_symbols
        if authoring_libraries:
            record["authoringDylibs"] = authoring_libraries
    elif existing and existing.get("authoringSourceSha256") and not existing.get("linkedGame") and all(
        existing.get(key) == record[key]
        for key in ("target", "version", "compilerPinSha256", "sourceSha256", "lto", "dev", "optProfile")
    ):
        # --game-only leaves the previous worker untouched. Its metadata is
        # valid only when the new shared receipt describes that same build.
        for key in ("authoringSourceSha256", "authoringSha256", "authoringSymbols", "authoringDylibs"):
            if key in existing:
                record[key] = existing[key]
    if link:
        link.verify_player(binary)
        record["linkedGame"] = link.digest
        if link.features:
            record["playerFeatures"] = link.features.split(",")
    if libraries:
        record["dylibs"] = libraries
    if runtime_dlls:
        record["runtimeDlls"] = runtime_dlls
    (out / RECEIPT).write_bytes((json.dumps(record, indent=2) + "\n").encode())

    result = dict(record, player=str(binary))
    if reused_player:
        result["reusedPlayer"] = True
    if authoring_binary is not None:
        result["authoringPlayer"] = str(authoring_binary)
    if self_test and target == here:
        print("==> [native] Running --headless --self-test...", file=sys.stderr)
        subprocess.run([str(binary), "--headless", "--self-test"], cwd=ROOT, check=True, stdout=sys.stderr)
        result["selfTest"] = True
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--target",
        default="native",
        choices=["native", *TARGETS.keys()],
        help="native (default), macos-arm64, linux-x64, linux-arm64, windows-x64, or wasm32",
    )
    parser.add_argument("--jobs", type=int, help="Parallel compile jobs hint")
    opt_group = parser.add_mutually_exclusive_group()
    opt_group.add_argument(
        "--dev",
        action="store_true",
        help="Fast local dev build (`--dev --lto off`)",
    )
    opt_group.add_argument(
        "--release",
        action="store_true",
        help="Full `-O3` release build (`--release`)",
    )
    parser.add_argument(
        "--lto",
        choices=["off", "thin", "full"],
        default=None,
        help="LLVM LTO mode (default: PE_BUILD_LTO or off for local dev)",
    )
    sym_group = parser.add_mutually_exclusive_group()
    sym_group.add_argument(
        "--symbols",
        dest="symbols",
        action="store_true",
        default=None,
        help="Preserve unstripped macOS `.symbols` sidecar (or set PE_NATIVE_SYMBOLS=1)",
    )
    sym_group.add_argument(
        "--no-symbols",
        dest="symbols",
        action="store_false",
        help="Skip macOS `.symbols` sidecar (default for local dev)",
    )
    parser.add_argument(
        "--game-only",
        action="store_true",
        help="Build only the shipping player-desktop binary (skip authoring/psychoengine-player)",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Force rebuilding native binaries even when source digests already match",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run `<player> --headless --self-test` after a native host build",
    )
    args = parser.parse_args()
    target = host() if args.target == "native" else args.target
    print(json.dumps(build(
        target,
        args.jobs,
        self_test=args.self_test,
        game_only=args.game_only,
        force=args.force,
        dev=args.dev,
        lto=args.lto,
        symbols=args.symbols,
        release=args.release,
    )))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit("Player build failed: " + str(error))
