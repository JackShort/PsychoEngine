// Exercise the exported player, including its actual tile loader and simulator.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const [app] = process.argv.slice(2)
const file = name => readFileSync(resolve(app, name))
const {initSync, Game, instantiateGameWasm} = await import(pathToFileURL(resolve(app, 'player.js')))
const player = new WebAssembly.Module(file('player_bg.wasm'))
assert.deepEqual(WebAssembly.Module.imports(player), [])
initSync({module: player})
const world = file('world.json').toString(), tiles = file('navigation.tiles'), code = file('orders.venom')
const gameFile = JSON.parse(file('manifest.json')).gameWasm
const broken = Buffer.from(tiles), stale = Buffer.from(tiles)
broken[broken.length - 1] ^= 1
stale[18] ^= 1

function counts(game) {
  const packed = BigInt.asUintN(64, game._wasm().pe_game_navigation_counts(game._handle))
  return [Number(packed & 0xffffffffn), Number(packed >> 32n)]
}

let digest
for (const [label, bytes] of [['warm', tiles], ['cold', null], ['damaged', broken], ['stale', stale]]) {
  const game = bytes ? Game.with_navigation(world, code, bytes) : new Game(world, code)
  try {
    if (gameFile) game.attachGameWasm(await instantiateGameWasm(file(gameFile)))
    game.advance(18)
    assert.equal(game.tick(), 18)
    const expected = label === 'warm' ? [2, 7] : [0, 9]
    assert.deepEqual(counts(game), expected, label)
    digest ??= game.digest()
    assert.equal(game.digest(), digest)
    const save = game.save()
    game.reset()
    game.advance(18)
    assert.deepEqual(counts(game), expected)
    assert.equal(game.digest(), digest)
    game.seek(0)
    game.seek(18)
    assert.equal(game.digest(), digest)
    game.restore(save)
    assert.equal(game.digest(), digest)
    assert.deepEqual(counts(game), expected)
  } finally {
    game.free()
  }
}
console.log(digest)
