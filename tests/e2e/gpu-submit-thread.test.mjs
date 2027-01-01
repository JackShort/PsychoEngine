// Dedicated GPU Submit Thread (`runtime.mjs?gpu` + `web/player.mjs`) unit & real-thread overlap suite.
// Verifies:
//   1. Zero opcode divergence across all 36 classic opcodes + wide opcodes (in-thread vs submit worker)
//   2. Bit-exact `computeGpuCacheKey` parity against Wasm `pe_gpu_cache_key`
//   3. 2-slot ping-pong transferable ArrayBuffer pool (0 steady-state allocations over 60 frames)
//   4. Bounded backpressure (`inFlight <= 1`) AND real CPU-prepare / GPU-submit overlap on OS threads
//   5. Strict FIFO ordering for resize, readbacks, capturePresented, timestamps, errorScopes, free()
//   6. Clean `device.lost` propagation (zero hanging promises) and persistent-worker reconnect
//   7. A worker that fails or stops responding is ended and tells why, and a slow one is left alone
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import test from 'node:test'
import { MessageChannel, Worker as NodeWorker } from 'node:worker_threads'
import {
  ABI_VERSION,
  HEADER_WORDS,
  OP,
  Renderer,
  attachGpuSubmitWorker,
  computeGpuCacheKey,
  createGpuDriver,
  createGpuSubmitWorkerHost,
  initSync,
} from '../../web/player.mjs'

const wasmPath = new URL('../../target/client/player_bg.wasm', import.meta.url)
const playerUrl = new URL('../../web/player.mjs', import.meta.url).href
const wasmModule = new WebAssembly.Module(readFileSync(wasmPath))

