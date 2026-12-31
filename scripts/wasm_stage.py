"""Stage only the freestanding player dependencies and publish the linked player."""
from contextlib import ExitStack
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

import player_sources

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


def prepare(root, stage):
    (stage / "workspace.blood").write_text(
        'Workspace { members: ["pkg/*", "packages/*", "plugins/*", "targets/*"] }\n'
    )
    # What the manifests link, and nothing else. A list by hand would miss the next package.
    folders = {p.relative_to(root).as_posix() for p in player_sources.linked(root, RECORDER)}
    for path in ["pkg", *sorted(p for p in folders if not p.startswith("pkg/"))]:
        shutil.copytree(root / path, stage / path, symlinks=True)
    for path in player_sources.PINS[player_sources.WEB_PLAYER]:
        (stage / path).parent.mkdir(exist_ok=True)
        shutil.copyfile(root / path, stage / path)


def wait(command, cwd):
    child = subprocess.Popen(command, cwd=cwd, stdin=subprocess.DEVNULL, start_new_session=True)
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
    code = windows_build.run(command, cwd) if os.name == "nt" else wait(command, cwd)
    if code:
        raise SystemExit(code if code > 0 else 128 - code)


def configure_threads(root, stage, database):
    # Every support object and LTO shard must agree on atomics. Keep the
    # objects out of the ordinary freestanding build cache, including when
    # only the platform support or its compiler ABI guard has changed.
    import hashlib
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
    os.environ.update(
        BLOOD_CC=str(wrappers[0]), BLOOD_WASM_LD=str(wrappers[1]),
        PE_THREAD_CC=cc, PE_THREAD_LD=ld,
        BLOOD_CACHE_DIR=str(database / ("atomic-" + version.hexdigest()[:16])),
    )


def build(root, database, output, threaded, compiler):
    if os.name == "nt":
        windows_build.job()
    else:
        import fcntl
    database = database.resolve()
    output = output.resolve()
    database.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    # Venom reuses the recorded checkout while that directory still exists.
    # Release the database lock only after the old checkout is gone. Separate
    # caches publishing into the same destination need an output lock as well.
    locks = {database / ".player-web.lock", output.parent / f".{output.name}.publish.lock"}
    with ExitStack() as resources:
        for path in sorted(locks):
            lock = resources.enter_context(path.open("a+b"))
            if os.name == "nt":
                windows_build.lock(lock)
            else:
                fcntl.flock(lock, fcntl.LOCK_EX)
        stage = Path(resources.enter_context(temporary_directory(prefix="pe-player-web-stage.")))
        pending = Path(resources.enter_context(temporary_directory(dir=output.parent, prefix=".player-web.")))
        if os.name == "nt":
            windows_build.forget_killed_build(database / ".player-web.stage", [stage, pending])
        prepare(root, stage)
        # The engine is marked with the same digest, so it can refuse a player that nobody built again.
        # Taken from the copy that is compiled, before a linked game joins it.
        sources = player_sources.digests(stage, [player_sources.WEB_PLAYER])
        # The object cache must live outside the staged checkout. The
        # compiler database, unlike the cache, records its input checkout.
        compiler_db = database
        link = None
        if os.environ.get("PE_LINK_GAME"):
            from link_game import configured
            link = configured()
            link.install(stage)
            # A --db associated with an existing stock checkout redirects
            # Venom away from our staged source. Keep linked projects local.
            compiler_db = stage / "target/linked-player-db"
            compiler_db.mkdir(parents=True)
        wasm = pending / "player_bg.wasm"
        adapter = pending / "player.js"
        shutil.copyfile(root / "web/player.mjs", adapter)
        # player.js imports this sibling directly, even for a headless
        # display-policy test that never opens a video.
        video = pending / "video.mjs"
        shutil.copyfile(root / "web/video.mjs", video)
        # Compile the bootstrap before configuring an atomics-only toolchain.
        # The transfer module has to run even when shared memory is unavailable.
        from transfer import build as build_transfer
        decoder = pending / "transfer.wasm"
        build_transfer(root, compiler[0], decoder)
        recorder = pending / RECORDER_FILE
        native = compiler_db.parent / (compiler_db.name + "-recorder")
        run([compiler[0], "build", RECORDER_ENTRY, "--opt", "2", "--db", str(native), "-o", str(recorder)], stage)
        if threaded:
            configure_threads(root, stage, database)
        run([*compiler, "--db", str(compiler_db), "-o", str(wasm)], stage)
        player_sources.mark(wasm, sources, None)
        profile = [sys.executable, "-B", root / "scripts/wasm_profile.py", wasm]
        if threaded:
            from wasm_profile import thread_pages
            pages = thread_pages(wasm.read_bytes())
            profile.append("--threaded")
            with adapter.open("ab") as f:
                f.write(b"\n// pe-web-threads: 1 (packaged separately via PE_WEB_THREADS=1)\n"
                        b"export const PE_WEB_THREADS = true\n")
                f.write(f"const PE_SHARED_MIN = {pages}\n".encode())
                f.write((root / "web/thread-player.mjs").read_bytes())
        run(profile, root)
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
            run(sys.argv[3:], Path.cwd())
        raise SystemExit(0)
    out = Path(sys.argv[2])
    with build(ROOT, Path(sys.argv[1]), out, sys.argv[3] == "1", sys.argv[5:]) as player:
        if os.name == "nt":
            windows_build.become("node", "-", str(out / "player_bg.wasm"), sys.argv[4], player)
        os.set_inheritable(player.fileno(), True)
        os.execlp("node", "node", "-", str(out / "player_bg.wasm"), sys.argv[4], str(player.fileno()))
