// Exercise the detached simulation ABI independently of browser scheduling.
// Pass a Rust city export's app-* directory, then a Venom app-* or a
// scripts/wasm.sh client directory. The blank template's orders do nothing.
// Use its empty source slot on the Venom side to isolate unlinked physics.
import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { performance } from 'node:perf_hooks'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [root, client, option, target, scenario] = process.argv.slice(2)
const read = (dir, file) => readFileSync(resolve(dir, file))
async function load(dir) {
  const mod = await import(pathToFileURL(resolve(dir, 'player.js')))
  const wasm = mod.initSync({ module: read(dir, 'player_bg.wasm') })
  return { Game: mod.Game, e: wasm.exports ?? wasm }
}
const rust = option === '--sample' && target !== 'rust' ? null : await load(root)
const { Game, e } = option === '--sample' && target === 'rust' ? rust : await load(client)
const project = JSON.parse(read(root, 'world.json'))
const orders = read(root, 'orders.psbc')
assert.equal(project.scripts[project.game.rules], '')
assert.ok(project.scene.entities[0].components.Camera)
delete project.files

function fixture(actors, bodies, kind = 'dynamic', moving = 0) {
  const w = { ...project, scene: { ...project.scene,
    entities: structuredClone(project.scene.entities.slice(0, actors + 1)) } }
  assert.equal(w.scene.entities.length, actors + 1)
  for (const [i, actor] of w.scene.entities.entries()) {
    if (!i) continue
    actor.components.Driver = {}
    if (i <= bodies) actor.components.Body = {
      kind: i <= moving ? 'dynamic' : kind, shape: { type: 'sphere', radius: 0.018 }, mask: 0, terrain: false,
    }
  }
  return JSON.stringify(w)
}

function budget(game) {
  const { scriptHeapBytes, ...report } = JSON.parse(game.budgetTelemetry())
  return report
}

