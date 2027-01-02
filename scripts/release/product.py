"""Build a relocatable Pure-Venom PsychoEngine product from an allowlist.

Ordinary installs never run this module or need Python or Venom.
Locked shipping platform matrix (macOS Intel x86_64 and Linux musl retired):
  - macos-arm64  -> aarch64-apple-darwin
  - linux-x64    -> x86_64-unknown-linux-gnu   (glibc)
  - windows-x64  -> x86_64-pc-windows-gnu
  - wasm32       -> wasm32-unknown-unknown     (bundled 0-import player_bg.wasm)
"""
import hashlib
import json
import os
from pathlib import Path, PurePath, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import release_env
import release_licenses
import private_documents as privacy

# Locked native release archive matrix (NO macOS x86_64, NO Linux musl).
TRIPLES = {
    "macos-arm64": "aarch64-apple-darwin",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-gnu",
}
ACCEPTED_TRIPLES = {
    "macos-arm64": ("aarch64-apple-darwin",),
    "linux-x64": ("x86_64-unknown-linux-gnu",),
    "windows-x64": ("x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"),
}
MAC_DYLIB_RE = re.compile(r"lib(?:SDL3|crypto|ssl|brotli(?:dec|enc|common))(?:\.[0-9]+)*\.dylib")
SCHEMA = "psychoengine.distribution.v1"
RUNTIME = (
    "harness cinema-worker cinema-encode cinema-runtime cinema-mix measure shots profile opening start-report shader-override "
    "forward-cost gi-cost diagnostics-view diagnostics geometry-residency gi"
).split()
DOCUMENTS = """
animation-bindings atmosphere audio-loops audio blender-lightmaps browser-runtime camera-arm camera-collision
cell-collision cells characters cinema-actors cinema-clipping cinema-focus
cinema-levels cinema-lighting cinema-motion cinema cloth clustered-geometry
compound continuous-audio convex delivery
dependencies district embed environment fab foliage forward-lighting gameplay-recording
geometry grading graphics install instrumentation kits
levels libraries live-audio live local-shadows locomotion mass-frames
mass-properties material-detail materials model-lod-advice model-mesh models
motion-sweep navigation network-services network npc
physics-planar physics planar portable-ui presentation profiling
scene-queries sdk sound-cursors startup
visual-diagnostics visual-samples water
""".split()
EXAMPLE_LIB_FILES = (
    "scene.venom",
    "characters.venom",
    "district.venom",
    "walk.venom",
    "play.css",
    "play.jsx",
)


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def encode(obj):
    return (json.dumps(obj, sort_keys=True, indent=2, ensure_ascii=False) + "\n").encode()


