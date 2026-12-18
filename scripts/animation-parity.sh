#!/bin/sh
# Run the animation parity example natively and as WebAssembly under Node,
# then require byte-identical reports. See docs/animation-graph.md.
set -eu
cd "$(dirname "$0")/.."
out=target/animation-parity
mkdir -p "$out"
./scripts/with-env cargo run --locked -q -p world --example animation_parity > "$out/native.txt"
./scripts/with-env cargo build --locked -q -p world --example animation_parity --target wasm32-unknown-unknown
# The example calls nothing from the host. The script runtime linked into
# the crate declares browser imports, which stay unused here and fail
# loudly if that ever changes.
node --input-type=module - target/wasm32-unknown-unknown/debug/examples/animation_parity.wasm > "$out/wasm.txt" <<'JS'
import fs from "node:fs"
const module = new WebAssembly.Module(fs.readFileSync(process.argv[2]))
const imports = {}
for (const {module: from, name} of WebAssembly.Module.imports(module)) {
  imports[from] ??= {}
  imports[from][name] = () => { throw new Error(`the run called the host import ${name}`) }
}
const {exports} = new WebAssembly.Instance(module, imports)
const length = exports.parity_run()
const bytes = new Uint8Array(exports.memory.buffer, exports.parity_report(), length)
process.stdout.write(new TextDecoder().decode(bytes) + "\n")
JS
if ! grep -q "^replay from 200 tick 300 state " "$out/native.txt"; then
  echo "animation parity: the native report is incomplete" >&2
  exit 1
fi
if cmp -s "$out/native.txt" "$out/wasm.txt"; then
  echo "animation parity: native and wasm32 agree on $(wc -l < "$out/native.txt" | tr -d ' ') checkpoints"
else
  echo "animation parity: native and wasm32 differ" >&2
  diff "$out/native.txt" "$out/wasm.txt" >&2 || true
  exit 1
fi
