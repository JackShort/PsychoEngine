#!/usr/bin/env node
// Real Chrome WebGPU 2560x1440 Benchmark & Profiling Harness (W12C-9).
//
// Launches real Chromium/Chrome with WebGPU + `timestamp-query` enabled
// (`--enable-unsafe-webgpu`, `--disable-dawn-features=timestamp_quantization`,
// Dawn/Metal on macOS, Vulkan on Linux) driving the actual built
// `target/client/player_bg.wasm` and `web/player.mjs` at 2560x1440 across
// representative high-density scenes (`bell-yard`, `city-lamps`,
// `city-vis-binned`, or any pre-exported `--web <dir>` bundle).
//
// Outputs clean JSON telemetry to stdout (and optional `--out <file>`):
//   - Frame time P50 / P95 / P99 (ms) and FPS at 2560x1440
//   - Hardware per-pass GPU timestamps (`timestamp-query`):
//     depth, forward, clouds, compose, post, total_gpu_ms + full pass map
//   - JS + Wasm CPU command-stream breakdown:
//     wasm_tick_ms, wasm_prepare_ms, decode_ms, submit_ms, draw_total_ms
//   - First-frame PSO compilation stall (`connect_ms`, `first_frame_ms` vs `steady_frame_ms`)
//   - Browser JS/Wasm heap size (`wasmMemoryBytes`, `jsHeapUsedBytes`) & 0 validation errors.

import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import http from 'node:http'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../..')

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm',
  '.mesh': 'application/octet-stream',
  '.mat': 'application/octet-stream',
  '.sky': 'application/octet-stream',
  '.venom': 'application/octet-stream',
  '.psbc': 'application/octet-stream',
  '.pui': 'application/octet-stream',
  '.png': 'image/png',
}

function parseArgs(argv) {
  const opts = {
    width: 2560,
    height: 1440,
    frames: 48,
    warmup: 16,
    scenes: ['bell-yard', 'city-lamps', 'city-vis-binned'],
    webDir: null,
    orders: 'orders.venom',
    clientDir: null,
    useClientJs: false,
    outPath: null,
    headed: false,
    quick: false,
    profileOps: false,
    strictAssert: true,
    useAsyncPipelines: false,
    compactJson: false,
    selfTest: false,
  }
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]
    const eq = arg.indexOf('=')
    const key = eq >= 0 ? arg.slice(0, eq) : arg
    const nextVal = () => (eq >= 0 ? arg.slice(eq + 1) : argv[++i])
    switch (key) {
      case '--width': opts.width = Math.max(64, Number(nextVal()) | 0); break
      case '--height': opts.height = Math.max(64, Number(nextVal()) | 0); break
      case '--frames': opts.frames = Math.max(4, Number(nextVal()) | 0); break
      case '--warmup': opts.warmup = Math.max(2, Number(nextVal()) | 0); break
      case '--scenes':
      case '--scene':
        opts.scenes = nextVal().split(',').map(s => s.trim()).filter(Boolean)
        break
      case '--web': opts.webDir = path.resolve(nextVal()); break
      case '--orders': opts.orders = nextVal(); break
      case '--client': opts.clientDir = path.resolve(nextVal()); break
      case '--use-client-js': opts.useClientJs = true; break
      case '--out': opts.outPath = path.resolve(nextVal()); break
      case '--headed': opts.headed = true; break
      case '--headless': opts.headed = false; break
      case '--quick': opts.quick = true; break
      case '--profile-ops': opts.profileOps = true; break
      case '--async-pipelines': opts.useAsyncPipelines = true; break
      case '--compact': opts.compactJson = true; break
      case '--no-assert': opts.strictAssert = false; break
      case '--self-test': opts.selfTest = true; break
      case '-h':
      case '--help':
        console.log(
          'Usage: node tests/e2e/webgpu-1440p-bench.mjs [options]\n' +
          '  --width=2560 --height=1440\n' +
          '  --scenes=bell-yard,city-lamps,city-vis-binned\n' +
          '  --web=<exported-web-dir>   Run an exported web bundle at 2560x1440\n' +
          '  --frames=48 --warmup=16    (or --quick for 20 frames / 8 warmup)\n' +
          '  --client=<dir>             Directory containing player_bg.wasm\n' +
          '  --use-client-js            Load player.js from --client instead of web/player.mjs\n' +
          '  --profile-ops              Collect per-frame WebGPU API call profile\n' +
          '  --async-pipelines          Enable createRenderPipelineAsync / createComputePipelineAsync\n' +
          '  --headed                   Run with a visible Chrome window\n' +
          '  --out=<file.json>          Write JSON telemetry report to disk\n'
        )
        process.exit(0)
      default:
        throw new Error(`Unknown option: ${arg}`)
    }
  }
  if (opts.quick) {
    opts.frames = Math.min(opts.frames, 20)
    opts.warmup = Math.min(opts.warmup, 8)
  }
  if (opts.webDir) {
    opts.scenes = ['exported-web']
  }
  return opts
}

// Exact overlap-conserving completion-order sweep-line attribution: partitions
// every active elementary interval [t_k, t_{k+1}] in the union to the earliest-
// completing active pass (tie-broken by earliest beginMs, then pass index).
// Guarantees sum(deltas) === exact union even for nested intervals (e.g. A=[0,5], B=[1,4]).
function attributeCompletionOrderSweep(passes) {
  const n = passes.length
  const deltas = new Array(n).fill(0)
  if (n === 0) return { deltas, unionMs: 0, sumMs: 0 }
  const ptsSet = new Set()
  const valid = []
  for (let i = 0; i < n; i++) {
    const p = passes[i]
    const b = p.beginMs
    const e = p.endMs
    if (!Number.isFinite(b) || !Number.isFinite(e) || e <= b) continue
    valid.push({ idx: i, beginMs: b, endMs: e })
    ptsSet.add(b)
    ptsSet.add(e)
  }
  if (valid.length === 0) return { deltas, unionMs: 0, sumMs: 0 }
  const pts = Array.from(ptsSet).sort((x, y) => x - y)
  let unionMs = 0
  for (let k = 0; k + 1 < pts.length; k++) {
    const t0 = pts[k]
    const t1 = pts[k + 1]
    const dt = t1 - t0
    if (dt <= 0) continue
    let winner = null
    for (let j = 0; j < valid.length; j++) {
      const iv = valid[j]
      if (iv.beginMs <= t0 && iv.endMs >= t1) {
        if (
          winner === null ||
          iv.endMs < winner.endMs ||
          (iv.endMs === winner.endMs && (iv.beginMs < winner.beginMs || (iv.beginMs === winner.beginMs && iv.idx < winner.idx)))
        ) {
          winner = iv
        }
      }
    }
    if (winner === null) continue
    unionMs += dt
    deltas[winner.idx] += dt
  }
  let sumMs = 0
  for (let i = 0; i < n; i++) sumMs += deltas[i]
  assert.ok(
    Math.abs(sumMs - unionMs) < 1e-6,
    `Completion-order sweep conservation violated: sum=${sumMs} union=${unionMs}`
  )
  return { deltas, unionMs, sumMs }
}

