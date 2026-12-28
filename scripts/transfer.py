"""Build the standalone, import-free Venom transfer decoder for static hosts."""
import base64
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import release_env


ROOT = Path(__file__).resolve().parents[1]


def build(root, compiler, destination):
    # Never inherit linked-game sources, the player's shared memory import
    # or its atomics flags. This module also runs before player startup.
    with tempfile.TemporaryDirectory(prefix="pe-transfer-") as tmp:
        stage = Path(tmp)
        (stage / "workspace.blood").write_text(
            'Workspace { members: ["pkg/*","packages/*","targets/*"] }\n')
        for path in ("pkg/brotli", "packages/pe-codec"):
            shutil.copytree(root / path, stage / path)
        shutil.copytree(root / "tools/transfer", stage / "targets/transfer")
        wasm = stage / "transfer.wasm"
        subprocess.run([compiler, "build", "transfer", "--emit", "cdylib", "--target",
                        "wasm32-unknown-unknown", "--opt", "3", "--lto", "thin",
                        "--fp-strict", "--db", str(stage / "db"), "-o", str(wasm)],
                       check=True, cwd=stage, stdin=subprocess.DEVNULL)
        release_env.verify(wasm)
        release_env.for_game(wasm)
        subprocess.run(["node", "-e", """
const m = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[1]))
const names = new Set(WebAssembly.Module.exports(m).map(x => x.name))
if (WebAssembly.Module.imports(m).length || WebAssembly.Module.customSections(m, 'name').length ||
    ['memory','blood_alloc','blood_free','pe_decode','pe_read','pe_release'].some(x=>!names.has(x)))
  throw Error('Invalid transfer Wasm ABI')
""", str(wasm)], check=True)
        src = (stage / "targets/transfer/adapter.mjs").read_bytes()
        if src.count(b"VENOM_TRANSFER_WASM") != 1:
            raise ValueError("missing decoder slot")
        data = src.replace(b"VENOM_TRANSFER_WASM", base64.b64encode(wasm.read_bytes()))
        destination.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=destination.parent) as pending:
            file = Path(pending) / destination.name
            file.write_bytes(data)
            os.replace(file, destination)


if __name__ == "__main__":
    dest = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/client/transfer.mjs"
    build(ROOT, os.environ["VENOM_BIN"], dest.resolve())
