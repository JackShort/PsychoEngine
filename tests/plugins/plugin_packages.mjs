// Replay a native recording in the exported WebAssembly player and compare the digests.
//   node tests/plugins/plugin_packages.mjs EXPORTED_APP RECORDING.json
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {exported} from './exported_game.mjs'
const [base, file] = process.argv.slice(2)
const recording = JSON.parse(readFileSync(file))
const {open} = await exported(base)
const game = await open()
game.reset(recording.seed,recording.seat)
for (const command of recording.inputs) game.command(JSON.stringify(command))
game.advance(recording.ticks)
assert.equal(game.digest(),recording.digest,'WebAssembly went another way than the native run')
for (const tick of [Math.floor(recording.ticks/2),1]) {
  game.seek(tick)
  assert.equal(game.tick(),tick)
  game.seek(recording.ticks)
  assert.equal(game.digest(),recording.digest,'after a seek to '+tick)
}
const other = await open()
other.restore(JSON.stringify(recording))
assert.equal(other.digest(),recording.digest,'after a restore')
console.log(recording.digest)
