"""Stage only the freestanding player dependencies and publish the linked player."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

import disk_room
import player_sources
import release_env

if os.name == "nt":
    import windows_build
    from windows_build import temporary_directory
else:
    temporary_directory = tempfile.TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
# The program that an export runs to list the programs of a scene. It links the browser player.
RECORDER = "player-recorder"
RECORDER_ENTRY = "pe_player_recorder.main"
RECORDER_FILE = "psychoengine-recorder" + (".exe" if os.name == "nt" else "")


WEB_WORKSPACE_BLOOD = 'Workspace { members: ["pkg/*", "packages/*", "plugins/*", "targets/*"] }\n'


def player_adapter(root, wasm, threaded):
    """Keep the build and the reuse check byte-for-byte identical."""
    source = (root / "web/player.mjs").read_bytes()
    if not threaded:
        return source
    from wasm_profile import thread_pages
    pages = thread_pages(wasm.read_bytes())
    return (source + b"\n// pe-web-threads: 1 (packaged separately via PE_WEB_THREADS=1)\n"
            b"export const PE_WEB_THREADS = true\n"
            + f"const PE_SHARED_MIN = {pages}\n".encode()
            + (root / "web/thread-player.mjs").read_bytes())


def _web_stage_entries(root):
    # What the manifests link, and nothing else. A list by hand would miss the next package.
    folders = {p.relative_to(root).as_posix() for p in player_sources.linked(root, RECORDER)}
    entries = ["pkg", *sorted(p for p in folders if not p.startswith("pkg/"))]
    for path in player_sources.PINS[player_sources.WEB_PLAYER]:
        if (Path(root) / path).exists():
            entries.append(path)
    return entries


def prepare(root, stage):
    from link_game import sync_stage
    sync_stage(
        root,
        stage,
        _web_stage_entries(root),
        generated={"workspace.blood": WEB_WORKSPACE_BLOOD.encode("utf-8")},
        ignore_dirs=("target", ".git", ".cache"),
    )


def _with_linked_pkg_opt(compiler, link):
    """Append `,{link.package}=3` to `--pkg-opt` for linked games while keeping engine packages cache-identical."""
    pkg = getattr(link, "package", None) if link is not None else None
    if not isinstance(pkg, str) or not pkg:
        return list(compiler)
    out = list(compiler)
    for i, arg in enumerate(out):
        if arg == "--pkg-opt" and i + 1 < len(out):
            val = out[i + 1]
            existing = {item.split("=", 1)[0] for item in val.split(",") if item}
            if pkg not in existing:
                out[i + 1] = f"{val},{pkg}=3" if val else f"{pkg}=3"
            return out
        if arg.startswith("--pkg-opt="):
            val = arg.split("=", 1)[1]
            existing = {item.split("=", 1)[0] for item in val.split(",") if item}
            if pkg not in existing:
                out[i] = f"--pkg-opt={val},{pkg}=3" if val else f"--pkg-opt={pkg}=3"
            return out
    return out


def _child_env(command, cwd):
    env = dict(os.environ)
    if env.get("BLOOD_DB") == "":
        env.pop("BLOOD_DB", None)
    if "wasm32-unknown-unknown" in command:
        # Host CPU overrides (e.g. BLOOD_CPU=native) must never leak into wasm32 codegen.
        env.pop("BLOOD_CPU", None)
    libllvm = release_env.discover_libllvm(env)
    if libllvm:
        env.setdefault("BLOOD_LIBLLVM", libllvm)
        if os.name == "nt":
            env.setdefault("BLOOD_LLVM_DLL", libllvm)
    if not env.get("BLOOD_CACHE_DIR") or release_env._is_within(env["BLOOD_CACHE_DIR"], cwd):
        env["BLOOD_CACHE_DIR"] = str(release_env.blood_cache_dir(env, root=cwd))
    return env


def wait(command, cwd, env=None):
    child = subprocess.Popen(
        command,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        start_new_session=True,
    )
    try:
        return child.wait()
    except BaseException:
        if child.poll() is None:
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
        raise


def run(command, cwd):
    env = _child_env(command, cwd)
    if os.name == "nt":
        keys = (
            "BLOOD_CPU", "BLOOD_CACHE_DIR", "BLOOD_LIBLLVM", "BLOOD_LLVM_DLL",
            "BLOOD_DB", "BLOOD_DEV_CC", "BLOOD_RELEASE_CC", "BLOOD_TEST_CC",
        )
        saved = {k: os.environ.get(k) for k in keys}
        try:
            for k in ("BLOOD_CPU", "BLOOD_DB"):
                if k not in env:
                    os.environ.pop(k, None)
            for k in ("BLOOD_CACHE_DIR", "BLOOD_LIBLLVM", "BLOOD_LLVM_DLL", "BLOOD_DEV_CC", "BLOOD_RELEASE_CC", "BLOOD_TEST_CC"):
                if k in env:
                    os.environ[k] = env[k]
            code = windows_build.run(command, cwd)
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
    else:
        code = wait(command, cwd, env=env)
    if code:
        raise SystemExit(code if code > 0 else 128 - code)


def configure_threads(root, stage, database):
    # Every support object and LTO shard must agree on atomics. Keep the
    # objects out of the ordinary freestanding build cache, including when
    # only the platform support or its compiler ABI guard has changed.
    version = hashlib.sha256()
    # The compiler starts only real programs on Windows. There clang.exe runs clang.py.
    windows = os.name == "nt"
    for suffix, name in ((".py", "clang.py" if windows else "clang"), (".py", "ld.py"), (".ll", "threads.ll")):
        source = root / "scripts" / ("wasm_threads" + suffix)
        version.update(source.read_bytes())
        dest = stage / name
        shutil.copyfile(source, dest)
        if suffix == ".py":
            dest.chmod(0o755)
    llvm = Path("/opt/homebrew/opt/llvm@22/bin/clang")
    cc = os.environ.get("BLOOD_CC") or (str(llvm) if llvm.is_file() else shutil.which("clang"))
    ld = os.environ.get("BLOOD_WASM_LD") or shutil.which("wasm-ld")
    if not cc or not ld:
        raise SystemExit("WebAssembly threads require clang and wasm-ld")
    if windows:
        # Venom sees the launcher as its compiler. Also isolate the object
        # cache by the actual compiler the launcher will invoke.
        compiler = shutil.which(cc)
        if compiler:
            with open(compiler, "rb") as file:
                for chunk in iter(lambda: file.read(1024 * 1024), b""):
                    version.update(chunk)
        wrappers = [windows_build.adapter(stage, name, cc) for name in ("clang", "ld")]
    else:
        wrappers = [stage / "clang", stage / "ld.py"]
    cache_base = Path(database)
    if release_env._is_within(cache_base, stage):
        cache_base = release_env.blood_cache_dir(root=stage)
    atomic_dir = release_env._ensure_private_dir(cache_base / ("atomic-" + version.hexdigest()[:16]))
    # CRITICAL SAFEGUARD: in Venom (`compiler/emit/cc_digest.blood`), explicit
    # `BLOOD_{DEV,RELEASE,TEST}_CC=libllvm` wins over a pinned `BLOOD_CC`. Threaded Wasm
    # MUST route every object/bitcode compile through the `wasm_threads.py` wrapper, so force
    # all three backend selectors to `clang` here.
    os.environ.update(
        BLOOD_CC=str(wrappers[0]), BLOOD_WASM_LD=str(wrappers[1]),
        PE_THREAD_CC=cc, PE_THREAD_LD=ld,
        BLOOD_CACHE_DIR=str(atomic_dir),
        BLOOD_DEV_CC="clang",
        BLOOD_RELEASE_CC="clang",
        BLOOD_TEST_CC="clang",
    )


def _sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def _recorder_digest(root, compiler_bin, stage, web_source_digest, link):
    """Deterministic SHA-256 over player-recorder + player-web sources and toolchain identity."""
    state = hashlib.sha256()
    state.update(b"pe-recorder-cache-v1\n")
    comp_path = Path(compiler_bin)
    try:
        st = comp_path.stat()
        state.update(f"compiler:{comp_path.resolve()}:{st.st_size}:{st.st_mtime_ns}\n".encode())
    except OSError:
        state.update(f"compiler:{compiler_bin}\n".encode())
    state.update(f"std_store:{os.environ.get('BLOOD_STD_STORE', '')}\n".encode())
    state.update(f"web_sources:{web_source_digest}\n".encode())
    if link is not None:
        link_digest = getattr(link, "player_key", getattr(link, "digest", None))
        if not isinstance(link_digest, str) or not link_digest:
            return None
        state.update(f"link:{link_digest}\n".encode())
    rec_dir = Path(stage) / "targets/player-recorder"
    if rec_dir.is_dir():
        for folder, dirs, files in os.walk(rec_dir):
            dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d not in ("target", "tests"))
            here = Path(folder)
            for name in sorted(files):
                if name.startswith(".") or name.endswith("_tests.blood"):
                    continue
                p = here / name
                rel = p.relative_to(rec_dir).as_posix()
                state.update(f"rec:{rel}:{_sha256_bytes(p.read_bytes())}\n".encode())
    for rel in ("scripts/venom.pin", "scripts/wasm_stage.py"):
        p = Path(root) / rel
        if p.is_file():
            state.update(f"script:{rel}:{_sha256_bytes(p.read_bytes())}\n".encode())
    return state.hexdigest()


def _atomic_copy(src, dst, *, executable=False):
    dst = Path(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dst.parent) as pending:
        tmp = Path(pending) / dst.name
        shutil.copyfile(src, tmp)
        if executable and os.name != "nt":
            tmp.chmod(0o755)
        os.replace(tmp, dst)


def _build_recorder(root, compiler_bin, stage, recorder_out, store_args, web_source_digest, link, raw_out=None):
    use_cache = os.environ.get("PE_RECORDER_NO_CACHE", "0") != "1"
    cache_dir = Path(root) / "target/recorder-cache"
    digest = _recorder_digest(root, compiler_bin, stage, web_source_digest, link) if use_cache else None
    exe = ".exe" if os.name == "nt" else ""
    if use_cache and digest:
        cached = cache_dir / f"{digest}{exe}"
        receipt = cache_dir / f"{digest}.sha256"
        if cached.is_file() and receipt.is_file():
            try:
                raw = cached.read_bytes()
                if _sha256_bytes(raw) == receipt.read_text(encoding="utf-8").strip():
                    _atomic_copy(cached, recorder_out, executable=True)
                    return True
            except OSError:
                pass

    target_out = Path(raw_out) if raw_out is not None else Path(recorder_out)
    target_out.parent.mkdir(parents=True, exist_ok=True)
    run(
        [
            compiler_bin, "build", RECORDER_ENTRY,
            "--opt", "2", "--lto", "off", "--fp-strict",
            *store_args,
            "-o", str(target_out),
        ],
        stage,
    )
    release_env.cleanup_publish_locks(target_out)
    if target_out != Path(recorder_out):
        release_env.clone_file(target_out, recorder_out)
    if os.name != "nt" and Path(recorder_out).is_file():
        Path(recorder_out).chmod(0o755)
    if use_cache and digest and Path(recorder_out).is_file():
        cache_dir.mkdir(parents=True, exist_ok=True)
        cached = cache_dir / f"{digest}{exe}"
        receipt = cache_dir / f"{digest}.sha256"
        _atomic_copy(recorder_out, cached, executable=True)
        with tempfile.TemporaryDirectory(dir=cache_dir) as pending:
            tmp_r = Path(pending) / receipt.name
            tmp_r.write_text(_sha256_bytes(Path(recorder_out).read_bytes()) + "\n", encoding="utf-8")
            os.replace(tmp_r, receipt)
    return False


def _maybe_wasm_opt(wasm_path, *, threaded=False):
    """Binaryen's -Oz over the finished player, only with PE_WASM_OPT=1.

    Off by default, as it does not pay. Measured on 2026-12-31 (Binaryen 134, M2 Max, Chromium 147):
    8% fewer raw bytes, but 0.5% more after Brotli, 65 s more to build, 25 ms more CPU time in the
    first frame and up to 57% more in later ones. -O3 is no better.
    """
    if os.environ.get("PE_WASM_OPT", "0") != "1":
        return False
    wasm_opt = shutil.which("wasm-opt")
    if not wasm_opt:
        print("note: PE_WASM_OPT=1 set, but wasm-opt is not on PATH; skipping Binaryen pass", file=sys.stderr)
        return False
    wasm_path = Path(wasm_path)
    opt_out = wasm_path.with_name(wasm_path.stem + ".opt.wasm")
    cmd = [
        wasm_opt, "-Oz",
        "--strip-debug", "--strip-producers",
        "--enable-simd", "--enable-bulk-memory",
        "--enable-nontrapping-float-to-int", "--enable-sign-ext",
        "--enable-mutable-globals", "--enable-multivalue",
        "--enable-reference-types",
    ]
    if threaded:
        cmd.append("--enable-threads")
    cmd.extend([str(wasm_path), "-o", str(opt_out)])
    run(cmd, wasm_path.parent)
    os.replace(opt_out, wasm_path)
    return True


def build(root, database, output, threaded, compiler, *, direct=False, slot=None):
    if os.name == "nt":
        windows_build.job()
    else:
        import fcntl
    root = Path(root).resolve()
    database = Path(database).resolve()
    output = Path(output).resolve()
    database.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    # Venom reuses the recorded checkout while that directory still exists.
    # Release the database lock only after the old checkout is gone. Separate
    # caches publishing into the same destination need an output lock as well.
    lock_name = f".player-web-{slot}.lock" if slot else ".player-web.lock"
    locks = {database / lock_name, output.parent / f".{output.name}.publish.lock"}
    with ExitStack() as resources:
        for path in sorted(locks):
            lock = resources.enter_context(path.open("a+b"))
            if os.name == "nt":
                windows_build.lock(lock)
            else:
                fcntl.flock(lock, fcntl.LOCK_EX)
        link = None
        if os.environ.get("PE_LINK_GAME"):
            from link_game import Link, configured, lasting_sync
            link = configured()
        use_direct = bool(direct and link is None and (root / "workspace.blood").is_file())

        pending = Path(resources.enter_context(temporary_directory(dir=output.parent, prefix=".player-web.")))
        sources = {}
        if use_direct or link:
            tools_dir = (
                Path(resources.enter_context(temporary_directory(prefix="pe-wasm-threads-tools.")))
                if threaded else None
            )
        if use_direct:
            stage = root
            mark_root = root
        elif link:
            mark_root = None
            if os.name == "nt":
                windows_build.forget_killed_build(database / ".player-web.stage", [pending])
            # Compute stock engine source digests before link overlays pe-linked / pe-menu / game packages.
            generated = {"workspace.blood": WEB_WORKSPACE_BLOOD.encode("utf-8")}
            after_sync = None
            if isinstance(link, Link):
                sources = link.player_sources(root, player_sources.WEB_PLAYER)
                generated.update(link.overlay_files(root))
            else:
                sources = player_sources.digests(root, [player_sources.WEB_PLAYER])
                after_sync = link.install
            stage = resources.enter_context(
                lasting_sync(
                    root,
                    link,
                    "web-threaded" if threaded else "web",
                    _web_stage_entries(root),
                    generated=generated,
                    ignore_dirs=("target", ".git", ".cache"),
                    after_sync=after_sync,
                )
            )
        else:
            stage = Path(resources.enter_context(temporary_directory(prefix="pe-player-web-stage.")))
            mark_root = None
            tools_dir = stage
            if os.name == "nt":
                windows_build.forget_killed_build(database / ".player-web.stage", [stage, pending])
            prepare(root, stage)

        # The engine is marked with the same digest, so it can refuse a player that nobody built again.
        # Taken from the copy that is compiled, before a linked game joins it.
        sources = sources or player_sources.digests(stage, [player_sources.WEB_PLAYER])
        web_digest = sources[player_sources.WEB_PLAYER]
        # The object cache must live outside the staged checkout. The
        # compiler database, unlike the cache, records its input checkout.
        if link:
            # A --db associated with an existing stock checkout redirects
            # Venom away from our staged source. Keep linked projects local.
            compiler_db = stage / "target/linked-player-db"
            compiler_db.mkdir(parents=True, exist_ok=True)
            web_store_args = ["--db", str(compiler_db)]
            rec_store_args = ["--db", str(compiler_db.parent / (compiler_db.name + "-recorder"))]
        elif use_direct and slot:
            web_store_args = ["--slot", slot]
            rec_store_args = ["--slot", "recorder"]
        else:
            web_store_args = ["--db", str(database)]
            rec_store_args = ["--db", str(database.parent / (database.name + "-recorder"))]

        # Preserve a persistent un-mutated `.raw` `-o` path in direct mode so Venom's
        # `build_product_hit` fires in ~40 ms on 0-edit rebuilds instead of missing on output.
        if use_direct or link:
            raw_dir = stage / "target/wasm-raw" / output.name
            raw_dir.mkdir(parents=True, exist_ok=True)
            raw_wasm = raw_dir / "player_bg.raw.wasm"
            raw_recorder = raw_dir / (RECORDER_FILE.removesuffix(".exe") + ".raw" + (".exe" if os.name == "nt" else ""))
        else:
            raw_wasm = None
            raw_recorder = None

        wasm = pending / "player_bg.wasm"
        adapter = pending / "player.js"
        # player.js imports this sibling directly, even for a headless
        # display-policy test that never opens a video.
        video = pending / "video.mjs"
        shutil.copyfile(root / "web/video.mjs", video)
        from transfer import build as build_transfer
        decoder = pending / "transfer.wasm"
        recorder = pending / RECORDER_FILE

        def do_transfer():
            build_transfer(root, compiler[0], decoder)

        def do_recorder():
            _build_recorder(
                root, compiler[0], stage, recorder, rec_store_args, web_digest, link,
                raw_out=raw_recorder,
            )

        web_compiler = _with_linked_pkg_opt(compiler, link)

        def do_web():
            out_target = raw_wasm if raw_wasm is not None else wasm
            with disk_room.watched():
                run([*web_compiler, *web_store_args, "-o", str(out_target)], stage)
            release_env.cleanup_publish_locks(out_target)
            if raw_wasm is not None:
                release_env.clone_file(raw_wasm, wasm)

        can_parallel = (
            (use_direct or link is not None)
            and not threaded
            and os.environ.get("PE_WASM_PARALLEL", "1") != "0"
        )
        if can_parallel:
            saved_jobserver = os.environ.get("BLOOD_JOBSERVER")
            if os.name != "nt" and not saved_jobserver:
                os.environ["BLOOD_JOBSERVER"] = "1"
            try:
                with ThreadPoolExecutor(max_workers=3) as pool:
                    futs = [pool.submit(fn) for fn in (do_transfer, do_recorder, do_web)]
                    for fut in futs:
                        fut.result()
            finally:
                if os.name != "nt" and not saved_jobserver:
                    os.environ.pop("BLOOD_JOBSERVER", None)
        else:
            # Compile the bootstrap and recorder before configuring an atomics-only toolchain.
            # The transfer module has to run even when shared memory is unavailable.
            do_transfer()
            do_recorder()
            if threaded:
                cache_parent = database
                if use_direct and release_env._is_within(cache_parent, root):
                    cache_parent = release_env.blood_cache_dir(root=root)
                configure_threads(root, tools_dir, cache_parent)
            do_web()

        profile = [sys.executable, "-B", root / "scripts/wasm_profile.py", wasm]
        adapter.write_bytes(player_adapter(root, wasm, threaded))
        if threaded:
            profile.append("--threaded")
        run(profile, root)
        _maybe_wasm_opt(wasm, threaded=threaded)
        player_sources.mark(wasm, sources, mark_root)
        run([sys.executable, "-B", root / "scripts/release_env.py", "game", wasm], root)
        if link:
            link.verify_player(wasm)
        files = [decoder, recorder, wasm, video, adapter]
        if os.name == "nt":
            windows_build.publish(files, output)
            return windows_build.private_copy(output / wasm.name)
        for file in files:
            os.replace(file, output / file.name)
        # The analyzer holds exactly the inode we installed. Later builds can
        # publish immediately, even while Brotli is still reading this build.
        return (output / wasm.name).open("rb")


def interrupt(number, _frame):
    raise SystemExit(128 + number)


if __name__ == "__main__":
    # Windows has no hangup. Ctrl+Break is what one program can send another there.
    hangup = signal.SIGBREAK if os.name == "nt" else signal.SIGHUP
    for sig in (signal.SIGTERM, hangup, signal.SIGINT):
        signal.signal(sig, interrupt)
    if sys.argv[1] == "--custom-threads":
        # Custom players have a generated dependency set. Reuse the exact
        # atomics-enabled toolchain without replacing their workspace.
        db = Path(sys.argv[2]).resolve()
        with temporary_directory(prefix="pe-custom-web-threads.") as stage:
            # The CLI can keep its database below the generated workspace,
            # while Venom requires its separate object cache outside it.
            cache = Path(stage) if db.is_relative_to(Path.cwd()) else db
            configure_threads(ROOT, Path(stage), cache)
            with disk_room.watched():
                run(sys.argv[3:], Path.cwd())
        raise SystemExit(0)
    args = list(sys.argv[1:])
    direct_flag = False
    slot_name = None
    while args and args[0].startswith("--"):
        opt = args.pop(0)
        if opt == "--direct":
            direct_flag = True
        elif opt == "--slot":
            slot_name = args.pop(0)
        elif opt.startswith("--slot="):
            slot_name = opt.split("=", 1)[1]
        else:
            raise SystemExit(f"Unknown wasm_stage option: {opt}")
    out = Path(args[1])
    with build(
        ROOT,
        Path(args[0]),
        out,
        args[2] == "1",
        args[4:],
        direct=direct_flag,
        slot=slot_name,
    ) as player:
        if os.name == "nt":
            windows_build.become("node", "-", str(out / "player_bg.wasm"), args[3], player)
        os.set_inheritable(player.fileno(), True)
        os.execlp("node", "node", "-", str(out / "player_bg.wasm"), args[3], str(player.fileno()))
