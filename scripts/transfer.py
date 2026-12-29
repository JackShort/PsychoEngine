"""Build the standalone, import-free Venom transfer decoder for static hosts."""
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


def run(command, cwd):
    if os.name != "nt":
        subprocess.run(command, check=True, cwd=cwd, stdin=subprocess.DEVNULL)
    elif code := windows_build.run(command, cwd):
        raise subprocess.CalledProcessError(code, command)


def build(root, compiler, destination):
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
        destination.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=destination.parent) as pending:
            file = Path(pending) / destination.name
            shutil.copyfile(wasm, file)
            os.replace(file, destination)


if __name__ == "__main__":
    dest = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/client/transfer.wasm"
    build(ROOT, os.environ["VENOM_BIN"], dest.resolve())