function runIntervalMathSelfTest() {
  // Nested intervals A=[0,5], B=[1,4]: must conserve [0,1] (A=2, B=3, sum=union=5)
  const nested = attributeCompletionOrderSweep([
    { label: 'A', beginMs: 0, endMs: 5 },
    { label: 'B', beginMs: 1, endMs: 4 },
  ])
  assert.ok(Math.abs(nested.unionMs - 5) < 1e-6)
  assert.ok(Math.abs(nested.sumMs - nested.unionMs) < 1e-6)
  assert.ok(Math.abs(nested.deltas[0] - 2) < 1e-6)
  assert.ok(Math.abs(nested.deltas[1] - 3) < 1e-6)

  // Staggered overlap A=[0,3], B=[1,5]: A gets [0,3]=3, B gets tail [3,5]=2
  const staggered = attributeCompletionOrderSweep([
    { label: 'A', beginMs: 0, endMs: 3 },
    { label: 'B', beginMs: 1, endMs: 5 },
  ])
  assert.ok(Math.abs(staggered.unionMs - 5) < 1e-6)
  assert.ok(Math.abs(staggered.deltas[0] - 3) < 1e-6)
  assert.ok(Math.abs(staggered.deltas[1] - 2) < 1e-6)

  // Deeply nested + disjoint gap: [0,10] containing [1,8],[2,5],[3,4] + disjoint [12,15]
  const deep = attributeCompletionOrderSweep([
    { label: 'A', beginMs: 0, endMs: 10 },
    { label: 'B', beginMs: 1, endMs: 8 },
    { label: 'C', beginMs: 2, endMs: 5 },
    { label: 'D', beginMs: 3, endMs: 4 },
    { label: 'E', beginMs: 12, endMs: 15 },
  ])
  assert.ok(Math.abs(deep.unionMs - 13) < 1e-6)
  assert.ok(Math.abs(deep.sumMs - 13) < 1e-6)
  assert.ok(Math.abs(deep.deltas[0] - 3) < 1e-6)
  assert.ok(Math.abs(deep.deltas[1] - 4) < 1e-6)
  assert.ok(Math.abs(deep.deltas[2] - 2) < 1e-6)
  assert.ok(Math.abs(deep.deltas[3] - 1) < 1e-6)
  assert.ok(Math.abs(deep.deltas[4] - 3) < 1e-6)

  // Identical intervals and empty/degenerate inputs
  const tied = attributeCompletionOrderSweep([
    { label: 'X', beginMs: 2.5, endMs: 6.5 },
    { label: 'Y', beginMs: 2.5, endMs: 6.5 },
    { label: 'Z', beginMs: 4.0, endMs: 4.0 },
  ])
  assert.ok(Math.abs(tied.unionMs - 4) < 1e-6)
  assert.ok(Math.abs(tied.sumMs - 4) < 1e-6)
  assert.ok(Math.abs(tied.deltas[0] - 4) < 1e-6)
  assert.ok(Math.abs(tied.deltas[1] - 0) < 1e-6)
  assert.ok(Math.abs(tied.deltas[2] - 0) < 1e-6)
}

