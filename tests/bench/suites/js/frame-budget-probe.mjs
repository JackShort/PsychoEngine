// Permanent Frame-Budget & GPU Upload Attribution Guard Probe (Node.js / Wasm).
//
// Zero edits to `web/player.mjs`: intercepts WebGPU `createBuffer`, `queue.writeBuffer`,
// and `queue.writeTexture` via an instrumented mock WebGPU device in Node.js while driving
// the unmodified Wasm player on the real 24,265-entity / 1,000-moving-unit city scene.
//
// Modes:
//   --mode upload      Per-frame GPU upload byte attribution (cold Frame 0, static camera
//                      pan, and 1,000 moving units) + sorted top_upload_buffers breakdown.
//   --mode prepare     Live `draw()` CPU prepare timing at `--threads 1` vs `--threads 4`
//                      using real Node `worker_threads` (`pe_prepare_help` helpers) with
//                      exact helper busy-time (`helper_active_ratio`) and chunk telemetry.
//   --mode worker-step `city-worker.mjs`-style steady simulation across 120-tick checkpoint
//                      retention boundaries (`step_p50_ms`, `step_p95_ms`, `step_p99_ms`,
//                      `checkpoint_spike_ratio = p99 / p50`, and digest/ledger parity).
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'
import { Worker, isMainThread, workerData } from 'node:worker_threads'
import { setTimeout as delay } from 'node:timers/promises'

// ---------------------------------------------------------------------------
// Worker Thread Entrypoint (Draw Prepare Helpers for `--mode prepare`)
// ---------------------------------------------------------------------------

if (!isMainThread) {
  const { clientDir, module, memory, thread, helperIndex, statsBuf, ctrlBuf } = workerData
  const player = await import(pathToFileURL(resolve(clientDir, 'player.js')).href)
  const initRes = player.initSync({ module, memory, thread })
  const e = initRes?.exports ?? initRes
  const cpu = new Int32Array(memory.buffer, e.pe_thread_control(), 192)
  const ctrl = new Int32Array(ctrlBuf)
  const stats = new Float64Array(statsBuf)
  const base = helperIndex * 2

  Atomics.add(cpu, 1, 1)
  Atomics.notify(cpu, 1)
  let busyMs = 0
  let helpCalls = 0
  try {
    for (;;) {
      const pulse = Atomics.load(cpu, 0)
      if (Atomics.load(cpu, 2)) break
      const recording = Atomics.load(ctrl, 0) === 1
      const t0 = recording ? performance.now() : 0
      const didWork = e.pe_prepare_help()
      if (didWork) {
        if (recording) {
          busyMs += performance.now() - t0
          helpCalls += 1
        }
      } else {
        Atomics.wait(cpu, 0, pulse)
      }
    }
  } finally {
    stats[base] = busyMs
    stats[base + 1] = helpCalls
    e.pe_prepare_stopped?.()
    Atomics.sub(cpu, 1, 1)
  }
  process.exit(0)
}

// ---------------------------------------------------------------------------
// CLI Parsing
// ---------------------------------------------------------------------------

function parseArgs(argv) {
  const out = {
    mode: 'upload',
    clientDir: null,
    appDir: null,
    orders: 'orders.venom',
    width: 960,
    height: 540,
    threads: 1,
    quick: false,
    warmup: null,
    frames: null,
    ticks: null,
    workerMode: 'auto',
  }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    if (a === '--mode') out.mode = argv[++i]
    else if (a === '--client') out.clientDir = resolve(argv[++i])
    else if (a === '--app') out.appDir = resolve(argv[++i])
    else if (a === '--orders') out.orders = argv[++i]
    else if (a === '--width') out.width = Number(argv[++i])
    else if (a === '--height') out.height = Number(argv[++i])
    else if (a === '--threads') out.threads = Math.max(1, Number(argv[++i]) | 0)
    else if (a === '--warmup') out.warmup = Number(argv[++i])
    else if (a === '--frames') out.frames = Number(argv[++i])
    else if (a === '--ticks') out.ticks = Number(argv[++i])
    else if (a === '--worker-mode') out.workerMode = argv[++i]
    else if (a === '--quick') out.quick = true
    else throw new Error(`Unknown argument: ${a}`)
  }
  if (!out.clientDir) throw new Error('--client <dir> is required')
  if (!out.appDir) throw new Error('--app <dir> is required')
  return out
}

const sha256 = data => createHash('sha256').update(data).digest('hex')

