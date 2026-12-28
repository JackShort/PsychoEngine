// Exercise the detached simulation ABI independently of browser scheduling.
// Pass a Rust city export's app-* directory, then a Venom app-* or a
// scripts/wasm.sh client directory. The blank template's orders do nothing.
// Use its empty source slot on the Venom side to isolate unlinked physics.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [root, client] = process.argv.slice(2)
const read = (dir, file) => readFileSync(resolve(dir, file))
async function load(dir) {
  const mod = await import(pathToFileURL(resolve(dir, 'player.js')))
  const wasm = mod.initSync({ module: read(dir, 'player_bg.wasm') })
  return { Game: mod.Game, e: wasm.exports }
}
const rust = await load(root)
const { Game, e } = await load(client)
const project = JSON.parse(read(root, 'world.json'))
const orders = read(root, 'orders.psbc')
assert.equal(project.scripts[project.game.rules], '')
assert.ok(project.scene.entities[0].components.Camera)
delete project.files

function fixture(actors, falling) {
  const w = { ...project, scene: { ...project.scene,
    entities: structuredClone(project.scene.entities.slice(0, actors + 1)) } }
  assert.equal(w.scene.entities.length, actors + 1)
  for (const [i, actor] of w.scene.entities.entries()) {
    if (!i) continue
    actor.components.Driver = {}
    if (i <= falling) actor.components.Body = {
      kind: 'dynamic', shape: { type: 'sphere', radius: 0.018 }, mask: 0, terrain: false,
    }
  }
  return JSON.stringify(w)
}

let states = 0, rejected = 0
function compare(actors, falling) {
  const world = fixture(actors, falling)
  const reference = new rust.Game(world, orders)
  const serial = new Game(world, new Uint8Array())
  const detached = new Game(world, new Uint8Array())
  const owner = detached._handle
  let job = e.pe_tick_begin(owner)
  const pending = []
  const queue = tick => {
    const row = e.pe_tick_record(owner, tick)
    assert.ok(row)
    pending.push(row)
    assert.equal(e.pe_tick_calculate(job, row), 1)
  }
  const check = tick => {
    const expected = reference.ledger()
    const digest = reference.digest()
    for (const game of [serial, detached]) {
      const label = [actors, falling, tick, game === serial ? 'serial' : 'detached'].join('/')
      assert.equal(game.tick(), tick, label)
      assert.equal(game.ledger(), expected, label + ' ledger')
      assert.equal(game.digest(), digest, label + ' digest')
    }
    states++
  }
  try {
    assert.ok(job)
    check(0)
    for (let tick = 1; tick <= 64; tick++) {
      if (tick === 17) {
        // Change the next command count after calculation. Reject the stale
        // tick and abandon its dependent rows before restarting the worker.
        for (const g of [reference, serial, detached]) assert.equal(g.controls('{"right":1}'), tick)
        assert.equal(e.pe_tick_publish(owner, pending.shift()), 0)
        rejected++
        assert.equal(detached.tick(), tick - 1)
        assert.equal(detached.ledger(), serial.ledger())
        while (pending.length) e.pe_tick_drop(pending.shift())
        e.pe_tick_close(job)
        job = e.pe_tick_begin(owner)
        assert.ok(job)
      }
      while (pending.length < 4) queue(tick + pending.length)
      reference.advance(1)
      serial.advance(1)
      assert.equal(e.pe_tick_publish(owner, pending.shift()), 1)
      check(tick)
    }
    assert.deepEqual(JSON.parse(detached.save()), JSON.parse(serial.save()))
  } finally {
    for (const row of pending) e.pe_tick_drop(row)
    if (job) e.pe_tick_close(job)
    for (const game of [reference, serial, detached]) game.free()
  }
}
for (const [actors, falling] of [[31, 0], [32, 0], [65, 3], [65, 65]]) compare(actors, falling)
console.log(JSON.stringify({ states, rejected }))