function discoverClientDir(explicitDir) {
  const candidates = []
  if (explicitDir) candidates.push(explicitDir)
  candidates.push(path.join(ROOT, 'target/client'))
  try {
    const common = execFileSync('git', ['-C', ROOT, 'rev-parse', '--path-format=absolute', '--git-common-dir'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim()
    if (common) {
      candidates.push(path.join(path.dirname(common), 'target/client'))
    }
  } catch {}
  for (const dir of candidates) {
    if (fs.existsSync(path.join(dir, 'player_bg.wasm'))) {
      return dir
    }
  }
  throw new Error(
    `Could not locate target/client/player_bg.wasm (searched: ${candidates.join(', ')}). Build with ./scripts/wasm.sh first.`
  )
}

function discoverChromeExecutable() {
  if (process.env.CHROMIUM && fs.existsSync(process.env.CHROMIUM)) {
    return process.env.CHROMIUM
  }
  const home = os.homedir()
  const candidates = []
  const pwCache = path.join(home, 'Library/Caches/ms-playwright')
  if (fs.existsSync(pwCache)) {
    const dirs = fs.readdirSync(pwCache).filter(d => d.startsWith('chromium-')).sort().reverse()
    for (const d of dirs) {
      for (const arch of ['chrome-mac-arm64', 'chrome-mac-x64']) {
        candidates.push(path.join(pwCache, d, arch, 'Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing'))
      }
      candidates.push(path.join(pwCache, d, 'chrome-linux/chrome'))
    }
  }
  candidates.push(
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    '/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary',
    '/Applications/Chromium.app/Contents/MacOS/Chromium',
  )
  for (const c of candidates) {
    if (fs.existsSync(c)) return c
  }
  return undefined
}

async function importPlaywright() {
  const candidates = []
  if (process.env.PSYCHOENGINE_PLAYWRIGHT) {
    candidates.push(pathToFileURL(process.env.PSYCHOENGINE_PLAYWRIGHT).href)
  }
  if (process.env.NODE_LIB) {
    candidates.push(pathToFileURL(path.join(process.env.NODE_LIB, 'playwright/index.mjs')).href)
  }
  const home = os.homedir()
  const codexCached = path.join(home, '.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright/index.mjs')
  if (fs.existsSync(codexCached)) {
    candidates.push(pathToFileURL(codexCached).href)
  }
  candidates.push('playwright')
  let lastErr = null
  for (const spec of candidates) {
    try {
      return await import(spec)
    } catch (err) {
      lastErr = err
    }
  }
  throw new Error(`Playwright module not found (run via ./scripts/with-env or set NODE_LIB): ${lastErr?.message}`)
}

function loadBellYardWorld() {
  const fixtureDir = path.join(ROOT, 'tests/fixtures/bell-yard')
  const game = JSON.parse(fs.readFileSync(path.join(fixtureDir, 'game.json'), 'utf8'))
  const scene = JSON.parse(fs.readFileSync(path.join(fixtureDir, 'scenes/main.scene.json'), 'utf8'))
  // Keep bell-yard faithful while adding a pair of warm yard lanterns so multi-lamp + fog + clouds execute.
  const entities = [...scene.entities]
  const hasLights = entities.some(e => e.components?.Light)
  if (!hasLights) {
    entities.push(
      {
        id: 'yard_lantern_west',
        name: 'Yard Lantern West',
        tags: ['bench_lamp'],
        components: {
          Transform: { translation: [-3.2, 2.8, 1.5], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Light: { kind: 'point', color: '#ffbe78', intensity: 28, range: 14, shadows: true },
        },
      },
      {
        id: 'yard_lantern_east',
        name: 'Yard Lantern East',
        tags: ['bench_lamp'],
        components: {
          Transform: { translation: [3.6, 2.6, -1.8], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Light: { kind: 'point', color: '#8ac6ff', intensity: 24, range: 14, shadows: false },
        },
      },
    )
  }
  const world = {
    game: {
      ...game,
      terrain: game.terrain ?? { form: 'flat', elevation: 0, water: 'dry', turf: '#4a5547' },
      environment: {
        ...game.environment,
        fog: Math.max(0.7, Number(game.environment?.fog ?? 0.7)),
        clouds: Math.max(0.45, Number(game.environment?.clouds ?? 0.45)),
      },
    },
    scene: { ...scene, entities },
    scripts: { game: '' },
    assets: {},
  }
  const camEnt = entities.find(e => e.components?.Camera)
  const camera = camEnt
    ? {
        eye: camEnt.components.Transform.translation,
        target: camEnt.components.Camera.target,
        fov: camEnt.components.Camera.fov ?? 52,
      }
    : { eye: [3.4, 2.3, 8.2], target: [-0.3, 1.7, -1.0], fov: 52 }
  return {
    name: 'bell-yard',
    worldJson: JSON.stringify(world),
    camera,
    orbitRadius: 8.5,
    visBinnedRequested: false,
    meta: {
      entities: entities.length,
      lights: entities.filter(e => e.components?.Light).length,
      clouds: world.game.environment.clouds,
      fog: world.game.environment.fog,
    },
  }
}

function buildCityMultiLampWorld({ name, visBinned = false, grid = 16, lampCount = 16 } = {}) {
  const palette = ['#7b664d', '#8a785c', '#697562', '#5f6474', '#865a4c', '#747a82', '#95846c']
  const lampColors = ['#ffaa55', '#66b8ff', '#ff7788', '#88ffaa', '#ffd27a', '#99aaff', '#ff9966', '#66ffee']
  const entities = [
    {
      id: 'camera',
      name: 'City Overview',
      tags: [],
      components: {
        Transform: { translation: [0, 15, 32], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
        Camera: { target: [0, 3.2, -4], fov: 52 },
      },
    },
    {
      id: 'plaza_ground',
      name: 'Plaza Ground',
      tags: ['ground'],
      components: {
        Transform: { translation: [0, -0.25, -4], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
        Visual: { kind: 'box', size: [92, 0.5, 92], color: '#464d57', roughness: 0.62, metallic: 0.08 },
      },
    },
    {
      id: 'glass_pavilion',
      name: 'Glass Pavilion',
      tags: ['transparent'],
      components: {
        Transform: { translation: [0, 3.0, 2.0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
        Visual: { kind: 'box', size: [5.5, 6.0, 0.35], color: '#9cd6d0', roughness: 0.12, metallic: 0.05, alpha: 0.35 },
      },
    },
  ]

  const half = Math.floor(grid / 2)
  let idx = 0
  for (let gz = -half; gz < half; gz++) {
    for (let gx = -half; gx < half; gx++) {
      // Leave central boulevard and plaza open for clear long-range sightlines + volumetric shafts.
      if (Math.abs(gx) <= 1 && Math.abs(gz) <= 1) continue
      const h = 1.8 + 0.85 * ((Math.abs(gx * 31 + gz * 17) + idx) % 11)
      const w = 1.5 + 0.35 * ((idx * 7) % 3)
      const d = 1.5 + 0.35 * ((idx * 5) % 3)
      const x = gx * 3.8
      const z = gz * 3.8 - 4.0
      const isHero = (idx % 9) === 0
      entities.push({
        id: `tower_${idx.toString().padStart(4, '0')}`,
        name: `Tower ${idx}`,
        tags: ['city'],
        components: {
          Transform: { translation: [x, h * 0.5, z], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
          Visual: {
            kind: idx % 7 === 0 ? 'cylinder' : 'box',
            size: [w, h, d],
            color: palette[idx % palette.length],
            roughness: isHero ? 0.24 : 0.48 + 0.08 * (idx % 5),
            metallic: isHero ? 0.72 : (idx % 4 === 0 ? 0.18 : 0.02),
          },
        },
      })
      // Add rooftop spire/cap geometry on taller blocks for higher vertex/cluster density.
      if (h > 5.5) {
        entities.push({
          id: `spire_${idx.toString().padStart(4, '0')}`,
          name: `Spire ${idx}`,
          tags: ['city_cap'],
          components: {
            Transform: { translation: [x, h + 0.9, z], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
            Visual: {
              kind: idx % 2 === 0 ? 'sphere' : 'box',
              size: [w * 0.55, 1.8, d * 0.55],
              color: palette[(idx + 2) % palette.length],
              roughness: 0.32,
              metallic: 0.45,
            },
          },
        })
      }
      idx++
    }
  }

  for (let i = 0; i < lampCount; i++) {
    const angle = (i / lampCount) * Math.PI * 2
    const ring = i % 2 === 0 ? 11.5 : 22.0
    const lx = Math.cos(angle) * ring
    const lz = Math.sin(angle) * ring - 4.0
    const ly = 3.2 + (i % 3) * 1.4
    entities.push({
      id: `lamp_${i.toString().padStart(2, '0')}`,
      name: `Lamp ${i}`,
      tags: ['lamp'],
      components: {
        Transform: { translation: [lx, ly, lz], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
        Light: {
          kind: 'point',
          color: lampColors[i % lampColors.length],
          intensity: 48 + (i % 4) * 12,
          range: 18,
          shadows: i < 4,
        },
      },
    })
  }

  const environment = {
    sun: [-0.52, 0.64, -0.56],
    sunStrength: 4.4,
    fog: 0.85,
    exposure: 1.05,
    wind: 0.8,
    clouds: 0.55,
    rain: 0.0,
    vegetation: 0.0,
    dayCycle: 0.0,
    ...(visBinned ? { renderToggles: { visBinned: true } } : {}),
  }

  const world = {
    game: {
      schema: 1,
      id: name,
      name,
      scene: 'main',
      seed: 7,
      tickLimit: 36000,
      rules: 'game',
      terrain: { form: 'flat', elevation: 0, water: 'dry', turf: '#44505e' },
      environment,
      play: { state: {}, controls: { move: false, actions: [] }, sdk: { version: 1 } },
    },
    scene: { schema: 1, scene: 'main', entities },
    scripts: { game: '' },
    assets: {},
  }
  return {
    name,
    worldJson: JSON.stringify(world),
    camera: { eye: [0, 15, 32], target: [0, 3.2, -4], fov: 52 },
    orbitRadius: 32,
    visBinnedRequested: visBinned,
    meta: {
      entities: entities.length,
      lights: lampCount,
      clouds: environment.clouds,
      fog: environment.fog,
    },
  }
}

function buildSceneConfig(name) {
  switch (name) {
    case 'bell-yard': return loadBellYardWorld()
    case 'city-lamps': return buildCityMultiLampWorld({ name: 'city-lamps', visBinned: false, grid: 16, lampCount: 16 })
    case 'city-vis-binned': return buildCityMultiLampWorld({ name: 'city-vis-binned', visBinned: true, grid: 16, lampCount: 16 })
    default:
      throw new Error(`Unknown scene '${name}' (expected bell-yard, city-lamps, city-vis-binned)`)
  }
}

function summarizeStats(values) {
  const clean = values.filter(v => Number.isFinite(v)).sort((a, b) => a - b)
  const n = clean.length
  if (!n) return { n: 0, min: null, p50: null, mean: null, p95: null, p99: null, max: null }
  const pct = q => clean[Math.min(n - 1, Math.max(0, Math.ceil(n * q) - 1))]
  const mean = clean.reduce((a, b) => a + b, 0) / n
  const round = v => Math.round(v * 1000) / 1000
  return {
    n,
    min: round(clean[0]),
    p50: round(pct(0.5)),
    mean: round(mean),
    p95: round(pct(0.95)),
    p99: round(pct(0.99)),
    max: round(clean[n - 1]),
  }
}

async function startBenchServer({ clientDir, useClientJs, webDir }) {
  const playerJsPath = useClientJs ? path.join(clientDir, 'player.js') : path.join(ROOT, 'web/player.mjs')
  const videoJsPath = path.join(ROOT, 'web/video.mjs')
  const wasmPath = path.join(clientDir, 'player_bg.wasm')

  let exportedAppDir = null
  if (webDir) {
    const apps = fs.readdirSync(webDir).filter(n => n.startsWith('app-') && fs.statSync(path.join(webDir, n)).isDirectory())
    exportedAppDir = apps.length === 1 ? path.join(webDir, apps[0]) : webDir
  }

  const server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1')
    res.setHeader('Cross-Origin-Opener-Policy', 'same-origin')
    res.setHeader('Cross-Origin-Embedder-Policy', 'require-corp')
    res.setHeader('Cache-Control', 'no-store')

    if (url.pathname === '/') {
      res.setHeader('Content-Type', 'text/html; charset=utf-8')
      res.end(
        '<!doctype html><html><head><meta charset="utf-8"><link rel="icon" href="data:,">' +
        '<style>*{margin:0;padding:0}html,body{width:100%;height:100%;overflow:hidden;background:#000}' +
        'canvas{display:block;width:100vw;height:100vh}</style></head>' +
        '<body><canvas id="c"></canvas></body></html>'
      )
      return
    }

    let filePath = null
    if (url.pathname === '/player.mjs' || url.pathname === '/player.js') {
      filePath = playerJsPath
    } else if (url.pathname === '/video.mjs') {
      filePath = videoJsPath
    } else if (url.pathname === '/player_bg.wasm') {
      filePath = wasmPath
    } else if (exportedAppDir && url.pathname.startsWith('/scene/')) {
      const rel = decodeURIComponent(url.pathname.slice('/scene/'.length))
      const resolved = path.resolve(exportedAppDir, rel)
      if (resolved.startsWith(path.resolve(exportedAppDir) + path.sep) && fs.existsSync(resolved) && fs.statSync(resolved).isFile()) {
        filePath = resolved
      }
    }

    if (!filePath || !fs.existsSync(filePath)) {
      res.writeHead(404)
      res.end('Not found')
      return
    }
    const ext = path.extname(filePath)
    res.setHeader('Content-Type', MIME_TYPES[ext] || 'application/octet-stream')
    res.setHeader('Content-Length', fs.statSync(filePath).size)
    fs.createReadStream(filePath).pipe(res)
  })

  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => resolve())
  })
  return {
    url: `http://127.0.0.1:${server.address().port}/`,
    exportedAppDir,
    close: () => new Promise(resolve => { server.closeAllConnections?.(); server.close(resolve) }),
  }
}

async function runSceneInBrowser(browser, serverUrl, cfg, opts) {
  const context = await browser.newContext({
    viewport: { width: opts.width, height: opts.height },
    deviceScaleFactor: 1,
  })
  const page = await context.newPage()
  page.setDefaultTimeout(120000)

  const pageErrors = []
  const consoleErrors = []
  page.on('pageerror', err => pageErrors.push(String(err?.message ?? err)))
  page.on('console', msg => {
    if (msg.type() === 'error') consoleErrors.push(msg.text())
  })
  page.on('crash', () => pageErrors.push('browser page crashed'))

  try {
    await page.goto(serverUrl, { waitUntil: 'domcontentloaded' })
    const raw = await page.evaluate(async ({ cfg, width, height, frames, warmup, orders, profileOps, useAsyncPipelines }) => {
      const validationErrors = []
      const uncapturedErrors = []

      // Lightweight synchronous submit + first-GPU-call hook to split Wasm prepare vs JS decode vs Queue submit
      // even when running against an uninstrumented baseline `web/player.mjs`.
      const phaseHook = {
        inDraw: false,
        decodeStarted: false,
        decodeStartMs: 0,
        submitMs: 0,
        submitCalls: 0,
        capturedDevice: null,
      }
      const origRequestDevice = GPUAdapter.prototype.requestDevice
      GPUAdapter.prototype.requestDevice = async function (...args) {
        const dev = await origRequestDevice.apply(this, args)
        phaseHook.capturedDevice = dev
        dev.addEventListener('uncapturederror', ev => {
          const e = ev?.error
          uncapturedErrors.push(`${e?.name ?? 'GPUError'}: ${e?.message ?? ''}`)
        })
        return dev
      }

      const markDecodeStart = () => {
        if (phaseHook.inDraw && !phaseHook.decodeStarted) {
          phaseHook.decodeStarted = true
          phaseHook.decodeStartMs = performance.now()
        }
      }

      const origWriteBuffer = GPUQueue.prototype.writeBuffer
      GPUQueue.prototype.writeBuffer = function (...args) {
        markDecodeStart()
        return origWriteBuffer.apply(this, args)
      }
      const origCreateCommandEncoder = GPUDevice.prototype.createCommandEncoder
      GPUDevice.prototype.createCommandEncoder = function (...args) {
        markDecodeStart()
        return origCreateCommandEncoder.apply(this, args)
      }
      const origCreateBindGroup = GPUDevice.prototype.createBindGroup
      GPUDevice.prototype.createBindGroup = function (...args) {
        markDecodeStart()
        return origCreateBindGroup.apply(this, args)
      }
      const origSubmit = GPUQueue.prototype.submit
      GPUQueue.prototype.submit = function (...args) {
        markDecodeStart()
        const t0 = performance.now()
        const ret = origSubmit.apply(this, args)
        if (phaseHook.inDraw) {
          phaseHook.submitMs += performance.now() - t0
          phaseHook.submitCalls += 1
        }
        return ret
      }

      if (!navigator.gpu) throw new Error('WebGPU unavailable in Chromium')
      const probeAdapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' })
      if (!probeAdapter) throw new Error('No WebGPU adapter returned')
      const adapterInfo = {
        vendor: probeAdapter.info?.vendor ?? '',
        architecture: probeAdapter.info?.architecture ?? '',
        device: probeAdapter.info?.device ?? '',
        description: probeAdapter.info?.description ?? '',
        isFallbackAdapter: Boolean(probeAdapter.info?.isFallbackAdapter ?? probeAdapter.isFallbackAdapter),
        timestampQuery: probeAdapter.features?.has?.('timestamp-query') ?? false,
        shaderF16: probeAdapter.features?.has?.('shader-f16') ?? false,
      }

      const canvas = document.getElementById('c')
      canvas.width = width
      canvas.height = height

      const tInit0 = performance.now()
      const mod = await import('/player.mjs')
      const wasm = await mod.default('/player_bg.wasm')
      const wasmInitMs = performance.now() - tInit0

      let worldJson = cfg.worldJson
      let sceneryJson = ''
      let baseBytes = null
      let codeBytes = new Uint8Array(0)
      let exportedMeta = null
      let camera = cfg.camera

      if (cfg.exportedWeb) {
        const fetchBytes = async rel => {
          const r = await fetch('/scene/' + rel)
          if (!r.ok) throw new Error(`Failed to fetch /scene/${rel} (${r.status})`)
          return new Uint8Array(await r.arrayBuffer())
        }
        const fetchText = async rel => {
          const r = await fetch('/scene/' + rel)
          if (!r.ok) throw new Error(`Failed to fetch /scene/${rel} (${r.status})`)
          return r.text()
        }
        const [wTxt, sTxt, oBytes] = await Promise.all([
          fetchText('world.json'),
          fetchText('scenery.json'),
          fetchBytes(orders),
        ])
        worldJson = wTxt
        sceneryJson = sTxt
        codeBytes = oBytes
        exportedMeta = JSON.parse(sTxt)
        const partNames = ['foundation', ...(exportedMeta.pages[0]?.parts ?? []).map(p => p.name)]
        const partFiles = await Promise.all(partNames.map(n => fetchBytes(`scenery/${n}.mesh`)))
        baseBytes = new Uint8Array(await new Blob(partFiles).arrayBuffer())
        const parsedWorld = JSON.parse(wTxt)
        const camEnt = parsedWorld.scene?.entities?.find(e => e.components?.Camera)
        if (camEnt) {
          camera = {
            eye: camEnt.components.Transform.translation,
            target: camEnt.components.Camera.target,
            fov: camEnt.components.Camera.fov ?? 52,
          }
        }
      }

      const g = new mod.Game(worldJson, codeBytes)
      const wasmMemoryOpeningBytes = wasm.memory.buffer.byteLength

      const connectOptions = useAsyncPipelines ? JSON.stringify({ useAsyncPipelines: true }) : undefined
      const tConnect0 = performance.now()
      const r = await mod.Renderer.connect(
        canvas,
        g,
        sceneryJson,
        baseBytes,
        false, // compact = false (full Standard 1440p quality)
        width,
        height,
        1, // scale = 1 (native 2560x1440!)
        false,
        width,
        height,
        connectOptions,
      )
      const connectMs = performance.now() - tConnect0

      if (cfg.exportedWeb && exportedMeta) {
        const fetchBytes = async rel => {
          const resp = await fetch('/scene/' + rel)
          if (!resp.ok) throw new Error(`Failed to fetch /scene/${rel}`)
          return new Uint8Array(await resp.arrayBuffer())
        }
        const parsedWorld = JSON.parse(worldJson)
        if (parsedWorld.game?.environment?.sky?.asset) {
          try { r.sky(await fetchBytes('world.sky')) } catch {}
        }
        if (exportedMeta.backgroundWidth) {
          try {
            const bgBytes = mod.prepare_background(await fetchBytes('background.sky'))
            let off = 0
            do { off = r.backgroundSlice(bgBytes, off) } while (off)
          } catch {}
        }
        if (exportedMeta.materials?.length) {
          try {
            r.materials(await fetchBytes('materials/coarse.mat'))
            for (const m of exportedMeta.materials) {
              r.materials(await fetchBytes(`materials/${m.slot}-${m.detailEdge ?? 512}.mat`))
            }
          } catch {}
        }
        for (const p of exportedMeta.pages.slice(1)) {
          const meshBytes = await fetchBytes(`scenery/${p.name}.mesh`)
          r.page(p.id, meshBytes)
        }
      }

      const device = phaseHook.capturedDevice
      if (!device) throw new Error('GPUDevice was not captured during Renderer.connect')
      const deviceTimestampQuery = device.features?.has?.('timestamp-query') ?? false

      // Enable hardware timestamp instrumentation for EVERY frame.
      r.instrument(true)

      const makeLens = (tick, cut) => {
        const angle = (tick * Math.PI) / 360
        const [bx, by, bz] = camera.eye
        const [tx, ty, tz] = camera.target
        const dx = bx - tx
        const dz = bz - tz
        const rx = tx + dx * Math.cos(angle) + dz * Math.sin(angle)
        const rz = tz + dz * Math.cos(angle) - dx * Math.sin(angle)
        return JSON.stringify({
          eye: [rx, by, rz],
          target: camera.target,
          fov: camera.fov ?? 52,
          scale: 1,
          jitter: true,
          cut,
          clearGi: cut,
          alpha: 1,
          seconds: tick / 60,
        })
      }

      const waitFrame = () => new Promise(resolve => requestAnimationFrame(resolve))

      const runDrawMeasured = (lensJson) => {
        phaseHook.inDraw = true
        phaseHook.decodeStarted = false
        phaseHook.decodeStartMs = 0
        phaseHook.submitMs = 0
        phaseHook.submitCalls = 0
        const t0 = performance.now()
        const res = r.draw(g, lensJson)
        const t1 = performance.now()
        phaseHook.inDraw = false
        if (!res) throw new Error(`r.draw returned falsy at tick ${g.tick()}`)
        // Prefer built-in driver breakdown when exposed by optimized web/player.mjs,
        // falling back to our synchronized GPU prototype hooks for unmodified baseline!
        const nativeBreak = typeof r.lastDrawTiming === 'function' ? r.lastDrawTiming() : null
        const totalDrawMs = t1 - t0
        let wasmPrepareMs, decodeMs, submitMs
        if (nativeBreak) {
          wasmPrepareMs = nativeBreak.wasmPrepareMs
          decodeMs = nativeBreak.decodeMs
          submitMs = nativeBreak.submitMs
        } else {
          wasmPrepareMs = phaseHook.decodeStarted ? Math.max(0, phaseHook.decodeStartMs - t0) : totalDrawMs
          submitMs = phaseHook.submitMs
          decodeMs = Math.max(0, totalDrawMs - wasmPrepareMs - submitMs)
        }
        return {
          totalDrawMs,
          wasmPrepareMs,
          decodeMs,
          submitMs,
          submitCalls: phaseHook.submitCalls,
          header: res.header ?? null,
        }
      }

      // Push a validation error scope around the entire benchmark run.
      device.pushErrorScope('validation')

      // --- First frame (captures first-frame PSO compilation + initial GPU submit stall) ---
      await waitFrame()
      const tFirst0 = performance.now()
      g.advance(1)
      const firstDraw = runDrawMeasured(makeLens(g.tick(), true))
      await device.queue.onSubmittedWorkDone()
      const firstFrameWithGpuMs = performance.now() - tFirst0
      const firstFrameCpuMs = firstDraw.totalDrawMs

      // --- Warmup frames ---
      for (let i = 1; i < warmup; i++) {
        await waitFrame()
        g.advance(1)
        runDrawMeasured(makeLens(g.tick(), false))
      }
      await device.queue.onSubmittedWorkDone()
      const wasmMemoryWarmedBytes = wasm.memory.buffer.byteLength

      // Drain warmup timing rows so measured window starts completely clean.
      r.timings()
      r.pass_spans()

      const tickSamples = []
      const drawTotalSamples = []
      const wasmPrepareSamples = []
      const decodeSamples = []
      const submitSamples = []
      const frameCpuSamples = []
      const intervalSamples = []
      const gpuRows = []
      const gpuSpans = []
      const sweepSamples = []
      let lastSweepFrame = -1
      let lastCmdWords = 0
      let lastCmdCount = 0
      let lastDrawCalls = 0
      let lastComputeDispatches = 0
      let lastPayloadBytes = 0

      // Capture raw per-pass timing labels straight from the Wasm timing meter when available.
      const rawStageSamples = new Map()
      const recordStageReport = (rep) => {
        for (const st of rep?.graphics?.stages ?? []) {
          const ms = st?.timing?.gpuMs
          if (st?.executing && Number.isFinite(ms) && ms > 0) {
            let arr = rawStageSamples.get(st.id)
            if (!arr) { arr = []; rawStageSamples.set(st.id, arr) }
            arr.push(ms)
          }
        }
      }
      const captureSweep = () => {
        if (typeof r.gpuPassTimings !== 'function') return
        const s = r.gpuPassTimings()
        if (s && s.frame > warmup && s.frame !== lastSweepFrame) {
          lastSweepFrame = s.frame
          sweepSamples.push(s)
        }
      }

      let prevStart = performance.now()
      for (let i = 0; i < frames; i++) {
        await waitFrame()
        const fStart = performance.now()
        g.advance(1)
        const fAfterTick = performance.now()
        const d = runDrawMeasured(makeLens(g.tick(), false))
        const fEnd = performance.now()

        const tickMs = fAfterTick - fStart
        tickSamples.push(tickMs)
        drawTotalSamples.push(d.totalDrawMs)
        wasmPrepareSamples.push(d.wasmPrepareMs)
        decodeSamples.push(d.decodeMs)
        submitSamples.push(d.submitMs)
        frameCpuSamples.push(fEnd - fStart)
        if (i > 0) intervalSamples.push(fStart - prevStart)
        prevStart = fStart

        if (d.header) {
          lastCmdWords = d.header.cmdWords
          lastCmdCount = d.header.cmdCount
          lastDrawCalls = d.header.drawCalls
          lastComputeDispatches = d.header.computeDispatches
          lastPayloadBytes = d.header.payloadBytes
        }

        const rows = r.timings()
        for (let j = 0; j + 11 < rows.length; j += 12) {
          if (rows[j] > warmup) gpuRows.push(Array.from(rows.slice(j, j + 12)))
        }
        const spanWidth = typeof r.span_width === 'function' ? r.span_width() : 36
        const spans = r.pass_spans()
        for (let j = 0; j + spanWidth - 1 < spans.length; j += spanWidth) {
          if (spans[j] > warmup) gpuSpans.push(Array.from(spans.slice(j, j + spanWidth)))
        }
        captureSweep()
      }

      // Let final GPU timestamp mapAsync callbacks finish landing!
      await device.queue.onSubmittedWorkDone()
      await waitFrame()
      await waitFrame()
      const tailRows = r.timings()
      for (let j = 0; j + 11 < tailRows.length; j += 12) {
        if (tailRows[j] > warmup) gpuRows.push(Array.from(tailRows.slice(j, j + 12)))
      }
      const spanWidth = typeof r.span_width === 'function' ? r.span_width() : 36
      const tailSpans = r.pass_spans()
      for (let j = 0; j + spanWidth - 1 < tailSpans.length; j += spanWidth) {
        if (tailSpans[j] > warmup) gpuSpans.push(Array.from(tailSpans.slice(j, j + spanWidth)))
      }
      captureSweep()

      const finalReport = JSON.parse(r.report())
      recordStageReport(finalReport)
      const frameGraph = typeof r.frame_graph === 'function' ? JSON.parse(r.frame_graph()) : null
      const cacheStats = typeof r.pipelineCacheStats === 'function' ? r.pipelineCacheStats() : null
      const wasmMemoryFinalBytes = wasm.memory.buffer.byteLength
      const jsHeapUsedBytes = performance.memory?.usedJSHeapSize ?? null

      // Optional separate 1-frame WebGPU API call profile (zero perturbation to timed loop above!)
      let opProfile = null
      if (profileOps) {
        const counts = {
          writeBuffer: 0,
          writeBufferBytes: 0,
          writeTexture: 0,
          createBuffer: 0,
          createTexture: 0,
          createTextureView: 0,
          createBindGroup: 0,
          createBindGroupLayout: 0,
          createPipelineLayout: 0,
          createRenderPipeline: 0,
          createComputePipeline: 0,
          createCommandEncoder: 0,
          beginRenderPass: 0,
          beginComputePass: 0,
          renderPassLabels: [],
          computePassLabels: [],
          setPipeline: 0,
          setBindGroup: 0,
          setBindGroupDynamic: 0,
          setVertexBuffer: 0,
          setIndexBuffer: 0,
          draw: 0,
          drawIndexed: 0,
          drawIndirect: 0,
          drawIndexedIndirect: 0,
          dispatchWorkgroups: 0,
          dispatchWorkgroupsIndirect: 0,
          submit: 0,
        }
        const restoreFns = []
        const patch = (proto, name, wrapper) => {
          const orig = proto[name]
          if (typeof orig !== 'function') return
          proto[name] = function (...args) {
            wrapper(args)
            return orig.apply(this, args)
          }
          restoreFns.push(() => { proto[name] = orig })
        }
        patch(GPUQueue.prototype, 'writeBuffer', a => {
          counts.writeBuffer++
          counts.writeBufferBytes += Number(a[4] ?? a[2]?.byteLength ?? 0)
        })
        patch(GPUQueue.prototype, 'writeTexture', () => { counts.writeTexture++ })
        patch(GPUQueue.prototype, 'submit', () => { counts.submit++ })
        patch(GPUDevice.prototype, 'createBuffer', () => { counts.createBuffer++ })
        patch(GPUDevice.prototype, 'createTexture', () => { counts.createTexture++ })
        patch(GPUTexture.prototype, 'createView', () => { counts.createTextureView++ })
        patch(GPUDevice.prototype, 'createBindGroup', () => { counts.createBindGroup++ })
        patch(GPUDevice.prototype, 'createBindGroupLayout', () => { counts.createBindGroupLayout++ })
        patch(GPUDevice.prototype, 'createPipelineLayout', () => { counts.createPipelineLayout++ })
        patch(GPUDevice.prototype, 'createRenderPipeline', () => { counts.createRenderPipeline++ })
        patch(GPUDevice.prototype, 'createComputePipeline', () => { counts.createComputePipeline++ })
        patch(GPUDevice.prototype, 'createCommandEncoder', () => { counts.createCommandEncoder++ })
        patch(GPUCommandEncoder.prototype, 'beginRenderPass', a => {
          counts.beginRenderPass++
          if (a[0]?.label) counts.renderPassLabels.push(a[0].label)
        })
        patch(GPUCommandEncoder.prototype, 'beginComputePass', a => {
          counts.beginComputePass++
          if (a[0]?.label) counts.computePassLabels.push(a[0].label)
        })
        patch(GPURenderPassEncoder.prototype, 'setPipeline', () => { counts.setPipeline++ })
        patch(GPURenderPassEncoder.prototype, 'setBindGroup', a => {
          counts.setBindGroup++
          if (a[2] && a[2].length > 0) counts.setBindGroupDynamic++
        })
        patch(GPURenderPassEncoder.prototype, 'setVertexBuffer', () => { counts.setVertexBuffer++ })
        patch(GPURenderPassEncoder.prototype, 'setIndexBuffer', () => { counts.setIndexBuffer++ })
        patch(GPURenderPassEncoder.prototype, 'draw', () => { counts.draw++ })
        patch(GPURenderPassEncoder.prototype, 'drawIndexed', () => { counts.drawIndexed++ })
        patch(GPURenderPassEncoder.prototype, 'drawIndirect', () => { counts.drawIndirect++ })
        patch(GPURenderPassEncoder.prototype, 'drawIndexedIndirect', () => { counts.drawIndexedIndirect++ })
        patch(GPUComputePassEncoder.prototype, 'setPipeline', () => { counts.setPipeline++ })
        patch(GPUComputePassEncoder.prototype, 'setBindGroup', a => {
          counts.setBindGroup++
          if (a[2] && a[2].length > 0) counts.setBindGroupDynamic++
        })
        patch(GPUComputePassEncoder.prototype, 'dispatchWorkgroups', () => { counts.dispatchWorkgroups++ })
        patch(GPUComputePassEncoder.prototype, 'dispatchWorkgroupsIndirect', () => { counts.dispatchWorkgroupsIndirect++ })
        try {
          g.advance(1)
          r.draw(g, makeLens(g.tick(), false))
        } finally {
          for (let k = restoreFns.length - 1; k >= 0; k--) restoreFns[k]()
        }
        opProfile = counts
      }

      const validationErr = await device.popErrorScope()
      if (validationErr) {
        validationErrors.push(`${validationErr.name ?? 'GPUValidationError'}: ${validationErr.message ?? ''}`)
      }

      // Restore prototypes
      GPUAdapter.prototype.requestDevice = origRequestDevice
      GPUQueue.prototype.writeBuffer = origWriteBuffer
      GPUDevice.prototype.createCommandEncoder = origCreateCommandEncoder
      GPUDevice.prototype.createBindGroup = origCreateBindGroup
      GPUQueue.prototype.submit = origSubmit

      r.free()
      g.free()

      return {
        adapterInfo,
        deviceTimestampQuery,
        wasmInitMs,
        connectMs,
        firstFrameCpuMs,
        firstFrameWithGpuMs,
        firstDrawBreakdown: firstDraw,
        tickSamples,
        drawTotalSamples,
        wasmPrepareSamples,
        decodeSamples,
        submitSamples,
        frameCpuSamples,
        intervalSamples,
        gpuRows,
        gpuSpans,
        sweepSamples,
        rawStages: Object.fromEntries(Array.from(rawStageSamples.entries(), ([k, v]) => [k, v[v.length - 1]])),
        finalReport: {
          internal: finalReport.internal ?? null,
          display: finalReport.display ?? null,
          memoryEstimate: finalReport.memoryEstimate ?? null,
          resources: finalReport.resources ?? null,
          opaqueTriangles: finalReport.opaqueTriangles ?? finalReport.geometry?.visuals?.opaqueTriangles ?? null,
          visibleEntities: finalReport.geometry?.visuals?.visible ?? null,
          totalEntities: finalReport.geometry?.visuals?.entities ?? null,
          visBuffer: finalReport.shading?.visBuffer ?? null,
          gpuFault: finalReport.gpuFault ?? null,
          stages: (finalReport.graphics?.stages ?? [])
            .filter(s => s.executing && s.timing?.gpuMs != null)
            .map(s => ({ id: s.id, gpuMs: s.timing.gpuMs })),
        },
        frameGraphSummary: frameGraph ? {
          atmosphere: frameGraph.atmosphere ?? null,
          visBinned: Boolean(frameGraph.visBinned || frameGraph.renderToggles?.visBinned),
        } : null,
        streamStats: {
          cmdWords: lastCmdWords,
          cmdCount: lastCmdCount,
          drawCalls: lastDrawCalls,
          computeDispatches: lastComputeDispatches,
          payloadBytes: lastPayloadBytes,
        },
        cacheStats,
        memory: {
          wasmMemoryBytes: wasmMemoryFinalBytes,
          wasmMemoryOpeningBytes,
          wasmMemoryWarmedBytes,
          wasmMemoryFinalBytes,
          jsHeapUsedBytes,
          gpuMemoryEstimateBytes: finalReport.memoryEstimate ?? null,
        },
        validationErrors: [...validationErrors, ...uncapturedErrors],
        opProfile,
      }
    }, {
      cfg,
      width: opts.width,
      height: opts.height,
      frames: opts.frames,
      warmup: opts.warmup,
      orders: opts.orders,
      profileOps: opts.profileOps,
      useAsyncPipelines: opts.useAsyncPipelines,
    })

    // Aggregate hardware GPU per-pass timestamps.
    // Row layout from targets/player-web/src/gpu_timing.blood:
    //   0: frame, 1: total_gpu_ms, 2: culling, 3: shadowNear, 4: shadowFar,
    //   5: giUpdate, 6: forward, 7: pyramid(depth), 8: atmosphere(clouds+fog+water+particles),
    //   9: reconstruct(compose/upscale), 10: bloom(post), 11: transfer(present)
    // Span layout (width 36): bucket k has [start = 2 + 2*k, duration = 3 + 2*k];
    //   bucket 16 = volumetric inject (clouds/fog volume).
    const col = idx => raw.gpuRows.map(r => r[idx]).filter(v => Number.isFinite(v) && v >= 0)
    const spanDur = bucket => raw.gpuSpans.map(s => s[3 + bucket * 2]).filter(v => Number.isFinite(v) && v >= 0)

    const totalGpuStats = summarizeStats(col(1))
    const cullingStats = summarizeStats(col(2))
    const shadowNearStats = summarizeStats(col(3))
    const shadowFarStats = summarizeStats(col(4))
    const giStats = summarizeStats(col(5))
    const forwardStats = summarizeStats(col(6))
    const depthStats = summarizeStats(col(7))
    const atmosphereStats = summarizeStats(col(8))
    const reconstructStats = summarizeStats(col(9))
    const bloomStats = summarizeStats(col(10))
    const transferStats = summarizeStats(col(11))
    const volInjectStats = summarizeStats(spanDur(16))

    const postPerFrame = raw.gpuRows.map(r => {
      const b = Number.isFinite(r[10]) ? r[10] : 0
      const t = Number.isFinite(r[11]) ? r[11] : 0
      return (Number.isFinite(r[10]) || Number.isFinite(r[11])) ? b + t : NaN
    }).filter(Number.isFinite)
    const postStats = summarizeStats(postPerFrame)

    // Exact TBDR sweep-line attribution across all hardware timestamped passes when exposed by web/player.mjs.
    const classifyPassBucket = (label) => {
      const l = String(label || '').toLowerCase()
      if (l.includes('depth') || l.includes('occlusion history') || l.includes('scene_order') || l.includes('cull')) return 'depth'
      if (l.includes('shadow') || l.includes('cascade')) return 'shadows'
      if (l.includes('ddgi') || l.includes('radiance cache') || l.includes('probe') || l.includes('ssgi') || l.includes('near-field gi')) return 'gi'
      if (l.includes('cloud') || l.includes('volumetric')) return 'clouds'
      if (l.includes('sky and forward') || l.includes('visbuffer') || l.includes('vis_') || l.includes('scenery_gbuf') || l.includes('deferred_')) return 'forward'
      if (l.includes('contact, atmosphere') || l.includes('motion reprojection') || l.includes('spatial resolve') || l.includes('glossy') || l.includes('contact shadow') || l.includes('occlusion filter')) return 'compose'
      if (l.includes('bloom') || l.includes('present') || l.includes('transfer') || l.includes('histogram') || l.includes('exposure') || l.includes('dof') || l.includes('motion blur') || l.includes('velocity') || l.includes('ui')) return 'post'
      return 'other'
    }
    let sweepSummary = null
    if (Array.isArray(raw.sweepSamples) && raw.sweepSamples.length > 0) {
      const byBucket = { depth: [], shadows: [], gi: [], forward: [], clouds: [], compose: [], post: [], other: [] }
      const byBucketEndDelta = { depth: [], shadows: [], gi: [], forward: [], clouds: [], compose: [], post: [], other: [] }
      const byLabelAttr = new Map()
      const byLabelRaw = new Map()
      const byLabelBegin = new Map()
      const byLabelEnd = new Map()
      const byLabelExcl = new Map()
      const byLabelEndDelta = new Map()
      const overlapRatios = []
      const unionMsArr = []
      const pushMap = (m, k, v) => {
        let arr = m.get(k)
        if (!arr) { arr = []; m.set(k, arr) }
        arr.push(v)
      }
      for (const s of raw.sweepSamples) {
        overlapRatios.push(s.overlapRatio)
        unionMsArr.push(s.unionMs)
        const frameSum = { depth: 0, shadows: 0, gi: 0, forward: 0, clouds: 0, compose: 0, post: 0, other: 0 }
        const frameEndDelta = { depth: 0, shadows: 0, gi: 0, forward: 0, clouds: 0, compose: 0, post: 0, other: 0 }
        const endSweep = attributeCompletionOrderSweep(s.passes)
        let attrSum = 0
        for (let i = 0; i < s.passes.length; i++) {
          const p = s.passes[i]
          const b = classifyPassBucket(p.label)
          const endDelta = endSweep.deltas[i]
          frameSum[b] += p.attributedMs
          attrSum += p.attributedMs
          frameEndDelta[b] += endDelta
          pushMap(byLabelAttr, p.label, p.attributedMs)
          pushMap(byLabelEndDelta, p.label, endDelta)
          pushMap(byLabelRaw, p.label, p.rawMs)
          pushMap(byLabelBegin, p.label, p.beginMs)
          pushMap(byLabelEnd, p.label, p.endMs)
          pushMap(byLabelExcl, p.label, p.exclusiveMs)
        }
        const bucketEndSum = Object.values(frameEndDelta).reduce((acc, v) => acc + v, 0)
        assert.ok(
          Math.abs(bucketEndSum - endSweep.unionMs) < 1e-6,
          `Bucket end-delta sum violated union conservation: sum=${bucketEndSum} union=${endSweep.unionMs}`
        )
        if (Number.isFinite(s.unionMs)) {
          assert.ok(
            Math.abs(attrSum - s.unionMs) < 1e-4,
            `Attributed sweep sum violated union conservation: sum=${attrSum} union=${s.unionMs}`
          )
        }
        for (const k of Object.keys(frameSum)) {
          byBucket[k].push(frameSum[k])
          byBucketEndDelta[k].push(frameEndDelta[k])
        }
      }
      const perPass = Array.from(byLabelAttr.keys()).map(label => ({
        label,
        bucket: classifyPassBucket(label),
        attributed_p50_ms: summarizeStats(byLabelAttr.get(label)).p50,
        end_delta_p50_ms: summarizeStats(byLabelEndDelta.get(label) || []).p50,
        exclusive_p50_ms: summarizeStats(byLabelExcl.get(label) || []).p50,
        begin_p50_ms: summarizeStats(byLabelBegin.get(label) || []).p50,
        end_p50_ms: summarizeStats(byLabelEnd.get(label) || []).p50,
        raw_p50_ms: summarizeStats(byLabelRaw.get(label)).p50,
      })).sort((a, b) => (b.attributed_p50_ms ?? 0) - (a.attributed_p50_ms ?? 0))
      sweepSummary = {
        samples: raw.sweepSamples.length,
        union_gpu_p50_ms: summarizeStats(unionMsArr).p50,
        overlap_ratio_p50: summarizeStats(overlapRatios).p50,
        buckets_attributed_p50_ms: Object.fromEntries(
          Object.entries(byBucket).map(([k, arr]) => [k, summarizeStats(arr).p50])
        ),
        buckets_end_delta_p50_ms: Object.fromEntries(
          Object.entries(byBucketEndDelta).map(([k, arr]) => [k, summarizeStats(arr).p50])
        ),
        per_pass: perPass,
      }
    }

    const cloudStageMs = sweepSummary?.buckets_attributed_p50_ms?.clouds
      ?? raw.rawStages['volumetric cloud shadows and sky dome']
      ?? raw.rawStages['volumetric inject']
      ?? volInjectStats.p50
      ?? atmosphereStats.p50

    const frameCpuStats = summarizeStats(raw.frameCpuSamples)
    const intervalStats = summarizeStats(raw.intervalSamples)
    const steadyFrameMs = totalGpuStats.p50 != null
      ? Math.max(frameCpuStats.p50 ?? 0, totalGpuStats.p50)
      : (frameCpuStats.p50 ?? intervalStats.p50)

    const fpsFromMs = ms => (ms && ms > 0 ? Math.round((1000 / ms) * 100) / 100 : null)
    const allErrors = [...raw.validationErrors, ...pageErrors, ...consoleErrors]
    if (raw.finalReport.gpuFault) allErrors.push(`gpuFault: ${raw.finalReport.gpuFault}`)

    const visBinnedActive = Boolean(
      raw.frameGraphSummary?.visBinned ||
      raw.finalReport.visBuffer?.enabled ||
      raw.finalReport.stages?.some(s => s.id === 'visbuffer unpack' || s.id === 'vis_material_bin')
    )

    return {
      scene: cfg.name,
      width: opts.width,
      height: opts.height,
      internalResolution: raw.finalReport.internal,
      entities: raw.finalReport.totalEntities ?? cfg.meta?.entities ?? null,
      visibleEntities: raw.finalReport.visibleEntities ?? null,
      opaqueTriangles: raw.finalReport.opaqueTriangles ?? null,
      lights: cfg.meta?.lights ?? null,
      clouds: cfg.meta?.clouds ?? null,
      fog: cfg.meta?.fog ?? null,
      visBinnedRequested: Boolean(cfg.visBinnedRequested),
      visBinnedActive,
      adapter: raw.adapterInfo,
      timestampQuerySupported: raw.deviceTimestampQuery,
      startup: {
        wasm_init_ms: Math.round(raw.wasmInitMs * 1000) / 1000,
        connect_ms: Math.round(raw.connectMs * 1000) / 1000,
        first_frame_ms: Math.round(raw.firstFrameWithGpuMs * 1000) / 1000,
        first_frame_cpu_ms: Math.round(raw.firstFrameCpuMs * 1000) / 1000,
        steady_frame_ms: steadyFrameMs != null ? Math.round(steadyFrameMs * 1000) / 1000 : null,
        pso_stall_delta_ms: steadyFrameMs != null
          ? Math.round(Math.max(0, raw.firstFrameWithGpuMs - steadyFrameMs) * 1000) / 1000
          : null,
      },
      frame_time_ms: {
        cpu_total: frameCpuStats,
        raf_interval: intervalStats,
        gpu_total: totalGpuStats,
      },
      fps: {
        from_raf_p50: fpsFromMs(intervalStats.p50),
        from_gpu_p50: fpsFromMs(totalGpuStats.p50),
        from_gpu_p95: fpsFromMs(totalGpuStats.p95),
        from_gpu_p99: fpsFromMs(totalGpuStats.p99),
        from_cpu_p50: fpsFromMs(frameCpuStats.p50),
        effective_p50: fpsFromMs(steadyFrameMs),
      },
      cpu_ms: {
        wasm_tick_ms: summarizeStats(raw.tickSamples),
        draw_total_ms: summarizeStats(raw.drawTotalSamples),
        wasm_prepare_ms: summarizeStats(raw.wasmPrepareSamples),
        decode_ms: summarizeStats(raw.decodeSamples),
        submit_ms: summarizeStats(raw.submitSamples),
      },
      gpu_passes_ms: {
        samples: raw.gpuRows.length,
        total_gpu_ms: totalGpuStats.p50,
        total_gpu_p95_ms: totalGpuStats.p95,
        total_gpu_p99_ms: totalGpuStats.p99,
        depth: sweepSummary?.buckets_attributed_p50_ms?.depth ?? depthStats.p50,
        forward: sweepSummary?.buckets_attributed_p50_ms?.forward ?? forwardStats.p50,
        clouds: cloudStageMs != null ? Math.round(cloudStageMs * 1000) / 1000 : null,
        compose: sweepSummary?.buckets_attributed_p50_ms?.compose ?? reconstructStats.p50 ?? atmosphereStats.p50,
        post: sweepSummary?.buckets_attributed_p50_ms?.post ?? postStats.p50,
        shadows: sweepSummary?.buckets_attributed_p50_ms?.shadows ?? shadowNearStats.p50,
        gi: sweepSummary?.buckets_attributed_p50_ms?.gi ?? giStats.p50,
        attribution_mode: sweepSummary ? 'sweep-line-tbdr' : 'raw-pass-interval',
        ...(sweepSummary ? { sweep_line: sweepSummary } : {}),
        breakdown: {
          culling: cullingStats,
          shadow_near: shadowNearStats,
          shadow_far: shadowFarStats,
          gi_update: giStats,
          forward: forwardStats,
          depth_pyramid: depthStats,
          atmosphere: atmosphereStats,
          volumetric_inject: volInjectStats,
          compose_reconstruct: reconstructStats,
          bloom: bloomStats,
          transfer_present: transferStats,
          post_total: postStats,
        },
        stages: raw.finalReport.stages,
      },
      stream: raw.streamStats,
      pipeline_cache: raw.cacheStats,
      memory: raw.memory,
      validation_error_count: allErrors.length,
      validation_errors: allErrors,
      ...(raw.opProfile ? { op_profile: raw.opProfile } : {}),
    }
  } finally {
    await context.close()
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2))
  if (opts.selfTest) {
    runIntervalMathSelfTest()
    console.log(JSON.stringify({ self_test: 'pass', nested_interval_conservation: true }))
    return
  }
  const clientDir = discoverClientDir(opts.clientDir)
  const executablePath = discoverChromeExecutable()
  const pw = await importPlaywright()

  const server = await startBenchServer({
    clientDir,
    useClientJs: opts.useClientJs,
    webDir: opts.webDir,
  })

  const launchArgs = [
    '--enable-unsafe-webgpu',
    '--disable-dawn-features=timestamp_quantization',
    '--ignore-gpu-blocklist',
    ...(process.platform === 'darwin' ? ['--use-angle=metal'] : []),
    ...(process.platform === 'linux' ? ['--enable-features=Vulkan', '--use-gl=angle', '--use-angle=vulkan'] : []),
    `--window-size=${opts.width},${opts.height}`,
  ]

  let browser
  try {
    browser = await pw.chromium.launch({
      headless: !opts.headed,
      executablePath,
      args: launchArgs,
    })

    const results = []
    for (const sceneName of opts.scenes) {
      const cfg = sceneName === 'exported-web'
        ? {
            name: path.basename(opts.webDir),
            exportedWeb: true,
            worldJson: '',
            camera: { eye: [0, 14, 28], target: [0, 2, -6], fov: 50 },
            visBinnedRequested: false,
            meta: {},
          }
        : buildSceneConfig(sceneName)
      const res = await runSceneInBrowser(browser, server.url, cfg, opts)
      results.push(res)
    }

    const totalValidationErrors = results.reduce((sum, r) => sum + r.validation_error_count, 0)
    const report = {
      harness: 'webgpu-1440p-bench',
      timestamp: new Date().toISOString(),
      platform: `${os.platform()} ${os.arch()} ${os.release()}`,
      cpu: os.cpus()[0]?.model ?? 'unknown',
      browser: browser.version(),
      resolution: `${opts.width}x${opts.height}`,
      width: opts.width,
      height: opts.height,
      warmup: opts.warmup,
      frames: opts.frames,
      player_source: opts.useClientJs ? path.join(clientDir, 'player.js') : path.join(ROOT, 'web/player.mjs'),
      wasm_path: path.join(clientDir, 'player_bg.wasm'),
      use_async_pipelines: opts.useAsyncPipelines,
      validation_error_count: totalValidationErrors,
      scenes: results,
    }

    const jsonText = JSON.stringify(report, null, 2)
    if (opts.outPath) {
      fs.mkdirSync(path.dirname(opts.outPath), { recursive: true })
      fs.writeFileSync(opts.outPath, jsonText + '\n', 'utf8')
    }
    console.log(opts.compactJson ? JSON.stringify(report) : jsonText)

    if (opts.strictAssert) {
      assert.equal(totalValidationErrors, 0, `Expected 0 WebGPU/browser validation errors, got ${totalValidationErrors}`)
      for (const r of results) {
        assert.equal(r.frame_time_ms.cpu_total.n, opts.frames, `${r.scene}: expected ${opts.frames} measured frames`)
        assert.ok(r.memory.wasmMemoryBytes > 0, `${r.scene}: expected non-zero wasmMemoryBytes`)
      }
    }
  } finally {
    await browser?.close()
    await server.close()
  }
}

main().catch(err => {
  console.error(err?.stack || String(err))
  process.exit(1)
})