function summarize(values) {
  if (!values.length) {
    return { n: 0, min: 0, p50: 0, mean: 0, p95: 0, p99: 0, max: 0 }
  }
  const s = [...values].sort((a, b) => a - b)
  const n = s.length
  const pct = q => s[Math.min(n - 1, Math.max(0, Math.ceil(n * q) - 1))]
  const mean = s.reduce((acc, v) => acc + v, 0) / n
  return { n, min: s[0], p50: pct(0.5), mean, p95: pct(0.95), p99: pct(0.99), max: s[n - 1] }
}

// ---------------------------------------------------------------------------
// Instrumented Mock WebGPU Device (100% Exact `writeBuffer` / `writeTexture` Attribution)
// ---------------------------------------------------------------------------

function installMockWebGpu(width, height, { trackAttribution = true } = {}) {
  if (typeof globalThis.GPUMapMode === 'undefined') {
    globalThis.GPUMapMode = { READ: 1, WRITE: 2 }
  }
  if (typeof globalThis.GPUBufferUsage === 'undefined') {
    globalThis.GPUBufferUsage = {
      MAP_READ: 1, MAP_WRITE: 2, COPY_SRC: 4, COPY_DST: 8,
      INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128, INDIRECT: 256, QUERY_RESOLVE: 512,
    }
  }
  if (typeof globalThis.GPUTextureUsage === 'undefined') {
    globalThis.GPUTextureUsage = {
      COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, STORAGE_BINDING: 8, RENDER_ATTACHMENT: 16,
    }
  }
  if (typeof globalThis.GPUShaderStage === 'undefined') {
    globalThis.GPUShaderStage = { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 }
  }

  let frameState = makeFrameAccumulator()
  function makeFrameAccumulator() {
    return {
      buffers: new Map(), // label -> { writes, bytes, zeroOffsetBytes }
      totalWrites: 0,
      totalBytes: 0,
      textureWrites: 0,
      textureBytes: 0,
      buffersCreated: 0,
      buffersCreatedBytes: 0,
      submitCount: 0,
    }
  }

  const resetFrame = () => {
    const prev = frameState
    frameState = makeFrameAccumulator()
    return prev
  }

  const noopView = {}
  const noopPipeline = { getBindGroupLayout: () => ({}) }
  const noopRenderPass = {
    setPipeline() {},
    setBindGroup() {},
    setVertexBuffer() {},
    setIndexBuffer() {},
    setViewport() {},
    setScissorRect() {},
    setBlendConstant() {},
    setStencilReference() {},
    beginOcclusionQuery() {},
    endOcclusionQuery() {},
    draw() {},
    drawIndexed() {},
    drawIndirect() {},
    drawIndexedIndirect() {},
    end() {},
  }
  const noopComputePass = {
    setPipeline() {},
    setBindGroup() {},
    dispatchWorkgroups() {},
    dispatchWorkgroupsIndirect() {},
    end() {},
  }
  const noopCmdBuf = {}
  const noopEncoder = {
    beginRenderPass: () => noopRenderPass,
    beginComputePass: () => noopComputePass,
    // The data of a picture comes in one buffer and is copied from there.
    copyBufferToBuffer(from, _at, to, dstOff, len) { if (from?.label === 'uploads') attribute(to, dstOff, len) },
    copyBufferToTexture() {},
    copyTextureToBuffer() {},
    copyTextureToTexture() {},
    clearBuffer() {},
    resolveQuerySet() {},
    finish: () => noopCmdBuf,
  }

  // Note: intentionally exclude 'timestamp-query' so the driver does not wait on async GPU timestamps.
  const features = new Set(['shader-f16', 'texture-compression-bc'])
  const limits = {
    maxTextureDimension2D: 8192,
    maxTextureArrayLayers: 256,
    maxStorageBuffersPerShaderStage: 10,
    maxSampledTexturesPerShaderStage: 16,
    maxColorAttachments: 8,
    maxBindGroups: 4,
    maxComputeWorkgroupStorageSize: 32768,
    maxBufferSize: 1073741824,
    maxStorageBufferBindingSize: 134217728,
    maxUniformBufferBindingSize: 65536,
  }

  const adapterInfo = {
    vendor: 'mock',
    architecture: 'node-frame-budget-probe',
    description: 'Node Instrumented Mock WebGPU Device',
    isFallbackAdapter: false,
  }

  const attribute = (buf, dstOff, len) => {
    frameState.totalWrites += 1
    frameState.totalBytes += len
    if (trackAttribution) {
      const label = buf?.label || '<unlabeled>'
      let rec = frameState.buffers.get(label)
      if (!rec) {
        rec = { writes: 0, bytes: 0, zeroOffsetBytes: 0 }
        frameState.buffers.set(label, rec)
      }
      rec.writes += 1
      rec.bytes += len
      if ((dstOff | 0) === 0) rec.zeroOffsetBytes += len
    }
  }
  let nextBufId = 1
  const mockDevice = {
    features,
    limits,
    adapterInfo,
    createBuffer(desc) {
      const label = desc?.label || '<unlabeled>'
      const size = Number(desc?.size || 0)
      if (trackAttribution) {
        frameState.buffersCreated += 1
        frameState.buffersCreatedBytes += size
      }
      return {
        _id: nextBufId++,
        label,
        size,
        usage: desc?.usage || 0,
        destroy() {},
        mapAsync: () => Promise.resolve(),
        getMappedRange: (off = 0, len) => new ArrayBuffer(len ?? size),
        unmap() {},
      }
    },
    createTexture(desc) {
      const w = desc?.size?.width ?? (Array.isArray(desc?.size) ? desc.size[0] : 1)
      const h = desc?.size?.height ?? (Array.isArray(desc?.size) ? desc.size[1] : 1)
      return {
        label: desc?.label || '<texture>',
        width: w,
        height: h,
        createView: () => noopView,
        destroy() {},
      }
    },
    createSampler: () => ({}),
    createShaderModule: () => ({}),
    createBindGroupLayout: () => ({}),
    createPipelineLayout: () => ({}),
    createBindGroup: () => ({}),
    createRenderPipeline: () => noopPipeline,
    createComputePipeline: () => noopPipeline,
    createRenderPipelineAsync: () => Promise.resolve(noopPipeline),
    createComputePipelineAsync: () => Promise.resolve(noopPipeline),
    createQuerySet: () => ({ destroy() {} }),
    createCommandEncoder: () => noopEncoder,
    pushErrorScope() {},
    popErrorScope: () => Promise.resolve(null),
    destroy() {},
    queue: {
      writeBuffer(buf, dstOff, data, dataOff = 0, byteLen) {
        attribute(buf, dstOff, byteLen !== undefined ? Number(byteLen) : Math.max(0, (data?.byteLength ?? 0) - Number(dataOff || 0)))
      },
      writeTexture(_dest, data, _layout, _size) {
        const len = data?.byteLength ?? 0
        frameState.textureWrites += 1
        frameState.textureBytes += len
      },
      submit() {
        frameState.submitCount += 1
      },
    },
  }

  const mockAdapter = {
    info: adapterInfo,
    features,
    limits,
    isFallbackAdapter: false,
    requestDevice: () => Promise.resolve(mockDevice),
  }

  const gpuObj = {
    getPreferredCanvasFormat: () => 'bgra8unorm',
    requestAdapter: () => Promise.resolve(mockAdapter),
  }

  // Node 22+ exposes `globalThis.navigator` as a non-writable getter property; override safely.
  Object.defineProperty(globalThis, 'navigator', {
    value: { ...(globalThis.navigator || {}), gpu: gpuObj },
    configurable: true,
    writable: true,
  })

  const swapTex = { width, height, createView: () => noopView }
  const mockContext = {
    canvas: null,
    configure() {},
    getCurrentTexture: () => swapTex,
  }
  const mockCanvas = {
    width,
    height,
    getContext: () => mockContext,
  }
  mockContext.canvas = mockCanvas

  return { mockCanvas, mockDevice, resetFrame, getFrame: () => frameState }
}

