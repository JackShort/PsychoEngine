// Subsystem 11 & 15: Scene Loading / Wasm Cold Startup — Measure Wasm compile,
// initSync, and cold Game() load of a 24,265-entity synthetic city world.
// Usage: node streaming_wasm.mjs <app_or_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [dir, ordersName = 'orders.venom', ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const entityCount = quick ? 6000 : 24265
const loadIters = quick ? 3 : 6

const wasmPath = resolve(dir, 'player_bg.wasm')
const wasmBytes = readFileSync(wasmPath)
const ordersPath = resolve(dir, ordersName)
const orders = existsSync(ordersPath) ? readFileSync(ordersPath) : new Uint8Array()
const sha = data => createHash('sha256').update(data).digest('hex')
const pct = (arr, q) => {
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1))]
}

// Measure cold Wasm compilation + initSync
const tImport = performance.now()
const playerMod = await import(pathToFileURL(resolve(dir, 'player.js')).href)
const importMs = performance.now() - tImport

const tCompile = performance.now()
const wasmModule = new WebAssembly.Module(wasmBytes)
const compileMs = performance.now() - tCompile

const tInit = performance.now()
const initRes = playerMod.initSync({ module: wasmModule })
const initMs = performance.now() - tInit
const e = initRes?.exports ?? initRes
const memBytes = () => e.memory.buffer.byteLength

// Synthesize exact city layout matching tests/e2e/linked_turn.py add_city()
const colors = ['#78654b', '#867558', '#6d7761', '#616473', '#85584b']
const entities = [{
  id: 'camera',
  name: 'Camera',
  tags: [],
  components: {
    Transform: { translation: [0, 12, 24], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
    Camera: { target: [0, 2, 0], fov: 50 },
  },
}]
for (let n = 0; n < entityCount - 1; n++) {
  const x = (n % 154) - 77
  let z = Math.floor(n / 154) - 75
  if (x > -4 && x < 4 && z > -4 && z < 4) z = 80 + z
  const h = 0.4 + 0.16 * (((x * 43 + z * 7) % 18 + 18) % 18)
  entities.push({
    id: `house${n}`,
    name: 'House',
    tags: [],
    components: {
      Transform: { translation: [x * 2.8, h * 0.5, z * 2.8], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
      Visual: { kind: 'box', color: colors[n % colors.length], size: [1.3, h, 1.4] },
    },
  })
}
const world = JSON.stringify({
  game: {
    schema: 1,
    id: 'bench_city_load',
    name: 'City Load Bench',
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
const worldBytes = Buffer.byteLength(world)
const worldSha = sha(world)

const memInitial = memBytes()
let peakMem = memInitial
const loadSamplesMs = []
const firstStepMs = []
let tick0Digest = ''
let tick5Digest = ''

for (let i = 0; i < loadIters; i++) {
  const t0 = performance.now()
  const game = new playerMod.Game(world, orders)
  const loadMs = performance.now() - t0
  peakMem = Math.max(peakMem, memBytes())
  try {
    const d0 = game.digest()
    const tStep = performance.now()
    game.advance(5)
    const stepDt = performance.now() - tStep
    const d5 = game.digest()
    if (i === 0) {
      tick0Digest = d0
      tick5Digest = d5
    } else {
      assert.equal(d0, tick0Digest)
      assert.equal(d5, tick5Digest)
    }
    loadSamplesMs.push(loadMs)
    firstStepMs.push(stepDt)
  } finally {
    game.free()
  }
}

console.log(JSON.stringify({
  wasmSha256: sha(wasmBytes),
  wasmBytes: wasmBytes.byteLength,
  entityCount,
  worldBytes,
  importMs,
  compileMs,
  initMs,
  coldTotalMs: compileMs + initMs + loadSamplesMs[0],
  loadP50Ms: pct(loadSamplesMs, 0.5),
  loadP95Ms: pct(loadSamplesMs, 0.95),
  first5StepsP50Ms: pct(firstStepMs, 0.5),
  bytesCopied: worldBytes * loadIters,
  memoryBytes: { initial: memInitial, peak: peakMem, final: memBytes() },
  digests: {
    world_sha256: worldSha,
    tick0_digest: tick0Digest,
    tick5_digest: tick5Digest,
  },
}))