function createRecordingMockGpu({ submitBusyMs = 0, timestampQuery = false, failErrorScope = null } = {}) {
  const log = []
  let nextObjId = 1
  let resolveLost = null
  const lost = new Promise((r) => { resolveLost = r })

  const busyWait = (ms) => {
    if (ms <= 0) return
    const end = performance.now() + ms
    while (performance.now() < end) { /* simulate synchronous Dawn IPC / WebGPU submit work */ }
  }

  const buffers = new Map()
  const textures = new Map()
  const errorScopeStack = []
  let canvasWidth = 320
  let canvasHeight = 180

  function makeBuffer(desc) {
    const id = nextObjId++
    const data = new Uint8Array(Math.max(1, desc?.size ?? 64))
    let mapped = Boolean(desc?.mappedAtCreation)
    const ranges = []
    const buf = {
      __id: id,
      __kind: 'buffer',
      label: desc?.label ?? '',
      size: desc?.size ?? 0,
      usage: desc?.usage ?? 0,
      __data: data,
      async mapAsync(mode, offset = 0, size = data.byteLength - offset) {
        log.push(['buffer.mapAsync', id, mode, offset, size])
        mapped = true
      },
      getMappedRange(offset = 0, size = data.byteLength - offset) {
        if (!mapped) throw new Error('Buffer not mapped')
        const range = data.slice(offset, offset + size)
        ranges.push([offset, range])
        return range.buffer
      },
      unmap() {
        log.push(['buffer.unmap', id])
        // What was written into a mapped range is in the buffer from here on.
        for (const [at, range] of ranges.splice(0)) data.set(range, at)
        mapped = false
      },
      destroy() {
        log.push(['buffer.destroy', id])
      },
    }
    buffers.set(id, buf)
    return buf
  }

  function makeTexture(desc) {
    const id = nextObjId++
    const w = desc?.size?.width ?? canvasWidth
    const h = desc?.size?.height ?? canvasHeight
    const tex = {
      __id: id,
      __kind: 'texture',
      width: w,
      height: h,
      format: desc?.format ?? 'bgra8unorm',
      createView(vdesc) {
        const vid = nextObjId++
        log.push(['texture.createView', id, vid, vdesc?.format ?? null, vdesc?.dimension ?? null])
        return { __id: vid, __kind: 'view', texId: id }
      },
      destroy() {
        log.push(['texture.destroy', id])
      },
    }
    textures.set(id, tex)
    return tex
  }

  const features = new Set(timestampQuery ? ['timestamp-query'] : [])
  const limits = {
    maxTextureDimension2D: 8192,
    maxTextureArrayLayers: 256,
    maxStorageBuffersPerShaderStage: 8,
    maxSampledTexturesPerShaderStage: 16,
    maxColorAttachments: 8,
    maxBindGroups: 4,
    maxComputeWorkgroupStorageSize: 16384,
    maxBufferSize: 268435456,
    maxStorageBufferBindingSize: 134217728,
    maxUniformBufferBindingSize: 65536,
  }

  let currentTex = null
  const context = {
    canvas: {
      get width() { return canvasWidth },
      set width(v) { canvasWidth = v; log.push(['canvas.width', v]) },
      get height() { return canvasHeight },
      set height(v) { canvasHeight = v; log.push(['canvas.height', v]) },
    },
    configure(cfg) {
      log.push(['context.configure', cfg.format, cfg.alphaMode, cfg.usage ?? null])
    },
    unconfigure() {
      log.push(['context.unconfigure'])
    },
    getCurrentTexture() {
      const tid = nextObjId++
      log.push(['context.getCurrentTexture', tid, canvasWidth, canvasHeight])
      currentTex = {
        __id: tid,
        __kind: 'swapchainTexture',
        width: canvasWidth,
        height: canvasHeight,
        createView() {
          const vid = nextObjId++
          log.push(['swapchain.createView', tid, vid])
          return { __id: vid, __kind: 'swapchainView', texId: tid }
        },
      }
      return currentTex
    },
  }

  let submitCount = 0
  let timestampTick = 1_000_000n

  const device = {
    features,
    limits,
    lost,
    createBuffer(desc) {
      const b = makeBuffer(desc)
      log.push(['createBuffer', b.__id, desc?.label ?? '', desc?.size ?? 0, desc?.usage ?? 0])
      return b
    },
    createTexture(desc) {
      const t = makeTexture(desc)
      log.push(['createTexture', t.__id, desc?.size?.width, desc?.size?.height, desc?.format, desc?.usage])
      return t
    },
    createSampler(desc) {
      const id = nextObjId++
      log.push(['createSampler', id, desc?.addressModeU, desc?.magFilter, desc?.minFilter, desc?.compare ?? null])
      return { __id: id, __kind: 'sampler' }
    },
    createShaderModule(desc) {
      const id = nextObjId++
      log.push(['createShaderModule', id, desc?.label ?? '', desc?.code?.length ?? 0])
      return { __id: id, __kind: 'shader' }
    },
    createBindGroupLayout(desc) {
      const id = nextObjId++
      log.push(['createBindGroupLayout', id, desc?.entries?.length ?? 0])
      return { __id: id, __kind: 'bgl' }
    },
    createPipelineLayout(desc) {
      const id = nextObjId++
      log.push(['createPipelineLayout', id, (desc?.bindGroupLayouts ?? []).map(x => x?.__id ?? null)])
      return { __id: id, __kind: 'pl' }
    },
    createBindGroup(desc) {
      const id = nextObjId++
      log.push(['createBindGroup', id, desc?.layout?.__id ?? null, (desc?.entries ?? []).length])
      return { __id: id, __kind: 'bg' }
    },
    createRenderPipeline(desc) {
      const id = nextObjId++
      log.push(['createRenderPipeline', id, desc?.vertex?.entryPoint ?? '', desc?.fragment?.entryPoint ?? ''])
      return { __id: id, __kind: 'rpipe', getBindGroupLayout: (i) => ({ __id: -(id * 10 + i) }) }
    },
    async createRenderPipelineAsync(desc) {
      return this.createRenderPipeline(desc)
    },
    createComputePipeline(desc) {
      const id = nextObjId++
      log.push(['createComputePipeline', id, desc?.compute?.entryPoint ?? ''])
      return { __id: id, __kind: 'cpipe', getBindGroupLayout: (i) => ({ __id: -(id * 10 + i) }) }
    },
    async createComputePipelineAsync(desc) {
      return this.createComputePipeline(desc)
    },
    createQuerySet(desc) {
      const id = nextObjId++
      log.push(['createQuerySet', id, desc?.type, desc?.count])
      return {
        __id: id,
        __kind: 'querySet',
        count: desc?.count ?? 0,
        destroy() { log.push(['querySet.destroy', id]) },
      }
    },
    pushErrorScope(filter) {
      log.push(['pushErrorScope', filter])
      errorScopeStack.push(filter)
    },
    async popErrorScope() {
      const filter = errorScopeStack.pop() ?? 'validation'
      log.push(['popErrorScope', filter])
      if (failErrorScope && failErrorScope === filter) {
        return { message: `simulated ${filter} error` }
      }
      return null
    },
    createCommandEncoder() {
      const eid = nextObjId++
      const cmds = []
      log.push(['createCommandEncoder', eid])
      return {
        beginRenderPass(desc) {
          log.push(['beginRenderPass', eid, desc?.label ?? '', desc?.colorAttachments?.length ?? 0, Boolean(desc?.timestampWrites)])
          return {
            setPipeline(p) { log.push(['rp.setPipeline', p?.__id ?? null]) },
            setBindGroup(idx, bg, dyn) { log.push(['rp.setBindGroup', idx, bg?.__id ?? null, dyn ? Array.from(dyn) : null]) },
            setVertexBuffer(slot, b, off, sz) { log.push(['rp.setVertexBuffer', slot, b?.__id ?? null, off, sz ?? null]) },
            setIndexBuffer(b, fmt, off, sz) { log.push(['rp.setIndexBuffer', b?.__id ?? null, fmt, off, sz ?? null]) },
            setViewport(x, y, w, h, minD, maxD) { log.push(['rp.setViewport', x, y, w, h, minD, maxD]) },
            setScissorRect(x, y, w, h) { log.push(['rp.setScissorRect', x, y, w, h]) },
            setBlendConstant(c) { log.push(['rp.setBlendConstant', c.r, c.g, c.b, c.a]) },
            setStencilReference(ref) { log.push(['rp.setStencilReference', ref]) },
            beginOcclusionQuery(at) { log.push(['rp.beginOcclusionQuery', at]) },
            endOcclusionQuery() { log.push(['rp.endOcclusionQuery']) },
            draw(vc, ic, fv, fi) { log.push(['rp.draw', vc, ic, fv, fi]) },
            drawIndexed(ic, inst, fi, bv, fins) { log.push(['rp.drawIndexed', ic, inst, fi, bv, fins]) },
            drawIndirect(b, off) { log.push(['rp.drawIndirect', b?.__id ?? null, off]) },
            drawIndexedIndirect(b, off) { log.push(['rp.drawIndexedIndirect', b?.__id ?? null, off]) },
            end() { log.push(['rp.end']) },
          }
        },
        beginComputePass(desc) {
          log.push(['beginComputePass', eid, desc?.label ?? '', Boolean(desc?.timestampWrites)])
          return {
            setPipeline(p) { log.push(['cp.setPipeline', p?.__id ?? null]) },
            setBindGroup(idx, bg, dyn) { log.push(['cp.setBindGroup', idx, bg?.__id ?? null, dyn ? Array.from(dyn) : null]) },
            dispatchWorkgroups(x, y, z) { log.push(['cp.dispatchWorkgroups', x, y, z]) },
            dispatchWorkgroupsIndirect(b, off) { log.push(['cp.dispatchWorkgroupsIndirect', b?.__id ?? null, off]) },
            end() { log.push(['cp.end']) },
          }
        },
        copyBufferToBuffer(src, srcOff, dst, dstOff, size) {
          log.push(['copyBufferToBuffer', src?.__id ?? null, srcOff, dst?.__id ?? null, dstOff, size])
          if (src?.__data && dst?.__data && size > 0) {
            dst.__data.set(src.__data.subarray(srcOff, srcOff + size), dstOff)
          }
        },
        copyTextureToBuffer(src, dst, ext) {
          log.push(['copyTextureToBuffer', src?.texture?.__id ?? null, dst?.buffer?.__id ?? null, ext?.width, ext?.height])
          if (dst?.buffer?.__data) {
            // Fill deterministic non-zero BGRA pattern so capturePresented pixel decode verifies real bytes.
            const d = dst.buffer.__data
            for (let i = 0; i + 3 < d.length; i += 4) {
              d[i] = 64     // B
              d[i + 1] = 128 // G
              d[i + 2] = 192 // R
              d[i + 3] = 255 // A
            }
          }
        },
        copyBufferToTexture(src, dst, ext) {
          log.push(['copyBufferToTexture', src?.buffer?.__id ?? null, dst?.texture?.__id ?? null, ext?.width, ext?.height])
        },
        copyTextureToTexture(src, dst, ext) {
          log.push(['copyTextureToTexture', src?.texture?.__id ?? null, dst?.texture?.__id ?? null, ext?.width, ext?.height])
        },
        clearBuffer(b, off, size) {
          log.push(['clearBuffer', b?.__id ?? null, off, size ?? null])
        },
        resolveQuerySet(qs, first, count, dst, dstOff) {
          log.push(['resolveQuerySet', qs?.__id ?? null, first, count, dst?.__id ?? null, dstOff])
          if (dst?.__data && count > 0) {
            const view = new BigUint64Array(dst.__data.buffer, dst.__data.byteOffset + dstOff, count)
            for (let i = 0; i < count; i++) {
              timestampTick += 250_000n
              view[i] = timestampTick
            }
          }
        },
        finish() {
          log.push(['encoder.finish', eid])
          return { __id: eid, cmds }
        },
      }
    },
    queue: {
      writeBuffer(b, dstOff, data, payOff = 0, byteLen = data.byteLength - payOff) {
        log.push(['queue.writeBuffer', b?.__id ?? null, dstOff, byteLen])
        if (b?.__data && byteLen > 0) {
          const u8 = new Uint8Array(data.buffer, data.byteOffset + payOff, byteLen)
          b.__data.set(u8, dstOff)
        }
      },
      writeTexture(dst, data, layout, ext) {
        log.push(['queue.writeTexture', dst?.texture?.__id ?? null, ext?.width, ext?.height, data?.byteLength ?? 0])
      },
      submit(cmdBufs) {
        busyWait(submitBusyMs)
        submitCount++
        log.push(['queue.submit', cmdBufs.length])
      },
    },
    destroy() {
      log.push(['device.destroy'])
    },
  }

  return {
    device,
    context,
    log,
    get submitCount() { return submitCount },
    triggerLost(reason = 'destroyed', message = 'simulated GPU process loss') {
      resolveLost({ reason, message })
    },
  }
}