function compareLimits() {
  // Three static bodies. Only an explicit true makes a static one a
  // recipient. Silence another driver without removing its scripted slot.
  const w = JSON.parse(fixture(8, 3, 'static'))
  w.scene.entities[1].components.Driver.receive = true
  w.scene.entities[6].components.Driver.receive = false
  w.game.budgets = {
    simulation: { sdkSlots: 8, actorChanges: 2 }, world: { bodies: 3 },
    rendering: { tier: 'high' },
  }
  for (const limit of [5, 4]) {
    w.game.budgets.simulation.receivingActors = limit
    const raw = JSON.stringify(w)
    const reference = new rust.Game(raw, orders)
    const serial = new Game(raw, new Uint8Array())
    try {
      assert.deepEqual(budget(serial), budget(reference), 'configured opening limits')
      if (limit === 5) {
        for (const game of [reference, serial]) game.advance(1)
        const expected = budget(reference)
        assert.equal(expected.simulation.receivingActors.current, limit)
        assert.ok(expected.warnings.length >= 3)
        assert.ok(expected.webPortabilityWarnings.length)
        assert.deepEqual(budget(serial), expected, 'configured warning thresholds')
      } else {
        for (const game of [reference, serial]) {
          for (let i = 0; i < 10; i++)
            game.command(JSON.stringify({ action: 'input', seat: 0, tick: 1, id: 'p' + i, input: {} }))
          const before = game.ledger()
          for (let attempt = 0; attempt < 2; attempt++) {
            assert.throws(() => game.advance(1), /simulation\.receivingActors budget exceeded/)
            const error = JSON.parse(game.status()).error
            assert.match(error, /^gameplay tick 1 stopped before commit:/)
            assert.match(error, /\[input p0,p1,p2,p3,p4,p5,p6,p7, 10 total\]$/)
          }
          assert.equal(game.tick(), 0)
          assert.equal(game.ledger(), before)
        }
        assert.equal(JSON.parse(serial.status()).error, JSON.parse(reference.status()).error)
        assert.deepEqual(budget(serial), budget(reference), 'rejected tick')
      }
    } finally {
      reference.free()
      serial.free()
    }
  }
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
    const expectedBudget = budget(reference)
    const hud = JSON.parse(reference.hud())
    const status = JSON.parse(reference.status())
    for (const game of [serial, detached]) {
      const label = [actors, falling, tick, game === serial ? 'serial' : 'detached'].join('/')
      assert.equal(game.tick(), tick, label)
      assert.equal(game.ledger(), expected, label + ' ledger')
      assert.equal(game.digest(), digest, label + ' digest')
      assert.deepEqual(budget(game), expectedBudget, label + ' budget telemetry')
      const actualHud = JSON.parse(game.hud(false))
      for (const [key, value] of Object.entries(hud))
        assert.deepEqual(actualHud[key], value, label + ' HUD ' + key)
      const actualStatus = JSON.parse(game.status())
      for (const [key, value] of Object.entries(status)) {
        // Rules fingerprints describe different source languages. Rust's
        // VM heap and Venom's retained host payload use different scopes.
        if (key === 'simulation') {
          assert.match(actualStatus.simulation, /^[a-f0-9]{64}$/)
          continue
        }
        if (key === 'script') {
          assert.equal(actualStatus.script.calls, value.calls, label + ' calls')
          assert.equal(actualStatus.script.requests, value.requests, label + ' requests')
          assert.equal(actualStatus.scriptHeapScope, 'hostPayloadBytes')
          assert.ok(Number.isSafeInteger(actualStatus.script.heap) && actualStatus.script.heap > 0)
          assert.equal(JSON.parse(game.budgetTelemetry()).scriptHeapBytes, actualStatus.script.heap)
          continue
        }
        assert.deepEqual(actualStatus[key], value, label + ' status ' + key)
      }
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
    while (pending.length) e.pe_tick_drop(pending.shift())
    e.pe_tick_close(job)
    job = null
    for (const g of [reference, serial, detached]) {
      assert.throws(() => g.reset(2, 1), /invalid seat/)
      assert.equal(g.tick(), 64)
      g.reset(2, 255)
    }
    check(0)
  } finally {
    for (const row of pending) e.pe_tick_drop(row)
    if (job) e.pe_tick_close(job)
    for (const game of [reference, serial, detached]) game.free()
  }
}
// --bench report.json runs the three paths in fresh processes. Isolate the
// cost of making and publishing a tick. Worker sleep, scheduling and draws
// need separate end-to-end tests in a threaded player.
// Keep the roster size fixed. Isolate pose-only, quiescent, sparse motion
// and dense motion costs. Falling bodies have no contacts or terrain.
const fixtures = {
  actors: [0, 'kinematic'],
  stationary: [1000, 'kinematic'],
  sparse: [1000, 'kinematic', 50],
  falling: [1000, 'dynamic', 1000],
}
function sample(mode, name) {
  const [bodies, kind, moving = 0] = fixtures[name]
  const world = fixture(1000, bodies, kind, moving)
  const bytes = () => e.memory.buffer.byteLength
  const initial = bytes()
  const started = performance.now()
  const game = new Game(world, mode === 'rust' ? orders : new Uint8Array())
  const handle = game._handle
  let job = mode === 'worker' ? e.pe_tick_begin(handle) : null
  if (mode === 'worker') assert.ok(job)
  const startupMs = performance.now() - started
  const opened = bytes()
  function tick(i) {
    if (!job) return game.advance(1)
    const row = e.pe_tick_record(handle, i)
    if (!row || e.pe_tick_calculate(job, row) !== 1 || e.pe_tick_publish(handle, row) !== 1)
      throw new Error('detached tick failed at ' + i)
  }
  try {
    const warmup = 200, count = 1800
    for (let i = 1; i <= warmup; i++) tick(i)
    const warmed = bytes()
    const samples = new Float64Array(count)
    for (let i = 0; i < count; i++) {
      const start = performance.now()
      tick(warmup + i + 1)
      samples[i] = performance.now() - start
    }
    const final = bytes()
    assert.equal(game.tick(), warmup + count)
    if (job) {
      e.pe_tick_close(job)
      job = null
    }
    const digest = game.digest(), ledger = hash(game.ledger())
    const seeks = []
    // Restore a retained boundary, an earlier tick, a non-boundary tick
    // and the opening. Finish by replaying through the final state.
    for (const tick of [1920, 480, 1985, 120, 0, 2000]) {
      const start = performance.now()
      game.seek(tick)
      const ms = performance.now() - start
      assert.equal(game.tick(), tick)
      seeks.push({ tick, ms, digest: game.digest(), ledger: hash(game.ledger()) })
    }
    assert.equal(seeks.at(-1).digest, digest)
    assert.equal(seeks.at(-1).ledger, ledger)
    const sorted = samples.slice().sort()
    const percentile = p => sorted[Math.ceil(count * p) - 1]
    return {
      mode, name, actors: 1000, bodies, moving, warmup, count, startupMs, p50: percentile(.5), p95: percentile(.95),
      p99: percentile(.99), memoryBytes: { initial, opened, warmed, final },
      digest, ledger, seeks, samplesMs: [...samples],
    }
  } finally {
    if (job) e.pe_tick_close(job)
    game.free()
  }
}
function hash(bytes) {
  return createHash('sha256').update(bytes).digest('hex')
}
function benchmark(output) {
  assert.ok(output, 'provide a new JSON output path')
  const report = { node: process.version, arch: process.arch, platform: process.platform,
    rust: hash(read(root, 'player_bg.wasm')), venom: hash(read(client, 'player_bg.wasm')),
    scene: hash(read(root, 'world.json')), orders: hash(orders), runs: [] }
  for (const n of Object.keys(fixtures)) {
    let reference
    for (const mode of ['rust', 'serial', 'worker', 'worker', 'serial', 'rust']) {
      const child = spawnSync(process.execPath, [process.argv[1], root, client, '--sample', mode, String(n)],
        { encoding: 'utf8', timeout: 180000 })
      if (child.status !== 0) throw new Error(child.error?.message ?? (child.stderr || child.stdout))
      const result = JSON.parse(child.stdout)
      if (!reference) reference = result
      assert.equal(result.digest, reference.digest, mode + ' digest, bodies ' + n)
      assert.equal(result.ledger, reference.ledger, mode + ' ledger, bodies ' + n)
      for (const [i, seek] of result.seeks.entries()) {
        assert.equal(seek.digest, reference.seeks[i].digest, mode + ' digest at ' + seek.tick)
        assert.equal(seek.ledger, reference.seeks[i].ledger, mode + ' ledger at ' + seek.tick)
      }
      report.runs.push(result)
    }
  }
  writeFileSync(output, JSON.stringify(report) + '\n', { flag: 'wx' })
}
if (option === '--sample') {
  console.log(JSON.stringify(sample(target, scenario)))
} else {
  for (const [actors, falling] of [[31, 0], [32, 0], [65, 3], [65, 65]]) compare(actors, falling)
  compareLimits()
  if (option === '--bench') benchmark(target)
  console.log(JSON.stringify({ states, rejected }))
}
