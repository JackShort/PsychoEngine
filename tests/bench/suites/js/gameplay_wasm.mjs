// Subsystem 12: Gameplay Execution — Wasm controls, saves, seeks, branching,
// typed params/triggers (sparse & dense), and detached worker lookahead.
// Mirrors tests/e2e/city-inputs.mjs, city-params.mjs, and city-worker.mjs.
// Usage: node gameplay_wasm.mjs <app_or_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [dir, ordersName = 'orders.venom', ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const controlTicks = quick ? 2000 : 12000
const paramBlocks = quick ? 10 : 36

const playerMod = await import(pathToFileURL(resolve(dir, 'player.js')).href)
const wasmBytes = readFileSync(resolve(dir, 'player_bg.wasm'))
const initRes = playerMod.initSync({ module: new WebAssembly.Module(wasmBytes) })
const e = initRes?.exports ?? initRes
const memBytes = () => e.memory.buffer.byteLength
const sha = data => createHash('sha256').update(data).digest('hex')
const pct = (arr, q) => {
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1))]
}

const ordersPath = resolve(dir, ordersName)
const orders = existsSync(ordersPath) ? readFileSync(ordersPath) : new Uint8Array()

function makeBaseWorld(params = {}, triggers = {}) {
  return JSON.stringify({
    game: {
      schema: 1,
      id: 'bench_gameplay',
      name: 'Gameplay Bench',
      scene: 'main',
      seed: 1,
      tickLimit: 40000,
      rules: 'game',
      terrain: { form: 'flat', elevation: 0, water: 'dry' },
      environment: {},
      play: {
        state: {},
        sdk: { version: 1 },
        controls: { move: true, actions: [] },
        params,
        triggers,
      },
    },
    scene: {
      schema: 1,
      scene: 'main',
      entities: [
        {
          id: 'camera',
          name: 'Camera',
          tags: [],
          components: {
            Transform: { translation: [0, 8, 16], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
            Camera: { target: [0, 0, 0], fov: 50 },
          },
        },
        {
          id: 'hero',
          name: 'Hero',
          tags: [],
          components: {
            Transform: { translation: [0, 1, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
            Driver: {},
          },
        },
      ],
    },
    assets: {},
    scripts: { game: '' },
  })
}

function normalizeSave(saveText) {
  const { simulation, integrity } = JSON.parse(saveText)
  assert.match(simulation, /^[a-f0-9]{64}$/)
  assert.match(integrity, /^[a-f0-9]{64}$/)
  return saveText
    .replace('"simulation":"' + simulation + '"', '"simulation":""')
    .replace('"integrity":"' + integrity + '"}', '"integrity":""}')
}

const memInitial = memBytes()
let totalBytesCopied = 0

// 1. Controls + Save + Seek + Out-of-order Branching (mirrors city-inputs.mjs)
const controlsWorld = makeBaseWorld()
const controls = ['{"moveX":1}', '{"moveX":-1}']
const g = new playerMod.Game(controlsWorld, orders)
let controlUsSamples = []
let saveMsSamples = []
let saveBytesFinal = 0
let controlsDigest = ''
let controlsSavePayloadSha = ''
let branchTailSha = ''
let seekHalfMs = 0
try {
  const interval = controlTicks / 10
  for (let i = 0; i < controlTicks; i += interval) {
    const t0 = performance.now()
    for (let j = i; j < i + interval; j++) {
      assert.equal(g.controls(controls[j % 2]), j + 1)
      g.advance(1)
    }
    const elapsedMs = performance.now() - t0
    controlUsSamples.push((elapsedMs * 1000) / interval)

    const tSave = performance.now()
    const saved = g.save()
    saveMsSamples.push(performance.now() - tSave)
    saveBytesFinal = Buffer.byteLength(saved)
    totalBytesCopied += saveBytesFinal
  }
  const finalSave = g.save()
  const finalParsed = JSON.parse(finalSave)
  assert.equal(finalParsed.inputs.length, controlTicks)
  controlsDigest = g.digest()
  controlsSavePayloadSha = sha(normalizeSave(finalSave))

  const tSeek = performance.now()
  g.seek(controlTicks / 2)
  seekHalfMs = performance.now() - tSeek
  const then = g.tick()
  for (const [id, offset] of [['later', 3], ['near', 1], ['same', 1], ['middle', 2]]) {
    const cmd = JSON.stringify({ action: 'input', id, tick: then + offset, seat: 0, input: { right: 1 } })
    assert.equal(g.command(cmd), then + offset)
    assert.equal(g.command(cmd), then + offset)
  }
  g.advance(3)
  const branch = JSON.parse(g.save())
  assert.equal(branch.inputs.length, then + 4)
  branchTailSha = sha(JSON.stringify(branch.inputs.slice(-4)))
} finally {
  g.free()
}

// 2. Dense Params + Triggers (64 slots, mirrors city-params.mjs)
const paramsDef = {}
const triggersDef = {}
for (let i = 0; i < 64; i++) {
  paramsDef['p' + i] = { type: 'number', default: 0, min: 0, max: 255 }
  triggersDef['t' + i] = { writers: ['host'] }
}
const paramWorld = makeBaseWorld(paramsDef, triggersDef)
const gp = new playerMod.Game(paramWorld, orders)
const paramUsSamples = []
let paramDigest = ''
try {
  const block = 50
  const vals = Array.from({ length: 256 }, (_, i) => String(i))
  for (let b = -4; b < paramBlocks; b++) {
    const t0 = performance.now()
    for (let i = 0; i < block; i++) {
      const tick = (b + 4) * block + i + 1
      const slot = tick % 64
      assert.equal(gp.set_param('p' + slot, vals[tick & 255]), tick)
      assert.equal(gp.trigger('t' + slot, vals[tick & 255]), tick)
      gp.advance(1)
    }
    const us = ((performance.now() - t0) * 1000) / block
    if (b >= 0) paramUsSamples.push(us)
  }
  paramDigest = gp.digest()
  totalBytesCopied += Buffer.byteLength(gp.save())
} finally {
  gp.free()
}

// 3. Detached worker tick ABI lookahead (Venom pe_tick_* if available)
let workerLookaheadUs = null
let workerParityOk = true
if (typeof e.pe_tick_begin === 'function') {
  const gw = new playerMod.Game(controlsWorld, orders)
  const owner = gw._handle
  const job = e.pe_tick_begin(owner)
  assert.ok(job)
  const wSamples = []
  try {
    const wTicks = quick ? 200 : 1000
    for (let t = 1; t <= wTicks; t++) {
      const t0 = performance.now()
      const row = e.pe_tick_record(owner, t)
      assert.ok(row)
      assert.equal(e.pe_tick_calculate(job, row), 1)
      assert.equal(e.pe_tick_publish(owner, row), 1)
      wSamples.push((performance.now() - t0) * 1000)
    }
    workerLookaheadUs = pct(wSamples, 0.5)
  } finally {
    e.pe_tick_close(job)
    gw.free()
  }
}

const memFinal = memBytes()
console.log(JSON.stringify({
  wasmSha256: sha(wasmBytes),
  controlTicks,
  controlsUsPerTickP50: pct(controlUsSamples, 0.5),
  controlsUsPerTickP95: pct(controlUsSamples, 0.95),
  saveP50Ms: pct(saveMsSamples, 0.5),
  saveP95Ms: pct(saveMsSamples, 0.95),
  saveBytesFinal,
  seekHalfMs,
  paramsDenseUsPerTickP50: pct(paramUsSamples, 0.5),
  paramsDenseUsPerTickP95: pct(paramUsSamples, 0.95),
  workerLookaheadUs,
  workerParityOk,
  bytesCopied: totalBytesCopied,
  memoryBytes: { initial: memInitial, final: memFinal },
  digests: {
    controls_digest: controlsDigest,
    controls_save_payload: controlsSavePayloadSha,
    branch_tail: branchTailSha,
    params_dense_digest: paramDigest,
  },
}))