// ---------------------------------------------------------------------------
// City Asset Loading Helper (Matches `tests/runtime/harness.mjs` Layout)
// ---------------------------------------------------------------------------

function loadCityAssets(appDir, ordersName) {
  const worldText = readFileSync(resolve(appDir, 'world.json'), 'utf8')
  const world = JSON.parse(worldText)
  const sceneryPath = resolve(appDir, 'scenery.json')
  const sceneryText = existsSync(sceneryPath) ? readFileSync(sceneryPath, 'utf8') : '{"materials":[],"pages":[]}'
  const meta = JSON.parse(sceneryText)

  const ordersPath = resolve(appDir, ordersName)
  const orders = existsSync(ordersPath) ? readFileSync(ordersPath) : new Uint8Array()

  // Concatenate foundation + any parts listed on pages[0] (identical to harness.mjs fetchFoundation).
  const foundationParts = ['foundation', ...(meta.pages?.[0]?.parts ?? []).map(p => p.name)]
  const chunks = []
  for (const partName of foundationParts) {
    const p = resolve(appDir, 'scenery', `${partName}.mesh`)
    if (existsSync(p)) chunks.push(readFileSync(p))
  }
  const baseBytes = chunks.length ? Buffer.concat(chunks) : new Uint8Array()

  const extraPages = []
  for (const page of (meta.pages ?? []).slice(1)) {
    const p = resolve(appDir, 'scenery', `${page.name}.mesh`)
    if (existsSync(p)) extraPages.push({ id: page.id, bytes: readFileSync(p) })
  }

  const materials = []
  if (meta.materials?.length) {
    const coarse = resolve(appDir, 'materials/coarse.mat')
    if (existsSync(coarse)) materials.push(readFileSync(coarse))
    for (const m of meta.materials) {
      const fine = resolve(appDir, `materials/${m.slot}-${m.detailEdge ?? 512}.mat`)
      if (existsSync(fine)) materials.push(readFileSync(fine))
    }
  }

  const skyPath = resolve(appDir, 'world.sky')
  const sky = world.game?.environment?.sky?.asset && existsSync(skyPath) ? readFileSync(skyPath) : null

  return { worldText, world, sceneryText, meta, orders, baseBytes, extraPages, materials, sky }
}

