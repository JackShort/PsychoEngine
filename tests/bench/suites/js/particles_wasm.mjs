// Subsystem 05: Particle & Volumetric Effects — Wasm 512 world-space emitters stepping benchmark.
// Usage: node particles_wasm.mjs <app_or_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [dir, ordersName = 'orders.venom', ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const emitterCount = quick ? 256 : 512
const warmup = quick ? 30 : 120
const count = quick ? 180 : 600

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

const entities = [{
  id: 'camera',
  name: 'Camera',
  tags: [],
  components: {
    Transform: { translation: [0, 12, 26], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
    Camera: { target: [0, 1, 0], fov: 50 },
  },
}]
const kinds = ['smoke', 'embers', 'dust', 'mist']
for (let i = 0; i < emitterCount; i++) {
  const id = `emit_${String(i).padStart(4, '0')}`
  entities.push({
    id,
    name: id,
    tags: [],
    components: {
      Transform: { translation: [(i % 24) * 1.2 - 14, 0.2, Math.floor(i / 24) * 1.2 - 12], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Driver: {},
      Emitter: {
        kind: kinds[i % kinds.length],
        color: i % 2 === 0 ? '#ff8040' : '#80acdd',
        rate: 45 + (i % 35),
        simulation: {
          space: 'world',
          capacity: 64,
          lifetime: 1.5,
          velocity: [0, 2.5, 0],
          spread: [0.8, 0.5, 0.8],
          acceleration: [0, -3.5, 0],
        },
      },
    },
  })
}

const world = JSON.stringify({
  game: {
    schema: 1,
    id: 'bench_particles',
    name: 'Particles Bench',
    scene: 'main',
    seed: 7,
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

const memInitial = memBytes()
const tOpen = performance.now()
const game = new playerMod.Game(world, orders)
const startupMs = performance.now() - tOpen
const memOpened = memBytes()
try {
  for (let i = 0; i < warmup; i++) game.advance(1)
  const memWarmed = memBytes()
  const samples = new Float64Array(count)
  for (let i = 0; i < count; i++) {
    const t0 = performance.now()
    game.advance(1)
    samples[i] = performance.now() - t0
  }
  const memFinal = memBytes()
  const digest = game.digest()
  const ledger = game.ledger()
  console.log(JSON.stringify({
    wasmSha256: sha(wasmBytes),
    emitters: emitterCount,
    warmup,
    count,
    startupMs,
    p50Ms: pct(samples, 0.5),
    p95Ms: pct(samples, 0.95),
    p99Ms: pct(samples, 0.99),
    bytesCopied: Buffer.byteLength(world) + Buffer.byteLength(ledger),
    memoryBytes: { initial: memInitial, opened: memOpened, warmed: memWarmed, final: memFinal },
    digests: { final_digest: digest, ledger_sha256: sha(ledger) },
  }))
} finally {
  game.free()
}
