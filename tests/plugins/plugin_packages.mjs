// Replay a native recording in the exported WebAssembly player and compare the digests.
//   node tests/plugins/plugin_packages.mjs EXPORTED_APP RECORDING.json
import assert from 'node:assert/strict'
import {existsSync,readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const [base, file] = process.argv.slice(2)
const read = name => readFileSync(resolve(base,name))
const {initSync, Game} = await import(pathToFileURL(resolve(base,'player.js')).href)
initSync({module:read('player_bg.wasm')})
const recording = JSON.parse(readFileSync(file))
const ordersFile = existsSync(resolve(base,'orders.venom')) ? 'orders.venom' : 'orders.psbc'
const open = () => new Game(read('world.json').toString(),read(ordersFile))
const game = open()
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
const other = open()
other.restore(JSON.stringify(recording))
assert.equal(other.digest(),recording.digest,'after a restore')
console.log(recording.digest)