test('computeGpuCacheKey matches Wasm pe_gpu_cache_key across all layout and pipeline encodings', () => {
  const { exports: e } = initSync({ module: wasmModule })
  const encoder = new TextEncoder()
  const payloadParts = ['vs_main', 'fs_main', 'cs_main', 'k_alpha', 'my_label']
  const offsets = {}
  let cursor = 0
  const chunks = []
  for (const s of payloadParts) {
    const b = encoder.encode(s)
    offsets[s] = [cursor, b.length]
    chunks.push(b)
    cursor += b.length
  }
  const payload = new Uint8Array(cursor)
  let off = 0
  for (const b of chunks) { payload.set(b, off); off += b.length }

  const cases = [
    // Classic BGL
    {
      name: 'CREATE_BIND_GROUP_LAYOUT',
      words: [(7 << 16) | OP.CREATE_BIND_GROUP_LAYOUT, 10, 1, 0, 3, 1, 0],
      args: [0, 0, 0],
    },
    // Wide BGL
    {
      name: 'WIDE_LAYOUT',
      words: [(9 << 16) | OP.WIDE_LAYOUT, 11, 1, 0, 7, 1, 0, 64, 0],
      args: [0, 0, 0],
    },
    // Classic Render Pipeline
    {
      name: 'CREATE_RENDER_PIPELINE',
      words: [
        (15 << 16) | OP.CREATE_RENDER_PIPELINE, 20, 5, 3,
        ...offsets.vs_main, ...offsets.fs_main,
        0, 10, 32, 2, 3, 1, 1,
      ],
      args: [101, 202, 202],
    },
    // Classic Compute Pipeline
    {
      name: 'CREATE_COMPUTE_PIPELINE',
      words: [
        (7 << 16) | OP.CREATE_COMPUTE_PIPELINE, 21, 5, 4,
        ...offsets.cs_main, 1,
      ],
      args: [101, 203, 0],
    },
    // Wide Compute Pipeline with 1 override constant and trailing label
    {
      name: 'WIDE_COMPUTE_PIPELINE',
      words: [
        (13 << 16) | OP.WIDE_COMPUTE_PIPELINE, 22, 5, 4,
        ...offsets.cs_main, 1, ...offsets.k_alpha, 0, 0x3ff00000,
        ...offsets.my_label,
      ],
      args: [101, 204, 0],
    },
    // Wide Render Pipeline with vertex + fragment stages
    {
      name: 'WIDE_RENDER_PIPELINE',
      words: [
        (26 << 16) | OP.WIDE_RENDER_PIPELINE, 23, 5,
        ...offsets.my_label,
        3, ...offsets.vs_main, 0,
        4, ...offsets.fs_main, 0,
        0, 0, 2, 0, 0xff,
        1, 0xffffffff, 0,
        0,
        1, 0, 15, 0,
      ],
      args: [101, 205, 206],
    },
  ]

  const payPtr = e.blood_alloc(payload.length, 16) >>> 0
  const outPtr = e.blood_alloc(4096 * 4, 16) >>> 0
  try {
    new Uint8Array(e.memory.buffer, payPtr, payload.length).set(payload)
    for (const tc of cases) {
      const cmdPtr = e.blood_alloc(tc.words.length * 4, 16) >>> 0
      try {
        const cmds = Uint32Array.from(tc.words)
        new Uint32Array(e.memory.buffer, cmdPtr, cmds.length).set(cmds)
        const n = e.pe_gpu_cache_key(cmdPtr, cmds.length, payPtr, payload.length, tc.args[0], tc.args[1], tc.args[2], outPtr, 4096)
        const wasmKey = n ? 'bgra8unorm/' + new Uint32Array(e.memory.buffer, outPtr, n).join(',') : null
        const jsKey = computeGpuCacheKey('bgra8unorm', cmds, 0, payload, tc.args[0], tc.args[1], tc.args[2])
        assert.equal(jsKey, wasmKey, `cache key mismatch for ${tc.name}`)
        assert.ok(jsKey !== null, `expected valid key for ${tc.name}`)
      } finally {
        e.blood_free(cmdPtr, tc.words.length * 4)
      }
    }
  } finally {
    e.blood_free(payPtr, payload.length)
    e.blood_free(outPtr, 4096 * 4)
  }
})

