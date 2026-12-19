// Compare rigid-body state digests from the native build with the same
// simulation compiled to plain WebAssembly and run single-threaded in Node.
// Build both first:
//   ./scripts/with-env cargo build --locked --release -p world --example physics_bench
//   ./scripts/with-env cargo build --locked --release -p world --example physics_portable --target wasm32-unknown-unknown
// Then: node tests/physics_portable.mjs [threads...]
import {execFileSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'

const root = new URL('..', import.meta.url).pathname
const native = `${root}target/release/examples/physics_bench`
const bytes = readFileSync(`${root}target/wasm32-unknown-unknown/release/examples/physics_portable.wasm`)
// A dependency links wasm-bindgen glue that physics never calls. Each import
// is a stub that fails the run if it is reached.
const module = new WebAssembly.Module(bytes)
const imports = {}
for (const {module: from, name} of WebAssembly.Module.imports(module)) {
  (imports[from] ||= {})[name] = () => { throw new Error(`physics called ${name}`) }
}
const instance = new WebAssembly.Instance(module, imports)
const names = ['boxes', 'spheres', 'chains', 'ragdolls', 'machines']
const cases = [
  ['boxes', 1024, 240], ['spheres', 1024, 240], ['chains', 1088, 240],
  ['ragdolls', 20, 600], ['ragdolls', 516, 240], ['machines', 500, 600],
]
const threads = process.argv.slice(2).length ? process.argv.slice(2) : ['1', '8']
let failed = false
for (const [name, bodies, ticks] of cases) {
  const wasm = BigInt.asUintN(64, instance.exports.digest(names.indexOf(name), bodies, ticks)).toString(16).padStart(16, '0')
  const row = {scene: name, bodies, ticks, wasm}
  for (const count of threads) {
    const out = execFileSync(native, [name, String(bodies), String(ticks)], {env: {...process.env, PHYSICS_THREADS: count}}).toString()
    row[`native${count}`] = /digest=([0-9a-f]{16})/.exec(out)?.[1] ?? out.trim()
    failed ||= row[`native${count}`] !== wasm
  }
  console.log(JSON.stringify(row))
}
assert(!failed, 'native and WebAssembly digests differ')
console.log('native and WebAssembly digests agree')