function makeCameraLens(world, tick, angle) {
  const camEnt = world.scene.entities.find(e => e.components?.Camera)
  const cam = camEnt?.components
  const baseEye = cam?.Transform?.translation ?? [0, 14, 28]
  const target = cam?.Camera?.target ?? [0, 1, 0]
  const fov = cam?.Camera?.fov ?? 50
  const [x, y, z] = baseEye
  const eye = angle === 0
    ? baseEye
    : [x * Math.cos(angle) + z * Math.sin(angle), y, z * Math.cos(angle) - x * Math.sin(angle)]
  return {
    eye,
    target,
    fov,
    scale: 1,
    jitter: true,
    cut: false,
    clearGi: false,
    alpha: 1,
    seconds: tick / 60,
  }
}

function aggregateUploadBreakdown(frames) {
  const n = frames.length
  if (!n) {
    return {
      frames: 0,
      meanBytes: 0,
      p50Bytes: 0,
      p95Bytes: 0,
      meanWrites: 0,
      meanTextureBytes: 0,
      meanPayloadBytes: 0,
      topBuffers: [],
    }
  }
  const totals = frames.map(f => f.totalBytes)
  const totalSum = totals.reduce((a, b) => a + b, 0)
  const writesSum = frames.reduce((a, f) => a + f.totalWrites, 0)
  const texSum = frames.reduce((a, f) => a + f.textureBytes, 0)
  const paySum = frames.reduce((a, f) => a + (f.payloadBytes ?? 0), 0)

  const byLabel = new Map()
  for (const f of frames) {
    for (const [label, rec] of f.buffers.entries()) {
      let acc = byLabel.get(label)
      if (!acc) {
        acc = { label, writes: 0, bytes: 0, zeroOffsetBytes: 0 }
        byLabel.set(label, acc)
      }
      acc.writes += rec.writes
      acc.bytes += rec.bytes
      acc.zeroOffsetBytes += rec.zeroOffsetBytes
    }
  }

  const meanBytes = totalSum / n
  const topBuffers = [...byLabel.values()]
    .map(rec => ({
      label: rec.label,
      writes_per_frame: Number((rec.writes / n).toFixed(2)),
      bytes_per_frame: Math.round(rec.bytes / n),
      zero_offset_bytes_per_frame: Math.round(rec.zeroOffsetBytes / n),
      pct_of_frame: totalSum > 0 ? Number(((rec.bytes / totalSum) * 100).toFixed(2)) : 0,
    }))
    .sort((a, b) => b.bytes_per_frame - a.bytes_per_frame || a.label.localeCompare(b.label))

  const stats = summarize(totals)
  return {
    frames: n,
    meanBytes: Math.round(meanBytes),
    p50Bytes: Math.round(stats.p50),
    p95Bytes: Math.round(stats.p95),
    meanWrites: Number((writesSum / n).toFixed(2)),
    meanTextureBytes: Math.round(texSum / n),
    meanPayloadBytes: Math.round(paySum / n),
    topBuffers,
  }
}

// ---------------------------------------------------------------------------
// Mode A: Per-Frame GPU Upload Byte Attribution
// ---------------------------------------------------------------------------