def sha(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def workspace_digest(source=ROOT):
    """Deterministic SHA-256 over workspace.blood + every member package.blood."""
    return release_licenses.inspect_workspace(Path(source).resolve())["workspaceSha256"]


def venom_pin(source=ROOT):
    """Read the pinned Venom toolchain record from scripts/venom.pin if present."""
    pin_path = Path(source) / "scripts/venom.pin"
    if not pin_path.is_file() or pin_path.is_symlink():
        return None
    record = {}
    for line in pin_path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        record[k.strip()] = v.strip()
    return record or None


def _read_uleb128(data, pos):
    result = 0
    shift = 0
    while True:
        require(pos < len(data), "Truncated LEB128 in WebAssembly module")
        byte = data[pos]
        pos += 1
        result |= (byte & 0x7F) << shift
        if (byte & 0x80) == 0:
            return result, pos
        shift += 7
        require(shift <= 35, "Oversized LEB128 in WebAssembly module")


def verify_wasm_zero_imports(path, *, require_zero_names=False):
    """Verify a freestanding Pure-Venom wasm32 module has 0 host imports (zero Node dependency)."""
    raw = Path(path).read_bytes()
    require(len(raw) >= 8 and raw[:8] == b"\x00asm\x01\x00\x00\x00",
            f"{Path(path).name} is not a valid WebAssembly 1.0 module")
    pos = 8
    imports = 0
    name_sections = 0
    while pos < len(raw):
        section_id = raw[pos]
        pos += 1
        sec_len, pos = _read_uleb128(raw, pos)
        sec_end = pos + sec_len
        require(sec_end <= len(raw), f"Truncated WebAssembly section {section_id}")
        if section_id == 2:  # Import section
            count, _ = _read_uleb128(raw, pos)
            imports += count
        elif section_id == 0:  # Custom section
            name_len, name_pos = _read_uleb128(raw, pos)
            require(name_pos + name_len <= sec_end, "Truncated custom section name in WebAssembly module")
            if raw[name_pos:name_pos + name_len] == b"name":
                name_sections += 1
        pos = sec_end
    require(imports == 0, f"{Path(path).name} must have 0 host imports, found {imports}")
    if require_zero_names:
        require(name_sections == 0, f"{Path(path).name} contains {name_sections} unstripped 'name' section(s)")
    return {
        "imports": imports,
        "nameSections": name_sections,
        "bytes": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
    }


def path_key(rel):
    if isinstance(rel, PurePath):
        rel = rel.as_posix()
    s = PurePosixPath(rel).as_posix()
    require(str(rel) == s, "Noncanonical release path")
    # The K2 standard store names its library archives by three independent hashes.
    limit = 320 if s.startswith("toolchain/std-store/k2-std/") else 220
    require(re.fullmatch(r"[A-Za-z0-9_.+/@-]+", s) and not s.startswith("/") and len(s) < limit,
            "Unsafe release path " + s)
    for item in s.split("/"):
        require(item and not item.startswith(".") and not item.endswith(".")
                and item.lower() not in {"target-cache", "node_modules", "work", "dist", "__pycache__",
                                         "credentials", "secrets", "private", "assets", "projects",
                                         "sessions", "state"}
                and item.lower().split(".")[0] not in {"con", "aux", "prn", "nul", "com1", "lpt1"},
                "Unexpected release path " + s)
    return s


def entries(root):
    require(root.is_dir() and not root.is_symlink(), "Expected a real folder " + str(root))
    unique = set()
    for file in sorted(root.rglob("*")):
        k = path_key(file.relative_to(root))
        require(k.casefold() not in unique, "Case collision " + k)
        unique.add(k.casefold())
        require(not file.is_symlink() and (file.is_dir() or file.is_file()), "Unexpected release entry " + k)
        if file.is_file():
            yield k, file


def inventory(root):
    return {
        key: dict(
            bytes=p.stat().st_size,
            sha256=hashlib.sha256(privacy.payload(key, p)).hexdigest(),
            exec=bool(p.stat().st_mode & 0o111),
        )
        for key, p in entries(root) if key != "distribution.json"
    }


def write(dst, data, execute=False):
    dst.parent.mkdir(parents=True, exist_ok=True)
    with dst.open("xb") as out:
        out.write(data)
    dst.chmod(0o755 if execute else 0o644)


def safe_source(root, name):
    p = root
    for part in path_key(name).split("/"):
        p = p / part
        require(not p.is_symlink(), "Refusing symbolic link in " + str(name))
    require(p.is_file(), "Missing file " + str(name))
    return p


def prepare_player(home, host, wire):
    """Prepare a relocatable transfer record from these exact stripped WebAssembly bytes.

    Engines without a `cache warm` CLI hook still work cleanly. Uses an isolated
    state directory even if the machine already has a warm cache.
    """
    if wire is None:
        return
    home = home.resolve()
    raw = safe_source(home, "target/client/player_bg.wasm")
    module = sha(raw)
    with tempfile.TemporaryDirectory() as tmp:
        state = Path(tmp).resolve() / "state"
        env = dict(os.environ, ENGINE_HOME=str(home), ENGINE_STATE=str(state))
        env.pop("ENGINE_SOCKET", None)

        def call_warm():
            proc = subprocess.run(
                [str(host.resolve()), "cache", "warm"],
                cwd=home, env=env, capture_output=True, text=True, timeout=300,
            )
            if proc.returncode != 0:
                try:
                    err = json.loads(proc.stdout.strip() or "{}")
                except json.JSONDecodeError:
                    err = {}
                if err.get("code") == "unknown_operation":
                    return None
                raise ValueError(f"pe cache warm failed (rc={proc.returncode}): {proc.stdout or proc.stderr}")
            result = json.loads(proc.stdout)
            require(
                result["wire"] == wire and result["playerSha256"] == module
                and result["playerBytes"] == raw.stat().st_size,
                "Different player or encoder",
            )
            return result

        first = call_warm()
        if first is None:
            return
        require(first["origin"] == "encoder", "Unexpected pre-existing transfer in packaging")
        stream = safe_source(state, "transfer-cache/player.bin").read_bytes()
        header = (wire + "\n" + module + "\n" + first["streamSha256"]).encode()
        require(
            stream.startswith(header) and len(stream) == len(header) + first["streamBytes"]
            and hashlib.sha256(stream[len(header):]).hexdigest() == first["streamSha256"],
            "Prepared player changed during transfer",
        )
        write(home / "target/client/player.transfer", stream)
        second = call_warm()
        require(
            second == dict(first, origin="installation") and sha(raw) == module,
            "Staged player transfer failed the native decoder check",
        )


def common(out, source, host, player, installers, public_key, version, fixture):
    """Run the native host only. All platform archives share identical starter data."""
    out.mkdir(parents=True)
    env = {**os.environ, "ENGINE_HOME": str(source)}
    env.pop("ENGINE_SOCKET", None)
    with tempfile.TemporaryDirectory(dir=out.parent) as t:
        tmp = Path(t).resolve()
        env["ENGINE_STATE"] = str(tmp / "state")

        def pe(*args):
            return json.loads(subprocess.check_output([str(host.resolve()), *args], cwd=tmp, env=env))

        api = pe("api")
        identity = pe("version")
        require(identity.get("dispatcherProtocol") == 1, "Native CLI lacks release dispatcher v1")
        require(
            api["engine"] == version == identity["version"] and api["schema"] == identity["schema"],
            "CLI version or schema mismatch",
        )
        write(out / "docs/api.json", encode(api))
        declarations = api.get("declarations")
        if isinstance(declarations, str) and declarations:
            write(out / "docs/sdk-types.txt", declarations.encode("utf-8"))
        for name in ["blank"]:
            project = tmp / name
            pe("project.create", json.dumps(dict(path=str(project), template=name, requestKey="starter-" + name)))
            require(not (project / "assets/data").exists(), "Starter contains cooked assets")
            for p in sorted(project.rglob("*")):
                rel = p.relative_to(project)
                if rel.parts[0] == ".engine" or p.is_dir():
                    continue
                k = path_key(rel)
                require(
                    rel.parts[0] in {"game.json", "game.lock", "scenes", "scripts", "ui", "routes", "kits"}
                    and p.suffix in {".json", ".lock", ".venom", ".psy", ".jsx", ".css"},
                    "Unexpected template input " + k,
                )
                write(out / "templates" / name / k, safe_source(project, k).read_bytes())

    for f in ("player.js", "video.mjs", "player_bg.wasm", "transfer.wasm"):
        src = safe_source(player, f)
        release_env.verify(src)
        if f == "player_bg.wasm":
            release_env.for_game(src)
            wasm_info = verify_wasm_zero_imports(src, require_zero_names=not fixture)
        write(out / "target/client" / f, src.read_bytes())
    prepare_player(out, host, api.get("playerCache"))
    for f in ("install.sh", "install.ps1"):
        write(out / "scripts" / f, safe_source(installers, f).read_bytes(), f.endswith(".sh"))
    write(out / "signing-public.pem", public_key.read_bytes())
    write(out / "VERSION", (version + "\n").encode())
    write(out / "package.json", encode(dict(name="psychoengine", type="module", private=True, version=version, license="MIT")))
    write(out / "build.json", encode(dict(
        fixture=fixture,
        toolchain="venom",
        venomPin=venom_pin(source),
        engine=version,
        api=api["schema"],
        sources=workspace_digest(source),
        signingKey=sha(public_key),
        wasmPlayer=wasm_info,
    )))
    if "commands" in api and isinstance(api["commands"], list):
        operations = len(api["commands"])
    else:
        operations = int(api.get("builtinCount", 0)) + int(
            api.get("pluginCommandCount", len(api.get("pluginCommands", [])))
        )
    return dict(operations=operations, schema=api["schema"], version=api["engine"], wasm=wasm_info)


def dispatcher(version, binary):
    return f"psychoengine.dispatch.v1\n{version}\n{sha(binary)}\n".encode("ascii")


def verify(root, expected=None):
    path = safe_source(root, "distribution.json")
    raw = privacy.payload("distribution.json", path)
    digest = hashlib.sha256(raw).hexdigest()
    if expected:
        require(digest == expected, "Distribution pin mismatch")
    meta = json.loads(raw)
    require(meta["schema"] == SCHEMA and meta["target"] in TRIPLES, "Unknown distribution format")
    require(meta["files"] == inventory(root), "Distribution inventory changed")
    target = meta["target"]
    binary = root / "bin" / ("pe.exe" if target == "windows-x64" else "pe")
    require(
        safe_source(root, "DISPATCHER").read_bytes() == dispatcher(meta["version"], binary),
        "Mismatch between release and dispatcher",
    )
    require(
        (root / "VERSION").read_text().strip() == meta["version"]
        and (root / "PLATFORM").read_text().strip() == target,
        "Target or version mismatch",
    )
    require(sha(root / "signing-public.pem") == meta["signingKey"], "Trust anchor mismatch")
    verify_wasm_zero_imports(safe_source(root, "target/client/player_bg.wasm"))
    return dict(
        version=meta["version"],
        target=target,
        entries=len(meta["files"]),
        sha256=digest,
        licenseStatus=meta["licenseStatus"],
        bytes=sum(r["bytes"] for r in meta["files"].values()),
        api=meta["api"],
    )


def _skill_source_dir(root):
    for candidate in ("packages/engine/skills/psychoengine", ".agents/skills/psychoengine"):
        p = root / candidate
        if p.is_dir() and not p.is_symlink():
            return candidate
    raise ValueError("Missing psychoengine skill directory (expected packages/engine/skills/psychoengine)")


def product_paths(root, *, skip_web_notices=False):
    yield "LICENSE", safe_source(root, "LICENSE")
    require(not (root / "assets").is_symlink(), "Unexpected assets link")
    yield "fonts/Ubuntu-Light.ttf", safe_source(root / "assets", "fonts/Ubuntu-Light.ttf")
    yield "fonts/Hack-Regular.ttf", safe_source(root, "tests/fixtures/folio.ui/Hack-Regular.ttf")
    if not skip_web_notices:
        safe_source(root, "web/THIRD-PARTY-NOTICES.txt")
    skill_src = _skill_source_dir(root)
    for part in ("web", "tools/live", skill_src):
        for key, p in entries(root / part):
            dest = part if part != skill_src else "skills/psychoengine"
            if part == "web":
                if skip_web_notices and key == "THIRD-PARTY-NOTICES.txt":
                    continue
                allowed = {".html", ".mjs", ".css", ".svg"}
                if key == "THIRD-PARTY-NOTICES.txt":
                    allowed.add(".txt")
                require(p.suffix != ".html" or key in privacy.WEB_PAGES, "Unexpected public page " + key)
            elif part == "tools/live":
                allowed = {".mjs"}
            else:
                allowed = {".md"}
                require(key in privacy.SKILL_PAGES, "Unexpected skill document " + key)
            require(p.suffix in allowed, "Unreviewed product input " + str(p))
            yield dest + "/" + key, p
    for lib in EXAMPLE_LIB_FILES:
        name = "examples/programs/lib/" + lib
        yield name, safe_source(root, name)
    for name in (
        ["tools/preview.mjs"]
        + ["tests/runtime/" + x + ".mjs" for x in RUNTIME]
        + ["docs/" + x + ".md" for x in DOCUMENTS]
    ):
        yield name, safe_source(root, name)


def allow_common(key):
    if key in {
        "VERSION",
        "signing-public.pem",
        "build.json",
        "docs/api.json",
        "docs/sdk-types.txt",
        "scripts/install.ps1",
        "scripts/install.sh",
        "package.json",
        "target/client/player_bg.wasm",
        "target/client/player.js",
        "target/client/video.mjs",
        "target/client/transfer.wasm",
        "target/client/player.transfer",
    }:
        return True
    return bool(re.fullmatch(
        r"templates/blank/(?:game\.(?:json|lock)|(?:scenes|routes|kits|ui|scripts)/[^/]+\.(?:json|venom|psy|jsx|css))",
        key,
    ))


def inspect_payload(path):
    privacy.payload(path.name, path)


def _is_valid_x64_pe_dll(path):
    raw = Path(path).read_bytes()
    if len(raw) < 0x80 or raw[:2] != b"MZ":
        return False
    pe = int.from_bytes(raw[0x3C:0x40], "little")
    if pe + 26 > len(raw):
        return False
    hdr = raw[pe:pe + 26]
    return (
        hdr[:6] == b"PE\x00\x00\x64\x86"
        and hdr[24:] == b"\x0b\x02"
        and (int.from_bytes(hdr[22:24], "little") & 0x2002) == 0x2002
    )


def _stage_windows_dlls(src_dir, dst_dir, *, allow_sdl=False, allow_dxc=False, expected_vc=None, fixture=False):
    import native_libraries
    import shader_compiler
    import vc_runtime

    # A command line has no window, but it opens encrypted ports like a player.
    beside = {name.lower() for name in native_libraries.BESIDE if allow_sdl or name != "SDL3.dll"}
    reviewed_dxc = {
        f["sha256"]
        for f in json.loads(shader_compiler.RECORD.read_text(encoding="utf-8"))["files"]
        if f.get("distribute")
    }
    staged = set()
    for entry in sorted(src_dir.iterdir()):
        if not entry.is_file() or entry.is_symlink() or entry.suffix.lower() != ".dll":
            continue
        low = entry.name.lower()
        if low in vc_runtime.ALLOWED_DLLS:
            info = vc_runtime.inspect(entry, "x64", verify_signature=False)
            if expected_vc is not None:
                require(low in {k.lower() for k in expected_vc}, f"Unexpected VC++ runtime DLL {entry.name}")
                exp_sha = next(v for k, v in expected_vc.items() if k.lower() == low)
                require(info["sha256"] == exp_sha, f"Modified VC++ runtime DLL {entry.name}")
            write(dst_dir / entry.name, entry.read_bytes())
            staged.add(low)
        elif low in beside:
            require(_is_valid_x64_pe_dll(entry), f"Invalid {entry.name}")
            write(dst_dir / entry.name, entry.read_bytes())
            staged.add(low)
        elif allow_dxc and low == "dxcompiler.dll":
            info = shader_compiler.inspect(entry, "x64")
            require(shader_compiler.usable(entry), "dxcompiler.dll is too old for Dawn D3D12")
            if not fixture:
                require(info["sha256"] in reviewed_dxc,
                        "dxcompiler.dll is not cleared for distribution in licenses/shader-compiler.json")
            write(dst_dir / entry.name, entry.read_bytes())
            staged.add(low)
        else:
            raise ValueError(f"Unreviewed Windows runtime DLL {entry.name}")
    if expected_vc:
        missing = {k.lower() for k in expected_vc} - staged
        require(not missing, f"Missing expected VC++ runtime DLL(s): {', '.join(sorted(missing))}")
    return staged


def package(
    out,
    source,
    binary,
    resources,
    licenses,
    target,
    version,
    *,
    desktop_player=None,
    include_runtime=False,
    triple=None,
):
    source = source.resolve()
    require(target in TRIPLES and not out.exists() and not out.is_symlink(),
            "Choose a new distribution destination and target")
    effective_triple = triple or TRIPLES[target]
    require(effective_triple in ACCEPTED_TRIPLES[target], f"Unsupported triple {effective_triple} for {target}")
    build = json.loads(safe_source(resources, "build.json").read_bytes())
    lock = workspace_digest(source)
    require(build["engine"] == version and build["sources"] == lock, "Resources from a different build")
    license_data = json.loads(safe_source(licenses, "manifest.json").read_bytes())
    require(
        license_data["target"] == effective_triple and license_data["lockSha256"] == lock,
        "License target or workspace digest changed",
    )
    require(build["fixture"] or not license_data["blockers"], "License review required before release")
    verify_cmd = [
        sys.executable, "-B", source / "scripts/release_licenses.py",
        "--verify", "--target", effective_triple,
    ]
    if not build["fixture"]:
        verify_cmd += ["--binary", binary.resolve(), "--check-browser"]
    verify_cmd.append(licenses)
    subprocess.run(verify_cmd, stdout=subprocess.DEVNULL, check=True)
    require(binary.is_file() and not binary.is_symlink(), "Missing CLI or unexpected link")
    release_env.verify(binary)
    if desktop_player is not None:
        desktop_player = Path(desktop_player)
        require(desktop_player.is_file() and not desktop_player.is_symlink(),
                "Missing native desktop player or unexpected link")
        release_env.verify(desktop_player)
        release_env.for_game(desktop_player)
    out.parent.mkdir(parents=True, exist_ok=True)
    # Write nothing under the final name until after complete verification.
    with tempfile.TemporaryDirectory(dir=out.parent) as t:
        home = Path(t) / "payload"
        write(home / "PLATFORM", (target + "\n").encode())
        launcher = home / "bin" / ("pe.exe" if target == "windows-x64" else "pe")
        write(launcher, binary.read_bytes(), True)
        if target == "windows-x64":
            _stage_windows_dlls(binary.parent, home / "bin", fixture=build["fixture"])
        native_mac = target == "macos-arm64" and (include_runtime or not build["fixture"])
        if native_mac:
            import macos_runtime
            import toolchain
            macos_runtime.relocate(launcher, launcher_version=version)
            toolchain.stage(home, venom_pin(source))
        write(home / "DISPATCHER", dispatcher(version, launcher))
        if desktop_player is not None:
            player_name = "psychoengine-player.exe" if target == "windows-x64" else "psychoengine-player"
            write(home / "target/native" / player_name, desktop_player.read_bytes(), True)
            native_notice = licenses / "native/NATIVE-THIRD-PARTY-NOTICES.txt"
            staged_notice = desktop_player.parent / "NATIVE-THIRD-PARTY-NOTICES.txt"
            receipt_file = desktop_player.parent / "psychoengine-player.json"
            receipt = json.loads(receipt_file.read_bytes()) if (receipt_file.is_file() and not receipt_file.is_symlink()) else None
            if target == "windows-x64" and receipt is not None and staged_notice.is_file() and not staged_notice.is_symlink():
                # Native Windows builds append verified VC++ Runtime and DXC sections to NATIVE-THIRD-PARTY-NOTICES.txt.
                base_notice_text = native_notice.read_text(encoding="utf-8").rstrip("\n")
                staged_notice_bytes = privacy.payload("NATIVE-THIRD-PARTY-NOTICES.txt", staged_notice)
                require(
                    staged_notice_bytes.decode("utf-8").startswith(base_notice_text)
                    and receipt.get("noticesSha256") == hashlib.sha256(staged_notice_bytes).hexdigest(),
                    "Windows desktop player notices do not match the base inventory and receipt",
                )
                write(home / "target/native/NATIVE-THIRD-PARTY-NOTICES.txt", staged_notice_bytes)
            elif native_notice.is_file() and not native_notice.is_symlink():
                write(home / "target/native/NATIVE-THIRD-PARTY-NOTICES.txt", native_notice.read_bytes())
            if native_mac:
                require(receipt is not None, "Missing native receipt")
                require(receipt.get("sha256") == sha(desktop_player)
                        and receipt.get("noticesSha256") == sha(native_notice),
                        "Desktop player or notices do not match the native receipt")
                libraries = receipt.get("dylibs", {})
                require(isinstance(libraries, dict) and libraries, "Missing player library receipts")
                for name, digest in libraries.items():
                    require(MAC_DYLIB_RE.fullmatch(name), "Unreviewed player library")
                    lib = safe_source(desktop_player.parent, name)
                    require(sha(lib) == digest, f"Modified player library {name}")
                    write(home / "target/native" / name, lib.read_bytes(), True)
                macos_runtime.check_local(home / "target/native" / player_name, set(libraries))
            elif target == "windows-x64":
                expected_vc = None
                if receipt is not None:
                    require(receipt.get("sha256") == sha(desktop_player),
                            "Windows desktop player does not match psychoengine-player.json")
                    expected_vc = receipt.get("runtimeDlls") or {}
                _stage_windows_dlls(
                    desktop_player.parent,
                    home / "target/native",
                    allow_sdl=True,
                    allow_dxc=True,
                    expected_vc=expected_vc,
                    fixture=build["fixture"],
                )
            if receipt_file.is_file() and not receipt_file.is_symlink():
                write(home / "target/native/psychoengine-player.json", receipt_file.read_bytes())
            # Stage authoring GPU worker (`target/native/authoring/psychoengine-player(.exe)`) when present.
            auth_dir = desktop_player.parent / "authoring"
            auth_bin = auth_dir / player_name
            if auth_bin.is_file() and not auth_bin.is_symlink():
                release_env.verify(auth_bin)
                write(home / "target/native/authoring" / player_name, auth_bin.read_bytes(), True)
                if native_mac:
                    auth_libs = set()
                    for lib in sorted(auth_dir.iterdir()):
                        if lib.is_file() and not lib.is_symlink() and MAC_DYLIB_RE.fullmatch(lib.name):
                            write(home / "target/native/authoring" / lib.name, lib.read_bytes(), True)
                            auth_libs.add(lib.name)
                    macos_runtime.check_local(home / "target/native/authoring" / player_name, auth_libs)
                elif target == "windows-x64":
                    _stage_windows_dlls(
                        auth_dir,
                        home / "target/native/authoring",
                        allow_sdl=True,
                        allow_dxc=True,
                        fixture=build["fixture"],
                    )
        for key, p in entries(resources):
            require(allow_common(key), "Unexpected shared resource " + key)
            write(home / key, p.read_bytes(), key == "scripts/install.sh")
        staged_web_notice = licenses / "web/THIRD-PARTY-NOTICES.txt"
        has_staged_web_notice = staged_web_notice.is_file() and not staged_web_notice.is_symlink()
        for key, p in product_paths(source, skip_web_notices=has_staged_web_notice):
            write(home / key, p.read_bytes())
        if has_staged_web_notice:
            write(home / "web/THIRD-PARTY-NOTICES.txt", staged_web_notice.read_bytes())
        staged_root_notice = licenses / "THIRD-PARTY-NOTICES.txt"
        if staged_root_notice.is_file() and not staged_root_notice.is_symlink():
            write(home / "THIRD-PARTY-NOTICES.txt", staged_root_notice.read_bytes())
        for key, p in entries(licenses):
            write(home / "licenses" / key, p.read_bytes())
        manifest = dict(
            schema=SCHEMA,
            toolchain="venom",
            version=version,
            target=target,
            api=build["api"],
            signingKey=build["signingKey"],
            licenseStatus=license_data["status"],
            fixture=build["fixture"],
            files=inventory(home),
        )
        write(home / "distribution.json", encode(manifest))
        result = verify(home)
        home.rename(out)
    return result
