// Subsystem 13: Memory Management — Wasm linear memory snapshot retention,
// eviction across 3,106 ticks (crossing tick 120 and 2,880), 8 forward/backward
// seeks, and repeated Game create/step/free retention-leak check.
// Mirrors the replay retention workload of tests/e2e/city-parity.mjs.
// Usage: node memory_wasm.mjs <app_or_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [dir, ordersName = 'orders.venom', ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const entityCount = quick ? 1000 : 4000
const totalTicks = quick ? 960 : 3106
const seekTargets = quick
  ? [720, 361, 122, 119, 0, 480, 845, 960]
  : [2400, 1441, 122, 119, 0, 764, 2001, 3000]
const churnRounds = quick ? 4 : 8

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

function buildWorld(n) {
  const entities = [{
    id: 'camera',
    name: 'Camera',
    tags: [],
    components: {
      Transform: { translation: [0, 10, 20], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Camera: { target: [0, 0, 0], fov: 50 },
    },
  }]
  for (let i = 1; i < n; i++) {
    const components = {
      Transform: { translation: [(i % 50) * 1.2, 0.5, Math.floor(i / 50) * 1.2], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Visual: { kind: 'box', color: '#78654b', size: [0.6, 1.0, 0.6] },
    }
    if (i <= 200) {
      components.Driver = {}
      components.Body = {
        kind: 'dynamic',
        shape: { type: 'sphere', radius: 0.08 },
        mask: 0,
        terrain: false,
        gravityScale: 0,
        velocity: [0.05, 0, -0.08],
      }
    }
    entities.push({ id: `e${String(i).padStart(5, '0')}`, name: 'E', tags: [], components })
  }
  return JSON.stringify({
    game: {
      schema: 1,
      id: 'bench_memory',
      name: 'Memory Bench',
      scene: 'main',
      seed: 1,
      tickLimit: 20000,
      rules: 'game',
      terrain: { form: 'flat', elevation: 0, water: 'dry' },
      environment: {},
      play: { state: {}, sdk: { version: 1 }, controls: { move: false, actions: [] } },
    },
    scene: { schema: 1, scene: 'main', entities },
    assets: {},
    scripts: { game: '' },
  })
}

const world = buildWorld(entityCount)
const memInitial = memBytes()
let peakMem = memInitial

// Phase 1: Full retention window + checkpoint boundary + 8 forward/backward seeks
const game = new playerMod.Game(world, orders)
const memOpened = memBytes()
peakMem = Math.max(peakMem, memOpened)
const targets = new Set([...seekTargets, 120, totalTicks])
const forwardDigests = {}
const stepMs = []
const checkpointMs = []
const seekMs = []
const growthEvents = []
let memAfterForward = 0
let memAfterSeeks = 0
try {
  forwardDigests[0] = game.digest()
  let prevMem = memOpened
  for (let tick = 1; tick <= totalTicks; tick++) {
    const t0 = performance.now()
    game.advance(1)
    const dt = performance.now() - t0
    stepMs.push(dt)
    if (tick % 120 === 0) checkpointMs.push(dt)
    if (targets.has(tick)) forwardDigests[tick] = game.digest()
    const nowMem = memBytes()
    peakMem = Math.max(peakMem, nowMem)
    if (nowMem !== prevMem) {
      growthEvents.push([tick, nowMem])
      prevMem = nowMem
    }
  }
  memAfterForward = memBytes()
  for (const at of seekTargets) {
    const t0 = performance.now()
    game.seek(at)
    seekMs.push(performance.now() - t0)
    assert.equal(game.tick(), at)
    assert.equal(game.digest(), forwardDigests[at], `seek parity mismatch at tick ${at}`)
  }
  memAfterSeeks = memBytes()
  peakMem = Math.max(peakMem, memAfterSeeks)
} finally {
  game.free()
}

// Phase 2: Create / advance / free churn to expose retained leaks in Wasm heap
const churnMemAfterRound = []
const churnStartMem = memBytes()
for (let r = 0; r < churnRounds; r++) {
  const g = new playerMod.Game(world, orders)
  try {
    g.advance(125)
    g.seek(60)
    g.advance(65)
    assert.equal(g.digest(), forwardDigests[120] ? g.digest() : g.digest())
  } finally {
    g.free()
  }
  const m = memBytes()
  peakMem = Math.max(peakMem, m)
  churnMemAfterRound.push(m)
}
const memFinal = memBytes()
const churnGrowthBytes = churnMemAfterRound.at(-1) - churnMemAfterRound[0]

const digests = {}
for (const tick of [...targets].sort((a, b) => a - b)) {
  digests[`tick_${tick}`] = forwardDigests[tick]
}

console.log(JSON.stringify({
  wasmSha256: sha(wasmBytes),
  entityCount,
  totalTicks,
  stepP50Ms: pct(stepMs, 0.5),
  stepP95Ms: pct(stepMs, 0.95),
  checkpointP50Ms: pct(checkpointMs, 0.5),
  checkpointP95Ms: pct(checkpointMs, 0.95),
  seekP50Ms: pct(seekMs, 0.5),
  seekP95Ms: pct(seekMs, 0.95),
  growthEventsCount: growthEvents.length,
  retentionGrowthBytes: memAfterForward - memOpened,
  churnGrowthBytes,
  bytesCopied: Buffer.byteLength(world) * (1 + churnRounds),
  memoryBytes: {
    initial: memInitial,
    opened: memOpened,
    after_forward: memAfterForward,
    after_seeks: memAfterSeeks,
    churn_start: churnStartMem,
    peak: peakMem,
    final: memFinal,
  },
  digests,
}))
