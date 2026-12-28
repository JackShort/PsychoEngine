// Verify the sealed game module directly on Wasm, including a save inside the hold.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const [app, record] = process.argv.slice(2)
const read = name => fs.readFileSync(path.join(app, name))
const {initSync, Game, instantiateGameWasm} = await import(pathToFileURL(path.resolve(app, 'player.js')))
initSync({module: read('player_bg.wasm')})
const game = new Game(read('world.json').toString(), read('orders.venom'))
const recording = JSON.parse(fs.readFileSync(record))
const manifest = JSON.parse(read('manifest.json'))
game.attachGameWasm(await instantiateGameWasm(read(manifest.gameWasm)))
try {
  game.reset(recording.seed, recording.seat)
  for (const command of recording.inputs) game.command(JSON.stringify(command))
  const views = []
  let saved
  for (const tick of [30, 143, 263, 341]) {
    game.advance(tick - game.tick())
    const state = JSON.parse(game.playState())
    const camera = JSON.parse(game.game_camera(1))
    views.push({tick, digest: game.digest(), state, eye: camera.eye})
    if (tick === 143) saved = game.save()
  }
  const [first, middle, last, end] = views
  for (const view of [first, middle, last]) {
    assert.equal(view.state.frame, 22)
    assert.equal(view.state.paused, true)
    assert(view.state.moving > 0)
    assert.equal(view.state.moving, first.state.moving)
    assert.equal(view.state.seen, first.state.seen)
  }
  assert(first.eye[0] < middle.eye[0] && middle.eye[0] < last.eye[0])
  assert.equal(last.state.busy, true)
  assert.equal(end.state.paused, false)
  assert.equal(end.state.frame, 100)
  assert(end.state.seen > last.state.seen)
  assert.equal(end.digest, recording.digest)
  game.restore(saved)
  assert.equal(game.digest(), middle.digest)
  game.advance(end.tick - middle.tick)
  assert.equal(game.digest(), end.digest)
  game.seek(0)
  game.advance(end.tick)
  assert.equal(game.digest(), end.digest)
  console.log('Live collapse, camera motion, restore and replay', JSON.stringify(views))
} finally {
  game.free()
}