async function runUploadAttribution(cfg) {
  const { mockCanvas, resetFrame } = installMockWebGpu(cfg.width, cfg.height, { trackAttribution: true })
  const player = await import(pathToFileURL(resolve(cfg.clientDir, 'player.js')).href)
  const wasmBytes = readFileSync(resolve(cfg.clientDir, 'player_bg.wasm'))
  const mod = new WebAssembly.Module(wasmBytes)
  const initRes = player.initSync({ module: mod })
  const mem = initRes?.memory ?? initRes?.exports?.memory
  const assets = loadCityAssets(cfg.appDir, cfg.orders)

  const memInitial = mem ? mem.buffer.byteLength : 0
  const game = new player.Game(assets.worldText, assets.orders)
  let renderer = null
  try {
    resetFrame()
    renderer = await player.Renderer.connect(
      mockCanvas,
      game,
      assets.sceneryText,
      assets.baseBytes,
      false,
      cfg.width,
      cfg.height,
      1,
      false,
    )
    if (assets.sky && renderer.sky) renderer.sky(assets.sky)
    for (const mat of assets.materials) renderer.materials?.(mat)
    for (const page of assets.extraPages) renderer.page?.(page.id, page.bytes)
    const setupFrame = resetFrame()

    const drawMeasured = (lens) => {
      resetFrame()
      const t0 = performance.now()
      const ok = renderer.draw(game, JSON.stringify(lens))
      const drawMs = performance.now() - t0
      assert.ok(ok, 'renderer.draw returned falsy')
      const acc = resetFrame()
      acc.drawMs = drawMs
      acc.payloadBytes = renderer._lastHeader?.payloadBytes ?? acc.totalBytes
      acc.cmdWords = renderer._lastHeader?.cmdWords ?? 0
      acc.drawCalls = renderer._lastHeader?.drawCalls ?? 0
      acc.computeDispatches = renderer._lastHeader?.computeDispatches ?? 0
      return acc
    }

    // Frame 0 (cold)
    const coldLens = makeCameraLens(assets.world, game.tick(), 0)
    coldLens.cut = true
    const coldFrame = drawMeasured(coldLens)

    // Phase 1: Static scene (camera pan only, simulation paused at tick 0)
    const staticWarmup = cfg.warmup ?? (cfg.quick ? 3 : 6)
    const staticCount = cfg.frames ?? (cfg.quick ? 10 : 24)
    const staticFrames = []
    for (let i = 0; i < staticWarmup + staticCount; i++) {
      const lens = makeCameraLens(assets.world, game.tick(), (i + 1) * Math.PI / 720)
      const acc = drawMeasured(lens)
      if (i >= staticWarmup) staticFrames.push(acc)
    }

    // Phase 1b: Static camera + static scene (zero camera movement, isolates pure unconditional uploads)
    const stillCount = cfg.quick ? 4 : 8
    const stillFrames = []
    const fixedAngle = (staticWarmup + staticCount) * Math.PI / 720
    for (let i = 0; i < stillCount; i++) {
      const lens = makeCameraLens(assets.world, game.tick(), fixedAngle)
      stillFrames.push(drawMeasured(lens))
    }

    // Phase 2: 1,000 moving units (advance simulation every frame + gentle camera orbit)
    const movingWarmup = cfg.warmup ?? (cfg.quick ? 3 : 6)
    const movingCount = cfg.frames ?? (cfg.quick ? 10 : 24)
    const movingFrames = []
    for (let i = 0; i < movingWarmup + movingCount; i++) {
      game.advance(1)
      const lens = makeCameraLens(assets.world, game.tick(), fixedAngle + (i + 1) * Math.PI / 720)
      const acc = drawMeasured(lens)
      if (i >= movingWarmup) movingFrames.push(acc)
    }

    const coldSummary = aggregateUploadBreakdown([coldFrame])
    const staticSummary = aggregateUploadBreakdown(staticFrames)
    const stillSummary = aggregateUploadBreakdown(stillFrames)
    const movingSummary = aggregateUploadBreakdown(movingFrames)
    const staticDrawStats = summarize(staticFrames.map(f => f.drawMs))
    const movingDrawStats = summarize(movingFrames.map(f => f.drawMs))

    const report = renderer.report ? JSON.parse(renderer.report()) : {}
    const memFinal = mem ? mem.buffer.byteLength : 0
    const movingEntities = assets.world.scene.entities.filter(e => e.components?.Body?.kind === 'dynamic').length

    console.log(JSON.stringify({
      mode: 'upload',
      wasmSha256: sha256(wasmBytes),
      entities: assets.world.scene.entities.length,
      movingEntities,
      resolution: [cfg.width, cfg.height],
      setup_upload_bytes: setupFrame.totalBytes,
      setup_buffers_created: setupFrame.buffersCreated,
      cold_frame0_upload_bytes: coldSummary.meanBytes,
      cold_frame0_payload_bytes: coldFrame.payloadBytes,
      cold_frame0_top_buffers: coldSummary.topBuffers.slice(0, 12),
      steady_still_upload_bytes_per_frame: stillSummary.meanBytes,
      steady_still_top_buffers: stillSummary.topBuffers.slice(0, 12),
      steady_static_upload_bytes_per_frame: staticSummary.meanBytes,
      steady_static_upload_p50_bytes: staticSummary.p50Bytes,
      steady_static_writes_per_frame: staticSummary.meanWrites,
      steady_static_payload_bytes_per_frame: staticSummary.meanPayloadBytes,
      steady_static_draw_p50_ms: staticDrawStats.p50,
      steady_static_top_buffers: staticSummary.topBuffers.slice(0, 15),
      steady_moving_1k_upload_bytes_per_frame: movingSummary.meanBytes,
      steady_moving_1k_upload_p50_bytes: movingSummary.p50Bytes,
      steady_moving_1k_writes_per_frame: movingSummary.meanWrites,
      steady_moving_1k_payload_bytes_per_frame: movingSummary.meanPayloadBytes,
      steady_moving_1k_draw_p50_ms: movingDrawStats.p50,
      top_upload_buffers: movingSummary.topBuffers.slice(0, 15),
      draw_calls_per_frame: movingFrames.at(-1)?.drawCalls ?? 0,
      compute_dispatches_per_frame: movingFrames.at(-1)?.computeDispatches ?? 0,
      visible_entities: report?.geometry?.visuals?.visible ?? null,
      opaque_triangles: report?.geometry?.visuals?.opaqueTriangles ?? null,
      tick: game.tick(),
      digest: game.digest(),
      memoryBytes: { initial: memInitial, final: memFinal },
    }))
  } finally {
    renderer?.free?.()
    game.free()
  }
}