test('zero opcode divergence: all 36 classic opcodes produce identical GPU calls in-thread vs GPU submit worker', async () => {
  initSync({ module: wasmModule })

  // 1) In-thread reference execution
  const refGpu = createRecordingMockGpu()
  const refRenderer = await Renderer.connect(null, 320, 180, {
    device: refGpu.device,
    context: refGpu.context,
    preferredFormat: 'bgra8unorm',
  })
  const refRes = refRenderer.drawAll36Demo()
  const refReadbacks = await refRenderer.flushReadbacks()
  const refScopes = await refRenderer.flushErrorScopes()
  const refSeen = refRenderer.getSeenOpcodes()
  refRenderer.free()

  // 2) Dedicated GPU submit worker execution (via MessageChannel + createGpuSubmitWorkerHost)
  const workerGpu = createRecordingMockGpu()
  const ch = new MessageChannel()
  const workerHost = createGpuSubmitWorkerHost(ch.port2, {
    device: workerGpu.device,
    context: workerGpu.context,
  })
  try {
    const workerRenderer = await Renderer.connect(null, 320, 180, {
      submitThread: true,
      submitWorker: ch.port1,
      submitWorkerBootstrapped: true,
      useSharedSync: false,
      preferredFormat: 'bgra8unorm',
    })
    assert.equal(workerRenderer.usesSubmitThread, true)
    const workerRes = workerRenderer.drawAll36Demo()
    const workerReadbacks = await workerRenderer.flushReadbacks()
    const workerScopes = await workerRenderer.flushErrorScopes()
    await workerRenderer.flushSubmit()
    const workerSeen = workerRenderer.getSeenOpcodes()
    workerRenderer.free()
    // Let close message drain cleanly on the worker port.
    await new Promise(r => setTimeout(r, 10))

    assert.equal(refRes.header.cmdCount, workerRes.header.cmdCount)
    assert.equal(refSeen.length, 36, 'expected all 36 classic WebGPU opcodes')
    assert.deepEqual(workerSeen, refSeen, 'seen opcode sets must match 1:1')
    assert.equal(workerReadbacks.length, refReadbacks.length)
    for (let i = 0; i < refReadbacks.length; i++) {
      assert.equal(workerReadbacks[i].reqId, refReadbacks[i].reqId)
      assert.deepEqual(workerReadbacks[i].bytes, refReadbacks[i].bytes)
    }
    assert.deepEqual(workerScopes, refScopes)
    // Worker close() additionally calls context.unconfigure() so the persistent canvas can cleanly reconnect.
    const workerLogBeforeUnconfigure = workerGpu.log.filter(entry => entry[0] !== 'context.unconfigure')
    assert.deepEqual(workerLogBeforeUnconfigure, refGpu.log, 'every GPU API call and argument must match 1:1')
    assert.ok(workerGpu.log.some(entry => entry[0] === 'context.unconfigure'))
  } finally {
    workerHost.dispose()
    ch.port1.close()
    ch.port2.close()
  }
})

test('2-slot transferable buffer pool achieves 0 steady-state ArrayBuffer allocations over 60 frames', async () => {
  initSync({ module: wasmModule })
  const gpu = createRecordingMockGpu()
  const ch = new MessageChannel()
  const workerHost = createGpuSubmitWorkerHost(ch.port2, {
    device: gpu.device,
    context: gpu.context,
  })
  try {
    const r = await Renderer.connect(null, 320, 180, {
      submitThread: true,
      submitWorker: ch.port1,
      submitWorkerBootstrapped: true,
      useSharedSync: false,
      preferredFormat: 'bgra8unorm',
    })
    // Warm up 2 frames so both ping-pong slots are in rotation.
    for (let i = 0; i < 2; i++) {
      const wait = r.waitSubmitReady()
      if (wait) await wait
      r.draw(1 / 60)
      await new Promise(resolve => setImmediate(resolve))
    }
    await r.flushSubmit()
    const before = r.submitPoolStats()

    // Steady-state 60 frames with event-loop turn between frames (matching rAF cadence).
    for (let i = 0; i < 60; i++) {
      const wait = r.waitSubmitReady()
      if (wait) await wait
      r.draw(1 / 60)
      await new Promise(resolve => setImmediate(resolve))
    }
    await r.flushSubmit()
    const after = r.submitPoolStats()
    r.free()

    assert.equal(after.allocations - before.allocations, 0, `expected 0 steady-state buffer allocations, got ${after.allocations - before.allocations}`)
    assert.ok(after.reuses - before.reuses >= 60, `expected >= 60 pool reuses, got ${after.reuses - before.reuses}`)
    assert.equal(after.drawsSubmitted, 62)
    assert.equal(after.drawsCompleted, 62)
    assert.ok(after.maxInFlightDraws <= 1, `expected maxInFlightDraws <= 1, got ${after.maxInFlightDraws}`)
  } finally {
    workerHost.dispose()
    ch.port1.close()
    ch.port2.close()
  }
})

