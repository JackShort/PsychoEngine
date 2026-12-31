"""Build the standalone, import-free Venom transfer decoder for static hosts."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import release_env

if os.name == "nt":
    import windows_build
    from windows_build import temporary_directory
else:
    temporary_directory = tempfile.TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
INPUT_TREES = ("pkg/brotli", "packages/pe-codec", "tools/transfer")
INPUT_FILES = ("web/transfer.mjs", "scripts/transfer.py", "scripts/venom.pin")


def _wasm_env(root=ROOT):
    """Clean Wasm32 toolchain env: external 0700 BLOOD_CACHE_DIR, no host BLOOD_CPU."""
    env = dict(os.environ)
    env.pop("BLOOD_CPU", None)
    if env.get("BLOOD_DB") == "":
        env.pop("BLOOD_DB", None)
    # Never inherit an atomics-only cache or toolchain wrapper from PE_WEB_THREADS.
    raw_cache = env.get("BLOOD_CACHE_DIR", "")
    if raw_cache and Path(raw_cache).name.startswith("atomic-"):
        env.pop("BLOOD_CACHE_DIR", None)
    env["BLOOD_CACHE_DIR"] = str(release_env.blood_cache_dir(env, root=root))
    libllvm = release_env.discover_libllvm(env)
    if libllvm:
        env.setdefault("BLOOD_LIBLLVM", libllvm)
        if os.name == "nt":
            env.setdefault("BLOOD_LLVM_DLL", libllvm)
    return env


def run(command, cwd):
    env = _wasm_env(ROOT)
    if os.name != "nt":
        subprocess.run(command, check=True, cwd=cwd, env=env, stdin=subprocess.DEVNULL)
    else:
        saved = {k: os.environ.get(k) for k in ("BLOOD_CPU", "BLOOD_CACHE_DIR", "BLOOD_LIBLLVM", "BLOOD_LLVM_DLL", "BLOOD_DB")}
        try:
            os.environ.pop("BLOOD_CPU", None)
            if os.environ.get("BLOOD_DB") == "":
                os.environ.pop("BLOOD_DB", None)
            for k in ("BLOOD_CACHE_DIR", "BLOOD_LIBLLVM", "BLOOD_LLVM_DLL"):
                if k in env:
                    os.environ[k] = env[k]
            if code := windows_build.run(command, cwd):
                raise subprocess.CalledProcessError(code, command)
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v


def _sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def _input_digest(root, compiler):
    """Deterministic SHA-256 over transfer decoder sources, harness, and toolchain identity."""
    root = Path(root)
    state = hashlib.sha256()
    state.update(b"pe-transfer-cache-v1\n")
    comp_path = Path(compiler)
    try:
        st = comp_path.stat()
        state.update(f"compiler:{comp_path.resolve()}:{st.st_size}:{st.st_mtime_ns}\n".encode())
    except OSError:
        state.update(f"compiler:{compiler}\n".encode())
    store = os.environ.get("BLOOD_STD_STORE", "")
    state.update(f"std_store:{store}\n".encode())
    for rel in INPUT_FILES:
        p = root / rel
        if p.is_file():
            state.update(f"file:{rel}:{_sha256_bytes(p.read_bytes())}\n".encode())
    for tree in INPUT_TREES:
        base = root / tree
        if not base.is_dir():
            continue
        for folder, dirs, files in os.walk(base):
            dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d not in ("target", "tests"))
            here = Path(folder)
            for name in sorted(files):
                if name.startswith(".") or name.endswith("_tests.blood"):
                    continue
                p = here / name
                rel = p.relative_to(root).as_posix()
                state.update(f"tree:{rel}:{_sha256_bytes(p.read_bytes())}\n".encode())
    return state.hexdigest()


def _atomic_install(src, destination):
    destination = Path(destination)
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as pending:
        file = Path(pending) / destination.name
        shutil.copyfile(src, file)
        os.replace(file, destination)


def build(root, compiler, destination):
    root = Path(root)
    destination = Path(destination)
    use_cache = os.environ.get("PE_TRANSFER_NO_CACHE", "0") != "1"
    cache_dir = root / "target/transfer-cache"
    digest = _input_digest(root, compiler) if use_cache else None
    if use_cache and digest:
        cached = cache_dir / f"{digest}.wasm"
        receipt = cache_dir / f"{digest}.sha256"
        if cached.is_file() and receipt.is_file():
            raw = cached.read_bytes()
            if _sha256_bytes(raw) == receipt.read_text(encoding="utf-8").strip():
                _atomic_install(cached, destination)
                return

    # Never inherit linked-game sources, the player's shared memory import
    # or its atomics flags. This module also runs before player startup.
    with temporary_directory(prefix="pe-transfer-") as tmp:
        stage = Path(tmp)
        (stage / "workspace.blood").write_text(
            'Workspace { members: ["pkg/*","packages/*","targets/*"] }\n')
        for path in ("pkg/brotli", "packages/pe-codec"):
            shutil.copytree(root / path, stage / path)
        shutil.copytree(root / "tools/transfer", stage / "targets/transfer")
        wasm = stage / "transfer.wasm"
        run([compiler, "build", "transfer", "--emit", "cdylib", "--target",
             "wasm32-unknown-unknown", "--opt", "3", "--lto", "thin",
             "--fp-strict", "--db", str(stage / "db"), "-o", str(wasm)], stage)
        release_env.verify(wasm)
        release_env.for_game(wasm)
        if wasm.stat().st_size > 1_048_576:
            raise ValueError("oversized transfer.wasm")
        # Exercise the shipped binding, including its arity and memory checks.
        # An incomplete generated client must not replace an installed one.
        subprocess.run(["node", "--input-type=module", "-e", """
import { readFileSync } from "node:fs"
import { pathToFileURL } from "node:url"
const { bindTransfer } = await import(pathToFileURL(process.argv[1]))
const module = new WebAssembly.Module(readFileSync(process.argv[2]))
if (WebAssembly.Module.customSections(module, "name").length)
  throw Error("Unexpected debug section in transfer.wasm")
const unpack = bindTransfer(module)
const packed = new Uint8Array(Buffer.from("GzkA4KVAyPoQYISBRqpML78UaSyDcpEB","base64"))
const text = "compression algorithm transformation structured dictionary"
if (new TextDecoder().decode(unpack(packed,text.length)) !== text)
  throw Error("Invalid transfer.wasm decoder")
""", str(root / "web/transfer.mjs"), str(wasm)], check=True)
        if use_cache and digest:
            cache_dir.mkdir(parents=True, exist_ok=True)
            cached = cache_dir / f"{digest}.wasm"
            receipt = cache_dir / f"{digest}.sha256"
            _atomic_install(wasm, cached)
            with tempfile.TemporaryDirectory(dir=cache_dir) as pending:
                tmp_r = Path(pending) / receipt.name
                tmp_r.write_text(_sha256_bytes(wasm.read_bytes()) + "\n", encoding="utf-8")
                os.replace(tmp_r, receipt)
        _atomic_install(wasm, destination)


if __name__ == "__main__":
    dest = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/client/transfer.wasm"
    build(ROOT, os.environ["VENOM_BIN"], dest.resolve())