// ---------------------------------------------------------------------------
// Mode B: Live `draw()` CPU Prepare Time & Multi-Core Speedup (`1T` vs `4T`)
// ---------------------------------------------------------------------------

async function runPrepareTiming(cfg) {
  const { mockCanvas, resetFrame } = installMockWebGpu(cfg.width, cfg.height, { trackAttribution: false })
  const player = await import(pathToFileURL(resolve(cfg.clientDir, 'player.js')).href)
  const wasmBytes = readFileSync(resolve(cfg.clientDir, 'player_bg.wasm'))
  const mod = new WebAssembly.Module(wasmBytes)
  const initRes = player.initSync({ module: mod })
  const mem = initRes?.memory ?? initRes?.exports?.memory
  const e = initRes?.exports ?? initRes
  const hasThreads = typeof e.pe_thread_control === 'function' && typeof player.pe_thread_stack === 'function'
  const cpu = hasThreads ? new Int32Array(mem.buffer, e.pe_thread_control(), 192) : null
  const helperCount = hasThreads ? Math.max(0, cfg.threads - 1) : 0

  const statsBuf = new SharedArrayBuffer(Math.max(1, helperCount) * 2 * 8)
  const ctrlBuf = new SharedArrayBuffer(16)
  const statsView = new Float64Array(statsBuf)
  const ctrlView = new Int32Array(ctrlBuf)

  const workers = []
  const exited = []
  if (helperCount > 0) {
    for (let i = 0; i < helperCount; i++) {
      const w = new Worker(new URL(import.meta.url), {
        workerData: {
          clientDir: cfg.clientDir,
          module: mod,
          memory: mem,
          thread: player.pe_thread_stack(2),
          helperIndex: i,
          statsBuf,
          ctrlBuf,
        },
      })
      workers.push(w)
      exited.push(new Promise((ok, bad) => {
        w.on('error', bad)
        w.on('exit', code => code ? bad(new Error(`helper ${i} exited ${code}`)) : ok())
      }))
    }
    const deadline = performance.now() + 30000
    while (Atomics.load(cpu, 1) < helperCount) {
      if (performance.now() > deadline) throw new Error('timed out waiting for prepare helper workers')
      await delay(1)
    }
  }

  const assets = loadCityAssets(cfg.appDir, cfg.orders)
  const game = new player.Game(assets.worldText, assets.orders)
  let renderer = null
  try {
    renderer = await player.Renderer.connect(
      mockCanvas,
      game,
      assets.sceneryText,
      assets.baseBytes,
      false,
      cfg.width,
      cfg.height,
      1,
      false,
    )
    if (assets.sky && renderer.sky) renderer.sky(assets.sky)
    for (const mat of assets.materials) renderer.materials?.(mat)
    for (const page of assets.extraPages) renderer.page?.(page.id, page.bytes)

    const warmup = cfg.warmup ?? (cfg.quick ? 6 : 16)
    const count = cfg.frames ?? (cfg.quick ? 24 : 60)

    // Warm up caches, pipelines, and steady-state pools.
    for (let i = 0; i < warmup; i++) {
      game.advance(1)
      const lens = makeCameraLens(assets.world, game.tick(), (i + 1) * Math.PI / 720)
      if (i === 0) lens.cut = true
      assert.ok(renderer.draw(game, JSON.stringify(lens)), 'warmup draw failed')
    }

    const helpedBefore = cpu ? Atomics.load(cpu, 4) : 0
    let writeBytesSum = 0
    const drawSamples = []
    const stepSamples = []
    const breakdownSamples = []

    Atomics.store(ctrlView, 0, 1)
    const wallStart = performance.now()
    for (let i = 0; i < count; i++) {
      const ts0 = performance.now()
      game.advance(1)
      stepSamples.push(performance.now() - ts0)

      const lens = makeCameraLens(assets.world, game.tick(), (warmup + i + 1) * Math.PI / 720)
      resetFrame()
      const td0 = performance.now()
      const ok = renderer.draw(game, JSON.stringify(lens))
      const dt = performance.now() - td0
      assert.ok(ok, `draw failed at sample ${i}`)
      const acc = resetFrame()
      writeBytesSum += acc.totalBytes
      drawSamples.push(dt)
      if (typeof renderer.cpu === 'function') {
        const bd = renderer.cpu()
        if (bd && bd.length >= 3) breakdownSamples.push([bd[0], bd[1], bd[2]])
      }
    }
    const totalWallMs = performance.now() - wallStart
    Atomics.store(ctrlView, 0, 0)
    const helpedAfter = cpu ? Atomics.load(cpu, 4) : 0
    const drawHelpedChunks = helpedAfter - helpedBefore

    // Shutdown helpers so they flush their exact busyMs into statsView before we read it.
    if (workers.length > 0) {
      Atomics.store(cpu, 2, 1)
      Atomics.add(cpu, 0, 1)
      Atomics.notify(cpu, 0)
      await Promise.all(exited)
    }

    let helperBusyMsSum = 0
    let helperCallsSum = 0
    for (let i = 0; i < helperCount; i++) {
      helperBusyMsSum += statsView[i * 2]
      helperCallsSum += statsView[i * 2 + 1]
    }
    const totalDrawMs = drawSamples.reduce((a, b) => a + b, 0)
    const helperActiveRatio = helperCount > 0 && totalDrawMs > 0
      ? Number((helperBusyMsSum / (helperCount * totalDrawMs)).toFixed(4))
      : 0

    const drawStats = summarize(drawSamples)
    const stepStats = summarize(stepSamples)
    const breakdownP50 = breakdownSamples.length
      ? [
          summarize(breakdownSamples.map(b => b[0])).p50,
          summarize(breakdownSamples.map(b => b[1])).p50,
          summarize(breakdownSamples.map(b => b[2])).p50,
        ]
      : null

    console.log(JSON.stringify({
      mode: 'prepare',
      wasmSha256: sha256(wasmBytes),
      threadsRequested: cfg.threads,
      threadsActive: 1 + helperCount,
      helpers: helperCount,
      hasThreads,
      frames: count,
      draw: drawStats,
      step: stepStats,
      breakdownP50Ms: breakdownP50,
      totalDrawWallMs: Number(totalDrawMs.toFixed(3)),
      totalLoopWallMs: Number(totalWallMs.toFixed(3)),
      drawHelpedChunks,
      drawHelpedChunksPerFrame: Number((drawHelpedChunks / count).toFixed(2)),
      helperBusyMsSum: Number(helperBusyMsSum.toFixed(3)),
      helperCallsSum,
      helperActiveRatio,
      meanUploadBytesPerFrame: Math.round(writeBytesSum / count),
      tick: game.tick(),
      digest: game.digest(),
      memoryBytes: { final: mem ? mem.buffer.byteLength : 0 },
    }))
  } finally {
    renderer?.free?.()
    game.free()
    if (workers.length > 0 && cpu && Atomics.load(cpu, 2) === 0) {
      Atomics.store(cpu, 2, 1)
      Atomics.add(cpu, 0, 1)
      Atomics.notify(cpu, 0)
      await Promise.allSettled(exited)
    }
  }
}

