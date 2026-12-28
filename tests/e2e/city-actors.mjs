// Use the two independently exported players and their real startup programs.
// Vary only the cast and the SDK declaration. Check the full serialized state,
// including its field order and float representation, before comparing digests.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

async function player(root, orders) {
  const dirs = readdirSync(root).filter(n => n.startsWith('app-'))
  assert.equal(dirs.length, 1)
  const app = resolve(root, dirs[0])
  const mod = await import(pathToFileURL(join(app, 'player.js')).href)
  mod.initSync({ module: readFileSync(join(app, 'player_bg.wasm')) })
  const world = JSON.parse(readFileSync(join(app, 'world.json'), 'utf8'))
  const code = readFileSync(join(app, orders))
  // The exported file table would shadow the inline project under test.
  delete world.files
  world.scene.entities.length = 1
  assert.ok(world.scene.entities[0].components.Camera)
  // The orders alone cannot provide a missing game.rules declaration.
  for (const scripts of [undefined, {}, { other: '' }]) {
    assert.throws(() => new mod.Game(JSON.stringify({ ...world, scripts }), code),
      /"rule":"script.missing","path":"game.rules","message":"Gameplay script is missing"/)
  }
  const game = { ...world.game }
  delete game.rules
  assert.throws(() => new mod.Game(JSON.stringify({ ...world, game }), code), /missing field `rules`/)
  function open(actors, sdk, budget) {
    const w = structuredClone(world)
    w.scene.entities.push(...actors)
    if (sdk) Object.assign(w.game.play.sdk, sdk)
    else delete w.game.play.sdk
    if (budget) w.game.budgets = { simulation: { sdkSlots: budget } }
    return new mod.Game(JSON.stringify(w), code)
  }
  return open
}

const rust = await player(process.argv[2], 'orders.psbc')
const venom = await player(process.argv[3], 'orders.venom')
const transform = { translation: [0, 8, 16], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }
const entity = (id, parts = {}, parent) => ({
  id, name: id, tags: [], parent, components: { Transform: transform, ...parts },
})
const driver = { Driver: {} }
const pool = { Driver: { pool: 'boxes' } }
const body = { Body: { kind: 'static', shape: { type: 'box', halfExtents: [1, 1, 1] } } }
const v1 = { version: 1 }, v2 = { version: 2 }
const parent = [entity('root'), entity('kid', driver, 'root')]
const pair = [entity('one', body), entity('two', driver)]
const count = n => ({ type: 'integer', default: n })
const checkpoints = [0, 1, 2, 120]
let matched = 0
function compare(name, actors, sdk, ticks = checkpoints, budget) {
  const a = rust(actors, sdk, budget), b = venom(actors, sdk, budget)
  try {
    for (const t of ticks) {
      for (const game of [a, b]) {
        if (t) game.advance(t - game.tick())
        assert.equal(game.tick(), t, name)
      }
      const label = name + ' at tick ' + t
      assert.equal(b.ledger(), a.ledger(), label + ' (ledger)')
      assert.equal(b.digest(), a.digest(), label + ' (digest)')
      const { scriptHeapBytes: rustHeap, ...expected } = JSON.parse(a.budgetTelemetry())
      const { scriptHeapBytes: venomHeap, ...actual } = JSON.parse(b.budgetTelemetry())
      assert.deepEqual(actual, expected, label + ' (usage, limits and warnings)')
      matched++
    }
  } finally {
    a.free?.()
    b.free?.()
  }
}

compare('camera only', [], v1)
compare('fixed scenery', [entity('post')], v1)
compare('driven', [entity('mover', driver)], v1)
compare('static body', [entity('platform', body)], v1)
compare('out of order slots', [entity('z', driver), entity('post'), entity('a', driver), entity('pool', pool)], v1)
compare('fixed parent', parent, v1)
compare('live hierarchy opt-in', parent, { ...v1, sceneGraph: true })
compare('live hierarchy', [entity('root'), entity('kid', {}, 'root')], v2)
compare('pooled subtree', [entity('a', {}, 'b'), entity('b', driver, 'z'), entity('z', pool)], v2)
compare('components', [entity('x', { Driver: { components: { Test: { n: 22, a: 4 } } } })],
  { ...v1, components: { Test: { type: 'object', properties: { n: count(2), a: count(1) } } } })
// The exported program targets v1 and contains no behavior implementation.
// Only exercise deserialization and startup for those two configurations.
compare('no SDK', [entity('mover', driver)], null, [0])
compare('binding startup', [entity('x', { Driver: { bindings: {
  rot: { module: 'rotator' }, idle: { module: 'rotator', disabled: true },
} } })], { ...v1, behaviors: { rotator: { script: 'game', version: 3 } } }, [0])
compare('at slot budget', [...pair, entity('post')], v1, checkpoints, 2)
for (const open of [rust, venom]) {
  assert.throws(() => open(pair, v1, 1), /simulation\.sdkSlots budget exceeded: observed 2 scripted slots, limit 1/)
}
console.log(JSON.stringify({ matched, budgetRejections: 2, scriptRejections: 8 }))