test('real OS submit worker thread overlaps 3.5 ms GPU submit with next frame CPU prepare and enforces inFlight <= 1', async () => {
  initSync({ module: wasmModule })
  const submitMs = 3.5
  const preDrawCpuMs = 5.0
  const frames = 14
  const spin = (ms) => { const end = performance.now() + ms; while (performance.now() < end) {} }

  // 1) Baseline: in-thread GPU submit pays BOTH Wasm CPU prepare + submitMs synchronously inside draw().
  const serialGpu = createRecordingMockGpu({ submitBusyMs: submitMs })
  const serialRenderer = await Renderer.connect(null, 320, 180, {
    device: serialGpu.device,
    context: serialGpu.context,
    preferredFormat: 'bgra8unorm',
  })
  serialRenderer.draw(1 / 60) // warm up
  const serialDraws = []
  for (let i = 0; i < frames; i++) {
    spin(preDrawCpuMs)
    const t0 = performance.now()
    serialRenderer.draw(1 / 60)
    serialDraws.push(performance.now() - t0)
  }
  serialRenderer.free()
  const serialP50 = [...serialDraws].sort((a, b) => a - b)[serialDraws.length >> 1]

  // 2) Dedicated GPU Submit Worker on a real OS thread (node:worker_threads + SharedArrayBuffer).
  const workerCode = `
    import { parentPort, workerData } from 'node:worker_threads'
    const { createGpuSubmitWorkerHost } = await import(workerData.playerUrl)
    const submitMs = workerData.submitMs
    const busyWait = (ms) => {
      const end = performance.now() + ms
      while (performance.now() < end) {}
    }
    const features = new Set()
    const limits = {
      maxTextureDimension2D: 8192, maxTextureArrayLayers: 256,
      maxStorageBuffersPerShaderStage: 8, maxSampledTexturesPerShaderStage: 16,
      maxColorAttachments: 8, maxBindGroups: 4, maxComputeWorkgroupStorageSize: 16384,
      maxBufferSize: 268435456, maxStorageBufferBindingSize: 134217728,
    }
    const context = {
      canvas: { width: 320, height: 180 },
      configure() {},
      unconfigure() {},
      getCurrentTexture() { return { width: 320, height: 180, createView: () => ({}) } },
    }
    const device = {
      features, limits, lost: new Promise(() => {}),
      createBuffer: () => ({ mapAsync: async () => {}, getMappedRange: (_, size = 64) => new ArrayBuffer(size), unmap() {}, destroy() {} }),
      createTexture: () => ({ createView: () => ({}), destroy() {} }),
      createSampler: () => ({}),
      createShaderModule: () => ({}),
      createBindGroupLayout: () => ({}),
      createPipelineLayout: () => ({}),
      createBindGroup: () => ({}),
      createRenderPipeline: () => ({ getBindGroupLayout: () => ({}) }),
      createComputePipeline: () => ({ getBindGroupLayout: () => ({}) }),
      createQuerySet: () => ({ destroy() {} }),
      pushErrorScope() {},
      popErrorScope: async () => null,
      createCommandEncoder: () => ({
        beginRenderPass: () => ({
          setPipeline() {}, setBindGroup() {}, setVertexBuffer() {}, setIndexBuffer() {},
          setViewport() {}, setScissorRect() {}, draw() {}, drawIndexed() {},
          drawIndirect() {}, drawIndexedIndirect() {}, end() {},
        }),
        beginComputePass: () => ({ setPipeline() {}, setBindGroup() {}, dispatchWorkgroups() {}, end() {} }),
        copyBufferToBuffer() {}, copyTextureToBuffer() {}, copyTextureToTexture() {},
        clearBuffer() {}, resolveQuerySet() {}, finish: () => ({}),
      }),
      queue: {
        writeBuffer() {},
        writeTexture() {},
        submit() { busyWait(submitMs) },
      },
      destroy() {},
    }
    parentPort.on('message', (msg) => {
      if (msg && msg.op === 'gpu-worker') {
        createGpuSubmitWorkerHost(parentPort, { device, context, syncSab: msg.syncSab })
      }
    })
  `
  const worker = new NodeWorker(workerCode, { eval: true, workerData: { playerUrl, submitMs } })
  try {
    const r = await Renderer.connect(null, 320, 180, {
      submitThread: true,
      submitWorker: worker,
      useSharedSync: true,
      preferredFormat: 'bgra8unorm',
    })
    assert.equal(r.usesSubmitThread, true)
    assert.equal(r.submitPoolStats().blockingBackpressure, true)

    // Warm up 2 frames
    for (let i = 0; i < 2; i++) {
      r.draw(1 / 60)
      await new Promise(resolve => setTimeout(resolve, 10))
    }
    await r.flushSubmit()

    // Phase A: CPU prepare (~9 ms) > submitMs (3.5 ms) -> worker overlaps submitMs with next frame's CPU prepare!
    const workerDraws = []
    for (let i = 0; i < frames; i++) {
      spin(preDrawCpuMs)
      const t0 = performance.now()
      r.draw(1 / 60)
      workerDraws.push(performance.now() - t0)
      await new Promise(resolve => setImmediate(resolve))
    }
    await r.flushSubmit()
    const statsA = r.submitPoolStats()
    const workerP50 = [...workerDraws].sort((a, b) => a - b)[workerDraws.length >> 1]
    const savedMs = serialP50 - workerP50
    assert.ok(savedMs >= submitMs * 0.65,
      `expected worker submit overlap to save >= ${(submitMs * 0.65).toFixed(2)} ms on p50 draw() (serial=${serialP50.toFixed(2)} ms, worker=${workerP50.toFixed(2)} ms, saved=${savedMs.toFixed(2)} ms)`)
    assert.ok(statsA.maxInFlightDraws <= 1, `expected maxInFlightDraws <= 1, got ${statsA.maxInFlightDraws}`)
    r.free()

    // Phase B: Fast prepare (minimal compute+submit stream, ~0.05 ms) < submitMs (6 ms) ->
    // Atomics.wait backpressure MUST enforce maxInFlightDraws <= 1 and pace to submitMs!
    const fastFrames = 8
    const wasm = initSync({ module: wasmModule })
    const native = wasm.exports
    const canvasKey = { width: 320, height: 180 }
    const workerB = new NodeWorker(workerCode, { eval: true, workerData: { playerUrl, submitMs } })
    try {
      const minCmds = Uint32Array.from([
        (3 << 16) | OP.BEGIN_COMPUTE_PASS, 0, 0,
        (2 << 16) | OP.END_PASS, 1,
        (1 << 16) | OP.SUBMIT,
      ])
      const cmdBufPtr = native.blood_alloc(minCmds.byteLength, 16) >>> 0
      new Uint32Array(native.memory.buffer, cmdBufPtr, minCmds.length).set(minCmds)
      wasm.exports = {
        ...native,
        pe_gpu_stream_views(_h, outPtr) {
          new Uint32Array(native.memory.buffer, outPtr, 4).set([cmdBufPtr, minCmds.length, 0, 0])
          return 1
        },
        pe_gpu_read_cmds(_h, dstPtr) {
          new Uint32Array(native.memory.buffer, dstPtr, minCmds.length).set(minCmds)
          return minCmds.length
        },
      }
      const rFast = await Renderer.connect(canvasKey, 320, 180, {
        submitThread: true,
        submitWorker: workerB,
        useSharedSync: true,
        preferredFormat: 'bgra8unorm',
      })
      try {
        const b0 = performance.now()
        for (let i = 0; i < fastFrames; i++) {
          rFast._driver.executeSessionFrame(rFast._handle, (_h, ptr) => {
            new Uint32Array(native.memory.buffer, ptr, HEADER_WORDS).set([ABI_VERSION, minCmds.length, 0, 3])
            return 1
          }, { isDraw: true })
          await new Promise(resolve => setImmediate(resolve))
        }
        const wallFast = performance.now() - b0
        await rFast.flushSubmit()
        const statsB = rFast.submitPoolStats()
        assert.ok(statsB.maxInFlightDraws <= 1, `backpressure must enforce maxInFlightDraws <= 1, got ${statsB.maxInFlightDraws}`)
        assert.equal(statsB.drawsSubmitted, fastFrames)
        assert.equal(statsB.drawsCompleted, fastFrames)
        assert.ok(wallFast >= (fastFrames - 1) * (submitMs * 0.75),
          `expected backpressured fast loop to take >= ${((fastFrames - 1) * submitMs * 0.75).toFixed(1)} ms, got ${wallFast.toFixed(1)} ms`)
      } finally {
        rFast.free()
        wasm.exports = native
        native.blood_free(cmdBufPtr, minCmds.byteLength)
      }
    } finally {
      await workerB.terminate()
    }
  } finally {
    await worker.terminate()
  }
})