// ---------------------------------------------------------------------------
// Mode C: Worker Simulation Step p50/p95/p99 & Checkpoint Tail Latency
// ---------------------------------------------------------------------------

async function runWorkerStep(cfg) {
  const player = await import(pathToFileURL(resolve(cfg.clientDir, 'player.js')).href)
  const wasmBytes = readFileSync(resolve(cfg.clientDir, 'player_bg.wasm'))
  const mod = new WebAssembly.Module(wasmBytes)
  const initRes = player.initSync({ module: mod })
  const mem = initRes?.memory ?? initRes?.exports?.memory
  const e = initRes?.exports ?? initRes

  const assets = loadCityAssets(cfg.appDir, cfg.orders)
  // Build the exact `city-worker.mjs` 1,000-moving-body fixture from the city world so
  // Rust and Venom run an identical 1,000-dynamic-body workload across checkpoint boundaries.
  const project = structuredClone(assets.world)
  delete project.files
  const entities = project.scene.entities.slice(0, 1001)
  for (let i = 1; i < entities.length; i++) {
    entities[i].components.Driver = {}
    entities[i].components.Body = {
      kind: 'dynamic',
      shape: { type: 'sphere', radius: 0.018 },
      mask: 0,
      terrain: false,
    }
  }
  project.scene.entities = entities
  const worldText = JSON.stringify(project)

  const memBytes = () => (mem ? mem.buffer.byteLength : 0)
  const memInitial = memBytes()
  const game = new player.Game(worldText, assets.orders)
  const handle = game._handle
  const useWorkerAbi = cfg.workerMode === 'worker' || (cfg.workerMode === 'auto' && typeof e.pe_tick_begin === 'function' && handle)
  let job = useWorkerAbi ? e.pe_tick_begin(handle) : null
  if (useWorkerAbi) assert.ok(job, 'pe_tick_begin failed')

  const memOpened = memBytes()
  const warmup = cfg.warmup ?? (cfg.quick ? 120 : 200)
  // Cross multiple 120-tick checkpoint retention & eviction boundaries (matching city-worker.mjs).
  const count = cfg.ticks ?? (cfg.quick ? 600 : 1800)

  const runTick = (tickIndex) => {
    if (!job) {
      game.advance(1)
      return
    }
    const row = e.pe_tick_record(handle, tickIndex)
    if (!row || e.pe_tick_calculate(job, row) !== 1 || e.pe_tick_publish(handle, row) !== 1) {
      throw new Error(`detached tick failed at ${tickIndex}`)
    }
  }

  try {
    for (let i = 1; i <= warmup; i++) runTick(i)
    const memWarmed = memBytes()

    const allSamples = []
    const checkpointSamples = []
    const nonCheckpointSamples = []
    const checkpointRows = []

    for (let i = 0; i < count; i++) {
      const tickNum = warmup + i + 1
      const t0 = performance.now()
      runTick(tickNum)
      const ms = performance.now() - t0
      allSamples.push(ms)
      if (tickNum % 120 === 0) {
        checkpointSamples.push(ms)
        checkpointRows.push({ tick: tickNum, ms: Number(ms.toFixed(4)) })
      } else {
        nonCheckpointSamples.push(ms)
      }
    }

    const memFinal = memBytes()
    assert.equal(game.tick(), warmup + count)
    if (job) {
      e.pe_tick_close(job)
      job = null
    }

    const digest = game.digest()
    const ledgerSha = sha256(game.ledger())
    const allStats = summarize(allSamples)
    const cpStats = summarize(checkpointSamples)
    const nonCpStats = summarize(nonCheckpointSamples)
    const checkpointSpikeRatio = allStats.p50 > 0 ? allStats.p99 / allStats.p50 : 1.0
    const checkpointBoundaryRatio = nonCpStats.p50 > 0 && cpStats.max > 0 ? cpStats.max / nonCpStats.p50 : 1.0

    console.log(JSON.stringify({
      mode: 'worker-step',
      wasmSha256: sha256(wasmBytes),
      executionPath: useWorkerAbi ? 'detached-worker-abi' : 'advance',
      actors: entities.length - 1,
      warmup,
      ticks: count,
      finalTick: game.tick(),
      step: allStats,
      step_p50_ms: allStats.p50,
      step_p95_ms: allStats.p95,
      step_p99_ms: allStats.p99,
      step_max_ms: allStats.max,
      checkpoint_p50_ms: cpStats.p50,
      checkpoint_max_ms: cpStats.max,
      non_checkpoint_p50_ms: nonCpStats.p50,
      checkpoint_spike_ratio: Number(checkpointSpikeRatio.toFixed(3)),
      checkpoint_boundary_ratio: Number(checkpointBoundaryRatio.toFixed(3)),
      checkpoint_ticks: checkpointRows,
      digest,
      ledgerSha256: ledgerSha,
      worldBytes: Buffer.byteLength(worldText),
      memoryBytes: { initial: memInitial, opened: memOpened, warmed: memWarmed, final: memFinal },
    }))
  } finally {
    if (job) e.pe_tick_close(job)
    game.free()
  }
}

// ---------------------------------------------------------------------------
// Main Dispatch
// ---------------------------------------------------------------------------

const cfg = parseArgs(process.argv.slice(2))
if (cfg.mode === 'upload') await runUploadAttribution(cfg)
else if (cfg.mode === 'prepare') await runPrepareTiming(cfg)
else if (cfg.mode === 'worker-step') await runWorkerStep(cfg)
else throw new Error(`Unknown --mode '${cfg.mode}' (expected upload, prepare, or worker-step)`)
