// Subsystem 02: Physics — Standalone Wasm 1,000-body stepping benchmark
// Mirrors tests/e2e/city-worker.mjs fixtures (actors, stationary, sparse, falling)
// plus colliding rigid-body stack, deterministic seek & Wasm memory telemetry.
// Usage: node physics_wasm.mjs <app_or_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [dir, ordersName = 'orders.venom', ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const warmup = quick ? 40 : 180
const count = quick ? 240 : 1200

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

function makeWorld(actors, bodies, kind, moving, colliding = false) {
  const entities = [{
    id: 'camera',
    name: 'Camera',
    tags: [],
    components: {
      Transform: { translation: [0, 8, 18], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Camera: { target: [0, 1, 0], fov: 50 },
    },
  }]
  for (let i = 1; i <= actors; i++) {
    const col = (i - 1) % 25
    const row = Math.floor((i - 1) / 25)
    const y = colliding ? (0.4 + (i % 6) * 0.45) : 2.0
    const x = colliding ? ((i % 10) - 4.5) * 0.42 : (col - 12) * 0.6
    const z = colliding ? (Math.floor(i / 60) - 2) * 0.55 : (row - 20) * 0.6
    const components = {
      Transform: { translation: [x, y, z], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Driver: {},
    }
    if (i <= bodies) {
      components.Body = colliding
        ? { kind: 'dynamic', shape: { type: 'box', halfExtents: [0.18, 0.18, 0.18] }, mask: 1, layer: 1, terrain: true }
        : { kind: i <= moving ? 'dynamic' : kind, shape: { type: 'sphere', radius: 0.018 }, mask: 0, terrain: false }
    }
    entities.push({ id: `u${String(i).padStart(4, '0')}`, name: 'Unit', tags: [], components })
  }
  return JSON.stringify({
    game: {
      schema: 1,
      id: 'bench_physics',
      name: 'Physics Bench',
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

const scenarios = [
  { name: 'stationary', actors: 1000, bodies: 1000, kind: 'kinematic', moving: 0, colliding: false },
  { name: 'sparse', actors: 1000, bodies: 1000, kind: 'kinematic', moving: 50, colliding: false },
  { name: 'falling', actors: 1000, bodies: 1000, kind: 'dynamic', moving: 1000, colliding: false },
  { name: 'contacts', actors: 180, bodies: 180, kind: 'dynamic', moving: 180, colliding: true },
]

const memInitial = memBytes()
const results = {}
const digests = {}
let peakMem = memInitial
let totalBytesCopied = 0

for (const sc of scenarios) {
  const world = makeWorld(sc.actors, sc.bodies, sc.kind, sc.moving, sc.colliding)
  totalBytesCopied += Buffer.byteLength(world)
  const tOpen = performance.now()
  const game = new playerMod.Game(world, orders)
  const startupMs = performance.now() - tOpen
  const memOpened = memBytes()
  peakMem = Math.max(peakMem, memOpened)
  try {
    for (let i = 0; i < warmup; i++) game.advance(1)
    const samples = new Float64Array(count)
    for (let i = 0; i < count; i++) {
      const t0 = performance.now()
      game.advance(1)
      samples[i] = performance.now() - t0
    }
    const endMem = memBytes()
    peakMem = Math.max(peakMem, endMem)
    assert.equal(game.tick(), warmup + count)
    const digest = game.digest()
    const ledger = game.ledger()
    totalBytesCopied += Buffer.byteLength(ledger)
    const ledgerHash = sha(ledger)

    // Verify deterministic seek roundtrip
    const midTick = Math.floor((warmup + count) / 2)
    const tSeek = performance.now()
    game.seek(midTick)
    const seekMidMs = performance.now() - tSeek
    game.seek(warmup + count)
    assert.equal(game.digest(), digest, `${sc.name} seek roundtrip diverged`)

    results[sc.name] = {
      actors: sc.actors,
      bodies: sc.bodies,
      moving: sc.moving,
      startupMs,
      p50Ms: pct(samples, 0.5),
      p95Ms: pct(samples, 0.95),
      p99Ms: pct(samples, 0.99),
      seekMidMs,
      memoryBytes: { opened: memOpened, final: endMem },
    }
    digests[`${sc.name}_digest`] = digest
    digests[`${sc.name}_ledger`] = ledgerHash
  } finally {
    game.free()
  }
}

console.log(JSON.stringify({
  wasmSha256: sha(wasmBytes),
  warmup,
  count,
  scenarios: results,
  primaryFallingP50Ms: results.falling.p50Ms,
  primaryContactsP50Ms: results.contacts.p50Ms,
  bytesCopied: totalBytesCopied,
  memoryBytes: { initial: memInitial, peak: peakMem, final: memBytes() },
  digests,
}))
