import { initSync, Game } from '../../target/client/player.js'
import fs from 'node:fs'
import assert from 'node:assert/strict'
const base = process.argv[2] || 'target/demo'
const read = name => fs.readFileSync(base+'/'+name)
const {memory} = initSync({module:fs.readFileSync('target/client/player_bg.wasm')})
const g = new Game(read('world.json').toString(), read('orders.psbc'))
const t0 = performance.now()
g.advance(36000)
const {simulation, digest, tick, outcome} = JSON.parse(g.status())
const elapsed = performance.now()-t0
console.log({simulation,digest,tick,outcome,elapsed,msPerTick:elapsed/tick,MiB:memory.buffer.byteLength/1048576})
const expected=JSON.parse(read('expected.json'))
assert.equal(digest, expected.status.digest)
assert.equal(simulation,expected.status.simulation)
const original=g.save()
for (const t of [3284, 2001, 241]) {
  g.seek(t)
  assert.equal(g.tick(), t)
  g.seek(tick)
  assert.equal(g.digest(),digest)
}
g.restore(JSON.stringify(expected.recording))
assert.deepEqual(JSON.parse(g.save()),JSON.parse(original))
console.log("Native Rust and WebAssembly matched. Rewind, seek and cross-target restore passed.")
