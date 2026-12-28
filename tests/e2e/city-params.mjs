// Compare the exported engines through Game's public API. The same authored
// scene and inputs must survive a seek, including duplicate trigger names.
import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { spawnSync } from 'node:child_process'
import { resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const [rust, venom, option, target, load] = process.argv.slice(2)
const read = (root, path) => readFileSync(resolve(root, path))
const scene = JSON.parse(read(rust, 'world.json'))
assert.equal(scene.scripts[scene.game.rules], '')
scene.scene.entities = scene.scene.entities.slice(0, 2)
scene.scene.entities[1].components.Driver = {}
delete scene.files
scene.game.play.params = {
  power: { type: 'number', min: 0, max: 5, default: 1, description: 'power', writers: ['host', 'script'] },
  secret: { type: 'bool', default: false, writers: ['script'], slot: 0 },
  wind: { type: 'vec2', default: [0, 1], unit: 'm/s' },
  tint: { type: 'color', default: '#00ff00', slot: 7 },
}
scene.game.play.triggers = {
  door: { writers: ['host', 'sequence'], description: 'open' },
  lock: { writers: ['script'], slot: 0 },
}

async function exercise(root, mode, stress = '') {
  if (stress) {
    const count = stress === 'sparse' ? 1 : 64
    scene.game.play.params = {}
    scene.game.play.triggers = {}
    for (let i = 0; i < count; ++i) {
      scene.game.play.params['p' + i] = { type: 'number', default: 0, min: 0, max: 255 }
      scene.game.play.triggers['t' + i] = { writers: ['host'] }
    }
  }
  const module = await import(pathToFileURL(resolve(root, 'player.js')))
  const wasm = module.initSync({ module: read(root, 'player_bg.wasm') })
  const e = wasm.exports ?? wasm
  const game = new module.Game(JSON.stringify(scene),
    mode === 'rust' ? read(root, 'orders.psbc') : new Uint8Array())
  const readParams = () => JSON.parse(game.params())
  const describe = () => JSON.parse(game.describe_params())
  const report = []
  const check = () => {
    const { inputs, digest, seen } = JSON.parse(game.save())
    assert.match(digest, /^[a-f0-9]{64}$/)
    report.push({
      tick: game.tick(), inputs, digest, seen, values: readParams(), info: describe(),
      events: JSON.parse(game.events(0)).filter(x => x.kind.startsWith('trigger.'))
        .map(({ tick, kind, detail }) => ({ tick, kind, detail: JSON.parse(detail) })),
    })
  }
  let job
  function step(tick) {
    if (mode !== 'worker') return game.advance(1)
    const row = e.pe_tick_record(game._handle, tick)
    assert.ok(row)
    assert.equal(e.pe_tick_calculate(job, row), 1)
    assert.equal(e.pe_tick_publish(game._handle, row), 1)
  }
  try {
    if (mode === 'worker') {
      job = e.pe_tick_begin(game._handle)
      assert.ok(job)
    }
    if (stress) {
      const names = stress === 'sparse' ? 1 : 64
      const block = 50
      const samples = []
      const value = Array.from({ length: 256 }, (_, i) => String(i))
      // Touch each declared slot during warmup. Keep request volume, replay
      // length and measurement windows fixed across declaration counts.
      for (let j = -4; j < 36; ++j) {
        const at = performance.now()
        for (let i = 0; i < block; ++i) {
          const tick = (j + 4) * block + i + 1
          const slot = tick % names
          assert.equal(game.set_param('p' + slot, value[tick & 255]), tick)
          assert.equal(game.trigger('t' + slot, value[tick & 255]), tick)
          step(tick)
        }
        const us = (performance.now() - at) * 1000 / block
        if (j >= 0) samples.push({ us, bytes: e.memory.buffer.byteLength })
      }
      const { digest, seen, inputs } = JSON.parse(game.save())
      assert.equal(inputs.length, 4000)
      assert.equal(game.tick(), 2000)
      const end = readParams()
      assert.equal(Object.values(end.triggers).reduce((s, t) => s + t.count, 0), 2000)
      return { mode, stress, samples, end, digest, seen }
    }
    check()
    const initial = game.save()
    for (const [name, value] of [['power', '6'], ['wind', '[true,1]'], ['secret', 'true'], ['absent', '1']]) {
      assert.throws(() => game.set_param(name, value))
      assert.throws(() => game.set_param_preview(name, value))
    }
    for (const [name, detail] of [['lock', 'null'], ['missing', '{}'], ['door', JSON.stringify('x'.repeat(1023))]]) {
      assert.throws(() => game.trigger(name, detail))
    }
    assert.equal(game.save(), initial)
    assert.equal(game.set_param('power', '2.5'), 1)
    assert.equal(game.set_param('wind', '[-2,1.5]'), 1)
    assert.equal(game.trigger('door', '{"key":2}'), 1)
    assert.equal(game.trigger('door', 'null'), 1)
    assert.equal(describe().params.power.pending, 2.5)
    assert.equal(readParams().params.power.value, 1)
    check()
    const pending = game.save()
    game.set_param_preview('power', '0.25')
    assert.equal(game.save(), pending)
    check()
    step(1)
    assert.equal(readParams().params.power.source, 'preview')
    assert.equal(readParams().triggers.door.count, 2)
    check()
    game.clear_param_preview('')
    assert.equal(readParams().params.power.value, 2.5)
    check()
    assert.equal(game.trigger('door', '[1,2,3]'), 2)
    assert.equal(game.set_param('power', '4'), 2)
    step(2)
    check()
    assert.equal(readParams().triggers.door.count, 3)
    if (job) {
      e.pe_tick_close(job)
      job = null
    }
    game.seek(1)
    assert.equal(readParams().triggers.door.count, 2)
    check()
    game.seek(2)
    assert.equal(readParams().triggers.door.count, 3)
    check()
    game.seek(1)
    assert.equal(game.set_param('power', '0'), 2)
    game.advance(1)
    assert.equal(readParams().triggers.door.count, 2)
    assert.equal(readParams().params.power.value, 0)
    check()
    const branch = game.save()
    game.set_param_preview('power', '0.25')
    game.restore(branch)
    assert.equal(readParams().params.power.value, 0)
    assert.equal(readParams().triggers.door.count, 2)
    check()
    // Regenerating param-1-0 must replace the abandoned branch even if its
    // first instruction was also a write to power with a different value.
    game.seek(0)
    assert.equal(game.set_param('power', '3'), 1)
    game.advance(1)
    assert.equal(readParams().params.power.value, 3)
    assert.equal(readParams().triggers.door.count, 0)
    check()
    game.set_param_preview('power', '0.25')
    game.reset(1, 0)
    assert.equal(readParams().params.power.value, 1)
    assert.equal(game.tick(), 0)
    check()
    return report
  } finally {
    if (job) e.pe_tick_close(job)
    game.free()
  }
}

if (option === '--sample') {
  console.log(JSON.stringify(await exercise(target === 'rust' ? rust : venom, target, load)))
} else if (option === '--bench') {
  const runs = []
  for (const stress of ['sparse', 'dense']) {
    let reference
    const order = ['rust', 'serial', 'worker', 'worker', 'serial', 'rust']
    for (const route of order) {
      const proc = spawnSync(process.execPath, [fileURLToPath(import.meta.url), rust, venom, '--sample', route, stress],
        { encoding: 'utf8', timeout: 120000 })
      if (proc.status !== 0) throw new Error(proc.error?.message ?? proc.stderr)
      const { samples, ...result } = JSON.parse(proc.stdout)
      const { mode, ...state } = result
      reference ??= state
      assert.deepEqual(state, reference, mode + ' state')
      const med = samples.map(s => s.us).sort((a, b) => a - b)[samples.length / 2]
      console.log(stress, route, med.toFixed(2), (samples.at(-1).bytes / 1048576).toFixed(2))
      runs.push({ ...result, samples })
    }
  }
  writeFileSync(target, JSON.stringify({ node: process.version, arch: process.arch, runs }))
} else {
  const reference = await exercise(rust, 'rust')
  for (const path of ['serial', 'worker']) assert.deepEqual(await exercise(venom, path), reference, path)
  console.log(JSON.stringify({ checkpoints: reference.length, routes: 3, triggers: reference[5].events.length }))
}