test('strict FIFO ordering for resize, capturePresented, readbacks, timestamps, errorScopes, and free()', async () => {
  initSync({ module: wasmModule })
  const gpu = createRecordingMockGpu({ timestampQuery: true, failErrorScope: 'validation' })
  const ch = new MessageChannel()
  const workerHost = createGpuSubmitWorkerHost(ch.port2, {
    device: gpu.device,
    context: gpu.context,
  })
  try {
    const r = await Renderer.connect(null, 64, 32, {
      submitThread: true,
      submitWorker: ch.port1,
      submitWorkerBootstrapped: true,
      useSharedSync: false,
      preferredFormat: 'bgra8unorm',
    })

    // 1. Resize then draw -> resizeCanvas MUST execute before the draw's swapchain acquisition.
    r.resize(48, 24)
    r.capturePresented()
    r.draw(1 / 60)
    const pixels = await r.presentedPixels()
    assert.equal(pixels.length, 48 * 24 * 3)
    // Mock copyTextureToBuffer wrote BGRA (64, 128, 192, 255) -> decoded RGB ≈ (192/255, 128/255, 64/255).
    assert.ok(Math.abs(pixels[0] - 192 / 255) < 0.01)
    assert.ok(Math.abs(pixels[1] - 128 / 255) < 0.01)
    assert.ok(Math.abs(pixels[2] - 64 / 255) < 0.01)

    const widthIdx = gpu.log.findIndex(e => e[0] === 'canvas.width' && e[1] === 48)
    const texIdx = gpu.log.findIndex(e => e[0] === 'context.getCurrentTexture' && e[2] === 48 && e[3] === 24)
    const copyIdx = gpu.log.findIndex(e => e[0] === 'copyTextureToBuffer')
    assert.ok(widthIdx >= 0 && texIdx > widthIdx && copyIdx > texIdx, 'resize -> getCurrentTexture -> capturePresented must execute in strict FIFO order')

    // 2. Readbacks + ErrorScopes through FIFO channel.
    r.drawAll36Demo()
    const readbacks = await r.flushReadbacks()
    const scopes = await r.flushErrorScopes()
    assert.ok(readbacks.length >= 1)
    assert.ok(scopes.length >= 1)
    assert.equal(scopes[0].error?.message, 'simulated validation error')

    // 3. Timestamps resolved asynchronously on worker and delivered back to Wasm meter.
    for (let i = 0; i < 4; i++) {
      const wait = r.waitSubmitReady()
      if (wait) await wait
      r.draw(1 / 60)
    }
    await r.flushSubmit()
    await new Promise(resolve => setTimeout(resolve, 20))
    const tsRows = r.timings()
    assert.ok(tsRows.length >= 12, `expected GPU timestamp row from worker, got ${tsRows.length} floats`)

    // 4. Clean teardown destroys resources on worker.
    r.free()
    await new Promise(resolve => setTimeout(resolve, 10))
    assert.ok(gpu.log.some(e => e[0] === 'context.unconfigure'))
  } finally {
    workerHost.dispose()
    ch.port1.close()
    ch.port2.close()
  }
})

test('device.lost cleanly rejects pending RPCs and subsequent draws, and persistent host supports reconnect', async () => {
  initSync({ module: wasmModule })
  let activeGpu = createRecordingMockGpu()
  const ch = new MessageChannel()
  const workerHost = createGpuSubmitWorkerHost(ch.port2, {
    gpu: {
      getPreferredCanvasFormat: () => 'bgra8unorm',
      async requestAdapter() {
        return {
          limits: activeGpu.device.limits,
          features: activeGpu.device.features,
          info: { description: 'MockAdapter' },
          async requestDevice() { return activeGpu.device },
        }
      },
    },
    context: activeGpu.context,
  })
  // Use a stable canvas key object (like runtime.mjs's OffscreenCanvas) across reconnects.
  const canvasKey = { width: 320, height: 180 }
  const events = []
  attachGpuSubmitWorker(canvasKey, ch.port1, {
    skipBootstrap: true,
    useSharedSync: false,
    onAdapterSeen: () => events.push('adapterSeen'),
    onDeviceOpened: () => events.push('deviceOpened'),
    onDeviceLost: (reason) => events.push('deviceLost:' + reason),
  })
  try {
    const r1 = await Renderer.connect(canvasKey, 320, 180, { preferredFormat: 'bgra8unorm' })
    assert.equal(r1.usesSubmitThread, true)
    r1.draw(1 / 60)
    await r1.flushSubmit()

    // Trigger device.lost on the worker!
    activeGpu.triggerLost('destroyed', 'GPU process crashed')
    await new Promise(resolve => setTimeout(resolve, 20))
    assert.ok(events.some(e => e.startsWith('deviceLost:')), `expected deviceLost hook, got ${JSON.stringify(events)}`)
    assert.throws(() => r1.draw(1 / 60), /device_lost/)
    await assert.rejects(() => r1.flushSubmit(), /device_lost/)
    r1.free()

    // Reconnect on the EXACT same canvasKey & persistent worker host (simulating runtime.mjs recover / quality switch).
    activeGpu = createRecordingMockGpu()
    const r2 = await Renderer.connect(canvasKey, 320, 180, { preferredFormat: 'bgra8unorm' })
    assert.equal(r2.usesSubmitThread, true)
    r2.draw(1 / 60)
    await r2.flushSubmit()
    assert.ok(activeGpu.submitCount >= 1)
    r2.free()
  } finally {
    workerHost.dispose()
    ch.port1.close()
    ch.port2.close()
  }
})

test('painter readbacks (pumpPainterReadbacks/waitPainterReadbacks) and collectSurface/admitSurface execute FIFO through worker', async () => {
  const wasm = initSync({ module: wasmModule })
  const native = wasm.exports
  const gpu = createRecordingMockGpu()
  const ch = new MessageChannel()
  const workerHost = createGpuSubmitWorkerHost(ch.port2, {
    device: gpu.device,
    context: gpu.context,
  })
  try {
    // 1. Emit a buffer + writeBuffer + READBACK_LATER (painter reqId=7 -> route 0) and verify pumpPainterReadbacks + waitPainterReadbacks.
    const payload = Uint8Array.from([11, 22, 33, 44, 55, 66, 77, 88])
    const cmds = Uint32Array.from([
      (6 << 16) | OP.CREATE_BUFFER, 900, 8, 9, 0, 0,
      (5 << 16) | OP.WRITE_BUFFER, 900, 0, 0, 8,
      (5 << 16) | OP.READBACK_LATER, 7, 900, 0, 8,
    ])
    const cmdPtr = native.blood_alloc(cmds.byteLength, 16) >>> 0
    const payPtr = native.blood_alloc(payload.byteLength, 16) >>> 0
    new Uint32Array(native.memory.buffer, cmdPtr, cmds.length).set(cmds)
    new Uint8Array(native.memory.buffer, payPtr, payload.length).set(payload)
    let activeStream = { cmdPtr, cmdWords: cmds.length, cmds, payPtr, payBytes: payload.length, payload }
    wasm.exports = {
      ...native,
      pe_gpu_stream_views(_h, outPtr) {
        new Uint32Array(native.memory.buffer, outPtr, 4).set([
          activeStream.cmdPtr, activeStream.cmdWords, activeStream.payPtr, activeStream.payBytes,
        ])
        return 1
      },
      pe_gpu_read_cmds(_h, dstPtr) {
        new Uint32Array(native.memory.buffer, dstPtr, activeStream.cmdWords).set(activeStream.cmds)
        return activeStream.cmdWords
      },
      pe_gpu_read_payload(_h, dstPtr) {
        new Uint8Array(native.memory.buffer, dstPtr, activeStream.payBytes).set(activeStream.payload)
        return activeStream.payBytes
      },
    }
    const r = await Renderer.connect(null, 64, 32, {
      submitThread: true,
      submitWorker: ch.port1,
      submitWorkerBootstrapped: true,
      useSharedSync: false,
      preferredFormat: 'bgra8unorm',
    })
    try {
      const heard = []
      const mark = r._driver.pendingReadbackCount()
      r._driver.executeSessionFrame(r._handle, (_h, ptr) => {
        const hdr = new Uint32Array(native.memory.buffer, ptr, HEADER_WORDS)
        hdr.fill(0)
        hdr[0] = ABI_VERSION
        hdr[1] = cmds.length
        hdr[2] = payload.length
        hdr[3] = 3
        hdr[8] = 1 // readbackCount = 1
        return 1
      })
      assert.equal(r._driver.pendingReadbackCount(), mark + 1)
      r._driver.pumpPainterReadbacks((reqId, bytes) => { heard.push({ reqId, bytes: Array.from(bytes) }) }, mark, false)
      assert.equal(r._driver.pendingReadbackCount(), 0)
      await r._driver.waitPainterReadbacks()
      assert.deepEqual(heard, [{ reqId: 7, bytes: [11, 22, 33, 44, 55, 66, 77, 88] }])

      // 2. Verify collectSurface + async prewarm + admitSurface round-trip through worker!
      const wgsl = new TextEncoder().encode('@compute @workgroup_size(1) fn main() {}')
      const entry = new TextEncoder().encode('main')
      const pipePay = new Uint8Array(wgsl.length + entry.length)
      pipePay.set(wgsl, 0)
      pipePay.set(entry, wgsl.length)
      const pipeCmds = Uint32Array.from([
        (6 << 16) | OP.CREATE_SHADER_MODULE, 901, 0, wgsl.length, 0, 0,
        (7 << 16) | OP.CREATE_COMPUTE_PIPELINE, 902, 0, 901, wgsl.length, entry.length, 1,
      ])
      const pCmdPtr = native.blood_alloc(pipeCmds.byteLength, 16) >>> 0
      const pPayPtr = native.blood_alloc(pipePay.byteLength, 16) >>> 0
      new Uint32Array(native.memory.buffer, pCmdPtr, pipeCmds.length).set(pipeCmds)
      new Uint8Array(native.memory.buffer, pPayPtr, pipePay.length).set(pipePay)
      activeStream = { cmdPtr: pCmdPtr, cmdWords: pipeCmds.length, cmds: pipeCmds, payPtr: pPayPtr, payBytes: pipePay.length, payload: pipePay }
      try {
        const staged = r._driver.collectSurface(r._handle, (_h, ptr) => {
          const hdr = new Uint32Array(native.memory.buffer, ptr, HEADER_WORDS)
          hdr.fill(0)
          hdr[0] = ABI_VERSION
          hdr[1] = pipeCmds.length
          hdr[2] = pipePay.length
          hdr[3] = 2
          return 1
        }, true)
        assert.ok(staged.promise && typeof staged.promise.then === 'function')
        await staged.promise
        r._driver.admitSurface(staged)
        await r.flushSubmit()
        const cache = r.pipelineCacheStats()
        assert.ok(cache.prewarmReady >= 1 && cache.computeHits >= 1,
          `expected collectSurface async prewarm + admitSurface cache hit, got ${JSON.stringify(cache)}`)
      } finally {
        native.blood_free(pCmdPtr, pipeCmds.byteLength)
        native.blood_free(pPayPtr, pipePay.byteLength)
      }
    } finally {
      r.free()
      wasm.exports = native
      native.blood_free(cmdPtr, cmds.byteLength)
      native.blood_free(payPtr, payload.byteLength)
    }
  } finally {
    workerHost.dispose()
    ch.port1.close()
    ch.port2.close()
  }
})

// A worker whose calls take as long as `orders` says: [0] each submission in
// ms, [1] each command in ms, [2] whether the next message throws.
const ordersWorker = `
  import { parentPort, workerData } from 'node:worker_threads'
  const { createGpuSubmitWorkerHost } = await import(workerData.playerUrl)
  const { orders } = workerData
  const sleep = ms => { if (ms) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms) }
  const answer = name => {
    if (name === 'submit') return () => sleep(Atomics.load(orders, 0))
    if (name === 'mapAsync' || name === 'popErrorScope') return async () => null
    if (name === 'getMappedRange') return (_, size = 64) => new ArrayBuffer(size)
    return () => { sleep(Atomics.load(orders, 1)); return thing }
  }
  const thing = new Proxy({}, { get: (_, name) => name === 'then' ? undefined : name === 'width' ? 320 : name === 'height' ? 180 : answer(name) })
  const limits = {
    maxTextureDimension2D: 8192, maxTextureArrayLayers: 256,
    maxStorageBuffersPerShaderStage: 8, maxSampledTexturesPerShaderStage: 16,
    maxColorAttachments: 8, maxBindGroups: 4, maxComputeWorkgroupStorageSize: 16384,
    maxBufferSize: 268435456, maxStorageBufferBindingSize: 134217728,
  }
  const device = new Proxy({}, { get: (_, name) =>
    name === 'then' ? undefined : name === 'features' ? new Set() : name === 'limits' ? limits :
    name === 'lost' ? new Promise(() => {}) : name === 'queue' ? thing : answer(name) })
  const context = { canvas: { width: 320, height: 180 }, configure() {}, unconfigure() {}, getCurrentTexture: () => thing }
  parentPort.on('message', msg => {
    if (Atomics.exchange(orders, 2, 0)) throw new Error('planned')
    if (msg?.op === 'gpu-worker') createGpuSubmitWorkerHost(parentPort, { device, context, syncSab: msg.syncSab })
  })
`

test('a submit worker that fails or stops is ended and tells why, and a slow one goes on', async () => {
  const wasm = initSync({ module: wasmModule })
  const native = wasm.exports
  // The real limit is a minute.
  let patience = 1500
  wasm.exports = { ...native, pe_gpu_worker_stuck: idle => idle >= patience }
  const workers = []
  const hire = async () => {
    const orders = new Int32Array(new SharedArrayBuffer(12)), told = []
    const worker = new NodeWorker(ordersWorker, { eval: true, workerData: { playerUrl, orders } })
    workers.push(worker)
    const canvas = { width: 320, height: 180 }
    attachGpuSubmitWorker(canvas, worker, { onWorkerLost: (...news) => told.push(news) })
    const renderer = await Renderer.connect(canvas, 320, 180, { preferredFormat: 'bgra8unorm' })
    renderer.draw(1 / 60)
    await renderer.flushSubmit()
    return { orders, told, canvas, renderer, worker }
  }
  const stopped = { message: 'device_lost: The graphics worker stopped responding.' }
  try {
    // Slow is not stuck. This picture takes longer than the patience, but its
    // commands go on between two looks.
    const slow = await hire()
    const before = performance.now()
    Atomics.store(slow.orders, 1, 12)
    slow.renderer.draw(1 / 60)
    slow.renderer.draw(1 / 60)
    await slow.renderer.flushSubmit()
    const took = performance.now() - before
    assert.ok(took > 2 * patience, `the slow pictures took only ${Math.round(took)} ms`)
    assert.deepEqual(slow.told, [])
    Atomics.store(slow.orders, 1, 0)

    // Stuck in a submission. The picture that waits for it throws, open
    // questions are refused, and everything after that fails at once.
    Atomics.store(slow.orders, 0, 1e9)
    slow.renderer.draw(1 / 60)
    const late = assert.rejects(slow.renderer.flushSubmit(), stopped)
    assert.throws(() => slow.renderer.draw(1 / 60), stopped)
    await late
    assert.deepEqual(slow.told, [['The graphics worker stopped responding.', true]])
    assert.throws(() => slow.renderer.draw(1 / 60), stopped)
    await assert.rejects(Renderer.connect(slow.canvas, 320, 180, { preferredFormat: 'bgra8unorm' }), stopped)
    slow.renderer.free()

    // Nobody waits here, so only the timer can see it.
    const idle = await hire()
    Atomics.store(idle.orders, 0, 1e9)
    idle.renderer.draw(1 / 60)
    await new Promise(resolve => setTimeout(resolve, patience + 2500))
    assert.deepEqual(idle.told, [['The graphics worker stopped responding.', true]])
    idle.renderer.free()

    // An uncaught error ends it as well.
    patience = 60000
    const failing = await hire()
    Atomics.store(failing.orders, 2, 1)
    failing.renderer.draw(1 / 60)
    for (let i = 0; !failing.told.length && i < 200; i++) await new Promise(resolve => setTimeout(resolve, 20))
    assert.deepEqual(failing.told, [['The graphics worker failed. planned', true]])
    assert.throws(() => failing.renderer.draw(1 / 60), { message: 'device_lost: The graphics worker failed. planned' })
    failing.renderer.free()

    // Another worker with another canvas goes on.
    const next = await hire()
    next.renderer.draw(1 / 60)
    await next.renderer.flushSubmit()
    assert.deepEqual(next.told, [])
    next.renderer.free()
  } finally {
    wasm.exports = native
    await Promise.all(workers.map(worker => worker.terminate()))
  }
})
