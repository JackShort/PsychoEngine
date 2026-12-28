// PsychoEngine Venom WebAssembly Player & 36-Opcode WebGPU Command-Buffer Driver.
// Drop-in zero-dependency replacement for `./player.js` imported by `web/runtime.mjs`,
// `web/materials.mjs`, `web/delivery.mjs`, `web/pipelines.mjs`, `web/audio-worklet.mjs`,
// `web/audio-graphs.mjs`, `web/input.mjs`, `web/levels.mjs`, and `web/network*.mjs`.
//
// Zero external dependencies, zero `wasm-bindgen`, and strictly 0 host imports
// required by the freestanding Venom `wasm32-unknown-unknown` binary.

export const ABI_VERSION = 2
export const HEADER_WORDS = 12
export const OPCODE_COUNT = 36
export const COMPILED_PLUGIN_COUNT = 15

export const OP = Object.freeze({
  // Resource creation & lifecycle (1..=12)
  CREATE_BUFFER: 1,
  CREATE_TEXTURE: 2,
  CREATE_TEXTURE_VIEW: 3,
  CREATE_SAMPLER: 4,
  CREATE_SHADER_MODULE: 5,
  CREATE_BIND_GROUP_LAYOUT: 6,
  CREATE_PIPELINE_LAYOUT: 7,
  CREATE_BIND_GROUP: 8,
  CREATE_RENDER_PIPELINE: 9,
  CREATE_COMPUTE_PIPELINE: 10,
  CREATE_QUERY_SET: 11,
  DESTROY_RESOURCE: 12,
  // Queue & surface (13..=16)
  CONFIGURE_SURFACE: 13,
  WRITE_BUFFER: 14,
  WRITE_TEXTURE: 15,
  SUBMIT: 16,
  // Command encoder & transfers (17..=24)
  BEGIN_RENDER_PASS: 17,
  BEGIN_COMPUTE_PASS: 18,
  END_PASS: 19,
  COPY_BUFFER_TO_BUFFER: 20,
  COPY_TEXTURE_TO_BUFFER: 21,
  COPY_TEXTURE_TO_TEXTURE: 22,
  CLEAR_BUFFER: 23,
  RESOLVE_QUERY_SET: 24,
  // Pass commands (25..=34)
  SET_PIPELINE: 25,
  SET_BIND_GROUP: 26,
  SET_VERTEX_BUFFER: 27,
  SET_INDEX_BUFFER: 28,
  SET_VIEWPORT: 29,
  SET_SCISSOR_RECT: 30,
  DRAW: 31,
  DRAW_INDEXED: 32,
  DRAW_INDIRECT: 33,
  DISPATCH_WORKGROUPS: 34,
  // Async & diagnostics (35..=36)
  ERROR_SCOPE: 35,
  MAP_ASYNC: 36,
  // Complete descriptors (40..=65), written by packages/pe-gpu-abi/src/wide.blood and lists.blood.
  // 37 to 39 are free. Ray queries (54, 55, 66, 67) and lists from several threads (64) are native only.
  WIDE_TEXTURE: 40,
  WIDE_VIEW: 41,
  WIDE_SAMPLER: 42,
  WIDE_LAYOUT: 43,
  WIDE_RENDER_PASS: 44,
  WIDE_COMPUTE_PASS: 45,
  IMAGE_TO_BUFFER: 46,
  BUFFER_TO_IMAGE: 47,
  IMAGE_TO_IMAGE: 48,
  MULTI_DRAW_INDIRECT: 49,
  DISPATCH_INDIRECT: 50,
  BLEND_CONSTANT: 51,
  STENCIL_REFERENCE: 52,
  OCCLUSION_QUERY: 53,
  WIDE_RENDER_PIPELINE: 60,
  WIDE_COMPUTE_PIPELINE: 61,
  WIDE_WRITE_TEXTURE: 62,
  SUBMIT_UNSEEN: 63,
  READBACK_LATER: 65,
})
const WIDE_OPS = new Set(Object.values(OP).filter((op) => op > OPCODE_COUNT))

export const FORMATS = Object.freeze([
  'bgra8unorm',       // 0: swapchain default
  'r8unorm',          // 1
  'rg8uint',          // 2
  'r16float',         // 3
  'rgba8unorm',       // 4
  'rgba8unorm-srgb',  // 5
  'bgra8unorm',       // 6
  'bgra8unorm-srgb',  // 7
  'rgba16float',      // 8
  'rgba32float',      // 9
  'depth32float',     // 10
  // 11 to 35: the same numbers as `format` in ffi/wgpu/native/src/codes.rs
  ...'r32uint r32float r32sint rg32uint rg32float rgba32uint rgba16uint rg8unorm rg16float rgb9e5ufloat '
    .concat('r8uint r16uint rg16uint rgba8uint rgba8snorm rgb10a2unorm rg11b10ufloat depth24plus depth16unorm ')
    .concat('depth32float-stencil8 stencil8 r8snorm rg8snorm rgba16sint rgba32sint').split(' '),
  , , , ,
  // 40 to 48, 50 to 55 and 60 to 65: compressed
  ...'bc1-rgba-unorm bc1-rgba-unorm-srgb bc3-rgba-unorm bc3-rgba-unorm-srgb bc4-r-unorm bc5-rg-unorm '
    .concat('bc6h-rgb-ufloat bc7-rgba-unorm bc7-rgba-unorm-srgb').split(' '),
  ,
  ...'etc2-rgb8unorm etc2-rgb8unorm-srgb etc2-rgba8unorm etc2-rgba8unorm-srgb eac-r11unorm eac-rg11unorm'.split(' '),
  , , , ,
  ...'astc-4x4-unorm astc-4x4-unorm-srgb astc-6x6-unorm astc-6x6-unorm-srgb astc-8x8-unorm astc-8x8-unorm-srgb'.split(' '),
])

const ADDRESS_MODES = ['clamp-to-edge', 'repeat', 'mirror-repeat']
const FILTER_MODES = ['nearest', 'linear']
const CULL_MODES = ['none', 'front', 'back']
const COMPARE_OPS = ['never', 'less', 'equal', 'less-equal', 'greater', 'not-equal', 'greater-equal', 'always']
const ERROR_FILTERS = ['validation', 'out-of-memory', 'internal']
const QUERY_TYPES = ['occlusion', 'timestamp']
const VIEW_DIMS = ['2d', '2d-array', 'cube', 'cube-array', '3d', '1d']

// Names for the other numbers of the wide operations, as in ffi/wgpu/native/src/codes.rs.
const NONE = 0xff
const W = Object.freeze({
  attribute: [, ...'uint8x2 uint8x4 unorm8x2 unorm8x4 snorm8x4 uint16x2 uint16x4 unorm16x2 unorm16x4 snorm16x2 snorm16x4 float16x2 '
    .concat('float16x4 float32 float32x2 float32x3 float32x4 uint32 uint32x2 uint32x3 uint32x4 sint32 sint32x2 sint32x4 ')
    .concat('unorm10-10-10-2 sint16x2 sint16x4 sint8x4').split(' ')],
  factor: 'zero one src one-minus-src src-alpha one-minus-src-alpha dst one-minus-dst dst-alpha one-minus-dst-alpha '
    .concat('src-alpha-saturated constant one-minus-constant').split(' '),
  blend: ['add', 'subtract', 'reverse-subtract', 'min', 'max'],
  stencil: 'keep zero replace invert increment-clamp decrement-clamp increment-wrap decrement-wrap'.split(' '),
  dimension: ['1d', '2d', '3d'],
  aspect: ['all', 'depth-only', 'stencil-only'],
  buffer: [, 'uniform', 'storage', 'read-only-storage'],
  sampler: ['filtering', 'non-filtering', 'comparison'],
  sample: ['float', 'unfilterable-float', 'depth', 'sint', 'uint'],
  access: ['write-only', 'read-only', 'read-write'],
  topology: ['triangle-list', 'triangle-strip', 'line-list', 'line-strip', 'point-list'],
  front: ['ccw', 'cw'],
  step: ['vertex', 'instance'],
  load: [, 'load', 'clear'],
})

let _decoder = null
let _encoder = null
const getDecoder = () => (_decoder ??= new TextDecoder('utf-8'))
// The Encoding API disallows views into shared linear memory. Copy only the
// returned UTF-8 bytes, never the entire memory or an ordinary Wasm view.
function decodePlayerText(bytes) {
  return getDecoder().decode(typeof SharedArrayBuffer !== 'undefined' &&
    bytes.buffer instanceof SharedArrayBuffer ? bytes.slice() : bytes)
}
const getEncoder = () => (_encoder ??= new TextEncoder())

let activeWasm = null
let poisoned = false

export function getActiveWasm() {
  return activeWasm
}

function requireWasm() {
  if (!activeWasm) throw new Error('PsychoEngine Wasm module is not initialized; call initSync({ module }) first.')
  if (poisoned) throw new Error('PsychoEngine Wasm instance is poisoned after a trap; reinitialize.')
  return activeWasm
}

export function readLastTrap(exportsObj = activeWasm?.exports) {
  if (!exportsObj || typeof exportsObj.__blood_last_trap_ptr !== 'function') return null
  const ptr = exportsObj.__blood_last_trap_ptr() >>> 0
  if (!ptr) return null
  const buf = exportsObj.memory.buffer
  if (ptr + 16 > buf.byteLength) return { kind: -1, exprId: 0, fnName: '<oob>' }
  const dv = new DataView(buf, ptr, 16)
  const kind = dv.getUint32(0, true)
  const exprId = dv.getUint32(4, true)
  const fnPtr = dv.getUint32(8, true)
  const fnLen = dv.getUint32(12, true)
  let fnName = ''
  if (fnPtr && fnLen && fnPtr + fnLen <= buf.byteLength) {
    fnName = decodePlayerText(new Uint8Array(buf, fnPtr, fnLen))
  }
  return { kind, exprId, fnName }
}

function guardWasmCall(fn) {
  try {
    return fn()
  } catch (err) {
    if (err instanceof WebAssembly.RuntimeError) {
      poisoned = true
      activeWasm?.exports?.pe_prepare_stopped?.()
      const trap = readLastTrap()
      if (trap) {
        throw new Error(`Venom Wasm trap (kind=${trap.kind}, expr=${trap.exprId}, fn=${trap.fnName}): ${err.message}`)
      }
    }
    throw err
  }
}

function allocBytes(e, len, align = 16) {
  const n = Math.max(1, len | 0)
  const ptr = e.blood_alloc(n, align) >>> 0
  if (!ptr) throw new Error(`blood_alloc(${n}, ${align}) returned null`)
  return { ptr, cap: n }
}

function freeBytes(e, ptr, cap) {
  if (ptr && cap > 0) e.blood_free(ptr, cap)
}

function growScratch(e, slot, needBytes) {
  if (needBytes <= slot.cap) return
  if (slot.ptr) e.blood_free(slot.ptr, slot.cap)
  let next = Math.max(256, slot.cap * 2)
  while (next < needBytes) next *= 2
  const ptr = e.blood_alloc(next, 16) >>> 0
  if (!ptr) throw new Error(`blood_alloc(${next}, 16) returned null`)
  slot.ptr = ptr
  slot.cap = next
}

function unwrapWasmInput(input) {
  if (input && typeof input === 'object' && !(input instanceof WebAssembly.Module) &&
      !(input instanceof ArrayBuffer) && !ArrayBuffer.isView(input) && !(input instanceof URL) &&
      !(typeof Response !== 'undefined' && input instanceof Response)) {
    if ('module' in input && input.module !== undefined) return input.module
    if ('module_or_path' in input && input.module_or_path !== undefined) return input.module_or_path
  }
  return input
}

function compileSyncModule(raw) {
  if (raw instanceof WebAssembly.Module) return raw
  if (raw instanceof ArrayBuffer || ArrayBuffer.isView(raw)) return new WebAssembly.Module(raw)
  throw new TypeError('Expected a WebAssembly.Module, ArrayBuffer, or TypedArray')
}

/**
 * Inspect a compiled or raw Venom `wasm32-unknown-unknown` binary for zero-import
 * compliance, stripped `name` sections, and absence of legacy bindgen symbols.
 */
export function inspectWasmModule(input) {
  const mod = compileSyncModule(unwrapWasmInput(input))
  const imports = WebAssembly.Module.imports(mod)
  const exports = WebAssembly.Module.exports(mod)
  const exportNames = exports.map((x) => x.name)
  const nameSections = WebAssembly.Module.customSections(mod, 'name').length
  const legacyBindgenRe = /^__w(?:bg_|bindgen)/
  const bindgenSymbols = [
    ...imports.map((x) => x.name),
    ...exportNames,
  ].filter((n) => legacyBindgenRe.test(n))
  return {
    module: mod,
    imports,
    importCount: imports.length,
    exports,
    exportNames,
    nameSections,
    hasMemory: exports.some((x) => x.name === 'memory' && x.kind === 'memory'),
    hasAlloc: exportNames.includes('blood_alloc') && exportNames.includes('blood_free'),
    zeroImports: imports.length === 0,
    zeroBindgen: imports.length === 0 && bindgenSymbols.length === 0,
    bindgenSymbols,
  }
}

export function verifyZeroImports(input) {
  const info = inspectWasmModule(input)
  if (!info.zeroImports) {
    throw new Error(`Expected freestanding Venom wasm32 module with 0 imports, got ${info.importCount}: ${JSON.stringify(info.imports)}`)
  }
  if (!info.zeroBindgen) {
    throw new Error(`Unexpected legacy bindgen symbols in Venom wasm32 module: ${info.bindgenSymbols.join(', ')}`)
  }
  return info
}

function playerModule(input, memory) {
  if (typeof pe_thread_module === 'function') return pe_thread_module(input, memory)
  return { info: verifyZeroImports(input), imports: memory ? { env: { memory } } : {} }
}

/**
 * Synchronous Wasm initialization accepting `{ module }`, `{ module_or_path }`,
 * `WebAssembly.Module`, `Uint8Array`, or `ArrayBuffer`.
 * Returns `{ module, instance, exports, memory, imports, nameSections }` so
 * `web/runtime.mjs` and `web/materials.mjs` can read `wasm.memory.buffer.byteLength`.
 */
export function initSync(input) {
  const opts = (input && typeof input === 'object' && !(input instanceof WebAssembly.Module) && !(input instanceof ArrayBuffer) && !ArrayBuffer.isView(input)) ? input : {}
  const { memory, thread_stack_size } = opts
  const { info, imports } = playerModule(input, memory)
  const instance = new WebAssembly.Instance(info.module, imports)
  const exportsObj = instance.exports
  const mem = exportsObj.memory instanceof WebAssembly.Memory ? exportsObj.memory : (memory instanceof WebAssembly.Memory ? memory : null)
  if (!(mem instanceof WebAssembly.Memory)) {
    throw new Error('Venom wasm32 module is missing exported linear memory')
  }
  if (typeof pe_thread_init === 'function') {
    pe_thread_init(exportsObj, opts)
  } else if (typeof exportsObj.__wasm_call_ctors === 'function') {
    exportsObj.__wasm_call_ctors()
  }
  poisoned = false
  activeWasm = {
    module: info.module,
    instance,
    exports: exportsObj,
    memory: mem,
    thread_stack_size: typeof thread_stack_size === 'number' ? thread_stack_size : undefined,
    imports: info.importCount,
    nameSections: info.nameSections,
  }
  return activeWasm
}

async function instantiateAsync(mod, opts = {}) {
  const { memory, thread_stack_size } = opts
  const { info, imports } = playerModule(mod, memory)
  const instance = await WebAssembly.instantiate(info.module, imports)
  const exportsObj = instance.exports
  const mem = exportsObj.memory instanceof WebAssembly.Memory ? exportsObj.memory : (memory instanceof WebAssembly.Memory ? memory : null)
  if (!(mem instanceof WebAssembly.Memory)) {
    throw new Error('Venom wasm32 module is missing exported linear memory')
  }
  if (typeof pe_thread_init === 'function') {
    pe_thread_init(exportsObj, opts)
  } else if (typeof exportsObj.__wasm_call_ctors === 'function') {
    exportsObj.__wasm_call_ctors()
  }
  poisoned = false
  activeWasm = {
    module: info.module,
    instance,
    exports: exportsObj,
    memory: mem,
    thread_stack_size: typeof thread_stack_size === 'number' ? thread_stack_size : undefined,
    imports: info.importCount,
    nameSections: info.nameSections,
  }
  return activeWasm
}

export default async function init(input) {
  if (input === undefined && activeWasm) return activeWasm
  const opts = (input && typeof input === 'object' && !(input instanceof WebAssembly.Module) && !(input instanceof ArrayBuffer) && !ArrayBuffer.isView(input) && !(typeof Response !== 'undefined' && input instanceof Response) && !(input instanceof URL)) ? input : {}
  const raw = unwrapWasmInput(input)
  if (raw instanceof WebAssembly.Module) {
    return instantiateAsync(raw, opts)
  }
  if (raw instanceof ArrayBuffer || ArrayBuffer.isView(raw)) {
    const mod = await WebAssembly.compile(raw)
    return instantiateAsync(mod, opts)
  }
  if (typeof Response !== 'undefined' && raw instanceof Response) {
    if (raw.headers?.get('Content-Type') === 'application/wasm' && typeof WebAssembly.compileStreaming === 'function') {
      const mod = await WebAssembly.compileStreaming(raw)
      return instantiateAsync(mod, opts)
    }
    const mod = await WebAssembly.compile(await raw.arrayBuffer())
    return instantiateAsync(mod, opts)
  }
  const url = raw ?? new URL('./player_bg.wasm', import.meta.url)
  const res = await fetch(url)
  if (!res.ok) throw new Error(`Failed to fetch Venom player Wasm (${res.status}): ${url}`)
  if (res.headers?.get('Content-Type') === 'application/wasm' && typeof WebAssembly.compileStreaming === 'function') {
    try {
      const mod = await WebAssembly.compileStreaming(res.clone())
      return instantiateAsync(mod, opts)
    } catch {}
  }
  const bytes = await res.arrayBuffer()
  const mod = await WebAssembly.compile(bytes)
  return instantiateAsync(mod, opts)
}

/** All 15 runtime/visual/network plugins are statically compiled into Venom `player_bg.wasm`. */
export function init_plugins() {
  return COMPILED_PLUGIN_COUNT
}

// ---------------------------------------------------------------------------
// Two-Phase Linear-Memory Worker Codecs (1:1 match with `web/materials.mjs`)
// ---------------------------------------------------------------------------

function runTwoPhase(fnName, inputBytes, extraArgs) {
  const { exports: e } = requireWasm()
  if (typeof e[fnName] !== 'function') {
    throw new Error(`Wasm export '${fnName}' is not present in this build`)
  }
  const src = inputBytes instanceof Uint8Array ? inputBytes : new Uint8Array(inputBytes)
  const inSlot = allocBytes(e, src.length, 16)
  try {
    if (src.length > 0) {
      new Uint8Array(e.memory.buffer, inSlot.ptr, src.length).set(src)
    }
    const needed = guardWasmCall(() => Number(e[fnName](inSlot.ptr, src.length, ...extraArgs, 0, 0)))
    if (needed < 0) throw new Error(`${fnName} failed with code ${needed}`)
    if (needed === 0) return new Uint8Array(0)
    const outSlot = allocBytes(e, needed, 16)
    try {
      const wrote = guardWasmCall(() => Number(e[fnName](inSlot.ptr, src.length, ...extraArgs, outSlot.ptr, needed)))
      if (wrote < 0) throw new Error(`${fnName} write failed with code ${wrote}`)
      // Copy out of Wasm linear memory so callers own a standalone transferable ArrayBuffer.
      return new Uint8Array(e.memory.buffer, outSlot.ptr, wrote).slice()
    } finally {
      freeBytes(e, outSlot.ptr, outSlot.cap)
    }
  } finally {
    freeBytes(e, inSlot.ptr, inSlot.cap)
  }
}

export function prepare_tile(bytes, format = 0, edge = 0) {
  const edgeVal = edge == null ? 0 : (edge >>> 0)
  return runTwoPhase('pe_prepare_tile', bytes, [format >>> 0, edgeVal])
}

export function prepare_virtual_page(bytes, mask, format) {
  return runTwoPhase('pe_prepare_virtual_page', bytes, [mask >>> 0, format >>> 0])
}

export function prepare_background(bytes) {
  return runTwoPhase('pe_prepare_background', bytes, [])
}

function blockFormatCode(format) {
  if (typeof format === 'number' && Number.isInteger(format) && format >= 0 && format <= 3) return format >>> 0
  const key = String(format ?? '').toLowerCase()
  if (key === 'rgba8' || key === 'rgba8-unorm') return 0
  if (key === 'bc7' || key === 'bc7-rgba-unorm') return 1
  if (key === 'astc' || key === 'astc4x4' || key === 'astc-4x4-unorm') return 2
  if (key === 'etc2' || key === 'etc2-rgba8' || key === 'etc2-rgba8unorm') return 3
  throw new Error(`Unknown block format '${format}' (expected 'bc7', 'astc', 'etc2', or 'rgba8')`)
}

export function encode_blocks(format, rgba, width, height) {
  const { exports: e } = requireWasm()
  if (typeof e.pe_encode_blocks !== 'function') {
    throw new Error(`encode_blocks('${format}', ${width}x${height}) is not exported by this Wasm module`)
  }
  const fmtCode = blockFormatCode(format)
  return runTwoPhase('pe_encode_blocks', rgba, [fmtCode, width >>> 0, height >>> 0])
}

/**
 * Drop-in message handler matching `web/materials.mjs` `self.onmessage` protocol.
 */
export function handleMaterialsWorkerMessage(data) {
  const { module, id, bytes, background, virtual: virt, encode, format, edge } = data
  if (module) {
    const w = initSync({ module })
    return { initialized: true, bytes: w.memory.buffer.byteLength }
  }
  const tile = encode
    ? encode_blocks(encode.format, bytes, encode.width, encode.height)
    : virt
      ? prepare_virtual_page(bytes, virt.mask, virt.format)
      : background
        ? prepare_background(bytes)
        : prepare_tile(bytes, format ?? 0, edge ?? 0)
  return { id, tile, bytes: requireWasm().memory.buffer.byteLength }
}

// ---------------------------------------------------------------------------
// Venom Wasm32 Verification & Integrated Parity Helpers
// ---------------------------------------------------------------------------

function readStringExport(fnName, extraArgs = []) {
  const { exports: e } = requireWasm()
  if (typeof e[fnName] !== 'function') {
    throw new Error(`Wasm export '${fnName}' is not present in this build`)
  }
  const needed = guardWasmCall(() => e[fnName](...extraArgs, 0, 0) >>> 0)
  if (needed === 0) return ''
  const slot = allocBytes(e, needed, 16)
  try {
    const wrote = guardWasmCall(() => e[fnName](...extraArgs, slot.ptr, needed) >>> 0)
    return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, wrote))
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

export function verifyGoldenMath() {
  const { exports: e } = requireWasm()
  if (typeof e.pe_verify_golden_math !== 'function') {
    throw new Error('pe_verify_golden_math export not present in Wasm module')
  }
  const out = allocBytes(e, 64, 16)
  try {
    const ok = guardWasmCall(() => e.pe_verify_golden_math(out.ptr, 64) >>> 0)
    const hex = decodePlayerText(new Uint8Array(e.memory.buffer, out.ptr, 64))
    return { ok: ok === 1, blake3: hex }
  } finally {
    freeBytes(e, out.ptr, out.cap)
  }
}

export function blake3Hex(input) {
  const { exports: e } = requireWasm()
  if (typeof e.pe_codec_blake3_hex !== 'function') {
    throw new Error('pe_codec_blake3_hex export not present in Wasm module')
  }
  const bytes = typeof input === 'string' ? getEncoder().encode(input) : new Uint8Array(input)
  const inSlot = allocBytes(e, bytes.length, 16)
  const outSlot = allocBytes(e, 64, 16)
  try {
    if (bytes.length > 0) {
      new Uint8Array(e.memory.buffer, inSlot.ptr, bytes.length).set(bytes)
    }
    const len = guardWasmCall(() => e.pe_codec_blake3_hex(inSlot.ptr, bytes.length, outSlot.ptr, 64) >>> 0)
    return decodePlayerText(new Uint8Array(e.memory.buffer, outSlot.ptr, len))
  } finally {
    freeBytes(e, inSlot.ptr, inSlot.cap)
    freeBytes(e, outSlot.ptr, outSlot.cap)
  }
}

export function runArtSlice() { return JSON.parse(readStringExport('pe_integ_art_slice')) }
export function runInterfaceSlice() { return JSON.parse(readStringExport('pe_integ_interface_slice')) }
export function runPhysicsBoxes16x60() { return readStringExport('pe_integ_physics_boxes') }
export function runOceanBuoyancySlice() { return JSON.parse(readStringExport('pe_integ_ocean_buoyancy')) }
export function runEchoSwitchesRoute() { return JSON.parse(readStringExport('pe_integ_echo_switches')) }
export function runSim15PluginsSlice() { return JSON.parse(readStringExport('pe_integ_sim_15_plugins')) }
export function runFullPipelineSlice(width = 320, height = 180) {
  return JSON.parse(readStringExport('pe_integ_full_pipeline', [width >>> 0, height >>> 0]))
}
export function runReadbackDigest(width, height, tick) {
  return readStringExport('pe_integ_readback_digest', [width >>> 0, height >>> 0, tick >>> 0])
}

// ---------------------------------------------------------------------------
// 36-Opcode Linear-Memory WebGPU Command-Buffer Driver
// ---------------------------------------------------------------------------

export function decodeHeader(memoryBuffer, headerPtr) {
  const dv = new DataView(memoryBuffer, headerPtr, HEADER_WORDS * 4)
  return {
    abiVersion: dv.getUint32(0, true),
    cmdWords: dv.getUint32(4, true),
    payloadBytes: dv.getUint32(8, true),
    cmdCount: dv.getUint32(12, true),
    frameNum: dv.getUint32(16, true),
    drawCalls: dv.getUint32(20, true),
    computeDispatches: dv.getUint32(24, true),
    liveResources: dv.getUint32(28, true),
    readbackCount: dv.getUint32(32, true),
    errorScopeCount: dv.getUint32(36, true),
    flags: dv.getUint32(40, true),
    checksum: dv.getUint32(44, true),
  }
}

const deviceCaches = new WeakMap()

function createDeviceCache() {
  return {
    nextId: 1,
    shaders: new Map(),
    bindGroupLayouts: new Map(),
    pipelineLayouts: new Map(),
    renderPipelines: new Map(),
    computePipelines: new Map(),
    inFlight: new Map(),
    cachedObjects: new WeakSet(),
    stats: {
      shaderHits: 0, shaderMisses: 0,
      bglHits: 0, bglMisses: 0,
      plHits: 0, plMisses: 0,
      renderHits: 0, renderMisses: 0,
      computeHits: 0, computeMisses: 0,
      prewarmStarted: 0, prewarmReady: 0,
    },
  }
}

function getDeviceCache(device) {
  if (!device || (typeof device !== 'object' && typeof device !== 'function')) {
    return createDeviceCache()
  }
  let c = deviceCaches.get(device)
  if (!c) {
    c = createDeviceCache()
    deviceCaches.set(device, c)
  }
  return c
}

function canonicalConstants(constants) {
  if (!constants) return null
  const keys = Object.keys(constants)
  if (keys.length === 0) return null
  keys.sort()
  const out = new Array(keys.length * 2)
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i]
    const v = constants[k]
    out[i * 2] = k
    out[i * 2 + 1] = Object.is(v, -0) ? '-0' : Number.isNaN(v) ? 'NaN' : v
  }
  return out
}

function canonicalBglKey(entries) {
  const list = entries.map((e) => {
    if (e.buffer) {
      return [
        e.binding, e.visibility, 'b',
        e.buffer.type ?? 'uniform',
        e.buffer.hasDynamicOffset ? 1 : 0,
        e.buffer.minBindingSize ?? 0,
      ]
    }
    if (e.sampler) {
      return [e.binding, e.visibility, 's', e.sampler.type ?? 'filtering']
    }
    if (e.texture) {
      return [
        e.binding, e.visibility, 't',
        e.texture.sampleType ?? 'float',
        e.texture.viewDimension ?? '2d',
        e.texture.multisampled ? 1 : 0,
      ]
    }
    if (e.storageTexture) {
      return [
        e.binding, e.visibility, 'st',
        e.storageTexture.access ?? 'write-only',
        e.storageTexture.format,
        e.storageTexture.viewDimension ?? '2d',
      ]
    }
    return [e.binding, e.visibility, 'x', JSON.stringify(e)]
  })
  list.sort((a, b) => a[0] - b[0])
  return JSON.stringify(list)
}

function canonicalPlKey(bglIds, bglKeyMap) {
  const parts = new Array(bglIds.length)
  for (let i = 0; i < bglIds.length; i++) {
    const k = bglKeyMap.get(bglIds[i])
    if (k === undefined) return null
    parts[i] = k
  }
  return JSON.stringify(parts)
}

function canonicalStencilFace(face) {
  if (!face) return ['always', 'keep', 'keep', 'keep']
  return [
    face.compare ?? 'always',
    face.failOp ?? 'keep',
    face.depthFailOp ?? 'keep',
    face.passOp ?? 'keep',
  ]
}

function canonicalRenderPipelineKey(layoutKey, vsKey, fsKey, desc) {
  if (layoutKey === undefined || vsKey === undefined) return null
  if (desc.fragment && fsKey === undefined) return null
  const vbufs = (desc.vertex?.buffers || []).map((b) => (
    b ? [
      b.arrayStride,
      b.stepMode ?? 'vertex',
      (b.attributes || []).map((a) => [a.shaderLocation, a.offset, a.format]),
    ] : null
  ))
  const vert = [
    vsKey,
    desc.vertex?.entryPoint ?? '',
    canonicalConstants(desc.vertex?.constants),
    vbufs,
  ]
  const frag = desc.fragment ? [
    fsKey,
    desc.fragment.entryPoint ?? '',
    canonicalConstants(desc.fragment.constants),
    (desc.fragment.targets || []).map((t) => (
      t ? [
        t.format,
        t.writeMask ?? 0xf,
        t.blend ? [
          t.blend.color.srcFactor, t.blend.color.dstFactor, t.blend.color.operation,
          t.blend.alpha.srcFactor, t.blend.alpha.dstFactor, t.blend.alpha.operation,
        ] : null,
      ] : null
    )),
  ] : null
  const p = desc.primitive || {}
  const prim = [
    p.topology ?? 'triangle-list',
    p.stripIndexFormat ?? null,
    p.frontFace ?? 'ccw',
    p.cullMode ?? 'none',
    Boolean(p.unclippedDepth),
  ]
  const d = desc.depthStencil
  const depth = d ? [
    d.format,
    Boolean(d.depthWriteEnabled),
    d.depthCompare ?? null,
    canonicalStencilFace(d.stencilFront),
    canonicalStencilFace(d.stencilBack),
    (d.stencilReadMask ?? 0xffffffff) >>> 0,
    (d.stencilWriteMask ?? 0xffffffff) >>> 0,
    d.depthBias || 0,
    d.depthBiasSlopeScale || 0,
    d.depthBiasClamp || 0,
  ] : null
  const m = desc.multisample || {}
  const ms = [
    m.count || 1,
    (m.mask ?? 0xffffffff) >>> 0,
    Boolean(m.alphaToCoverageEnabled),
  ]
  return JSON.stringify(['r', layoutKey, vert, frag, prim, depth, ms])
}

function canonicalComputePipelineKey(layoutKey, csKey, desc) {
  if (layoutKey === undefined || csKey === undefined) return null
  return JSON.stringify([
    'c',
    layoutKey,
    csKey,
    desc.compute?.entryPoint ?? '',
    canonicalConstants(desc.compute?.constants),
  ])
}

// Studio uses the same 17 GPU intervals as the desktop trace reader. Device time is a
// separate clock from performance.now(). Missing passes stay NaN throughout the trace.
// Indexing follows the render timer. Only the named pass owns its interval.
// Filtering, skin, glossy and other dedicated passes have their own counters.
const GPU_SPAN_WIDTH = 36
const CORE_GPU_PASSES = new Map([
  ['cull and refine', 0], ['sun cascade', 1], ['outer sun cascade', 2],
  ['multi-bounce DDGI', 3], ['sky and forward', 4], ['depth pyramid', 5],
  ['contact, atmosphere, water and particles', 6], ['motion reprojection and upscale', 7],
  ['spatial resolve', 7], ['bloom', 8], ['bloom of the last picture', 8],
  ['present', 9], ['web_present_swapchain', 9], ['transfer', 9],
  ['pe_ui_overlay', 10], ['particle layer', 15], ['particles_draw', 15],
  ['volumetric inject', 16],
])
function classifyPassLabel(label, custom) {
  if (!label) return -1
  const authored = custom?.findIndex(p => p.id === label) ?? -1
  if (authored >= 0) return authored < 4 ? 11 + authored : -1
  if (label.startsWith('web_ui_over_')) return 10
  return CORE_GPU_PASSES.get(label) ?? -1
}

const SUN_CASCADE_PASSES = ['sun cascade', 'outer sun cascade', 'distant sun cascade 0',
  'distant sun cascade 1', 'detail sun cascade']

function applyGpuTimings(report, latest, row, shadows) {
  if (shadows && report.sunShadowAttribution) {
    for (const layer of report.sunShadowAttribution.cascades) {
      const pass = shadows[layer.index]
      if (pass) {
        layer.gpuTimingFrame = pass.frame
        layer.gpuMs = pass.ms
      }
    }
  }
  for (const stage of report.graphics?.stages ?? []) {
    if (!stage.executing) continue
    const timing = latest.get(stage.id)
    if (timing?.ms > 0) stage.timing = { frame: timing.frame, gpuMs: timing.ms, source: 'timestamp-query' }
  }
  const s = report.shading
  if (!s) return
  const sample = (...names) => {
    for (const name of names) {
      const t = latest.get(name)
      if (t) return t
    }
  }
  const source = 'timestamp-query'
  const empty = { unavailable: 'No completed timestamp batch for an interactive frame.' }
  const drained = { unavailable: 'No undrained timestamp batch for an interactive frame.' }
  const recent = i => row?.[i + 2] > 0 ? { frame: row[0], ms: row[i + 2] } : null
  const vis = sample('visbuffer unpack')
  if (s.visBuffer && vis) s.visBuffer.timing = {
    frame: vis.frame, unpackMs: vis.ms, source, includes: 'visibility buffer screen-space unpack pass'
  }
  const trace = sample('contact shadow and ambient occlusion'), filter = sample('occlusion filter')
  if (s.ambientOcclusion) s.ambientOcclusion.timing = trace && filter && trace.frame === filter.frame ?
    { frame: trace.frame, traceMs: trace.ms, filterMs: filter.ms, source, includes: 'sun contact shadow' } : empty
  const forward = recent(4), indirect = recent(3), compose = recent(6)
  if (s.lightClusters) s.lightClusters.timing = forward ?
    { frame: forward.frame, forwardMs: forward.ms, indirectMs: indirect?.ms ?? null,
      composeMs: compose?.ms ?? null, source, includes: 'all shading in each pass' } : drained
  if (s.decals) s.decals.timing = forward ?
    { frame: forward.frame, forwardMs: forward.ms, source, includes: 'all shading in the forward pass' } : drained
  if (s.meshTracing) {
    s.meshTracing.timing = indirect ?
      { frame: indirect.frame, indirectMs: indirect.ms, forwardMs: forward?.ms ?? null, source,
        includes: 'The indirect pass includes every probe and local reflection update. The forward pass includes all shading and traced reflections.' } : drained
    const glossy = sample('glossy reflections')
    if (glossy && s.meshTracing.glossyPass) {
      s.meshTracing.glossyPass.timing = { frame: glossy.frame, computeMs: glossy.ms, source }
    }
  }
  const skin = sample('skin diffusion', 'pe_skin_diffusion')
  if (s.subsurface) s.subsurface.timing = skin ?
    { frame: skin.frame, filterMs: skin.ms, source, includes: 'the screen filter alone' } : empty
  const glass = sample('transparent over the finished opaque scene', 'see-through')
  if (s.refraction) s.refraction.timing = glass ?
    { frame: glass.frame, transparentMs: glass.ms, source, includes: 'transparent surfaces after copying the scene' } : empty
  const feedback = sample('virtual tile feedback')
  if (report.virtualTexture && feedback) {
    report.virtualTexture.timing = { frame: feedback.frame, gatherMs: feedback.ms, source }
  }
  if (s.sunShadows) {
    const cut = sample('cut casters'), detail = sample('detail sun cascade')
    s.sunShadows.casterCut = cut ? { ...cut, source, includes: 'the choice of clusters that the cascades draw' } : null
    if (s.sunShadows.detail && detail) s.sunShadows.detail.timing = { ...detail, source, includes: "the detail cascade's depth pass" }
  }
}

export function createGpuDriver(device, options = {}) {
  const wasm = requireWasm()
  const e = wasm.exports
  let frameTex = null
  let frameView = null
  const getSwapchainView = options.getSwapchainView ?? (() => {
    if (options.context) {
      if (!frameTex) {
        frameTex = options.context.getCurrentTexture()
        frameView = frameTex.createView()
      }
      return frameView
    }
    throw new Error('No swapchain view supplier configured')
  })
  const preferredFormat = options.preferredFormat ?? 'bgra8unorm'

  const hasTimestamps = Boolean(
    device?.features?.has?.('timestamp-query') &&
    typeof device?.createQuerySet === 'function' &&
    typeof device?.createBuffer === 'function'
  )
  const TS_SLOTS = 8
  const TS_MAX_QUERIES = 512
  const TS_QUERY_RESOLVE = globalThis.GPUBufferUsage?.QUERY_RESOLVE ?? 0x200
  const TS_COPY_SRC = globalThis.GPUBufferUsage?.COPY_SRC ?? 0x04
  const TS_COPY_DST = globalThis.GPUBufferUsage?.COPY_DST ?? 0x08
  const TS_MAP_READ = globalThis.GPUBufferUsage?.MAP_READ ?? 0x01
  const TS_READ_MODE = globalThis.GPUMapMode?.READ ?? 1
  let tsSlots = null
  let activeTiming = null
  const gpuTimingRows = []
  const latestPasses = new Map()
  let shadowPasses = null
  let timingGeneration = 0
  let lastTimedFrame = 0, lastTimedEnd = 0n
  let latestPresent = null

  function ensureTsSlots() {
    if (tsSlots || !hasTimestamps) return tsSlots
    tsSlots = []
    for (let i = 0; i < TS_SLOTS; i++) {
      try {
        tsSlots.push({
          querySet: device.createQuerySet({ type: 'timestamp', count: TS_MAX_QUERIES }),
          resolveBuf: device.createBuffer({ size: TS_MAX_QUERIES * 8, usage: TS_QUERY_RESOLVE | TS_COPY_SRC }),
          readBuf: device.createBuffer({ size: TS_MAX_QUERIES * 8, usage: TS_COPY_DST | TS_MAP_READ }),
          busy: false,
        })
      } catch {
        break
      }
    }
    return tsSlots
  }

  function attachPassTiming(desc) {
    if (!activeTiming || desc.timestampWrites) return
    if (activeTiming.used + 2 > TS_MAX_QUERIES) return
    const begin = activeTiming.used
    const end = begin + 1
    activeTiming.used += 2
    activeTiming.records.push({ begin, end, label: desc.label, passIdx: classifyPassLabel(desc.label, activeTiming.custom) })
    desc.timestampWrites = {
      querySet: activeTiming.slot.querySet,
      beginningOfPassWriteIndex: begin,
      endOfPassWriteIndex: end,
    }
  }

  const cache = getDeviceCache(device)
  const resources = new Map()
  const shaderKeyById = new Map()
  // The pure Wasm player cannot read a wall clock. Measure custom programs
  // here, where the browser actually compiles the emitted GPU commands.
  const customModules = new WeakMap()
  const customTimes = new Map()
  let totalCompileMs = 0, lastReconcileWallMs = 0, batchStart = null, latestStart = -1
  function beginCustom(desc) {
    const master = customModules.get(desc.vertex?.module) ?? customModules.get(desc.fragment?.module)
    if (master === undefined) return null
    const start = performance.now()
    batchStart ??= start
    return { master, start, batchStart }
  }
  function finishCustom(measurement) {
    if (!measurement) return
    const finish = performance.now()
    const elapsed = finish - measurement.start
    const id = measurement.master
    customTimes.set(id, (customTimes.get(id) ?? 0) + elapsed)
    totalCompileMs += elapsed
    if (measurement.batchStart >= latestStart) {
      latestStart = measurement.batchStart
      lastReconcileWallMs = finish - latestStart
    }
  }
  function materialTimes(report) {
    report.totalCompileMs = totalCompileMs
    report.lastReconcileWallMs = lastReconcileWallMs
    report.dxilCache = null
    for (const m of report.masters) {
      m.compileMs = customTimes.get(m.id) ?? 0
      // DXIL cache statistics have no entries on WebGPU.
      m.dxilHits = m.dxilMisses = m.dxilCompileMs = 0
    }
  }
  const bglKeyById = new Map()
  const plKeyById = new Map()
  const pendingPipelines = new Map()
  // A pipelineBatch collector returns a placeholder while the native WebGPU
  // compilation runs. Keep that placeholder out of both live resource tables.
  let preparingSurface = null
  const pendingReadbacks = []
  const pendingErrorScopes = []
  const seenOpcodes = new Set()

  const headerSlot = allocBytes(e, HEADER_WORDS * 4, 16)
  const cmdScratch = { ptr: 0, cap: 0 }
  const payScratch = { ptr: 0, cap: 0 }
  let closed = false

  function markCached(obj) {
    if (obj && (typeof obj === 'object' || typeof obj === 'function')) {
      cache.cachedObjects.add(obj)
    }
  }

  function getOrCreateShader(id, code, label, resMap, sKeyMap) {
    let entry = cache.shaders.get(code)
    if (entry) {
      cache.stats.shaderHits++
    } else {
      cache.stats.shaderMisses++
      const obj = device.createShaderModule({ label, code })
      markCached(obj)
      entry = { obj, keyId: cache.nextId++ }
      cache.shaders.set(code, entry)
    }
    resMap.set(id, entry.obj)
    sKeyMap.set(id, entry.keyId)
    const master = /^custom (?:gbuf|material) (.+)$/.exec(label)
    if (master) customModules.set(entry.obj, master[1])
  }

  function getOrCreateBgl(id, entries, resMap, bKeyMap) {
    const key = canonicalBglKey(entries)
    let entry = cache.bindGroupLayouts.get(key)
    if (entry) {
      cache.stats.bglHits++
    } else {
      cache.stats.bglMisses++
      const obj = device.createBindGroupLayout({ entries })
      markCached(obj)
      entry = { obj, keyId: cache.nextId++ }
      cache.bindGroupLayouts.set(key, entry)
    }
    resMap.set(id, entry.obj)
    bKeyMap.set(id, entry.keyId)
  }

  function getOrCreatePl(id, bglIds, resMap, bKeyMap, pKeyMap) {
    const key = canonicalPlKey(bglIds, bKeyMap)
    if (key !== null) {
      let entry = cache.pipelineLayouts.get(key)
      if (entry) {
        cache.stats.plHits++
      } else {
        cache.stats.plMisses++
        const bindGroupLayouts = new Array(bglIds.length)
        for (let j = 0; j < bglIds.length; j++) bindGroupLayouts[j] = resMap.get(bglIds[j])
        const obj = device.createPipelineLayout({ bindGroupLayouts })
        markCached(obj)
        entry = { obj, keyId: cache.nextId++ }
        cache.pipelineLayouts.set(key, entry)
      }
      resMap.set(id, entry.obj)
      pKeyMap.set(id, entry.keyId)
      return
    }
    cache.stats.plMisses++
    const bindGroupLayouts = new Array(bglIds.length)
    for (let j = 0; j < bglIds.length; j++) bindGroupLayouts[j] = resMap.get(bglIds[j])
    resMap.set(id, device.createPipelineLayout({ bindGroupLayouts }))
  }

  function fmtName(code) {
    return code === 0 ? preferredFormat : (FORMATS[code] ?? preferredFormat)
  }

  function readStr(buf, payBase, off, len) {
    return len === 0 ? '' : decodePlayerText(new Uint8Array(buf, payBase + off, len))
  }

  function makeWideReaders(op, at, end, cmds, f32, buf, payBase) {
    let cur = at
    const u = () => {
      if (cur >= end) throw new Error(`GPU operation ${op} ends early`)
      return cmds[cur++]
    }
    const f = () => { u(); return f32[cur - 1] }
    const text = () => { const off = u(); return readStr(buf, payBase, off, u()) }
    const name = (table, code) => {
      const found = table[code]
      if (found === undefined) throw new Error(`GPU operation ${op} holds an unknown code ${code}`)
      return found
    }
    const format = (code) => (code === 0 ? preferredFormat : name(FORMATS, code))
    const constants = () => {
      const out = {}
      for (let n = u(); n > 0; n--) {
        const key = text()
        const bits = new Uint32Array([u(), u()])
        out[key] = new Float64Array(bits.buffer)[0]
      }
      return out
    }
    return { u, f, text, name, format, constants }
  }

  function decodeWideLayout(r) {
    const { u, name, format } = r
    const id = u(), entries = []
    for (let n = u(); n > 0; n--) {
      const entry = { binding: u(), visibility: u() }
      const kind = u(), a = u(), b = u(), c = u()
      if (kind <= 3) entry.buffer = { type: name(W.buffer, kind), hasDynamicOffset: a === 1, minBindingSize: b }
      else if (kind === 4) entry.sampler = { type: name(W.sampler, a) }
      else if (kind === 5) entry.texture = { sampleType: name(W.sample, a), viewDimension: name(VIEW_DIMS, b), multisampled: c === 1 }
      else if (kind === 6) entry.storageTexture = { access: name(W.access, a), format: format(b), viewDimension: name(VIEW_DIMS, c) }
      else throw new Error(`A browser has no binding of kind ${kind}`)
      entries.push(entry)
    }
    return { id, entries }
  }

  function decodeWideRenderPipeline(r, resMap, sKeyMap, pKeyMap) {
    const { u, f, text, name, format, constants } = r
    const id = u(), layout = u()
    const desc = { layout: layout ? resMap.get(layout) : 'auto', label: text() }
    const stage = () => {
      const modId = u()
      return { modId, stage: { module: resMap.get(modId), entryPoint: text(), constants: constants() } }
    }
    const vs = stage()
    desc.vertex = { ...vs.stage, buffers: [] }
    const fs = stage()
    const fragment = fs.stage
    desc.primitive = { topology: name(W.topology, u()), frontFace: name(W.front, u()), cullMode: name(CULL_MODES, u()), unclippedDepth: u() === 1 }
    const depth = u()
    if (depth !== NONE) {
      const face = () => ({ compare: name(COMPARE_OPS, u()), failOp: name(W.stencil, u()), depthFailOp: name(W.stencil, u()), passOp: name(W.stencil, u()) })
      desc.depthStencil = {
        format: format(depth), depthWriteEnabled: u() === 1, depthCompare: COMPARE_OPS[u()], stencilFront: face(), stencilBack: face(),
        stencilReadMask: u(), stencilWriteMask: u(), depthBias: u() | 0, depthBiasSlopeScale: f(), depthBiasClamp: f(),
      }
    }
    desc.multisample = { count: u() || 1, mask: u(), alphaToCoverageEnabled: u() === 1 }
    for (let n = u(); n > 0; n--) {
      const slot = { arrayStride: u(), stepMode: name(W.step, u()), attributes: [] }
      for (let k = u(); k > 0; k--) slot.attributes.push({ format: name(W.attribute, u()), offset: u(), shaderLocation: u() })
      desc.vertex.buffers.push(slot.arrayStride || slot.attributes.length ? slot : null)
    }
    fragment.targets = []
    const part = () => ({ srcFactor: name(W.factor, u()), dstFactor: name(W.factor, u()), operation: name(W.blend, u()) })
    for (let n = u(); n > 0; n--) {
      const code = u()
      if (code === NONE) { fragment.targets.push(null); continue }
      const target = { format: format(code), writeMask: u() }
      if (u()) target.blend = { color: part(), alpha: part() }
      fragment.targets.push(target)
    }
    if (fragment.module) desc.fragment = fragment
    const layoutKey = layout ? pKeyMap.get(layout) : 'auto'
    const vsKey = sKeyMap.get(vs.modId)
    const fsKey = fragment.module ? sKeyMap.get(fs.modId) : null
    const key = canonicalRenderPipelineKey(layoutKey, vsKey, fsKey, desc)
    return { id, desc, key }
  }

  function decodeWideComputePipeline(r, resMap, sKeyMap, pKeyMap) {
    const { u, text, constants } = r
    const id = u(), layout = u(), modId = u()
    const desc = {
      layout: layout ? resMap.get(layout) : 'auto',
      compute: { module: resMap.get(modId), entryPoint: text(), constants: constants() },
      label: text(),
    }
    const layoutKey = layout ? pKeyMap.get(layout) : 'auto'
    const csKey = sKeyMap.get(modId)
    const key = canonicalComputePipelineKey(layoutKey, csKey, desc)
    return { id, desc, key }
  }

  // One operation from 40 on. Reads its words in the order in which packages/pe-gpu-abi/src/wide.blood
  // writes them; ffi/wgpu/native/src/stream.rs reads the same.
  function wide(op, at, end, cmds, f32, buf, payBase, passes) {
    const r = makeWideReaders(op, at, end, cmds, f32, buf, payBase)
    const { u, f, text, name, format } = r
    const rest = (n) => n || undefined
    const place = (n) => (n === 0xffffffff ? undefined : n)
    const clock = () => {
      const querySet = resources.get(u())
      const beginningOfPassWriteIndex = place(u()), endOfPassWriteIndex = place(u())
      return querySet ? { timestampWrites: { querySet, beginningOfPassWriteIndex, endOfPassWriteIndex } } : {}
    }
    const size = () => ({ width: u(), height: u(), depthOrArrayLayers: u() || 1 })
    const origin = () => ({ x: u(), y: u(), z: u() })
    const image = () => ({ texture: resources.get(u()), mipLevel: u(), origin: origin() })
    const texels = () => ({ buffer: resources.get(u()), offset: u(), bytesPerRow: rest(u()), rowsPerImage: rest(u()) })
    const color = () => ({ r: f(), g: f(), b: f(), a: f() })
    switch (op) {
      case OP.WIDE_TEXTURE: {
        const id = u(), extent = size(), mipLevelCount = u() || 1, sampleCount = u() || 1, own = format(u()), usage = u()
        // The highest bit: views may also take it with or without sRGB, whichever its format is not.
        const other = own.endsWith('-srgb') ? own.slice(0, -5) : `${own}-srgb`
        resources.set(id, device.createTexture({
          size: extent, mipLevelCount, sampleCount, format: own, usage: usage & 0x7fffffff,
          viewFormats: usage >>> 31 ? [other] : [], dimension: name(W.dimension, u()), label: text(),
        }))
        return
      }
      case OP.WIDE_VIEW: {
        const id = u(), texture = resources.get(u()), code = u()
        resources.set(id, texture.createView({
          format: code === NONE ? undefined : format(code), dimension: VIEW_DIMS[u()], aspect: name(W.aspect, u()),
          baseMipLevel: u(), mipLevelCount: rest(u()), baseArrayLayer: u(), arrayLayerCount: rest(u()), usage: rest(u()),
        }))
        return
      }
      case OP.WIDE_SAMPLER: {
        const id = u()
        resources.set(id, device.createSampler({
          addressModeU: name(ADDRESS_MODES, u()), addressModeV: name(ADDRESS_MODES, u()), addressModeW: name(ADDRESS_MODES, u()),
          magFilter: name(FILTER_MODES, u()), minFilter: name(FILTER_MODES, u()), mipmapFilter: name(FILTER_MODES, u()),
          lodMinClamp: f(), lodMaxClamp: f(), compare: COMPARE_OPS[u()], maxAnisotropy: u() || 1,
        }))
        return
      }
      case OP.WIDE_LAYOUT: {
        const { id, entries } = decodeWideLayout(r)
        getOrCreateBgl(id, entries, resources, bglKeyById)
        return
      }
      case OP.WIDE_RENDER_PIPELINE: {
        const { id, desc, key } = decodeWideRenderPipeline(r, resources, shaderKeyById, plKeyById)
        makePipeline(id, desc, 'createRenderPipeline', key, true)
        return
      }
      case OP.WIDE_COMPUTE_PIPELINE: {
        const { id, desc, key } = decodeWideComputePipeline(r, resources, shaderKeyById, plKeyById)
        makePipeline(id, desc, 'createComputePipeline', key, true)
        return
      }
      case OP.WIDE_RENDER_PASS: {
        const desc = { label: text(), colorAttachments: [] }
        for (let n = u(); n > 0; n--) {
          const view = u(), resolve = u()
          const target = { loadOp: u() === 1 ? 'clear' : 'load', storeOp: u() === 1 ? 'store' : 'discard', clearValue: color() }
          if (resolve) target.resolveTarget = resources.get(resolve)
          if (view !== 0xffffffff) target.view = view ? resources.get(view) : getSwapchainView()
          desc.colorAttachments.push(target.view ? target : null)
        }
        const view = resources.get(u()), depthLoad = u(), depthStore = u(), depthClearValue = f()
        const stencilLoad = u(), stencilStore = u(), stencilClearValue = u()
        if (view) {
          const depth = { view, depthClearValue, stencilClearValue }
          if (depthLoad) Object.assign(depth, { depthLoadOp: name(W.load, depthLoad), depthStoreOp: depthStore ? 'store' : 'discard' })
          else depth.depthReadOnly = true
          if (stencilLoad) Object.assign(depth, { stencilLoadOp: name(W.load, stencilLoad), stencilStoreOp: stencilStore ? 'store' : 'discard' })
          desc.depthStencilAttachment = depth
        }
        Object.assign(desc, clock())
        attachPassTiming(desc)
        const occlusion = resources.get(u())
        if (occlusion) desc.occlusionQuerySet = occlusion
        passes.render = passes.encoder().beginRenderPass(desc)
        return
      }
      case OP.WIDE_COMPUTE_PASS: {
        const desc = { label: text(), ...clock() }
        attachPassTiming(desc)
        passes.compute = passes.encoder().beginComputePass(desc)
        return
      }
      case OP.IMAGE_TO_BUFFER: {
        const from = image(), extent = size()
        from.aspect = name(W.aspect, u())
        passes.encoder().copyTextureToBuffer(from, texels(), extent)
        return
      }
      case OP.BUFFER_TO_IMAGE: {
        const from = texels(), to = image(), extent = size()
        to.aspect = name(W.aspect, u())
        passes.encoder().copyBufferToTexture(from, to, extent)
        return
      }
      case OP.IMAGE_TO_IMAGE:
        passes.encoder().copyTextureToTexture(image(), image(), size())
        return
      case OP.MULTI_DRAW_INDIRECT: {
        const indexed = u() !== 0, buffer = resources.get(u()), from = u(), n = u()
        for (let i = 0; i < n; i++) {
          if (indexed) passes.render.drawIndexedIndirect(buffer, from + i * 20)
          else passes.render.drawIndirect(buffer, from + i * 16)
        }
        return
      }
      case OP.DISPATCH_INDIRECT:
        passes.compute.dispatchWorkgroupsIndirect(resources.get(u()), u())
        return
      case OP.BLEND_CONSTANT:
        passes.render.setBlendConstant(color())
        return
      case OP.STENCIL_REFERENCE:
        passes.render.setStencilReference(u())
        return
      case OP.OCCLUSION_QUERY: {
        const begins = u() === 1, at = u()
        if (begins) passes.render.beginOcclusionQuery(at)
        else passes.render.endOcclusionQuery()
        return
      }
      case OP.WIDE_WRITE_TEXTURE: {
        const to = image(), extent = size(), bytesPerRow = rest(u()), rowsPerImage = rest(u())
        to.aspect = name(W.aspect, u())
        const off = u()
        device.queue.writeTexture(to, new Uint8Array(buf, payBase + off, u()), { offset: 0, bytesPerRow, rowsPerImage }, extent)
        return
      }
      case OP.SUBMIT_UNSEEN:
        passes.submit()
        return
      case OP.READBACK_LATER:
        pendingReadbacks.push({ reqId: u(), buffer: resources.get(u()), offset: u(), size: u() })
        return
      default:
        throw new Error(`Unhandled WebGPU opcode ${op}`)
    }
  }

  function makePipeline(id, desc, how, key, asyncAllowed = true) {
    const isRender = how === 'createRenderPipeline'
    const pipeMap = isRender ? cache.renderPipelines : cache.computePipelines
    if (preparingSurface) {
      preparingSurface.commands.push({ id, desc, how, key })
      if (preparingSurface.compile && !pipeMap.has(key)) device[how](desc)
      return
    }
    if (key !== null && key !== undefined) {
      const hit = pipeMap.get(key)
      if (hit !== undefined) {
        if (isRender) cache.stats.renderHits++
        else cache.stats.computeHits++
        resources.set(id, hit)
        return
      }
    }
    if (isRender) cache.stats.renderMisses++
    else cache.stats.computeMisses++
    if (asyncAllowed && options.useAsyncPipelines && typeof device[`${how}Async`] === 'function') {
      const existing = key !== null && key !== undefined ? cache.inFlight.get(key) : null
      const measurement = existing ? null : beginCustom(desc)
      const p = (existing ?? device[`${how}Async`](desc)).then((made) => {
        finishCustom(measurement)
        if (made !== undefined && made !== null) {
          if (key !== null && key !== undefined) {
            pipeMap.set(key, made)
            if (cache.inFlight.get(key) === p) cache.inFlight.delete(key)
          }
          markCached(made)
          resources.set(id, made)
        }
        pendingPipelines.delete(id)
        return made
      })
      if (key !== null && key !== undefined && !existing) cache.inFlight.set(key, p)
      pendingPipelines.set(id, p)
      return
    }
    const measurement = beginCustom(desc)
    const made = device[how](desc)
    finishCustom(measurement)
    if (key !== null && key !== undefined) {
      pipeMap.set(key, made)
      cache.inFlight.delete(key)
    }
    markCached(made)
    resources.set(id, made)
  }

  function prewarmPipeline(desc, how, key, started) {
    if (key === null || key === undefined) return
    const isRender = how === 'createRenderPipeline'
    const pipeMap = isRender ? cache.renderPipelines : cache.computePipelines
    if (pipeMap.has(key)) return
    const existing = cache.inFlight.get(key)
    if (existing) {
      started.push(existing)
      return
    }
    const asyncFn = device[`${how}Async`]
    if (typeof asyncFn !== 'function') return
    const measurement = beginCustom(desc)
    let raw
    try {
      raw = asyncFn.call(device, desc)
    } catch {
      return
    }
    if (!raw || typeof raw.then !== 'function') return
    cache.stats.prewarmStarted++
    const p = raw.then((made) => {
      finishCustom(measurement)
      if (made !== undefined && made !== null) {
        pipeMap.set(key, made)
        markCached(made)
        cache.stats.prewarmReady++
      }
      return made
    }, () => null).finally(() => {
      if (cache.inFlight.get(key) === p) cache.inFlight.delete(key)
    })
    cache.inFlight.set(key, p)
    started.push(p)
  }

  function decodeClassicBglEntries(cmds, ip, count) {
    const entries = []
    for (let j = 0; j < count; j++) {
      const b = ip + 3 + j * 4
      const binding = cmds[b], visibility = cmds[b + 1], kind = cmds[b + 2]
      const entry = { binding, visibility }
      if (kind === 1) entry.buffer = { type: 'uniform' }
      else if (kind === 3) entry.texture = { sampleType: 'float' }
      else if (kind === 4) entry.sampler = { type: 'filtering' }
      else entry.buffer = { type: 'read-only-storage' }
      entries.push(entry)
    }
    return entries
  }

  function decodeClassicRenderPipeline(cmds, ip, buf, payBase, resMap, sKeyMap, pKeyMap) {
    const id = cmds[ip + 1], layoutId = cmds[ip + 2], shaderId = cmds[ip + 3]
    const vs = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
    const fs = readStr(buf, payBase, cmds[ip + 6], cmds[ip + 7])
    const colorFormat = fmtName(cmds[ip + 8])
    const depthCode = cmds[ip + 9]
    const stride = cmds[ip + 10]
    const cullMode = CULL_MODES[cmds[ip + 11]] ?? 'none'
    const dflags = cmds[ip + 12]
    const sampleCount = cmds[ip + 13]
    const asyncFlag = cmds[ip + 14]
    const modObj = resMap.get(shaderId)
    const desc = {
      layout: layoutId === 0 ? 'auto' : resMap.get(layoutId),
      vertex: {
        module: modObj,
        entryPoint: vs,
        buffers: stride > 0 ? [{ arrayStride: stride, attributes: [] }] : [],
      },
      fragment: { module: modObj, entryPoint: fs, targets: [{ format: colorFormat }] },
      primitive: { topology: 'triangle-list', cullMode },
      multisample: { count: sampleCount || 1 },
    }
    if (depthCode !== 0xff) {
      desc.depthStencil = {
        format: fmtName(depthCode),
        depthWriteEnabled: (dflags & 1) !== 0,
        depthCompare: COMPARE_OPS[(dflags >>> 1) & 0x7] ?? 'greater-equal',
      }
    }
    const layoutKey = layoutId === 0 ? 'auto' : pKeyMap.get(layoutId)
    const sKey = sKeyMap.get(shaderId)
    const key = canonicalRenderPipelineKey(layoutKey, sKey, sKey, desc)
    return { id, desc, key, asyncFlag }
  }

  function decodeClassicComputePipeline(cmds, ip, buf, payBase, resMap, sKeyMap, pKeyMap) {
    const id = cmds[ip + 1], layoutId = cmds[ip + 2], shaderId = cmds[ip + 3]
    const entryPoint = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
    const asyncFlag = cmds[ip + 6] & 1
    const desc = {
      layout: layoutId === 0 ? 'auto' : resMap.get(layoutId),
      compute: { module: resMap.get(shaderId), entryPoint },
    }
    const layoutKey = layoutId === 0 ? 'auto' : pKeyMap.get(layoutId)
    const csKey = sKeyMap.get(shaderId)
    const key = canonicalComputePipelineKey(layoutKey, csKey, desc)
    return { id, desc, key, asyncFlag }
  }

  function replayStream(header, cmds, f32, payloadU8, buf, payBase) {
    batchStart = null
    let encoderObj = null
    let computePass = null
    let renderPass = null
    let ip = 0
    let decoded = 0
    const cmdWords = header.cmdWords

    while (ip < cmdWords) {
      const word0 = cmds[ip]
      const op = word0 & 0xffff
      const words = word0 >>> 16
      if (op === 0 || (op > OPCODE_COUNT && !WIDE_OPS.has(op)) || words === 0 || ip + words > cmdWords) {
        throw new Error(`Malformed GPU command packet at word ${ip} (op=${op}, words=${words})`)
      }
      seenOpcodes.add(op)
      decoded++

      switch (op) {
        case OP.CREATE_BUFFER: {
          const id = cmds[ip + 1], size = cmds[ip + 2], usage = cmds[ip + 3]
          const label = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
          resources.set(id, device.createBuffer({ label, size, usage }))
          break
        }
        case OP.CREATE_TEXTURE: {
          const id = cmds[ip + 1], width = cmds[ip + 2], height = cmds[ip + 3]
          const depthOrArrayLayers = cmds[ip + 4], mipLevelCount = cmds[ip + 5]
          const sampleCount = cmds[ip + 6], format = fmtName(cmds[ip + 7]), usage = cmds[ip + 8]
          resources.set(id, device.createTexture({
            size: { width, height, depthOrArrayLayers },
            mipLevelCount,
            sampleCount,
            format,
            usage,
          }))
          break
        }
        case OP.CREATE_TEXTURE_VIEW: {
          const id = cmds[ip + 1], texId = cmds[ip + 2], format = fmtName(cmds[ip + 3])
          const baseMipLevel = cmds[ip + 4], mipLevelCount = cmds[ip + 5]
          const dimension = VIEW_DIMS[cmds[ip + 6]] ?? '2d'
          resources.set(id, resources.get(texId).createView({ format, baseMipLevel, mipLevelCount, dimension }))
          break
        }
        case OP.CREATE_SAMPLER: {
          const id = cmds[ip + 1]
          const addr = ADDRESS_MODES[cmds[ip + 2]] ?? 'clamp-to-edge'
          const magFilter = FILTER_MODES[cmds[ip + 3]] ?? 'linear'
          const minFilter = FILTER_MODES[cmds[ip + 4]] ?? 'linear'
          const cmp = cmds[ip + 5]
          const desc = { addressModeU: addr, addressModeV: addr, addressModeW: addr, magFilter, minFilter }
          if (cmp !== 0xff && COMPARE_OPS[cmp]) desc.compare = COMPARE_OPS[cmp]
          resources.set(id, device.createSampler(desc))
          break
        }
        case OP.CREATE_SHADER_MODULE: {
          const id = cmds[ip + 1]
          const code = readStr(buf, payBase, cmds[ip + 2], cmds[ip + 3])
          const label = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
          getOrCreateShader(id, code, label, resources, shaderKeyById)
          break
        }
        case OP.CREATE_BIND_GROUP_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const entries = decodeClassicBglEntries(cmds, ip, count)
          getOrCreateBgl(id, entries, resources, bglKeyById)
          break
        }
        case OP.CREATE_PIPELINE_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const bglIds = new Array(count)
          for (let j = 0; j < count; j++) bglIds[j] = cmds[ip + 3 + j]
          getOrCreatePl(id, bglIds, resources, bglKeyById, plKeyById)
          break
        }
        case OP.CREATE_BIND_GROUP: {
          const id = cmds[ip + 1], ownerId = cmds[ip + 2], ownerKind = cmds[ip + 3]
          const groupIndex = cmds[ip + 4], count = cmds[ip + 5]
          const layout = ownerKind === 0
            ? resources.get(ownerId)
            : resources.get(ownerId).getBindGroupLayout(groupIndex)
          const entries = []
          for (let j = 0; j < count; j++) {
            const b = ip + 6 + j * 5
            const binding = cmds[b], resKind = cmds[b + 1], resId = cmds[b + 2]
            const offset = cmds[b + 3], size = cmds[b + 4]
            const obj = resources.get(resId)
            if (resKind === 1) {
              const resource = size > 0 ? { buffer: obj, offset, size } : { buffer: obj, offset }
              entries.push({ binding, resource })
            } else {
              entries.push({ binding, resource: obj })
            }
          }
          resources.set(id, device.createBindGroup({ layout, entries }))
          break
        }
        case OP.CREATE_RENDER_PIPELINE: {
          const { id, desc, key, asyncFlag } = decodeClassicRenderPipeline(cmds, ip, buf, payBase, resources, shaderKeyById, plKeyById)
          makePipeline(id, desc, 'createRenderPipeline', key, Boolean(asyncFlag))
          break
        }
        case OP.CREATE_COMPUTE_PIPELINE: {
          const { id, desc, key, asyncFlag } = decodeClassicComputePipeline(cmds, ip, buf, payBase, resources, shaderKeyById, plKeyById)
          makePipeline(id, desc, 'createComputePipeline', key, Boolean(asyncFlag))
          break
        }
        case OP.CREATE_QUERY_SET: {
          const id = cmds[ip + 1], type = QUERY_TYPES[cmds[ip + 2]] ?? 'timestamp', count = cmds[ip + 3]
          resources.set(id, device.createQuerySet({ type, count }))
          break
        }
        case OP.DESTROY_RESOURCE: {
          const id = cmds[ip + 2]
          const obj = resources.get(id)
          if (obj && !cache.cachedObjects.has(obj) && typeof obj.destroy === 'function') obj.destroy()
          resources.delete(id)
          shaderKeyById.delete(id)
          bglKeyById.delete(id)
          plKeyById.delete(id)
          break
        }
        case OP.CONFIGURE_SURFACE: {
          const width = cmds[ip + 1], height = cmds[ip + 2], format = fmtName(cmds[ip + 3])
          const alphaMode = cmds[ip + 4] === 1 ? 'premultiplied' : 'opaque'
          if (options.context && typeof options.context.configure === 'function') {
            options.context.configure({ device, format, alphaMode, width, height })
          }
          break
        }
        case OP.WRITE_BUFFER: {
          const bufId = cmds[ip + 1], dstOff = cmds[ip + 2], payOff = cmds[ip + 3], byteLen = cmds[ip + 4]
          device.queue.writeBuffer(resources.get(bufId), dstOff, payloadU8, payOff, byteLen)
          break
        }
        case OP.WRITE_TEXTURE: {
          const texId = cmds[ip + 1], mipLevel = cmds[ip + 2], x = cmds[ip + 3], y = cmds[ip + 4]
          const width = cmds[ip + 5], height = cmds[ip + 6], bytesPerRow = cmds[ip + 7]
          const payOff = cmds[ip + 8], byteLen = cmds[ip + 9]
          const slice = new Uint8Array(buf, payBase + payOff, byteLen)
          device.queue.writeTexture(
            { texture: resources.get(texId), mipLevel, origin: { x, y, z: 0 } },
            slice,
            { offset: 0, bytesPerRow, rowsPerImage: height },
            { width, height, depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.SUBMIT: {
          if (encoderObj) {
            device.queue.submit([encoderObj.finish()])
            encoderObj = null
          }
          break
        }
        case OP.BEGIN_RENDER_PASS: {
          encoderObj ??= device.createCommandEncoder()
          const cId = cmds[ip + 1], cLoad = cmds[ip + 2]
          const dId = cmds[ip + 7], dLoad = cmds[ip + 8]
          const label = readStr(buf, payBase, cmds[ip + 10], cmds[ip + 11])
          const desc = {
            label,
            colorAttachments: [{
              view: cId === 0 ? getSwapchainView() : resources.get(cId),
              loadOp: cLoad ? 'clear' : 'load',
              storeOp: 'store',
              clearValue: { r: f32[ip + 3], g: f32[ip + 4], b: f32[ip + 5], a: f32[ip + 6] },
            }],
          }
          if (dId !== 0) {
            desc.depthStencilAttachment = {
              view: resources.get(dId),
              depthLoadOp: dLoad ? 'clear' : 'load',
              depthStoreOp: 'store',
              depthClearValue: f32[ip + 9],
            }
          }
          attachPassTiming(desc)
          renderPass = encoderObj.beginRenderPass(desc)
          break
        }
        case OP.BEGIN_COMPUTE_PASS: {
          encoderObj ??= device.createCommandEncoder()
          const label = readStr(buf, payBase, cmds[ip + 1], cmds[ip + 2])
          const cdesc = { label }
          attachPassTiming(cdesc)
          computePass = encoderObj.beginComputePass(cdesc)
          break
        }
        case OP.END_PASS: {
          const passKind = cmds[ip + 1]
          if (passKind === 1) {
            computePass.end()
            computePass = null
          } else {
            renderPass.end()
            renderPass = null
          }
          break
        }
        case OP.COPY_BUFFER_TO_BUFFER: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyBufferToBuffer(
            resources.get(cmds[ip + 1]), cmds[ip + 2],
            resources.get(cmds[ip + 3]), cmds[ip + 4],
            cmds[ip + 5],
          )
          break
        }
        case OP.COPY_TEXTURE_TO_BUFFER: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToBuffer(
            { texture: resources.get(cmds[ip + 1]), mipLevel: cmds[ip + 2] },
            { buffer: resources.get(cmds[ip + 3]), offset: cmds[ip + 4], bytesPerRow: cmds[ip + 5], rowsPerImage: cmds[ip + 6] },
            { width: cmds[ip + 7], height: cmds[ip + 8], depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.COPY_TEXTURE_TO_TEXTURE: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToTexture(
            { texture: resources.get(cmds[ip + 1]), mipLevel: cmds[ip + 2], origin: { x: cmds[ip + 5], y: cmds[ip + 6], z: 0 } },
            { texture: resources.get(cmds[ip + 3]), mipLevel: cmds[ip + 4], origin: { x: 0, y: 0, z: 0 } },
            { width: cmds[ip + 7], height: cmds[ip + 8], depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.CLEAR_BUFFER: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.clearBuffer(resources.get(cmds[ip + 1]), cmds[ip + 2], cmds[ip + 3] || undefined)
          break
        }
        case OP.RESOLVE_QUERY_SET: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.resolveQuerySet(
            resources.get(cmds[ip + 1]), cmds[ip + 2], cmds[ip + 3],
            resources.get(cmds[ip + 4]), cmds[ip + 5],
          )
          break
        }
        case OP.SET_PIPELINE: {
          const passKind = cmds[ip + 1], pipe = resources.get(cmds[ip + 2])
          if (passKind === 1) computePass.setPipeline(pipe)
          else renderPass.setPipeline(pipe)
          break
        }
        case OP.SET_BIND_GROUP: {
          const passKind = cmds[ip + 1], groupIdx = cmds[ip + 2], bg = resources.get(cmds[ip + 3])
          const dynCount = cmds[ip + 4]
          const pass = passKind === 1 ? computePass : renderPass
          if (dynCount > 0) {
            const dyn = cmds.subarray(ip + 5, ip + 5 + dynCount)
            pass.setBindGroup(groupIdx, bg, dyn)
          } else {
            pass.setBindGroup(groupIdx, bg)
          }
          break
        }
        case OP.SET_VERTEX_BUFFER: {
          renderPass.setVertexBuffer(cmds[ip + 1], resources.get(cmds[ip + 2]), cmds[ip + 3], cmds[ip + 4] || undefined)
          break
        }
        case OP.SET_INDEX_BUFFER: {
          renderPass.setIndexBuffer(resources.get(cmds[ip + 1]), cmds[ip + 2] ? 'uint32' : 'uint16', cmds[ip + 3], cmds[ip + 4] || undefined)
          break
        }
        case OP.SET_VIEWPORT: {
          renderPass.setViewport(f32[ip + 1], f32[ip + 2], f32[ip + 3], f32[ip + 4], f32[ip + 5], f32[ip + 6])
          break
        }
        case OP.SET_SCISSOR_RECT: {
          renderPass.setScissorRect(cmds[ip + 1], cmds[ip + 2], cmds[ip + 3], cmds[ip + 4])
          break
        }
        case OP.DRAW: {
          renderPass.draw(cmds[ip + 1], cmds[ip + 2], cmds[ip + 3], cmds[ip + 4])
          break
        }
        case OP.DRAW_INDEXED: {
          renderPass.drawIndexed(cmds[ip + 1], cmds[ip + 2], cmds[ip + 3], cmds[ip + 4] | 0, cmds[ip + 5])
          break
        }
        case OP.DRAW_INDIRECT: {
          const indexed = cmds[ip + 1], bufObj = resources.get(cmds[ip + 2]), off = cmds[ip + 3]
          if (indexed) renderPass.drawIndexedIndirect(bufObj, off)
          else renderPass.drawIndirect(bufObj, off)
          break
        }
        case OP.DISPATCH_WORKGROUPS: {
          computePass.dispatchWorkgroups(cmds[ip + 1], cmds[ip + 2], cmds[ip + 3])
          break
        }
        case OP.ERROR_SCOPE: {
          const mode = cmds[ip + 1], arg = cmds[ip + 2]
          if (mode === 0) {
            if (typeof device.pushErrorScope === 'function') {
              device.pushErrorScope(ERROR_FILTERS[arg] ?? 'validation')
            }
          } else if (typeof device.popErrorScope === 'function') {
            pendingErrorScopes.push({ scopeId: arg, promise: device.popErrorScope() })
          }
          break
        }
        case OP.MAP_ASYNC: {
          const reqId = cmds[ip + 1], bufObj = resources.get(cmds[ip + 2])
          const offset = cmds[ip + 3], size = cmds[ip + 4]
          pendingReadbacks.push({ reqId, buffer: bufObj, offset, size })
          break
        }
        default: {
          const passes = {
            encoder: () => (encoderObj ??= device.createCommandEncoder()), render: renderPass, compute: computePass,
            submit: () => { if (encoderObj) device.queue.submit([encoderObj.finish()]); encoderObj = null },
          }
          wide(op, ip + 1, ip + words, cmds, f32, buf, payBase, passes)
          renderPass = passes.render
          computePass = passes.compute
        }
      }
      ip += words
    }

    if (decoded !== header.cmdCount) {
      throw new Error(`Decoded command count ${decoded} != FrameHeader.cmdCount ${header.cmdCount}`)
    }
    return { decoded, readbacks: pendingReadbacks.length, errorScopes: pendingErrorScopes.length }
  }

  function replaySessionHeader(handle) {
    if (closed) throw new Error('GPU driver is closed')
    const header = decodeHeader(e.memory.buffer, headerSlot.ptr)
    if (header.abiVersion !== ABI_VERSION) {
      throw new Error(`ABI version mismatch: expected ${ABI_VERSION}, got ${header.abiVersion}`)
    }

    if (header.cmdWords > 0) {
      growScratch(e, cmdScratch, header.cmdWords * 4)
      const got = guardWasmCall(() => e.pe_gpu_read_cmds(handle, cmdScratch.ptr, cmdScratch.cap >>> 2) >>> 0)
      if (got !== header.cmdWords) throw new Error(`Command word read mismatch: ${got} != ${header.cmdWords}`)
    }
    if (header.payloadBytes > 0) {
      growScratch(e, payScratch, header.payloadBytes)
      const got = guardWasmCall(() => e.pe_gpu_read_payload(handle, payScratch.ptr, payScratch.cap) >>> 0)
      if (got !== header.payloadBytes) throw new Error(`Payload byte read mismatch: ${got} != ${header.payloadBytes}`)
    }

    // Re-acquire buffer after any potential memory.grow above.
    const buf = e.memory.buffer
    const cmds = header.cmdWords > 0 ? new Uint32Array(buf, cmdScratch.ptr, header.cmdWords) : new Uint32Array(0)
    const f32 = header.cmdWords > 0 ? new Float32Array(buf, cmdScratch.ptr, header.cmdWords) : new Float32Array(0)
    const payloadU8 = header.payloadBytes > 0 ? new Uint8Array(buf, payScratch.ptr, header.payloadBytes) : new Uint8Array(0)

    const replay = replayStream(header, cmds, f32, payloadU8, buf, payScratch.ptr)
    return { ok: true, header, replay, seenOpcodes: seenOpcodes.size }
  }

  function executeSessionFrame(handle, callFn, frameOpts = null) {
    if (closed) throw new Error('GPU driver is closed')
    frameTex = null
    frameView = null
    if (frameOpts?.timingFrame && hasTimestamps) {
      const slots = ensureTsSlots()
      if (slots) {
        const free = slots.find((s) => !s.busy)
        if (free) {
          free.busy = true
          activeTiming = { frame: frameOpts.timingFrame, generation: timingGeneration, slot: free, used: 0, records: [],
            custom: frameOpts.custom, spans: frameOpts.spans }
        }
      }
    }
    try {
      const ok = guardWasmCall(() => callFn(handle, headerSlot.ptr, HEADER_WORDS) >>> 0)
      if (!ok) {
        const msg = typeof e.pe_gpu_last_error === 'function'
          ? readSessionError(e, 'pe_gpu_last_error', handle, 'Wasm GPU frame call returned failure')
          : 'Wasm GPU frame call returned failure'
        throw new Error(msg)
      }
      const res = replaySessionHeader(handle)
      if (frameOpts?.timingFrame) {
        // Keep the last completed timestamps as of this draw, including when
        // a frozen inspection is first read several live frames later.
        const opts = frameOpts.shadowCamera
        const view = opts?.liveView?.active && opts.liveView
        const freeze = opts?.freezeShadowAttribution || view?.freezeShadows
        const collect = opts?.shadowAttribution || view?.shadowHighlight || view?.overlays?.includes('shadowCasters')
        if (!freeze && !collect) shadowPasses = null
        else if (!freeze || !shadowPasses) shadowPasses = SUN_CASCADE_PASSES.map(name => latestPasses.get(name))
      }
      if (typeof frameOpts?.onAfterFrame === 'function') {
        frameOpts.onAfterFrame(frameTex)
      }
      if (activeTiming) {
        const timing = activeTiming
        activeTiming = null
        if (timing.used > 0) {
          const byteLen = timing.used * 8
          const tsEnc = device.createCommandEncoder()
          tsEnc.resolveQuerySet(timing.slot.querySet, 0, timing.used, timing.slot.resolveBuf, 0)
          tsEnc.copyBufferToBuffer(timing.slot.resolveBuf, 0, timing.slot.readBuf, 0, byteLen)
          device.queue.submit([tsEnc.finish()])
          timing.slot.readBuf.mapAsync(TS_READ_MODE, 0, byteLen).then(() => {
            if (closed || timing.generation !== timingGeneration) {
              try { timing.slot.readBuf.unmap() } catch {}
              timing.slot.busy = false
              return
            }
            const raw = new BigUint64Array(timing.slot.readBuf.getMappedRange(0, byteLen))
            let minStart = null
            let maxEnd = null
            const passMs = new Float32Array(10).fill(NaN)
            passMs[1] = passMs[2] = 0
            const intervals = timing.spans ? new Array(17) : null
            let presentMs = 0
            for (const rec of timing.records) {
              const t0 = raw[rec.begin]
              const t1 = raw[rec.end]
              if (t1 >= t0 && t0 > 0n) {
                if (minStart === null || t0 < minStart) minStart = t0
                if (maxEnd === null || t1 > maxEnd) maxEnd = t1
                const dtMs = Number(t1 - t0) * 1e-6
                if (Number.isFinite(dtMs) && dtMs >= 0) {
                  // Secondary cameras are encoded first. Count the primary pass once, as
                  // in the fixed query slots used by the desktop renderer.
                  if (rec.passIdx >= 0 && rec.passIdx < 10) passMs[rec.passIdx] = dtMs
                  if (rec.passIdx === 9) presentMs = dtMs
                  if (intervals && rec.passIdx >= 0) intervals[rec.passIdx] = { start: t0, duration: dtMs }
                  if (rec.label && (latestPasses.get(rec.label)?.frame ?? 0) <= timing.frame) {
                    latestPasses.set(rec.label, { frame: timing.frame, ms: dtMs })
                  }
                }
              }
            }
            timing.slot.readBuf.unmap()
            timing.slot.busy = false
            if (minStart !== null && maxEnd !== null && maxEnd >= minStart) {
              const start = timing.frame === lastTimedFrame + 1 && lastTimedEnd > minStart ? lastTimedEnd : minStart
              const totalMs = Math.max(0, Number(maxEnd - start) * 1e-6)
              if (timing.frame > lastTimedFrame) {
                lastTimedFrame = timing.frame
                lastTimedEnd = maxEnd
              }
              const row = new Float32Array(12)
              row[0] = timing.frame
              row[1] = totalMs
              for (let k = 0; k < 10; k++) row[2 + k] = passMs[k]
              if (intervals) {
                const spans = new Float64Array(GPU_SPAN_WIDTH).fill(NaN)
                spans[0] = timing.frame
                spans[1] = Number(minStart) * 1e-6
                intervals.forEach(({ start, duration }, i) => {
                  spans[2 * i + 2] = Number(start - minStart) * 1e-6
                  spans[2 * i + 3] = duration
                })
                if (timing.spans.length >= 512) timing.spans.splice(0,32)
                timing.spans.push(spans)
              }
              if (gpuTimingRows.length >= 512) gpuTimingRows.splice(0,32)
              gpuTimingRows.push(row)
              if (presentMs > 0) {
                latestPresent = { frame: timing.frame, presentMs, source: 'timestamp-query' }
              }
            }
          }, () => {
            timing.slot.busy = false
          })
        } else {
          timing.slot.busy = false
        }
      }
      return res
    } finally {
      if (activeTiming) {
        activeTiming.slot.busy = false
        activeTiming = null
      }
      frameTex = null
      frameView = null
    }
  }

  async function flushAsyncPipelines() {
    if (pendingPipelines.size === 0) return []
    return Promise.all([...pendingPipelines.values()])
  }

  async function flushReadbacks() {
    const out = []
    while (pendingReadbacks.length > 0) {
      const req = pendingReadbacks.shift()
      if (req.buffer && typeof req.buffer.mapAsync === 'function') {
        const readMode = globalThis.GPUMapMode?.READ ?? 1
        await req.buffer.mapAsync(readMode, req.offset, req.size)
        const mapped = new Uint8Array(req.buffer.getMappedRange(req.offset, req.size)).slice()
        req.buffer.unmap()
        out.push({ reqId: req.reqId, bytes: mapped })
      }
    }
    return out
  }

  async function flushErrorScopes() {
    const out = []
    while (pendingErrorScopes.length > 0) {
      const item = pendingErrorScopes.shift()
      const err = await item.promise
      out.push({ scopeId: item.scopeId, error: err })
    }
    return out
  }

  function scanAndPrewarmSessionHeader(handle, customHeaderPtr = headerSlot.ptr) {
    batchStart = null
    if (closed) return []
    const header = decodeHeader(e.memory.buffer, customHeaderPtr)
    if (header.abiVersion !== ABI_VERSION) return []
    if (header.cmdWords > 0) {
      growScratch(e, cmdScratch, header.cmdWords * 4)
      const got = guardWasmCall(() => e.pe_gpu_read_cmds(handle, cmdScratch.ptr, cmdScratch.cap >>> 2) >>> 0)
      if (got !== header.cmdWords) return []
    }
    if (header.payloadBytes > 0) {
      growScratch(e, payScratch, header.payloadBytes)
      const got = guardWasmCall(() => e.pe_gpu_read_payload(handle, payScratch.ptr, payScratch.cap) >>> 0)
      if (got !== header.payloadBytes) return []
    }
    const buf = e.memory.buffer
    const cmds = header.cmdWords > 0 ? new Uint32Array(buf, cmdScratch.ptr, header.cmdWords) : new Uint32Array(0)
    const f32 = header.cmdWords > 0 ? new Float32Array(buf, cmdScratch.ptr, header.cmdWords) : new Float32Array(0)
    const payBase = payScratch.ptr
    const cmdWords = header.cmdWords
    const scanRes = new Map()
    const scanShaderKey = new Map()
    const scanBglKey = new Map()
    const scanPlKey = new Map()
    const started = []

    let ip = 0
    while (ip < cmdWords) {
      const word0 = cmds[ip]
      const op = word0 & 0xffff
      const words = word0 >>> 16
      if (op === 0 || words === 0 || ip + words > cmdWords) break
      switch (op) {
        case OP.CREATE_SHADER_MODULE: {
          const id = cmds[ip + 1]
          const code = readStr(buf, payBase, cmds[ip + 2], cmds[ip + 3])
          const label = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
          getOrCreateShader(id, code, label, scanRes, scanShaderKey)
          break
        }
        case OP.CREATE_BIND_GROUP_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const entries = decodeClassicBglEntries(cmds, ip, count)
          getOrCreateBgl(id, entries, scanRes, scanBglKey)
          break
        }
        case OP.WIDE_LAYOUT: {
          const r = makeWideReaders(op, ip + 1, ip + words, cmds, f32, buf, payBase)
          const { id, entries } = decodeWideLayout(r)
          getOrCreateBgl(id, entries, scanRes, scanBglKey)
          break
        }
        case OP.CREATE_PIPELINE_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const bglIds = new Array(count)
          for (let j = 0; j < count; j++) bglIds[j] = cmds[ip + 3 + j]
          getOrCreatePl(id, bglIds, scanRes, scanBglKey, scanPlKey)
          break
        }
        case OP.CREATE_RENDER_PIPELINE: {
          const { desc, key } = decodeClassicRenderPipeline(cmds, ip, buf, payBase, scanRes, scanShaderKey, scanPlKey)
          prewarmPipeline(desc, 'createRenderPipeline', key, started)
          break
        }
        case OP.WIDE_RENDER_PIPELINE: {
          const r = makeWideReaders(op, ip + 1, ip + words, cmds, f32, buf, payBase)
          const { desc, key } = decodeWideRenderPipeline(r, scanRes, scanShaderKey, scanPlKey)
          prewarmPipeline(desc, 'createRenderPipeline', key, started)
          break
        }
        case OP.CREATE_COMPUTE_PIPELINE: {
          const { desc, key } = decodeClassicComputePipeline(cmds, ip, buf, payBase, scanRes, scanShaderKey, scanPlKey)
          prewarmPipeline(desc, 'createComputePipeline', key, started)
          break
        }
        case OP.WIDE_COMPUTE_PIPELINE: {
          const r = makeWideReaders(op, ip + 1, ip + words, cmds, f32, buf, payBase)
          const { desc, key } = decodeWideComputePipeline(r, scanRes, scanShaderKey, scanPlKey)
          prewarmPipeline(desc, 'createComputePipeline', key, started)
          break
        }
        case OP.DESTROY_RESOURCE: {
          const id = cmds[ip + 2]
          scanRes.delete(id)
          scanShaderKey.delete(id)
          scanBglKey.delete(id)
          scanPlKey.delete(id)
          break
        }
      }
      ip += words
    }
    return started
  }

  function close() {
    if (closed) return
    closed = true
    if (tsSlots) {
      for (const s of tsSlots) {
        try { s.querySet.destroy() } catch {}
        try { s.resolveBuf.destroy() } catch {}
        try { s.readBuf.destroy() } catch {}
      }
      tsSlots = null
    }
    freeBytes(e, headerSlot.ptr, headerSlot.cap)
    freeBytes(e, cmdScratch.ptr, cmdScratch.cap)
    freeBytes(e, payScratch.ptr, payScratch.cap)
    resources.clear()
    shaderKeyById.clear()
    bglKeyById.clear()
    plKeyById.clear()
  }

  function takeReadbackById(reqId) {
    let found = null
    const keep = []
    while (pendingReadbacks.length > 0) {
      const req = pendingReadbacks.shift()
      if (req.reqId === reqId) found = req
      else keep.push(req)
    }
    for (const req of keep) pendingReadbacks.push(req)
    return found
  }

  async function mapReadback(req) {
    if (!req || !req.buffer || typeof req.buffer.mapAsync !== 'function') return null
    const readMode = globalThis.GPUMapMode?.READ ?? 1
    await req.buffer.mapAsync(readMode, req.offset, req.size)
    const mapped = new Uint8Array(req.buffer.getMappedRange(req.offset, req.size)).slice()
    req.buffer.unmap()
    return mapped
  }

  async function flushReadbackById(reqId) {
    return mapReadback(takeReadbackById(reqId))
  }

  function pendingReadbackCount() {
    return pendingReadbacks.length
  }

  function discardPendingReadbacksFrom(startIndex, minId, maxId) {
    if (pendingReadbacks.length <= startIndex) return
    const head = pendingReadbacks.slice(0, startIndex)
    const tail = pendingReadbacks.slice(startIndex).filter((r) => r.reqId < minId || r.reqId > maxId)
    pendingReadbacks.length = 0
    for (const r of head) pendingReadbacks.push(r)
    for (const r of tail) pendingReadbacks.push(r)
  }

  function discardPendingReadbacks(exceptId = -1) {
    if (pendingReadbacks.length === 0) return
    if (exceptId < 0) { pendingReadbacks.length = 0; return }
    const keep = pendingReadbacks.filter((r) => r.reqId === exceptId)
    pendingReadbacks.length = 0
    for (const r of keep) pendingReadbacks.push(r)
  }

  function discardPendingReadbacksInRange(minId, maxId) {
    if (pendingReadbacks.length === 0) return
    const keep = pendingReadbacks.filter((r) => r.reqId < minId || r.reqId > maxId)
    pendingReadbacks.length = 0
    for (const r of keep) pendingReadbacks.push(r)
  }

  const inFlightPainterReadbacks = new Set()

  function pumpPainterReadbacks(onResult) {
    if (closed || pendingReadbacks.length === 0) return
    const keep = []
    while (pendingReadbacks.length > 0) {
      const req = pendingReadbacks.shift()
      if (req.reqId >= 4096 || req.reqId === 28 || req.reqId === 0x55494c59 || req.reqId === HDR_REGION_READBACK_ID) {
        keep.push(req)
        continue
      }
      if (!req.buffer || typeof req.buffer.mapAsync !== 'function') {
        onResult(req.reqId, new Uint8Array(0))
        continue
      }
      const readMode = globalThis.GPUMapMode?.READ ?? 1
      const p = req.buffer.mapAsync(readMode, req.offset, req.size).then(() => {
        if (closed) { try { req.buffer.unmap() } catch {}; return }
        const mapped = new Uint8Array(req.buffer.getMappedRange(req.offset, req.size)).slice()
        req.buffer.unmap()
        onResult(req.reqId, mapped)
      }, () => {
        if (!closed) onResult(req.reqId, new Uint8Array(0))
      }).finally(() => {
        inFlightPainterReadbacks.delete(p)
      })
      inFlightPainterReadbacks.add(p)
    }
    for (const r of keep) pendingReadbacks.push(r)
  }

  async function waitPainterReadbacks() {
    if (inFlightPainterReadbacks.size > 0) {
      await Promise.all([...inFlightPainterReadbacks])
    }
  }

  function drainGpuTimings() {
    if (!gpuTimingRows.length) return new Float32Array(0)
    const out = new Float32Array(gpuTimingRows.length * 12)
    for (let i = 0; i < gpuTimingRows.length; i++) out.set(gpuTimingRows[i], i * 12)
    gpuTimingRows.length = 0
    return out
  }

  return {
    headerPtr: () => headerSlot.ptr,
    replaySessionHeader,
    scanAndPrewarmSessionHeader,
    collectSurface(handle, prepare, compile) {
      const commands = []
      preparingSurface = { commands, compile }
      try { executeSessionFrame(handle, prepare) }
      finally { preparingSurface = null }
      return commands
    },
    admitSurface(commands) {
      for (const { id, desc, how, key } of commands) makePipeline(id, desc, how, key, false)
    },
    executeSessionFrame,
    hasTimestamps: () => hasTimestamps,
    drainGpuTimings,
    latestPresentTiming: () => latestPresent,
    applyGpuTimings: report => applyGpuTimings(report, latestPasses, gpuTimingRows.at(-1), shadowPasses),
    resetGpuTimings: () => {
      timingGeneration++
      latestPasses.clear()
      shadowPasses = null
      gpuTimingRows.length = 0
      latestPresent = null
      lastTimedFrame = 0
      lastTimedEnd = 0n
    },
    cacheStats: () => ({ ...cache.stats, inFlight: cache.inFlight.size }),
    materialTimes,
    flushAsyncPipelines,
    flushReadbacks,
    flushReadbackById,
    takeReadbackById,
    mapReadback,
    pendingReadbackCount,
    discardPendingReadbacks,
    discardPendingReadbacksInRange,
    discardPendingReadbacksFrom,
    pumpPainterReadbacks,
    waitPainterReadbacks,
    getResource: (id) => resources.get(id),
    flushErrorScopes,
    pipelineProgress: () => ({ waiting: pendingPipelines.size }),
    getSeenOpcodes: () => [...seenOpcodes].sort((a, b) => a - b),
    resourceCount: () => resources.size,
    close,
  }
}

// ---------------------------------------------------------------------------
// `./player.js` Host Wrapper Classes (matching `web/runtime.mjs` & `web/*.mjs`)
// ---------------------------------------------------------------------------

function safeJsonParse(text, fallback = null) {
  if (text == null) return fallback
  if (typeof text === 'object') return text
  try { return JSON.parse(String(text)) } catch { return fallback }
}

// Mirror art.ScenePage.room(false). Older manifests lack visualBlocks, so
// include the header in each 1024-vertex group, then round to 64-word blocks.
function webModelBytes(pages) {
  const packed = n => n ? Math.ceil((16 + Math.ceil(n * 282 / 32)) / 64) : 0
  let blocks = 0, words = 0
  for (const page of pages ?? []) {
    const vertices = page.visualVertices >>> 0
    blocks += (page.visualBlocks >>> 0) || Math.floor(vertices / 1024) * packed(1024) + packed(vertices % 1024)
    words += page.visualIndices >>> 0
  }
  return Math.max(blocks * 256, words * 4)
}

function describeWebGpuDevice(adapter, device, surface, format) {
  const info = adapter?.info ?? device?.adapterInfo ?? {}
  const available = name => Boolean((adapter?.features ?? device?.features)?.has?.(name))
  const enabled = name => Boolean(device?.features?.has?.(name))
  const limits = device?.limits ?? {}
  return {
    name: info.description ?? '',
    backend: 'BrowserWebGpu',
    vendor: Number(info.vendor) || 0,
    model: 'Other',
    headless: !surface,
    softwareFallback: Boolean(info.isFallbackAdapter ?? adapter?.isFallbackAdapter),
    timestampsAvailable: available('timestamp-query'),
    f16Available: available('shader-f16'),
    f16Enabled: enabled('shader-f16'),
    bcAvailable: available('texture-compression-bc'),
    bc7Enabled: format === 1,
    astcAvailable: available('texture-compression-astc'),
    etc2Available: available('texture-compression-etc2'),
    textureCompression: ['rgba8-unorm', 'bc7-rgba-unorm', 'astc-4x4-unorm', 'etc2-rgba8unorm'][format],
    rayQueries: false,
    limits: {
      maxTextureDimension2d: limits.maxTextureDimension2D,
      maxTextureArrayLayers: limits.maxTextureArrayLayers,
      maxStorageBuffersPerShaderStage: limits.maxStorageBuffersPerShaderStage,
      maxSampledTexturesPerShaderStage: limits.maxSampledTexturesPerShaderStage,
      maxBufferSize: limits.maxBufferSize,
      maxStorageBufferBindingSize: limits.maxStorageBufferBindingSize,
      maxUniformBufferBindingSize: limits.maxUniformBufferBindingSize,
    },
  }
}

function detectVirtualFormat(device) {
  const feats = device?.features
  if (!feats || typeof feats.has !== 'function') return 0
  if (feats.has('texture-compression-bc')) return 1
  if (feats.has('texture-compression-astc')) return 2
  if (feats.has('texture-compression-etc2')) return 3
  return 0
}

function identityMatrix4() {
  return new Float32Array([
    1, 0, 0, 0,
    0, 1, 0, 0,
    0, 0, 1, 0,
    0, 0, 0, 1,
  ])
}

export class PreparedLevel {
  constructor(meta = {}) {
    this._meta = meta
    this._freed = false
  }
  free() {
    this._freed = true
    this._meta = null
  }
}

// ---------------------------------------------------------------------------
// Linear-Memory ABI Helpers for Real Project Sessions (`pe_game_*`, `pe_sound_*`, `pe_ui_*`)
// ---------------------------------------------------------------------------

function toU8(input) {
  if (input == null) return new Uint8Array(0)
  if (input instanceof Uint8Array) return input
  if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
  if (input instanceof ArrayBuffer) return new Uint8Array(input)
  return getEncoder().encode(String(input))
}

function withU8(e, data, fn) {
  const bytes = toU8(data)
  if (bytes.length === 0) return fn(0, 0)
  const slot = allocBytes(e, bytes.length, 16)
  try {
    new Uint8Array(e.memory.buffer, slot.ptr, bytes.length).set(bytes)
    return fn(slot.ptr, bytes.length)
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

function readCachedString(e, readFnName, handle, len) {
  if (len <= 0) return ''
  const slot = allocBytes(e, len, 16)
  try {
    const got = guardWasmCall(() => e[readFnName](handle, slot.ptr, len) >>> 0)
    return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, Math.min(got, len)))
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

function readSessionError(e, errFnName, handle, fallback) {
  if (!errFnName || typeof e[errFnName] !== 'function') return fallback
  const n = guardWasmCall(() => e[errFnName](handle, 0, 0) >>> 0)
  if (n === 0) return fallback
  return readCachedString(e, errFnName, handle, n) || fallback
}

function callOutString(e, fnName, readOutName, errFnName, handle, extraArgs, initialCap = 4096, isSigned = false) {
  const cap = Math.max(64, initialCap >>> 0)
  const slot = allocBytes(e, cap, 16)
  let rawRet
  let outStr = ''
  try {
    rawRet = guardWasmCall(() => e[fnName](handle, ...extraArgs, slot.ptr, cap))
    const len = isSigned ? Number(rawRet) : (Number(rawRet) >>> 0)
    if (isSigned && len < 0) {
      throw new Error(readSessionError(e, errFnName, handle, `${fnName} failed`))
    }
    if (len === 0) return ''
    if (len <= cap) {
      outStr = decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, len))
      return outStr
    }
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
  const len = isSigned ? Number(rawRet) : (Number(rawRet) >>> 0)
  return readCachedString(e, readOutName, handle, len)
}

function callOutF32(e, fnName, readPcmName, handle, extraArgs, initialLen = 2048, errFnName = null, isSigned = false) {
  const capLen = Math.max(64, initialLen >>> 0)
  const slot = allocBytes(e, capLen * 4, 16)
  let need = 0
  try {
    const raw = guardWasmCall(() => e[fnName](handle, ...extraArgs, slot.ptr, capLen))
    need = isSigned ? Number(raw) : (Number(raw) >>> 0)
    if (isSigned && need < 0) {
      throw new Error(readSessionError(e, errFnName, handle, `${fnName} failed`))
    }
    if (need === 0) return new Float32Array(0)
    if (need <= capLen) {
      return new Float32Array(e.memory.buffer, slot.ptr, need).slice()
    }
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
  const big = allocBytes(e, need * 4, 16)
  try {
    const got = guardWasmCall(() => e[readPcmName](handle, big.ptr, need) >>> 0)
    return new Float32Array(e.memory.buffer, big.ptr, Math.min(got, need)).slice()
  } finally {
    freeBytes(e, big.ptr, big.cap)
  }
}

// ---------------------------------------------------------------------------
// Deterministic Hashing, Camera Math, Portable UI (`ui.psy`), Shading Quality,
// Clustered Geometry Residency, Software Diagnostics & Live Scene WebGPU Pass
// ---------------------------------------------------------------------------

function wasmBlake3Hex(bytes) {
  const u8 = bytes instanceof Uint8Array ? bytes : (typeof bytes === 'string' ? getEncoder().encode(bytes) : new Uint8Array(bytes ?? 0))
  const e = activeWasm?.exports
  if (e && typeof e.pe_codec_blake3_hex === 'function') {
    const out = allocBytes(e, 128, 16)
    try {
      const n = withU8(e, u8, (ptr, len) => guardWasmCall(() => e.pe_codec_blake3_hex(ptr, len, out.ptr, 128) >>> 0))
      if (n > 0 && n <= 128) {
        return decodePlayerText(new Uint8Array(e.memory.buffer, out.ptr, n))
      }
    } finally {
      freeBytes(e, out.ptr, out.cap)
    }
  }
  let h0 = 0x811c9dc5 >>> 0, h1 = 0x9e3779b9 >>> 0
  for (let i = 0; i < u8.length; i++) {
    h0 = Math.imul(h0 ^ u8[i], 0x01000193) >>> 0
    h1 = Math.imul(h1 ^ ((u8[i] + i) & 255), 0x85ebca6b) >>> 0
  }
  return (h0.toString(16).padStart(8, '0') + h1.toString(16).padStart(8, '0')).repeat(4)
}

function applyMat4(m, x, y, z) {
  return [
    m[0] * x + m[4] * y + m[8] * z + m[12],
    m[1] * x + m[5] * y + m[9] * z + m[13],
    m[2] * x + m[6] * y + m[10] * z + m[14],
    m[3] * x + m[7] * y + m[11] * z + m[15],
  ]
}

function f16BitsToF32(h) {
  const s = (h >>> 15) & 1
  const e = (h >>> 10) & 0x1f
  const f = h & 0x3ff
  if (e === 0) return (s ? -1 : 1) * (f / 1024) * Math.pow(2, -14)
  if (e === 31) return f ? NaN : (s ? -Infinity : Infinity)
  return (s ? -1 : 1) * (1 + f / 1024) * Math.pow(2, e - 15)
}

function unpadRows(raw, rowBytes, tightRow, height) {
  if (!raw || height <= 0 || tightRow <= 0) return new Uint8Array(0)
  if (rowBytes === tightRow && raw.byteLength === tightRow * height) return raw
  const out = new Uint8Array(tightRow * height)
  for (let y = 0; y < height; y++) {
    const srcOff = y * rowBytes
    if (srcOff + tightRow <= raw.byteLength) {
      out.set(raw.subarray(srcOff, srcOff + tightRow), y * tightRow)
    }
  }
  return out
}

function callOutU32(e, fnName, handle, extraArgs = [], initialLen = 128) {
  const capLen = Math.max(16, initialLen >>> 0)
  let slot = allocBytes(e, capLen * 4, 16)
  let need = 0
  try {
    need = guardWasmCall(() => e[fnName](handle, ...extraArgs, slot.ptr, capLen) >>> 0)
    if (need === 0) return new Uint32Array(0)
    if (need <= capLen) return new Uint32Array(e.memory.buffer, slot.ptr, need).slice()
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
  slot = allocBytes(e, need * 4, 16)
  try {
    const got = guardWasmCall(() => e[fnName](handle, ...extraArgs, slot.ptr, need) >>> 0)
    return new Uint32Array(e.memory.buffer, slot.ptr, Math.min(got, need)).slice()
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

const UI_LAYER_READBACK_ID = 0x55494c59
const HDR_REGION_READBACK_ID = 0x48445252
const LIVE_PICK_SIGHT_READBACK_ID = 0x5049434b
const LIVE_PICK_VAL_READBACK_ID = 0x5049434c
const DIAG_READBACK_MIN_ID = 4096
const DIAG_READBACK_MAX_ID = 8191
const AA_MODE_CODES = Object.freeze({ off: 0, fxaa: 1, taa: 2, tsr: 2 })
const WEB_HDR_HEADROOM = 3.0

function wgpuFormatToPascal(fmt) {
  switch (String(fmt || '').toLowerCase()) {
    case 'rgba16float': return 'Rgba16Float'
    case 'bgra8unorm': return 'Bgra8Unorm'
    case 'rgba8unorm': return 'Rgba8Unorm'
    case 'bgra8unorm-srgb': return 'Bgra8UnormSrgb'
    case 'rgba8unorm-srgb': return 'Rgba8UnormSrgb'
    default: return 'Bgra8Unorm'
  }
}

function chooseOutputMode(requested, extended, displayRange) {
  if (requested === 'sdr') return { hdr: false, reason: 'requested' }
  if (!extended) return { hdr: false, reason: 'the surface has no extended-range format' }
  if (requested === 'hdr') return { hdr: true, reason: 'requested' }
  if (displayRange === 'high') return { hdr: true, reason: 'the display reports a high dynamic range' }
  if (displayRange === 'standard') return { hdr: false, reason: 'the display reports a standard range' }
  return { hdr: false, reason: "the display's range is unknown" }
}

function parseOutputOptions(options) {
  let requested = 'sdr'
  if (options && options.output !== undefined && options.output !== null) {
    const s = String(options.output)
    if (s !== 'auto' && s !== 'sdr' && s !== 'hdr') {
      throw new Error(`unknown output ${s}: expected auto, sdr or hdr`)
    }
    requested = s
  }
  let displayRange = 'unknown'
  if (options && options.displayRange !== undefined && options.displayRange !== null) {
    const s = String(options.displayRange)
    if (s !== 'high' && s !== 'standard' && s !== 'unknown') {
      throw new Error(`unknown display range ${s}: expected high or standard`)
    }
    displayRange = s
  }
  let headroom = null
  if (options && options.headroom !== undefined && options.headroom !== null) {
    const h = Number(options.headroom)
    if (!Number.isFinite(h) || h < 1 || h > 64) {
      throw new Error('headroom must be in [1,64]')
    }
    headroom = h
  }
  return { requested, displayRange, headroom }
}

// Exact 1:1 port of `origin/main:crates/interface/src/ui.psy` runtime host for `.pui` code
function compileUiProgram(code) {
  if (typeof code !== 'string' || !code.trim()) return null
  const body = `
"use strict";
let ui, __commands, __windows;
function __jsx(kind, props, children, source) {
  const list = [];
  function add(v) {
    if (Array.isArray(v)) { for (const item of v) add(item); }
    else if (v !== "" && v !== false && v !== null && v !== undefined && v !== true) list.push(v);
  }
  add(children);
  if (kind === "") return list;
  if (typeof kind === "function") return kind({...(props || {}), children: list}, ui);
  const nested = [];
  let text = "";
  let inline = kind === "text" || kind === "heading" || kind === "label" || kind === "status" || kind === "span";
  for (const child of list) {
    if (typeof child === "object") {
      nested.push(child);
      if (child.tag !== "span" && child.tag !== "icon" && child.tag !== "br") inline = false;
    } else text += String(child);
  }
  if (inline && nested.length) {
    const runs = [];
    text = "";
    for (const child of list) {
      if (typeof child === "object") {
        runs.push(child);
        text += child.tag === "br" ? "\\n" : (child.text || "");
      } else {
        const part = String(child);
        text += part;
        if (runs.length && typeof runs[runs.length - 1] === "string") runs[runs.length - 1] += part;
        else runs.push(part);
      }
    }
    return {tag: kind, props: props || {}, children: [], text, runs, source};
  }
  return {tag: kind, props: props || {}, children: nested, text, source};
}
function t(key, fallback) {
  const v = ui.strings && ui.strings[key];
  return typeof v === "string" ? v : (fallback || key);
}
function local(key, init) {
  if (!ui.local[key]) ui.local[key] = {...(init || {})};
  return ui.local[key];
}
function emit(name, value = 1) { __commands.push({kind: "input", name, value}); }
function command(name, data = {}) { __commands.push({kind: "platform", name, data}); }
function send(event) { __commands.push({kind: "event", event}); }
function virtualize(id, items, rowHeight, count, make, overscan = 2, keyOf) {
  if (typeof id !== "string" || !id || __windows[id] !== undefined ||
      !Array.isArray(items) || !Number.isInteger(count) || count < 1 ||
      !Number.isInteger(overscan) || overscan < 0 || !Number.isFinite(rowHeight) ||
      !(rowHeight > 0) || !Number.isFinite(items.length * rowHeight) ||
      items.length * rowHeight > 1e9) throw new Error("Invalid virtual window " + id);
  function itemKey(item, i) {
    let key = keyOf ? keyOf(item, i) : item;
    if (!keyOf && typeof item === "object") key = item?.key ?? item?.id ?? i;
    if (typeof key !== "string" && !Number.isInteger(key)) throw new Error("Expected string or integer key in " + id);
    return String(key);
  }
  const keys = [];
  if (items.length <= 65536) { for (let i = 0; i < items.length; i++) keys.push(itemKey(items[i], i)); }
  const maxIndex = Math.max(0, items.length - count);
  const scroll = Number((ui.scroll && ui.scroll[id]) || 0);
  const position = Math.max(0, Math.min(maxIndex, Number.isFinite(scroll) ? scroll / rowHeight : 0));
  const index = Math.floor(position);
  const from = Math.max(0, index - overscan);
  const to = Math.min(items.length, Math.ceil(position) + count + overscan);
  const rows = [];
  function gap(n) {
    if (n <= 0) return;
    rows.push(__jsx("spacer", {style: {height: n * rowHeight, flexShrink: 0}}, [], "virtualize"));
  }
  gap(from);
  for (let i = from; i < to; i++) {
    const key = keys.length ? keys[i] : (keyOf ? itemKey(items[i], i) : String(i));
    const row = make(items[i], i);
    if (!row || typeof row.tag !== "string") throw new Error("Expected one row per item in " + id);
    const props = {key, ...row.props, virtualList: id, virtualKey: key, virtualIndex: i, virtualCount: items.length};
    rows.push({...row, props});
  }
  gap(items.length - to);
  __windows[id] = {from, to, index, rowHeight, count, total: items.length, keys};
  return rows;
}
${code}
function __handle() {
  for (const event of (ui.events || [])) {
    if (typeof handle === "function") {
      const next = handle(event, ui.state, ui);
      if (next !== null && next !== undefined) ui.state = next;
    }
  }
  return {commands: __commands, windows: __windows};
}
function __show(next) {
  if (next) {
    next.soundCursor = ui.soundCursor;
    ui = next;
    __commands = [];
  }
  const value = typeof view === "function" ? view(ui) : null;
  const tree = Array.isArray(value) ? value : (value ? [value] : []);
  return {tree, state: ui.state, local: ui.local, commands: __commands, windows: __windows};
}
return {
  handle(input) {
    ui = input;
    __commands = [];
    __windows = {};
    return __handle();
  },
  show(observed) {
    ui = observed;
    return __show();
  },
}
`
  return retainUiView(new Function(body)(), code.includes('opening'))
}

// Keep handlers separate from the reads of view(). Ordinary enumerable getters
// preserve Object.keys, spread, structuredClone and property order. Only values
// read by the view are compared on the next frame. Comparing JSON also preserves
// the order of records nested inside a field, including those in arrays.
function retainUiView(program, namesOpening) {
  const isRecord = v => v !== null && typeof v === 'object' && !Array.isArray(v)
  const shape = v => JSON.stringify(Object.keys(v))
  // Type tags distinguish e.g. a record from a string containing its JSON.
  const stamp = v => typeof v === 'object' ? 'json:' + JSON.stringify(v) :
    typeof v === 'string' ? 'str:' + v : v
  const same = (fields, source) => {
    for (const [key, old] of fields) {
      if (!Object.is(old, stamp(source[key]))) return false
    }
    return true
  }
  const matches = (reads, input) => {
    if (reads.viewport !== stamp(input.viewport) || reads.keys !== shape(input.game)
        || !same(reads.ui, input) || !same(reads.game, input.game)) return false
    if (reads.stateKeys == null) return true
    const state = input.game.state
    return isRecord(state) && reads.stateKeys === shape(state) && same(reads.state, state)
  }
  let last = null
  function frame(input) {
    const old = last
    last = null
    const hadEvents = input.events?.length > 0
    // A handler gets a private, writable game snapshot for this frame.
    // Mutating it must invalidate both this view and the next fresh one.
    if (hadEvents) input.game = structuredClone(input.game)
    const snapshot = () => JSON.stringify([input.game, input.state, input.local])
    const before = hadEvents ? snapshot() : null
    const handled = program.handle(input)
    const changed = hadEvents && (before !== snapshot() || !Object.isExtensible(input.game)
      || (isRecord(input.game.state) && !Object.isExtensible(input.game.state)))
    if (!changed && old && !Object.keys(handled.windows).length && matches(old.reads, input)) {
      last = old
      return { tree:old.tree, windows:old.windows, commands:handled.commands,
        state:input.state, local:input.local, reused:true, readOpening:namesOpening && old.reads.game.has('opening') }
    }
    const reads = { ui:new Map(), game:new Map(), state:new Map(),
      keys:shape(input.game), viewport:stamp(input.viewport), stateKeys:null }
    let dirty = false
    const copies = []
    function observe(record, fields) {
      const copy = {}
      for (const key of Object.keys(record)) {
        let read = false, value
        Object.defineProperty(copy, key, { enumerable:true, configurable:true,
          get() {
            if (read) return value
            read = true
            const raw = record[key]
            if (fields === reads.ui && key === 'game') {
              value = observe(raw, reads.game)
            } else if (fields === reads.game && key === 'state' && isRecord(raw)) {
              reads.stateKeys = shape(raw)
              value = observe(raw, reads.state)
            } else {
              // Only materialize a writable copy of the fields the program
              // actually reads. A scripted mutation cannot alter a later save.
              fields.set(key,stamp(raw))
              value = fields === reads.ui || hadEvents || raw == null || typeof raw !== 'object'
                ? raw : structuredClone(raw)
              if (value !== raw) copies.push(() => fields.get(key) !== stamp(value))
            }
            return value
          },
          set(next) {
            if (Object.isFrozen(copy)) throw new TypeError('Cannot modify a frozen UI record')
            dirty = read = true
            value = next
          },
        })
      }
      if (Object.isFrozen(record)) Object.freeze(copy)
      copies.push(() => shape(record) !== shape(copy))
      return copy
    }
    const count = handled.commands.length
    const shown = program.show(observe(input,reads.ui))
    shown.readOpening = namesOpening && reads.game.has('opening')
    if (!changed && !dirty && shown.commands.length === count && !copies.some(changed => changed()) && matches(reads,input)) {
      last = {reads,tree:shown.tree,windows:shown.windows}
    }
    return shown
  }
  frame.invalidate = () => { last = null }
  return frame
}

// Capture the tick's state text at bind time. Parsing can wait until a script
// reads state or the user takes a snapshot, even if the game has since advanced.
function bindUiModel(platform, game) {
  const model = platform && typeof platform === 'object' ? { ...platform } : {}
  let hud
  if (game && typeof game.hud === 'function') {
    try { hud = JSON.parse(typeof game._uiModel === 'function' ? game._uiModel() : game.hud()) } catch {}
  }
  if (hud?.tick !== undefined) model.tick = hud.tick
  if (hud?.outcome !== undefined) model.outcome = hud.outcome
  if (model.state === undefined) model.state = {}
  if (typeof game?.playState === 'function') {
    try {
      const committed = game.playState()
      const initial = model.state
      let parsed = false, state
      Object.defineProperty(model, 'state', { enumerable:true, configurable:true,
        get() {
          if (!parsed) { state = safeJsonParse(committed, initial); parsed = true }
          return state
        },
        set(value) { state = value; parsed = true },
      })
    } catch {}
  } else if (typeof game?.ledger === 'function') {
    try {
      const led = safeJsonParse(game.ledger(), null)
      if (led?.play?.state !== undefined) model.state = led.play.state
    } catch {}
  }
  if (hud?.ui !== undefined) model.hud = hud.ui
  else if (hud?.play !== undefined) model.hud = hud.play
  if (hud?.play?.camera !== undefined) model.camera = hud.play.camera
  if (hud?.play?.level !== undefined) model.level = hud.play.level
  return model
}


function resolveLocaleStrings(stringsMap, locale = 'en') {
  const map = (stringsMap && typeof stringsMap === 'object') ? stringsMap : {}
  const out = { ...(map.en || {}) }
  const loc = String(locale || 'en')
  const dash = loc.indexOf('-')
  if (dash > 0 && map[loc.slice(0, dash)]) Object.assign(out, map[loc.slice(0, dash)])
  if (map[loc]) Object.assign(out, map[loc])
  return out
}

// Exact 1:1 port of `origin/main:crates/render/src/quality.rs` + `render.rs::shading_report`
function buildShadingReport(info, overrides = {}, clusterErrorScale = 1, dims = [320, 180, 320, 180]) {
  const ov = (overrides && typeof overrides === 'object') ? overrides : {}
  const compact = Boolean(info.compact || info.tier === 'compact' || info.tier === 'mobile')
  const offline = false
  const aa = info.antiAliasing || 'tsr'
  const [iw, ih, rw, rh] = dims
  const scale = Number.isFinite(info.scale) ? Math.max(0.1, Math.min(2, info.scale)) : 1

  const flag = (key, def) => (ov[key] !== undefined && ov[key] !== null) ? Boolean(ov[key]) : def
  const aoEnabled = flag('ambientOcclusion', true)
  const aoLow = compact || ov.ambientOcclusionQuality === 'low'
  const aoSlices = aoLow ? 2 : 3
  const aoSteps = aoLow ? 3 : 4
  const aoReach = aoLow ? 0.12 : 0.18
  const aoDepthTaps = aoEnabled ? (aoSlices * aoSteps * 2) : 0

  const shadowCascades = flag('shadowCascades', true)
  const softShadows = !compact && flag('softShadows', true)
  const sunDetail = flag('sunDetail', true)
  const localSoft = !compact && flag('localSoftShadows', true)
  const localMaps = flag('localShadowMaps', true)
  const areaLights = flag('areaLights', true)
  const lightProfiles = flag('lightProfiles', true)
  const lightClusters = flag('lightClusters', true)
  const meshTracing = !compact && flag('meshTracing', true)
  const glossyPass = meshTracing && flag('glossyPass', true)
  const refraction = flag('refraction', true)
  const decals = flag('decals', true)
  const decalMaps = decals && flag('decalMaps', true)
  const subsurface = !compact && flag('subsurface', true)
  const strands = !compact && flag('strands', true)
  const visBuffer = !compact && flag('visBuffer', true)
  const occlusionMaps = flag('occlusionMaps', true)
  const parallax = flag('parallax', true)
  const anisotropy = flag('anisotropy', true)
  const eyes = flag('eyes', true)
  const layerBlend = flag('layerBlend', true)
  const skinMaps = flag('skinMaps', true)
  const wrinkles = flag('wrinkles', true)
  const tsrTemporal = aa === 'tsr' || aa === 'taa'
  const rcasEnabled = tsrTemporal && flag('tsrSharpening', true)
  const bloom = flag('bloom', true)
  const motionBlur = !compact && flag('motionBlur', true)
  const depthOfField = !compact && flag('depthOfField', true)

  return {
    antiAliasing: aa,
    ambientOcclusion: {
      enabled: aoEnabled,
      method: 'horizon',
      quality: aoLow ? 'low' : 'high',
      radiusM: aoEnabled ? 1.1 : 0,
      strength: 1,
      slices: aoSlices,
      stepsPerSide: aoSteps,
      depthTaps: aoDepthTaps,
      fadeM: [80, 112],
      maxFootprintPx: Math.max(8, aoReach * ih),
      resolution: 'half',
      appliesTo: 'ambient share of each opaque pixel',
      timing: { unavailable: 'No completed timestamp batch for an interactive frame.' },
    },
    refraction: {
      enabled: refraction,
      sceneTaps: refraction ? 8 : 0,
      minThicknessM: 0.005,
      maxThicknessM: 0.75,
      maxBlurFrameHeights: 0.25,
      sceneBytes: 0,
      drawn: false,
      appliesTo: 'glass family surfaces over the opaque scene',
      timing: { unavailable: 'No completed timestamp batch drew glass.' },
    },
    strands: {
      enabled: strands,
      drawn: false,
      parts: 0,
      triangles: 0,
      widestPx: 0,
      minimumPx: 2,
      fadeFrames: 8,
      appliesTo: 'hair imported with groom, once it is wide enough on screen',
    },
    subsurface: {
      enabled: subsurface,
      available: !compact,
      drawn: false,
      reachPx: 0,
      lightBytes: 0,
      method: 'normalized diffusion',
      taps: 16,
      appliesTo: 'diffuse light on skin family surfaces near the camera',
    },
    meshTracing: {
      requested: meshTracing,
      enabled: false,
      probeVisits: meshTracing ? 4096 : 0,
      reflectionReachM: meshTracing ? 48 : 0,
      reflectionRoughness: meshTracing ? [0.05, 0.55] : [0, 0],
      reflectionVisits: meshTracing ? 512 : 0,
      lampVisits: meshTracing ? 128 : 0,
      glossyPass: {
        enabled: glossyPass,
        fromRoughness: glossyPass ? 0.08 : 0,
        resolution: 'half',
        drawn: false,
        targetBytes: 0,
        rayQueries: false,
      },
      scene: { triangles: 0, instances: 0, nodes: 0, compact },
      appliesTo: 'irradiance probe rays, glossy reflections, and bright proxy-shadowed lamp rays',
    },
    localSoftShadows: {
      enabled: localSoft,
      method: 'blocker search and variable disk',
      blockerTaps: localSoft ? 8 : 0,
      comparisonTaps: localSoft ? 12 : (compact ? 1 : 4),
      maxSearchTexels: 16,
      appliesTo: 'mapped local lights with a source',
    },
    areaLights: {
      enabled: areaLights,
      diffuse: 'exact polygon and line irradiance clipped to the surface\'s horizon',
      specular: 'linearly transformed cosines fitted to the engine\'s lobe',
      appliesTo: 'rect and tube sources; points at their centre when off',
    },
    localShadowMaps: {
      enabled: localMaps,
      appliesTo: 'lights with shadow map; proxies when off',
    },
    lightProfiles: {
      enabled: lightProfiles,
      taps: lightProfiles ? 1 : 0,
      appliesTo: 'spot lights with a photometric or projected profile; the plain cone when off',
    },
    sunDetail: {
      enabled: sunDetail,
      widthM: 18,
      appliesTo: 'sunlit surfaces near the camera, inside the detail cascade; the near cascade when off',
    },
    sunShadows: {
      cascades: shadowCascades ? (compact ? 2 : 4) : 1,
      soft: softShadows,
      detail: sunDetail,
    },
    visBuffer: {
      enabled: visBuffer,
      supported: false,
      drawn: false,
      swClusters: 0,
      swTriangles: 0,
      hwClusters: 0,
      foliageDenseClusters: 0,
      bufferBytes: 0,
      method: 'lock-free reverse-z compute visibility buffer',
    },
    occlusionMaps: { enabled: occlusionMaps },
    parallax: { enabled: parallax, method: parallax ? 'steep' : 'off' },
    anisotropy: { enabled: anisotropy, lights: ['sun', 'local', 'environment'] },
    decals: { enabled: decals },
    decalMaps: { enabled: decalMaps, channels: ['color', 'opacity', 'normal', 'roughness', 'metalness', 'emission'] },
    eyes: { enabled: eyes },
    layerBlend: { enabled: layerBlend, channels: ['color', 'normal', 'roughness', 'metalness'] },
    skinMaps: { enabled: skinMaps, channels: ['scattering', 'cavity'] },
    wrinkles: { enabled: wrinkles, maps: ['stretched', 'compressed'], regions: 4 },
    lightClusters: { enabled: lightClusters, proxyLampVisits: compact ? 192 : 256 },
    foliageBends: { active: 0, limit: 64 },
    screenSpaceGi: {
      enabled: !compact,
      separatedSpecularSsr: !compact,
      halfResolution: [Math.max(1, iw >> 1), Math.max(1, ih >> 1)],
      bytes: 0,
    },
    upscaling: {
      mode: aa,
      internal: [iw, ih],
      resolve: [rw, rh],
      scale: Math.round(scale * 1000) / 1000,
      active: !offline && scale < 0.99,
      rcasEnabled,
      rcasGain: rcasEnabled ? 0.25 : 0,
      jitterPhases: tsrTemporal ? (scale < 0.99 ? 16 : 8) : 1,
    },
    postProcess: {
      bloom,
      motionBlur,
      depthOfField,
    },
    geometry: {
      clusterErrorScale: Number.isFinite(clusterErrorScale) ? Math.max(1, Math.min(16, clusterErrorScale)) : 1,
    },
  }
}

export class Renderer {
  constructor(handle, driver, device, info = {}) {
    this._handle = handle
    this._driver = driver
    this._device = device
    this._context = info.context ?? null
    this._scenePainter = Boolean(info.scenePainter)
    this._info = {
      mode: 'spatial',
      width: 320,
      height: 180,
      resolveWidth: info.resolveWidth ?? info.width ?? 320,
      resolveHeight: info.resolveHeight ?? info.height ?? 180,
      scale: 1,
      compact: false,
      preferredFormat: 'bgra8unorm',
      antiAliasing: 'tsr',
      debugDraw: false,
      tier: 'standard',
      ...info,
    }
    this._frameNumber = 0
    this._lastSeconds = null
    this._lastHeader = null
    this._lastDrawMs = 0
    this._instrumented = false
    this._scenery = null
    this._lastShadingOverrides = {}
    this._clusterErrorScale = 1
    this._lastCamera = { eye: [0, 3.2, 8.2], target: [0, 1, 0], fov: 48, roll: 0, near: 0.1, far: 500 }
    this._lastDrawOpts = {}
    this._liveView = null
    this._uiPack = null
    this._uiBackup = null
    this._uiFeedbackOverride = null
    this._uiInfo = null
    this._uiProg = null
    this._uiMounted = false
    this._uiAppState = {}
    this._uiLocal = {}
    this._uiState = { model: null, viewport: null, timeMs: 0 }
    this._uiPendingFrame = null
    this._uiLastFrame = null
    this._uiBoundModel = null
    this._uiDirty = false
    this._uiFeedback = null
    this._uiApart = false
    this._uiLayerDrawn = false
    this._tilesFound = true
    this._vFormat = info.blockFormat ?? detectVirtualFormat(device)
    this._spanRows = null
    if (this._scenePainter) bindProfileClock(activeWasm?.exports)
    this._readbackQueue = Promise.resolve()
    this._readbackDepth = 0
    this._gameHandle = 0n
    this._game = null
    this._surveyActive = false
    this._warmJobs = new Map()
    this._stagedSurface = null
    this._warmNextToken = 1
    this.cellGeneration = 0
    this._presentedArmed = false
    this._presentedCopy = null
  }

  _enqueueReadback(fn) {
    const immediate = this._readbackDepth === 0
    this._readbackDepth++
    const run = () => {
      try {
        return Promise.resolve(fn())
      } catch (err) {
        return Promise.reject(err)
      }
    }
    const next = (immediate ? run() : this._readbackQueue.then(run, run)).finally(() => {
      this._readbackDepth--
    })
    this._readbackQueue = next.then(() => {}, () => {})
    return next
  }

  /**
   * Supports BOTH:
   * 1. Direct Venom signature: `Renderer.connect(canvas, width, height, options)`
   * 2. Host worker signature (`web/runtime.mjs` / `web/network-render.mjs`):
   *    `Renderer.connect(canvas, game, sceneryJson, base, compact, width, height, scale, fixedProducts, resolveWidth, resolveHeight, optionsJson, pipelineBatch)`
   */
  static async connect(canvas, a1, a2, ...rest) {
    let width, height, scale = 1, compact = false, resolveWidth, resolveHeight, options = {}, scenery = null, sceneryText = '', baseBytes = null
    let attachedGame = null
    if (typeof a1 === 'number') {
      width = a1 >>> 0
      height = (a2 ?? 180) >>> 0
      options = (rest[0] && typeof rest[0] === 'object') ? rest[0] : {}
    } else {
      if (a1 && typeof a1 === 'object') attachedGame = a1
      sceneryText = typeof a2 === 'string' ? a2 : (a2 ? JSON.stringify(a2) : '')
      scenery = safeJsonParse(sceneryText, { materials: [], pages: [] })
      baseBytes = rest[0] instanceof Uint8Array ? rest[0] : (rest[0] ? new Uint8Array(rest[0]) : null)
      compact = Boolean(rest[1])
      width = (rest[2] ?? canvas?.width ?? 320) >>> 0
      height = (rest[3] ?? canvas?.height ?? 180) >>> 0
      scale = Number.isFinite(rest[4]) ? rest[4] : 1
      resolveWidth = rest[6]
      resolveHeight = rest[7]
      const parsedOpts = safeJsonParse(rest[8], {}) || {}
      options = { ...parsedOpts }
    }
    width = Math.max(1, width)
    height = Math.max(1, height)
    const rw = Math.max(1, (resolveWidth ?? width) >>> 0)
    const rh = Math.max(1, (resolveHeight ?? height) >>> 0)
    const mode = options.mode ?? (this === PlanarRenderer ? 'planar' : 'spatial')

    const { exports: e } = requireWasm()
    let adapter = null
    const wantTex = options.textures ?? null
    if (wantTex !== null && !['bc7', 'astc', 'etc2', 'rgba8'].includes(wantTex)) {
      throw new Error('unknown texture format ' + wantTex)
    }
    const device = options.device ?? await (async () => {
      if (!globalThis.navigator?.gpu) throw new Error('WebGPU is unavailable in this browser.')
      adapter = await globalThis.navigator.gpu.requestAdapter()
      if (!adapter) throw new Error('No WebGPU adapter available.')
      const lim = adapter.limits || {}
      const requiredLimits = {}
      const clampLim = (k, target) => {
        if (typeof lim[k] === 'number' && lim[k] > 0) requiredLimits[k] = Math.min(lim[k], target)
      }
      clampLim('maxTextureArrayLayers', 2016)
      clampLim('maxStorageBuffersPerShaderStage', 8)
      clampLim('maxSampledTexturesPerShaderStage', 16)
      clampLim('maxColorAttachments', 8)
      clampLim('maxBindGroups', 4)
      clampLim('maxComputeWorkgroupStorageSize', 16384)
      const modelBytes = webModelBytes(scenery?.pages)
      const wantBuf = Math.max(268435456, modelBytes)
      if (typeof lim.maxBufferSize === 'number') {
        requiredLimits.maxBufferSize = Math.min(wantBuf, lim.maxBufferSize)
      }
      if (typeof lim.maxStorageBufferBindingSize === 'number') {
        const cap = requiredLimits.maxBufferSize ?? lim.maxStorageBufferBindingSize
        requiredLimits.maxStorageBufferBindingSize = Math.min(Math.max(134217728, modelBytes), lim.maxStorageBufferBindingSize, cap)
      }
      const requiredFeatures = []
      const feats = adapter.features
      if (feats && typeof feats.has === 'function') {
        if (feats.has('shader-f16')) requiredFeatures.push('shader-f16')
        if (wantTex !== 'rgba8') {
          if ((!wantTex || wantTex === 'bc7') && feats.has('texture-compression-bc')) {
            requiredFeatures.push('texture-compression-bc')
          } else if ((!wantTex || wantTex === 'astc') && feats.has('texture-compression-astc')) {
            requiredFeatures.push('texture-compression-astc')
          } else if ((!wantTex || wantTex === 'etc2') && feats.has('texture-compression-etc2')) {
            requiredFeatures.push('texture-compression-etc2')
          }
        }
        if (feats.has('timestamp-query')) {
          requiredFeatures.push('timestamp-query')
        }
      }
      const desc = {}
      if (Object.keys(requiredLimits).length) desc.requiredLimits = requiredLimits
      if (requiredFeatures.length) desc.requiredFeatures = requiredFeatures
      return adapter.requestDevice(desc)
    })()

    const outOpts = parseOutputOptions(options)
    const context = canvas && typeof canvas.getContext === 'function' ? canvas.getContext('webgpu') : options.context
    const sdrFormat = options.preferredFormat ?? globalThis.navigator?.gpu?.getPreferredCanvasFormat?.() ?? 'bgra8unorm'
    const RENDER_ATTACHMENT = globalThis.GPUTextureUsage?.RENDER_ATTACHMENT ?? 0x10
    const COPY_SRC = globalThis.GPUTextureUsage?.COPY_SRC ?? 0x01
    let extendedSurface = true
    let copySrc = false
    let surfaceFormat = sdrFormat
    let outputChoice = chooseOutputMode(outOpts.requested, true, outOpts.displayRange)

    if (context && typeof context.configure === 'function') {
      const tryConfigure = (cfg) => {
        try {
          context.configure(cfg)
          return true
        } catch {
          return false
        }
      }
      if (outputChoice.hdr) {
        if (tryConfigure({
          device,
          format: 'rgba16float',
          alphaMode: 'opaque',
          usage: RENDER_ATTACHMENT | COPY_SRC,
          toneMapping: { mode: 'extended' },
        })) {
          surfaceFormat = 'rgba16float'
          copySrc = true
        } else if (tryConfigure({
          device,
          format: 'rgba16float',
          alphaMode: 'opaque',
          usage: RENDER_ATTACHMENT,
          toneMapping: { mode: 'extended' },
        })) {
          surfaceFormat = 'rgba16float'
          copySrc = false
        } else {
          extendedSurface = false
          outputChoice = chooseOutputMode(outOpts.requested, false, outOpts.displayRange)
        }
      }
      if (!outputChoice.hdr) {
        surfaceFormat = sdrFormat
        if (tryConfigure({
          device,
          format: sdrFormat,
          alphaMode: 'opaque',
          usage: RENDER_ATTACHMENT | COPY_SRC,
          toneMapping: { mode: 'standard' },
        })) {
          copySrc = true
        } else if (tryConfigure({
          device,
          format: sdrFormat,
          alphaMode: 'opaque',
          usage: RENDER_ATTACHMENT | COPY_SRC,
        })) {
          copySrc = true
        } else if (tryConfigure({
          device,
          format: sdrFormat,
          alphaMode: 'opaque',
          usage: RENDER_ATTACHMENT,
        })) {
          copySrc = false
        }
      }
    } else if (outputChoice.hdr) {
      surfaceFormat = 'rgba16float'
    }

    const driver = createGpuDriver(device, {
      context,
      preferredFormat: surfaceFormat,
      getSwapchainView: options.getSwapchainView,
      useAsyncPipelines: Boolean(options.useAsyncPipelines),
    })

    const hasSurface = Boolean(context || options.getSwapchainView)
    const forcedCode = wantTex === null ? null : blockFormatCode(wantTex)
    const blockFormat = forcedCode === null ? detectVirtualFormat(device)
      : forcedCode && device.features?.has?.(['', 'texture-compression-bc', 'texture-compression-astc', 'texture-compression-etc2'][forcedCode]) ? forcedCode : 0
    const deviceReport = describeWebGpuDevice(adapter, device, hasSurface, blockFormat)
    const bindingLimit = BigInt(Math.max(16 * 1024 * 1024, Number(device?.limits?.maxStorageBufferBindingSize ?? 134217728)))
    const openPayload = {
      ...options,
      shaderF16: deviceReport.f16Enabled,
      tier: options.tier ?? (compact ? 'compact' : 'standard'),
      scale,
      output: outOpts.requested,
      displayRange: outOpts.displayRange,
      extendedSurface,
      preferredFormat: surfaceFormat,
      maxTextureDimension2D: Number(device?.limits?.maxTextureDimension2D ?? 8192),
    }
    if (outOpts.headroom !== null) openPayload.headroom = outOpts.headroom
    const optsJson = JSON.stringify(openPayload)

    let handle = 0n
    let scenePainter = false
    if (attachedGame?._handle && mode !== 'planar' && typeof e.pe_gpu_open_scene === 'function') {
      handle = withU8(e, sceneryText, (sPtr, sLen) =>
        withU8(e, baseBytes ?? new Uint8Array(0), (bPtr, bLen) =>
          withU8(e, optsJson, (oPtr, oLen) =>
            guardWasmCall(() => e.pe_gpu_open_scene(
              attachedGame._handle,
              sPtr, sLen,
              bPtr, bLen,
              0, 0, // coarse uploaded via .materials()
              0, 0, // sky uploaded via .sky()
              width >>> 0, height >>> 0,
              rw >>> 0, rh >>> 0,
              compact ? 1 : 0,
              blockFormat >>> 0,
              bindingLimit,
              hasSurface ? 1 : 0,
              oPtr, oLen,
              driver.headerPtr(), HEADER_WORDS,
            ))
          )
        )
      )
      if (!handle) {
        const detail = readSessionError(e, 'pe_game_last_error', attachedGame._handle, '')
        driver.close()
        throw new Error(detail ? `Failed to open Wasm pe_render.Painter scene: ${detail}` : 'Failed to open Wasm pe_render.Painter scene')
      }
      driver.replaySessionHeader(handle)
      scenePainter = true
    } else if (attachedGame?._handle && typeof e.pe_gpu_open_for_game === 'function') {
      handle = guardWasmCall(() => e.pe_gpu_open_for_game(width >>> 0, height >>> 0, attachedGame._handle))
    } else {
      handle = guardWasmCall(() => e.pe_gpu_open(width >>> 0, height >>> 0))
    }

    const renderer = new this(handle, driver, device, {
      mode,
      scenePainter,
      context,
      width,
      height,
      scale,
      compact,
      resolveWidth: rw,
      resolveHeight: rh,
      preferredFormat: surfaceFormat,
      surfaceFormat,
      copySrc,
      extendedSurface,
      tier: options.tier ?? (compact ? 'compact' : 'standard'),
      output: outputChoice.hdr ? 'hdr' : 'sdr',
      outputRequested: outOpts.requested,
      outputReason: outputChoice.reason,
      outputHdr: outputChoice.hdr,
      outputHeadroom: outOpts.headroom ?? WEB_HDR_HEADROOM,
      outputHeadroomSource: outOpts.headroom !== null ? 'setting' : 'assumed',
      displayRange: outOpts.displayRange,
      hasSurface,
      deviceReport,
      blockFormat,
      bindingLimit,
      openOptions: safeJsonParse(optsJson, {}),
    })
    if (attachedGame) {
      renderer._game = attachedGame
      renderer._live = !rest[5]
      renderer._streamKey = attachedGame._streamKey
      renderer._gameHandle = attachedGame._handle || 0n
    }
    renderer._scenery = scenery
    return renderer
  }

  _dimensions() {
    const w = Math.max(1, this._info.width ?? 320)
    const h = Math.max(1, this._info.height ?? 180)
    const rw = Math.max(1, this._info.resolveWidth ?? w)
    const rh = Math.max(1, this._info.resolveHeight ?? h)
    const sc = Number.isFinite(this._info.scale) ? Math.max(0.1, Math.min(2, this._info.scale)) : 1
    const iw = Math.max(1, Math.round(rw * sc))
    const ih = Math.max(1, Math.round(rh * sc))
    return [iw, ih, rw, rh]
  }

  _pumpPainterReadbacks() {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_hear !== 'function' || !this._handle) return
    const generation = this.cellGeneration
    this._driver.pumpPainterReadbacks((reqId, bytes) => {
      // The same handle can own a new painter by the time mapAsync resolves.
      // Its ring slots have the same numbers but different GPU buffers.
      if (!this._handle || this.cellGeneration !== generation) return
      this._hearPainterReadback(e, reqId, bytes)
    })
  }

  _hearPainterReadback(e, reqId, bytes) {
    try {
      withU8(e, bytes, (ptr, len) => guardWasmCall(() => e.pe_gpu_hear(this._handle, reqId >>> 0, ptr, len)))
    } catch {}
  }

  /**
   * Supports BOTH direct `draw(dtSec = 1/60)` and host `draw(game, optionsJson)`.
   * 100% real Wasm `pe_render.Painter` + `WebPresentBlit` + `WebLiveInspector` — zero JS shortcuts.
   */
  draw(arg0 = 1 / 60, arg1) {
    const { exports: e } = requireWasm()
    let dtSec = 1 / 60
    let alpha = 1.0
    let gameHandle = this._gameHandle
    let opts = null
    let optsText = ''
    if (typeof arg0 === 'number') {
      dtSec = Number.isFinite(arg0) && arg0 > 0 ? arg0 : 1 / 60
    } else {
      if (arg0 && typeof arg0 === 'object') {
        this._game = arg0
        if (arg0._handle) {
          gameHandle = arg0._handle
          this._gameHandle = gameHandle
        }
      }
      if (arg1 !== undefined) {
        optsText = typeof arg1 === 'string' ? arg1 : JSON.stringify(arg1)
        opts = safeJsonParse(optsText, null)
        if (opts) {
          if (Number.isFinite(opts.alpha)) alpha = Math.max(0, Math.min(1, opts.alpha))
          if (Number.isFinite(opts.scale)) this._info.scale = opts.scale
          this._lastShadingOverrides = (opts.shading && typeof opts.shading === 'object') ? opts.shading : {}
          this._clusterErrorScale = Number.isFinite(opts.clusterErrorScale)
            ? Math.max(1, Math.min(16, opts.clusterErrorScale))
            : 1
          this._liveView = (opts.liveView && typeof opts.liveView === 'object') ? opts.liveView : null
          this._lastDrawOpts = opts
          if (Number.isFinite(opts.seconds)) {
            if (this._lastSeconds !== null && opts.seconds > this._lastSeconds) {
              dtSec = Math.min(0.25, Math.max(1 / 240, opts.seconds - this._lastSeconds))
            }
            this._lastSeconds = opts.seconds
          }
          if (Array.isArray(opts.eye) && Array.isArray(opts.target)) {
            this._lastCamera = {
              eye: opts.eye.slice(0, 3),
              target: opts.target.slice(0, 3),
              fov: Number.isFinite(opts.fov) ? opts.fov : (this._lastCamera.fov || 48),
              roll: Number.isFinite(opts.roll) ? opts.roll : 0,
              near: Number.isFinite(opts.nearMeters) ? opts.nearMeters : 0.1,
              far: Number.isFinite(opts.farMeters) ? opts.farMeters : 500,
            }
          }
        }
      } else {
        this._lastDrawOpts = null
        this._lastShadingOverrides = {}
        this._liveView = null
      }
    }

    // Flush pending/dirty portable UI frame with the live `game` before drawing (matches Rust `Overlay::record`).
    if ((this._uiPendingFrame || this._uiDirty) && this._game) {
      this._flushInterfaceFrame(this._game)
    }

    const t0 = typeof performance !== 'undefined' ? performance.now() : 0
    const rbMark = this._driver.pendingReadbackCount()
    const nextFrame = this._frameNumber + 1
    const frameOpts = {
      timingFrame: this._filmShadows ? 0 : nextFrame,
      shadowCamera: this._lastDrawOpts,
      spans: this._spanRows,
      custom: this._game?._world?.game?.gpu?.passes,
      onAfterFrame: this._presentedArmed ? (tex) => {
        if (!tex) return
        this._presentedArmed = false
        if (this._presentedCopy?.buffer) {
          try { this._presentedCopy.buffer.destroy() } catch {}
          this._presentedCopy = null
        }
        const w = Math.max(1, (tex.width ?? this._info.width) >>> 0)
        const h = Math.max(1, (tex.height ?? this._info.height) >>> 0)
        const fmt = this._info.surfaceFormat || this._info.preferredFormat || 'bgra8unorm'
        const bpp = fmt === 'rgba16float' ? 8 : 4
        const pitch = ((w * bpp + 255) >>> 8) << 8
        const size = pitch * h
        const COPY_DST = globalThis.GPUBufferUsage?.COPY_DST ?? 0x08
        const MAP_READ = globalThis.GPUBufferUsage?.MAP_READ ?? 0x01
        const buf = this._device.createBuffer({ label: 'presented readback', size, usage: COPY_DST | MAP_READ })
        const enc = this._device.createCommandEncoder()
        enc.copyTextureToBuffer(
          { texture: tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } },
          { buffer: buf, offset: 0, bytesPerRow: pitch, rowsPerImage: h },
          { width: w, height: h, depthOrArrayLayers: 1 },
        )
        this._device.queue.submit([enc.finish()])
        this._presentedCopy = { buffer: buf, width: w, height: h, pitch, size, format: fmt }
      } : null,
    }
    let res
    if (gameHandle && typeof e.pe_gpu_draw_scene === 'function') {
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        withU8(e, optsText, (oPtr, oLen) => e.pe_gpu_draw_scene(h, gameHandle, alpha, oPtr, oLen, ptr, words)),
        frameOpts,
      )
      this._scenePainter = true
    } else if (gameHandle && typeof e.pe_gpu_frame_game === 'function') {
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        e.pe_gpu_frame_game(h, gameHandle, alpha, dtSec, ptr, words),
        frameOpts,
      )
    } else {
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        e.pe_gpu_frame(h, dtSec, ptr, words),
        frameOpts,
      )
    }
    this._frameNumber = nextFrame
    this._lastHeader = res.header

    // Live-view modes copy diagnostic targets GPU-to-GPU; drop only unused staging readbacks pushed by THIS draw.
    if (this._liveView?.active) {
      this._driver.discardPendingReadbacksFrom(rbMark, DIAG_READBACK_MIN_ID, DIAG_READBACK_MAX_ID)
    }
    this._driver.discardPendingReadbacksFrom(rbMark, UI_LAYER_READBACK_ID, UI_LAYER_READBACK_ID)
    this._pumpPainterReadbacks()

    this._lastDrawMs = typeof performance !== 'undefined' ? Math.max(0.01, performance.now() - t0) : 0.01
    return res
  }

  drawAll36Demo() {
    const { exports: e } = requireWasm()
    const res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_frame_all36(h, ptr, words))
    this._frameNumber++
    this._lastHeader = res.header
    return res
  }

  resize(width, height, scale, resolveWidth, resolveHeight) {
    const w = Math.max(1, width >>> 0)
    const h = Math.max(1, height >>> 0)
    this._info.width = w
    this._info.height = h
    if (Number.isFinite(scale)) this._info.scale = scale
    const rw = Number.isFinite(resolveWidth) ? Math.max(1, resolveWidth >>> 0) : w
    const rh = Number.isFinite(resolveHeight) ? Math.max(1, resolveHeight >>> 0) : h
    this._info.resolveWidth = rw
    this._info.resolveHeight = rh
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_resize_scene === 'function' && this._handle) {
      this._driver.executeSessionFrame(this._handle, (hd, ptr, words) =>
        e.pe_gpu_resize_scene(hd, w, h, rw, rh, Number(this._info.scale) || 1, ptr, words)
      )
      return
    }
    if (e && typeof e.pe_gpu_resize === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_resize(this._handle, w, h))
    }
  }

  describeFrameGraph() {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_read_graph_json !== 'function' || !this._handle) return '{}'
    return readStringExport('pe_gpu_read_graph_json', [this._handle]) || '{}'
  }

  frame_graph() {
    return this.describeFrameGraph()
  }

  cmdStreamBlake3() {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_cmd_stream_blake3 !== 'function' || !this._handle) return ''
    return readStringExport('pe_gpu_cmd_stream_blake3', [this._handle])
  }

  pushKeyEvent(code, down, mods = 0) {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_input_key !== 'function' || !this._handle) return false
    return withU8(e, String(code), (ptr, len) =>
      (guardWasmCall(() => e.pe_input_key(this._handle, ptr, len, down ? 1 : 0, mods >>> 0)) >>> 0) === 1
    )
  }

  pushPointerDelta(dx, dy) {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_input_pointer !== 'function' || !this._handle) return false
    return (guardWasmCall(() => e.pe_input_pointer(this._handle, Number(dx) || 0, Number(dy) || 0)) >>> 0) === 1
  }

  frame_number() { return this._frameNumber }
  matrix() {
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_matrix === 'function' && this._handle) {
      const slot = allocBytes(e, 64, 16)
      try {
        const n = guardWasmCall(() => e.pe_gpu_matrix(this._handle, slot.ptr, 16) >>> 0)
        if (n === 16) return new Float32Array(e.memory.buffer, slot.ptr, 16).slice()
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
    }
    return identityMatrix4()
  }
  cpu() {
    const e = requireWasm().exports
    if (!this._scenePainter) return new Float32Array(3)
    const slot = allocBytes(e, 12, 16)
    try {
      const n = guardWasmCall(() => e.pe_gpu_cpu(this._handle, slot.ptr, 3))
      return new Float32Array(e.memory.buffer, slot.ptr, n).slice()
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
  timings() { return this._driver.drainGpuTimings() }
  pass_spans() {
    const rows = this._spanRows
    if (!rows?.length) return new Float64Array(0)
    const out = new Float64Array(rows.length * GPU_SPAN_WIDTH)
    rows.forEach((row, i) => out.set(row, i * GPU_SPAN_WIDTH))
    rows.length = 0
    return out
  }
  span_width() { return GPU_SPAN_WIDTH }
  instrument(enabled) {
    if (this._instrumented === Boolean(enabled)) return
    this._instrumented = Boolean(enabled)
    this._spanRows = enabled ? [] : null
  }

  setAntiAliasing(mode) {
    if (!(mode in AA_MODE_CODES)) return false
    this._info.antiAliasing = mode
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_set_aa === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_set_aa(this._handle, AA_MODE_CODES[mode]))
    }
    return true
  }

  set_debug_draw(on) {
    this._info.debugDraw = Boolean(on)
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_set_debug_draw === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_set_debug_draw(this._handle, this._info.debugDraw ? 1 : 0))
    }
  }

  debug_draw_report() {
    return JSON.stringify({ enabled: this._info.debugDraw, lines: 0 })
  }

  _fallbackOutputObject() {
    const hdr = Boolean(this._info.outputHdr)
    const fmt = wgpuFormatToPascal(this._info.surfaceFormat ?? this._info.preferredFormat ?? 'bgra8unorm')
    const w = Math.max(1, (this._info.width ?? 1) >>> 0)
    const h = Math.max(1, (this._info.height ?? 1) >>> 0)
    const hr = hdr ? (Number(this._info.outputHeadroom) || WEB_HDR_HEADROOM) : 1
    const pt = this._driver.latestPresentTiming()
    return {
      requested: this._info.outputRequested ?? 'sdr',
      mode: hdr ? 'hdr' : 'sdr',
      reason: this._info.outputReason ?? 'requested',
      displayRange: this._info.displayRange ?? 'unknown',
      format: fmt,
      colorSpace: hdr ? 'extended-srgb' : 'srgb',
      surfaceWhite: 1,
      headroom: hr,
      targetHeadroom: hr,
      headroomSource: hdr ? (this._info.outputHeadroomSource ?? 'assumed') : 'none',
      surfaceBytes: w * h * (fmt === 'Rgba16Float' ? 8 : 4),
      timing: pt
        ? { frame: pt.frame, presentMs: pt.presentMs, source: pt.source }
        : { unavailable: 'No completed timestamp batch for an interactive frame.' },
    }
  }

  outputReport() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_output_report === 'function' && this._handle) {
      const raw = callOutString(e, 'pe_gpu_output_report', 'pe_gpu_read_out', null, this._handle, [], 1024, false)
      const parsed = safeJsonParse(raw, null)
      if (parsed && typeof parsed === 'object') {
        const pt = this._driver.latestPresentTiming()
        if (pt) parsed.timing = { frame: pt.frame, presentMs: pt.presentMs, source: pt.source }
        return JSON.stringify(parsed)
      }
    }
    return JSON.stringify(this._fallbackOutputObject())
  }

  capturePresented() {
    if (!this._info.copySrc) {
      throw new Error('this surface cannot be read back')
    }
    if (this._presentedCopy?.buffer) {
      try { this._presentedCopy.buffer.destroy() } catch {}
      this._presentedCopy = null
    }
    this._presentedArmed = true
  }

  async presentedPixels() {
    return this._enqueueReadback(async () => {
      const copy = this._presentedCopy
      this._presentedCopy = null
      if (!copy || !copy.buffer) {
        throw new Error('no frame was presented since capturePresented')
      }
      const readMode = globalThis.GPUMapMode?.READ ?? 1
      try {
        await copy.buffer.mapAsync(readMode, 0, copy.size)
        const bytes = new Uint8Array(copy.buffer.getMappedRange(0, copy.size)).slice()
        copy.buffer.unmap()
        const out = new Float32Array(copy.width * copy.height * 3)
        if (copy.format === 'rgba16float') {
          const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
          for (let y = 0; y < copy.height; y++) {
            const rowOff = y * copy.pitch
            for (let x = 0; x < copy.width; x++) {
              const pOff = rowOff + x * 8
              const di = (y * copy.width + x) * 3
              out[di] = f16BitsToF32(dv.getUint16(pOff, true))
              out[di + 1] = f16BitsToF32(dv.getUint16(pOff + 2, true))
              out[di + 2] = f16BitsToF32(dv.getUint16(pOff + 4, true))
            }
          }
        } else {
          const swap = copy.format === 'bgra8unorm' || copy.format === 'bgra8unorm-srgb'
          for (let y = 0; y < copy.height; y++) {
            const rowOff = y * copy.pitch
            for (let x = 0; x < copy.width; x++) {
              const pOff = rowOff + x * 4
              const di = (y * copy.width + x) * 3
              out[di] = (swap ? bytes[pOff + 2] : bytes[pOff]) / 255
              out[di + 1] = bytes[pOff + 1] / 255
              out[di + 2] = (swap ? bytes[pOff] : bytes[pOff + 2]) / 255
            }
          }
        }
        return out
      } finally {
        try { copy.buffer.destroy() } catch {}
      }
    })
  }

  frameReport() {
    return this.report(true)
  }

  report(bounded = false) {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_report === 'function' && this._handle) {
      const raw = callOutString(e, 'pe_gpu_report', 'pe_gpu_read_out', null, this._handle, [bounded ? 1 : 0], 8192, false)
      const parsed = safeJsonParse(raw, null)
      if (parsed && typeof parsed === 'object') {
        if (this._info.deviceReport) {
          parsed.device = this._info.deviceReport
          parsed.deviceLimits = parsed.device.limits
        }
        parsed.resources = this._driver.resourceCount()
        if (parsed.customMaterials) this._driver.materialTimes(parsed.customMaterials)
        this._driver.applyGpuTimings(parsed)
        parsed.timing = {
          cpuMs: this._lastDrawMs,
          draws: this._lastHeader?.drawCalls ?? 0,
          dispatches: this._lastHeader?.computeDispatches ?? 0,
        }
        const pt = this._driver.latestPresentTiming()
        if (parsed.output && typeof parsed.output === 'object' && pt) {
          parsed.output.timing = { frame: pt.frame, presentMs: pt.presentMs, source: pt.source }
        }
        if (this._uiPack !== null) {
          parsed.interface = {
            loaded: true,
            backend: 'wgpu',
            pass: 'interface',
            package: this._uiInfo?.digest ?? '',
            nodes: this._uiInfo?.nodes ?? 0,
          }
        }
        return JSON.stringify(parsed)
      }
    }
    // Fallback for direct `Renderer.connect(canvas, w, h)` demo sessions without a Game
    const w = this._info.width ?? 0
    const h = this._info.height ?? 0
    const dims = this._dimensions()
    const [internalW, internalH] = dims
    const shading = buildShadingReport(this._info, this._lastShadingOverrides, this._clusterErrorScale, dims)
    return JSON.stringify({
      abiVersion: ABI_VERSION,
      runtime: 'venom-wasm32',
      mode: this._info.mode ?? 'spatial',
      plane: this._info.mode === 'planar' ? { width: w, height: h } : null,
      device: this._info.deviceReport ?? describeWebGpuDevice(null, this._device, this._info.hasSurface, this._vFormat),
      profile: this._info.tier ?? 'standard',
      width: w,
      height: h,
      display: [w, h],
      internal: dims,
      frame: this._frameNumber,
      resources: this._driver.resourceCount(),
      memoryEstimate: activeWasm?.memory?.buffer?.byteLength ?? 0,
      tier: { name: this._info.tier ?? 'standard', gpuBudgetMiB: this._info.compact ? 256 : 512 },
      memoryPools: { geometryBytes: 0, textureBytes: 0 },
      scalableTargetBytes: internalW * internalH * 16,
      lighting: { bytes: 0, probes: 0 },
      localLights: [],
      cellLights: { lamps: 0, distant: 0, enclosed: 0, room: 0, withoutRoom: 0, sharedWithoutRoom: 0 },
      pluginLights: null,
      grade: {},
      optics: {},
      localShadows: 0,
      localLightShadowModes: {},
      sunCascadeRefresh: 0,
      shading,
      opaqueTriangles: this._lastHeader?.drawCalls ?? 0,
      overdraw: 1,
      timing: { cpuMs: this._lastDrawMs, draws: this._lastHeader?.drawCalls ?? 0, dispatches: this._lastHeader?.computeDispatches ?? 0 },
      jitter: [0, 0],
      sky: { ready: true },
      terrainLayers: 0,
      effects: { plugins: COMPILED_PLUGIN_COUNT },
      graphics: { enabled: false },
      atmosphere: { active: true },
      materials: { slots: 0, resident: [] },
      geometry: { resident: [0], residentPages: 1, modelGeneration: 1, visuals: { clusterAdvice: { models: [] } } },
      output: this._fallbackOutputObject(),
      interface: this._uiPack !== null
        ? { loaded: true, backend: 'wgpu', pass: 'interface', package: this._uiInfo?.digest ?? '', nodes: this._uiInfo?.nodes ?? 0 }
        : { loaded: false, backend: 'wgpu' },
      inheritedMaterials: false,
      virtualTexture: { enabled: false },
    })
  }

  sky(bytes) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_sky !== 'function' || !this._handle) return
    const data = toU8(bytes)
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, data, (bp, bl) => e.pe_gpu_sky(h, bp, bl, ptr, words))
    )
    this._backgroundPacket = undefined
  }

  materials(bytes) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_materials !== 'function' || !this._handle) return
    const data = toU8(bytes)
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, data, (bp, bl) => e.pe_gpu_materials(h, bp, bl, ptr, words))
    )
  }

  _filmCommand(op, a = 0, b = 0, weight = 0) {
    const { exports: e } = requireWasm()
    if (!this._scenePainter || !this._handle || !e.pe_gpu_film) throw new Error('film requires a resident scene')
    let result = 0
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) => {
      result = e.pe_gpu_film(h, op, a, b, weight, ptr, words) >>> 0
      return result
    })
    return result
  }

  filmStart(shadows) {
    if (this._filmShadows || this._frameNumber || this._info.compact) throw new Error('use a fresh standard renderer for film')
    const limit = this._device.limits.maxTextureDimension2D
    if (!Number.isInteger(shadows) || shadows < 512 || shadows > limit || (shadows & (shadows - 1))) {
      throw new Error('unsupported film resolution or shadow size')
    }
    this._filmCommand(0, shadows, limit)
    this._filmShadows = shadows
  }

  filmLevelVersion() { return 1 }

  filmSimulates() { return this._filmCommand(9) === 2 }

  filmSimulationOpen(shot, first, goals, afresh) {
    this._filmCommand(10, shot, first, afresh ? 1 : 0)
    let previous = first - 1
    return Int32Array.from(goals, goal => {
      if (!Number.isInteger(goal) || goal <= previous) throw new Error('Expected increasing film ticks')
      const start = Math.max(previous, this._filmCommand(11, goal) - 2)
      previous = goal
      return start
    })
  }

  filmSimulationStep(game, options, keep) {
    if (!game?._handle || !this._filmShadows) throw new Error('Simulation requires a film renderer and game')
    const { exports: e } = requireWasm()
    const camera = JSON.parse(options)
    if (!Array.isArray(camera.filmRun)) throw new Error('Expected a film path')
    const bytes = JSON.stringify({ ...camera, __filmAdvance: true, __filmKeep: !!keep })
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, bytes, (p, n) => e.pe_gpu_draw_scene(h, game._handle, 1, p, n, ptr, words)))
  }

  filmSample(weight, first, motion) {
    this._filmCommand(1, first ? 1 : 0, motion ? 1 : 0, weight)
  }

  filmPartialLights() {
    const { exports: e } = requireWasm()
    return callOutString(e, 'pe_gpu_film_partial', 'pe_gpu_film_partial', null, this._handle, [], 4096, false)
  }

  filmTilesOpen() {
    this._filmCommand(5)
    this._filmCollectingTiles = true
  }

  filmTiles(first, last) {
    this._filmCommand(6, first ? 1 : 0, last ? 1 : 0)
    if (last) this._pumpPainterReadbacks()
  }

  filmTilesShow() {
    this._filmCommand(8)
    this._filmCollectingTiles = false
  }

  filmLightVersion() { return 1 }
  filmPoseVersion() { return 1 }
  filmMotionVersion() { return 1 }
  filmClipVersion() { return 1 }
  filmStabilizationVersion() { return 1 }

  async _filmReadback(op, row = 0, rows = 0) {
    return this._enqueueReadback(async () => {
      const { exports: e } = requireWasm()
      await this._driver.waitPainterReadbacks()
      const size = this._filmCommand(op, row, rows)
      const req = this._driver.takeReadbackById(HDR_REGION_READBACK_ID)
      try {
        const raw = await this._driver.mapReadback(req)
        if (!raw || raw.byteLength !== size) throw new Error('incomplete film readback')
        if (op === 3) {
          if (size % 64) throw new Error('incomplete irradiance probe records')
          return withU8(e, raw, (ptr, bytes) =>
            callOutF32(e, 'pe_gpu_probe_samples', null, this._handle, [ptr, bytes], size / 64 * 36))
        }
        return raw.slice()
      } finally {
        if (this._handle) this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_read_hdr_release(h, ptr, words))
      }
    })
  }

  async filmPixels(row, rows) {
    if (!Number.isInteger(row) || row < 0 || row > 0xffffffff || !Number.isInteger(rows) || rows < 1 || rows > 256) {
      throw new Error('film readback requires 1 to 256 rows inside the frame')
    }
    return this._filmReadback(2, row, rows)
  }

  async probeField() {
    return this._filmReadback(3)
  }

  async gpuVisibility() {
    const bytes = await this._filmReadback(4)
    const v = new Uint32Array(bytes.buffer, bytes.byteOffset, 12)
    return JSON.stringify({
      indices: v[0], visible: v[5], parents: v[6], culled: v[7], children: v[8],
      occluded: v[9], requestedMask: v[10], pendingDiameter: v[11],
      refinement: JSON.parse(await this.clusterSnapshot(0, 0)),
    })
  }

  filmMaterial(bytes) {
    const e = requireWasm().exports
    if (!this._scenePainter || !this._handle) throw new Error('filmMaterial needs a resident scene')
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, toU8(bytes), (bp, bl) => e.pe_gpu_film_material(h, bp, bl, ptr, words))
    )
  }

  materialSlice(slot, edge, bytes, offset = 0) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_material_slice !== 'function' || !this._handle) return 0
    const data = toU8(bytes)
    offset >>>= 0
    if (offset && this._detailPacket !== bytes) {
      throw new Error(this._detailPacket ? 'stale or out-of-order detail upload' : 'no matching detail upload in this material set')
    }
    const budget = 2 * 1024 * 1024
    const window = data.subarray(offset, offset + budget + (offset ? 0 : 20))
    const nextOff = withU8(e, window, (bp, bl) =>
      Number(guardWasmCall(() => e.pe_gpu_material_slice(
        this._handle, slot >>> 0, edge >>> 0, bp, bl, data.byteLength, offset, this._driver.headerPtr(), HEADER_WORDS,
      )))
    )
    if (nextOff < 0) {
      throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, `materialSlice(${slot}, ${edge}) failed`))
    }
    this._driver.replaySessionHeader(this._handle)
    this._detailPacket = nextOff ? bytes : undefined
    return nextOff >>> 0
  }

  backgroundSlice(bytes, offset = 0) {
    const e = requireWasm().exports
    if (!this._scenePainter || !this._handle) throw new Error('background detail requires a resident Standard panorama')
    // DMP1 has a four-byte magic, a 32-byte base digest and 4096 x 2048 RGBA pixels.
    // Keep the decoded packet in JS and transfer at most 64 rows on each visit.
    const data = toU8(bytes)
    const header = 36, row = 4096 * 4
    if (data.byteLength !== header + 2048 * row) throw new Error('invalid background transfer length')
    offset >>>= 0
    if (offset && this._backgroundPacket !== bytes) {
      throw new Error(this._backgroundPacket ? 'stale or out-of-order background rows' : 'no pending background upload')
    }
    const chunk = data.subarray(offset ? header + row * offset : 0, header + row * (offset + 64))
    const next = withU8(e, chunk, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_background_slice(
      this._handle, ptr, len, data.byteLength, offset, this._device.limits.maxTextureDimension2D,
      this._driver.headerPtr(), HEADER_WORDS,
    ))))
    if (next < 0) throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, 'Background upload failed'))
    this._driver.replaySessionHeader(this._handle)
    this._backgroundPacket = next ? bytes : undefined
    return next
  }

  page(id, bytes) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_page !== 'function' || !this._handle) return
    const data = toU8(bytes)
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, data, (bp, bl) => e.pe_gpu_page(h, id >>> 0, bp, bl, ptr, words))
    )
  }

  requests() {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_requests !== 'function' || !this._handle) {
      return new Uint32Array(0)
    }
    return callOutU32(e, 'pe_gpu_requests', this._handle, [], 128)
  }

  released() {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_released !== 'function' || !this._handle) {
      return new Uint32Array(0)
    }
    return callOutU32(e, 'pe_gpu_released', this._handle, [], 128)
  }

  settling() {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_settling !== 'function' || !this._handle) return false
    return (guardWasmCall(() => e.pe_gpu_settling(this._handle)) >>> 0) !== 0
  }

  lightSettling() {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_light_settling !== 'function' || !this._handle) return false
    return (guardWasmCall(() => e.pe_gpu_light_settling(this._handle)) >>> 0) !== 0
  }

  geometryBudget(bytes) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_geometry_budget !== 'function' || !this._handle) return 0
    const hasVal = bytes !== undefined && bytes !== null
    const val = hasVal ? BigInt(Math.max(0, Math.floor(Number(bytes) || 0))) : 0n
    return Number(guardWasmCall(() => e.pe_gpu_geometry_budget(this._handle, hasVal ? 1 : 0, val)))
  }

  cutBudget(indices) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_cut_budget !== 'function' || !this._handle) return []
    const hasVal = indices !== undefined && indices !== null
    const val = hasVal ? BigInt(Math.max(0, Math.floor(Number(indices) || 0))) : 0n
    return Array.from(callOutU32(e, 'pe_gpu_cut_budget', this._handle, [hasVal ? 1 : 0, val], 16))
  }

  async clusterSnapshot(start = 0, limit = 4096) {
    const from = Math.max(0, Number(start) | 0)
    const lim = Math.max(0, Math.min(8192, Number(limit ?? 4096) | 0))
    const e = activeWasm?.exports
    if (this._scenePainter && e && this._handle) {
      if (typeof e.pe_gpu_cluster_snapshot_prepare === 'function' && typeof e.pe_gpu_cluster_snapshot_decode === 'function') {
        return this._enqueueReadback(async () => {
          await this._driver.waitPainterReadbacks()
          const hdrSlotPtr = this._driver.headerPtr()
          const totalBytes = BigInt(guardWasmCall(() => e.pe_gpu_cluster_snapshot_prepare(this._handle, hdrSlotPtr, HEADER_WORDS)))
          this._driver.replaySessionHeader(this._handle)
          const rbReq = totalBytes > 0n ? this._driver.takeReadbackById(28) : null
          try {
            const rawBytes = rbReq ? ((await this._driver.mapReadback(rbReq)) ?? new Uint8Array(0)) : new Uint8Array(0)
            const raw = withU8(e, rawBytes, (rp, rl) =>
              callOutString(e, 'pe_gpu_cluster_snapshot_decode', 'pe_gpu_read_out', null, this._handle, [from >>> 0, lim >>> 0, rp, rl], 16384, false)
            )
            return raw || JSON.stringify({
              domains: [], pages: [], clusters: [], count: 0, offset: from, omitted: 0,
              frame: this._frameNumber, valid: true, errors: [], selected: 0, pageMisses: 0,
              residentPageBytes: 0, geometryBufferBytes: 0, cutBufferBytes: 0,
              proxies: { count: 0, digest: wasmBlake3Hex('[]') }, residency: null, conventional: {}, advice: { models: [] },
            })
          } finally {
            if (typeof e.pe_gpu_cluster_snapshot_release === 'function') {
              try {
                this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_cluster_snapshot_release(h, ptr, words))
              } catch {}
            }
          }
        })
      }
      if (typeof e.pe_gpu_cluster_snapshot === 'function') {
        await this._driver.waitPainterReadbacks()
        const raw = callOutString(e, 'pe_gpu_cluster_snapshot', 'pe_gpu_read_out', null, this._handle, [from >>> 0, lim >>> 0], 16384, false)
        if (raw) return raw
      }
    }
    return JSON.stringify({
      domains: [], pages: [], clusters: [], count: 0, offset: from, omitted: 0,
      frame: this._frameNumber, valid: true, errors: [], selected: 0, pageMisses: 0,
      residentPageBytes: 0, geometryBufferBytes: 0, cutBufferBytes: 0,
      proxies: { count: 0, digest: wasmBlake3Hex('[]') }, residency: null, conventional: {}, advice: { models: [] },
    })
  }

  async diagnosticFrame(game, optsJson = '{}') {
    return this._enqueueReadback(async () => {
      if (game && typeof game === 'object') {
        this._game = game
        if (game._handle) this._gameHandle = game._handle
      }
      const e = activeWasm?.exports
      if (!this._scenePainter || !e || typeof e.pe_gpu_diag_prepare !== 'function' || !this._handle) {
        throw new Error('diagnosticFrame requires an active Wasm pe_render.Painter scene')
      }
      const text = typeof optsJson === 'string' ? optsJson : JSON.stringify(optsJson ?? {})
      const gh = this._gameHandle
      this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        withU8(e, text, (oPtr, oLen) => e.pe_gpu_diag_prepare(h, gh, oPtr, oLen, ptr, words))
      )
      const metaRaw = callOutString(e, 'pe_gpu_diag_meta', 'pe_gpu_diag_meta', null, this._handle, [], 4096, false)
      const meta = safeJsonParse(metaRaw, null)
      if (!meta || !Array.isArray(meta.slots)) {
        throw new Error('Failed to decode GPU diagnostic frame metadata')
      }
      // Take all pending readback handles synchronously BEFORE any await so concurrent draw() can never drop them.
      const slotReqs = meta.slots.map((slot) => ({
        slot,
        req: this._driver.takeReadbackById(slot.id >>> 0),
      }))
      const buffers = {}
      try {
        for (const { slot, req } of slotReqs) {
          const raw = await this._driver.mapReadback(req)
          if (!raw) throw new Error(`Missing GPU readback for diagnostic slot '${slot.key}' (id=${slot.id})`)
          // Atomic counters such as cost are tightly packed storage buffers.
          // Their zero row pitches describe a byte stream even for tall views.
          buffers[slot.key] = slot.rowBytes > 0 && slot.rowBytes !== slot.tightRow
            ? unpadRows(raw, slot.rowBytes >>> 0, slot.tightRow >>> 0, slot.height >>> 0)
            : raw.subarray(0, slot.byteLen >>> 0)
        }
      } finally {
        if (typeof e.pe_gpu_diag_release === 'function') {
          try {
            this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_diag_release(h, ptr, words))
          } catch {}
        }
      }
      // Report the same committed frame and selection whose buffers were
      // copied. Slots and staging handles are private transport metadata.
      const { slots, ...details } = meta
      const options = safeJsonParse(text, {})
      if (options.shadowHighlight != null) details.shadowHighlight = options.shadowHighlight
      if (details.materialTable && !details.materials) details.materials = details.materialTable
      if (details.sunShadowAttribution) this._driver.applyGpuTimings(details)
      return { report: JSON.stringify(details), ...buffers }
    })
  }

  async objectIds() {
    if (this._lastDrawOpts?.debug !== 4) throw new Error('set debug to 4 for object IDs')
    const [width, height] = this._dimensions()
    const rgb = await this._readHdrRegion(false, 0, 0, width, height)
    const ids = new Uint32Array(width * height)
    for (let i = 0, j = 0; i < ids.length; i++, j += 3) {
      ids[i] = Math.round(rgb[j] * 255)
        | (Math.round(rgb[j + 1] * 255) << 8)
        | (Math.round(rgb[j + 2] * 255) << 16)
    }
    return ids
  }

  async _readHdrRegion(resolved, x = 0, y = 0, width, height, view = 0) {
    return this._enqueueReadback(async () => {
      const e = activeWasm?.exports
      if (!this._scenePainter || !e || typeof e.pe_gpu_read_hdr_region !== 'function' || !this._handle) {
        throw new Error('HDR region readback requires an active Wasm pe_render.Painter scene')
      }
      const layout = JSON.parse(this.viewLayout())
      if (!Number.isInteger(view) || view < 0 || view >= layout.views.length) throw new Error('no such view')
      const [iw, ih, rw, rh] = layout.views[view].internal ?? this._dimensions()
      const maxW = resolved ? rw : iw
      const maxH = resolved ? rh : ih
      const ox = (Number(x) || 0) >>> 0
      const oy = (Number(y) || 0) >>> 0
      const w = (width === undefined ? maxW : Number(width)) >>> 0
      const h = (height === undefined ? maxH : Number(height)) >>> 0
      if (ox >= maxW || oy >= maxH || w === 0 || h === 0 || w > maxW - ox || h > maxH - oy) {
        throw new Error('invalid capture region')
      }
      await this._driver.waitPainterReadbacks()
      const hdrPtr = this._driver.headerPtr()
      const byteLen = guardWasmCall(() => e.pe_gpu_read_view_region
        ? e.pe_gpu_read_view_region(this._handle, view, resolved ? 1 : 0, ox, oy, w, h, hdrPtr, HEADER_WORDS)
        : e.pe_gpu_read_hdr_region(this._handle, resolved ? 1 : 0, ox, oy, w, h, hdrPtr, HEADER_WORDS)
      ) >>> 0
      if (!byteLen) {
        throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, 'invalid capture region'))
      }
      this._driver.replaySessionHeader(this._handle)
      const req = this._driver.takeReadbackById(HDR_REGION_READBACK_ID)
      try {
        const raw = await this._driver.mapReadback(req)
        if (!raw || raw.byteLength < w * h * 12) {
          throw new Error('Missing GPU readback for HDR region')
        }
        return new Float32Array(raw.buffer, raw.byteOffset, w * h * 3).slice()
      } finally {
        if (typeof e.pe_gpu_read_hdr_release === 'function' && this._handle) {
          try {
            this._driver.executeSessionFrame(this._handle, (hd, ptr, words) => e.pe_gpu_read_hdr_release(hd, ptr, words))
          } catch {}
        }
      }
    })
  }

  async viewPixels(view, resolved = false) {
    if (this._frameNumber === 0) throw new Error('expected a presented game frame')
    return this._readHdrRegion(resolved, 0, 0, undefined, undefined, view)
  }

  async resolvedPixels(x = 0, y = 0, width, height) {
    const dbg = Number(this._lastDrawOpts?.debug ?? 0) >>> 0
    if (this._frameNumber === 0 || this._filmShadows || dbg !== 0) {
      throw new Error('expected a presented game frame')
    }
    return this._readHdrRegion(true, x, y, width, height)
  }

  async linearPixels(x = 0, y = 0, width, height) {
    const e = activeWasm?.exports
    if (this._scenePainter && this._frameNumber > 0 && e && typeof e.pe_gpu_read_hdr_region === 'function' && this._handle) {
      return this._readHdrRegion(false, x, y, width, height)
    }
    const dbg = Number(this._lastDrawOpts?.debug ?? 0) >>> 0
    if (dbg === 11) {
      // Debug mode 11: linear view-space axial distance (`1 / clip_inv.w`, 0 on sky) matching main.wgsl `case 11u`.
      const diag = await this.diagnosticFrame(this._game, JSON.stringify({ passes: ['ids', 'depth'] }))
      const rep = safeJsonParse(diag.report, { width: 1, height: 1 })
      const iw = Math.max(1, rep.width >>> 0)
      const ih = Math.max(1, rep.height >>> 0)
      const rw = Math.max(1, (width ?? iw) >>> 0)
      const rh = Math.max(1, (height ?? ih) >>> 0)
      const ox = Math.max(0, x >>> 0)
      const oy = Math.max(0, y >>> 0)
      const out = new Float32Array(rw * rh * 3)
      const sight = diag.sight
      const inv = Array.isArray(rep.inverse) && rep.inverse.length >= 16 ? rep.inverse : null
      if (sight && sight.byteLength >= iw * ih * 16 && inv) {
        const u32 = new Uint32Array(sight.buffer, sight.byteOffset, sight.byteLength / 4)
        const f32 = new Float32Array(sight.buffer, sight.byteOffset, sight.byteLength / 4)
        for (let row = 0; row < rh; row++) {
          const sy = Math.min(ih - 1, oy + row)
          const ny = 1 - ((sy + 0.5) / ih) * 2
          for (let col = 0; col < rw; col++) {
            const sx = Math.min(iw - 1, ox + col)
            const p4 = (sy * iw + sx) * 4
            const id = u32[p4]
            const nz = f32[p4 + 3]
            let z = 0
            if (id !== 0 || nz > 0) {
              const nx = ((sx + 0.5) / iw) * 2 - 1
              const cw = inv[3] * nx + inv[7] * ny + inv[11] * nz + inv[15]
              if (Number.isFinite(cw) && cw > 0) z = 1 / cw
            }
            const di = (row * rw + col) * 3
            out[di] = z
            out[di + 1] = z
            out[di + 2] = z
          }
        }
      }
      return out
    }
    const DEBUG_PASS = {
      0: 'color', 1: 'direct', 2: 'indirect', 3: 'specular', 6: 'shadow', 7: 'albedo',
      8: 'bounce', 10: 'emission', 13: 'fog', 14: 'normals', 15: 'material', 16: 'velocity',
    }
    const passName = DEBUG_PASS[dbg] ?? 'color'
    const diag = await this.diagnosticFrame(this._game, JSON.stringify({ passes: [passName] }))
    const rep = safeJsonParse(diag.report, { width: 1, height: 1 })
    const iw = Math.max(1, rep.width >>> 0)
    const ih = Math.max(1, rep.height >>> 0)
    const rw = Math.max(1, (width ?? iw) >>> 0)
    const rh = Math.max(1, (height ?? ih) >>> 0)
    const ox = Math.max(0, x >>> 0)
    const oy = Math.max(0, y >>> 0)
    const buf = diag[passName] ?? diag.color
    const out = new Float32Array(rw * rh * 3)
    if (buf && buf.byteLength >= iw * ih * 8) {
      const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength)
      for (let row = 0; row < rh; row++) {
        const sy = Math.min(ih - 1, oy + row)
        for (let col = 0; col < rw; col++) {
          const sx = Math.min(iw - 1, ox + col)
          const bOff = (sy * iw + sx) * 8
          const di = (row * rw + col) * 3
          out[di] = f16BitsToF32(dv.getUint16(bOff, true))
          out[di + 1] = f16BitsToF32(dv.getUint16(bOff + 2, true))
          out[di + 2] = f16BitsToF32(dv.getUint16(bOff + 4, true))
        }
      }
    }
    return out
  }

  liveCompiling() {
    return !!this._liveView?.active && (this._driver?.pipelineProgress().waiting ?? 0) > 0
  }

  async livePick(game, u, v) {
    return this._enqueueReadback(async () => {
      if (game && typeof game === 'object') {
        this._game = game
        if (game._handle) this._gameHandle = game._handle
      }
      const nu = Number(u), nv = Number(v)
      if (!(nu >= 0 && nu <= 1 && nv >= 0 && nv <= 1)) {
        return JSON.stringify({ hit: false, reason: 'coordinates out of bounds' })
      }
      const e = activeWasm?.exports
      if (!this._scenePainter || !e || typeof e.pe_gpu_live_pick_encode !== 'function' || !this._handle) {
        return JSON.stringify({ hit: false, reason: 'livePick unavailable' })
      }
      const gh = this._gameHandle
      this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        e.pe_gpu_live_pick_encode(h, gh, nu, nv, ptr, words)
      )
      const sightReq = this._driver.takeReadbackById(LIVE_PICK_SIGHT_READBACK_ID)
      const valReq = this._driver.takeReadbackById(LIVE_PICK_VAL_READBACK_ID)
      const sightBytes = (await this._driver.mapReadback(sightReq)) ?? new Uint8Array(0)
      const valBytes = (await this._driver.mapReadback(valReq)) ?? new Uint8Array(0)
      return withU8(e, sightBytes, (sp, sl) =>
        withU8(e, valBytes, (vp, vl) =>
          callOutString(e, 'pe_gpu_live_pick_decode', 'pe_gpu_read_out', null, this._handle, [gh, nu, nv, sp, sl, vp, vl], 1024, false)
        )
      )
    })
  }

  async replaceScene(game, expectedTick, manifestText, base, coarse, sky) {
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_replace_scene !== 'function' || !this._handle) {
      throw new Error('replaceScene requires an active Wasm pe_render.Painter scene')
    }
    const gh = this._gameHandle
    const tickArg = expectedTick == null ? -1n : BigInt(expectedTick | 0)
    const mText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, mText, (mp, ml) =>
        withU8(e, toU8(base), (bp, bl) =>
          withU8(e, toU8(coarse), (cp, cl) =>
            withU8(e, toU8(sky), (kp, kl) =>
              e.pe_gpu_replace_scene(h, gh, tickArg, mp, ml, bp, bl, cp, cl, kp, kl, ptr, words)
            )
          )
        )
      )
    )
    this._backgroundPacket = undefined
    this._detailPacket = undefined
    this._driver.resetGpuTimings()
    this._scenery = safeJsonParse(mText, this._scenery)
    this._stagedSurface = null
    this.cellGeneration++
    return callOutString(e, 'pe_gpu_read_out', 'pe_gpu_read_out', null, this._handle, [], 1024, false)
  }

  rearrangeScene(game, expectedTick) {
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_rearrange_scene !== 'function' || !this._handle) {
      throw new Error('rearrangeScene requires an active Wasm pe_render.Painter scene')
    }
    const tickArg = expectedTick == null ? -1n : BigInt(expectedTick | 0)
    return callOutString(e, 'pe_gpu_rearrange_scene', 'pe_gpu_read_out', 'pe_gpu_last_error', this._handle, [this._gameHandle, tickArg], 1024, true)
  }

  async replaceModels(game, expectedTick, manifestText, base, coarse) {
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_replace_models !== 'function' || !this._handle) {
      throw new Error('replaceModels requires an active Wasm pe_render.Painter scene')
    }
    const gh = this._gameHandle
    const tickArg = expectedTick == null ? -1n : BigInt(expectedTick | 0)
    const mText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, mText, (mp, ml) =>
        withU8(e, toU8(base), (bp, bl) =>
          withU8(e, toU8(coarse), (cp, cl) =>
            e.pe_gpu_replace_models(h, gh, tickArg, mp, ml, bp, bl, cp, cl, ptr, words)
          )
        )
      )
    )
    this._scenery = safeJsonParse(mText, this._scenery)
    this._stagedSurface = null
    this.cellGeneration++
    return callOutString(e, 'pe_gpu_read_out', 'pe_gpu_read_out', null, this._handle, [], 1024, false)
  }

  async replaceMaterials(game, expectedTick, manifestText, coarse) {
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_replace_materials !== 'function' || !this._handle) {
      throw new Error('replaceMaterials requires an active Wasm pe_render.Painter scene')
    }
    const gh = this._gameHandle
    const tickArg = expectedTick == null ? -1n : BigInt(expectedTick | 0)
    const mText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      withU8(e, mText, (mp, ml) =>
        withU8(e, toU8(coarse), (cp, cl) =>
          e.pe_gpu_replace_materials(h, gh, tickArg, mp, ml, cp, cl, ptr, words)
        )
      )
    )
    this._detailPacket = undefined
    return callOutString(e, 'pe_gpu_read_out', 'pe_gpu_read_out', null, this._handle, [], 1024, false)
  }

  async replacePluginInput(game, expectedTick, payloadJson) {
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_replace_plugin_input !== 'function' || !this._handle) {
      throw new Error('replacePluginInput requires an active Wasm pe_render.Painter scene')
    }
    const tickArg = expectedTick == null ? -1n : BigInt(expectedTick | 0)
    const text = typeof payloadJson === 'string' ? payloadJson : JSON.stringify(payloadJson ?? {})
    return withU8(e, text, (pp, pl) =>
      callOutString(e, 'pe_gpu_replace_plugin_input', 'pe_gpu_read_out', 'pe_gpu_last_error', this._handle, [this._gameHandle, tickArg, pp, pl], 1024, true)
    )
  }

  async resolvedSamples(pointsJson = '[]') {
    const pts = safeJsonParse(pointsJson, [])
    if (!Array.isArray(pts) || pts.length < 1 || pts.length > 128) {
      throw new Error('expected 1-128 normalized [u,v] positions')
    }
    // Capture the frame number synchronously before awaiting GPU readback so subsequent
    // draw() ticks cannot advance gpuFrame past the frame whose resolved light was sampled.
    const gpuFrame = this._frameNumber
    const diag = await this.diagnosticFrame(this._game, JSON.stringify({ passes: ['color'] }))
    const rep = safeJsonParse(diag.report, null)
    const [dimW, dimH] = this._dimensions()
    const iw = Math.max(1, (rep?.width >>> 0) || dimW)
    const ih = Math.max(1, (rep?.height >>> 0) || dimH)
    const colorBuf = diag.color
    const colorView = (colorBuf && colorBuf.byteLength >= iw * ih * 8)
      ? new DataView(colorBuf.buffer, colorBuf.byteOffset, colorBuf.byteLength)
      : null
    const sightBuf = diag.sight
    const sightView = (sightBuf && sightBuf.byteLength >= iw * ih * 16)
      ? new DataView(sightBuf.buffer, sightBuf.byteOffset, sightBuf.byteLength)
      : null
    const samples = pts.map((p) => {
      const u = Number(p?.[0])
      const v = Number(p?.[1])
      const isNorm = Number.isFinite(u) && Number.isFinite(v) && u >= 0 && u <= 1 && v >= 0 && v <= 1
      const x = Math.max(0, Math.min(iw - 1, Math.floor(isNorm ? u * iw : (u || 0))))
      const y = Math.max(0, Math.min(ih - 1, Math.floor(isNorm ? v * ih : (v || 0))))
      let r = 0, g = 0, b = 0
      if (colorView) {
        const bOff = (y * iw + x) * 8
        r = f16BitsToF32(colorView.getUint16(bOff, true))
        g = f16BitsToF32(colorView.getUint16(bOff + 2, true))
        b = f16BitsToF32(colorView.getUint16(bOff + 4, true))
      }
      let depthMeters = 0
      if (sightView) {
        const sOff = (y * iw + x) * 16
        const matPlus1 = sightView.getUint32(sOff + 4, true)
        if (matPlus1 > 0) {
          const d = sightView.getFloat32(sOff + 8, true)
          if (Number.isFinite(d) && d >= 0) depthMeters = d
        }
      }
      const rgb = [r, g, b]
      return {
        x, y,
        uv: [(x + 0.5) / iw, (y + 0.5) / ih],
        rgb,
        linear: rgb,
        depthMeters,
        luma: rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722,
      }
    })
    return JSON.stringify({
      gpuFrame,
      frame: gpuFrame,
      width: iw,
      height: ih,
      exposure: Number.isFinite(rep?.exposure) ? rep.exposure : 1,
      fov: Number.isFinite(this._lastCamera?.fov) ? this._lastCamera.fov : 48,
      samples,
      readBytes: samples.length * 8,
      source: 'Resolved scene-linear sRGB D65 before sharpening, defocus, bloom, grade, grain and UI',
    })
  }

  release_survey() {
    if (!this._surveyActive || !this._handle) return
    const e = requireWasm().exports
    this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
      e.pe_gpu_survey_complete(h, 0, 0, 0, ptr, words))
    this._surveyActive = false
  }

  async survey(requestsJson = '[]') {
    const e = requireWasm().exports
    const driver = this._driver, handle = this._handle
    if (!handle || !this._scenePainter || typeof e.pe_gpu_survey_begin !== 'function') {
      throw new Error('survey requires an active scene after a draw')
    }
    let ticket = 0
    const text = typeof requestsJson === 'string' ? requestsJson : JSON.stringify(requestsJson)
    driver.executeSessionFrame(handle, (h, ptr, words) => withU8(e, text, (p, n) => {
      ticket = e.pe_gpu_survey_begin(h, p, n, ptr, words) >>> 0
      return ticket
    }))
    this._surveyActive = true
    // Claim this request now, before a draw can pump any other readback.
    const req = driver.takeReadbackById(ticket)
    // A level or model replacement keeps the painter session. Return the
    // issued frame's snapshot and retire its staging memory after the edit.
    const same = () => this._handle === handle && this._driver === driver
    let bytes = null
    try {
      bytes = await driver.mapReadback(req)
      if (!same()) throw new Error('survey belongs to an earlier scene')
      if (!bytes?.length) throw new Error('missing subject survey readback')
    } finally {
      if (same()) {
        driver.executeSessionFrame(handle, (h, ptr, words) => withU8(e, bytes || new Uint8Array(0),
          (p, n) => e.pe_gpu_survey_complete(h, ticket, p, n, ptr, words)))
      }
    }
    return readStringExport('pe_gpu_read_out', [handle])
  }

  residentMaterials() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_resident_materials === 'function' && this._handle) {
      return Array.from(callOutU32(e, 'pe_gpu_resident_materials', this._handle, [], 64))
    }
    return []
  }

  materialDemand() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_material_demand === 'function' && this._handle) {
      return Array.from(callOutF32(e, 'pe_gpu_material_demand', 'pe_gpu_material_demand', this._handle, [], 64))
    }
    return []
  }

  materialGoals() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_material_goals === 'function' && this._handle) {
      return Array.from(callOutU32(e, 'pe_gpu_material_goals', this._handle, [], 64))
    }
    return []
  }

  virtualFormat() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_virtual_format === 'function' && this._handle) {
      return guardWasmCall(() => e.pe_gpu_virtual_format(this._handle)) >>> 0
    }
    return this._vFormat
  }
  virtualRequests() {
    if (this._filmCollectingTiles) this._filmCommand(7)
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_virtual_requests === 'function' && this._handle) {
      return callOutU32(e, 'pe_gpu_virtual_requests', this._handle, [], 64)
    }
    return new Uint32Array(0)
  }
  virtualRoom() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_virtual_room === 'function' && this._handle) {
      return (guardWasmCall(() => e.pe_gpu_virtual_room(this._handle)) >>> 0) !== 0
    }
    return false
  }
  virtualTiles(slot, packet) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_virtual_tiles !== 'function' || !this._handle) return 0
    const data = toU8(packet)
    const res = withU8(e, data, (ptr, len) =>
      guardWasmCall(() => e.pe_gpu_virtual_tiles(this._handle, slot >>> 0, ptr, len)) | 0
    )
    if (res < 0) {
      throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, `virtualTiles(${slot}) failed`))
    }
    return res >>> 0
  }
  freshCapture(clip = false) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e?.pe_gpu_fresh_capture || !this._handle) return
    const ok = guardWasmCall(() => e.pe_gpu_fresh_capture(this._handle, clip ? 1 : 0))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, 'freshCapture failed'))
  }

  seekTiles() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_seek_tiles === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_seek_tiles(this._handle))
      this._tilesFound = false
      return
    }
    this._tilesFound = true
  }
  tilesFound() {
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_tiles_found === 'function' && this._handle) {
      return (guardWasmCall(() => e.pe_gpu_tiles_found(this._handle)) >>> 0) !== 0
    }
    return this._tilesFound
  }

  interface_load(packed) {
    const bytes = packed instanceof Uint8Array ? packed : new Uint8Array(packed ?? 0)
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_ui_load !== 'function' || !this._handle) throw new Error('UI renderer unavailable')
    const previous = this._uiPack == null ? null : {
      pack: this._uiPack, info: this._uiInfo, prog: this._uiProg, mounted: this._uiMounted,
      state: this._uiAppState, local: this._uiLocal, feedback: this._uiFeedback, feedbackOverride: this._uiFeedbackOverride,
      lastFrame: this._uiLastFrame, model: this._uiBoundModel, pending: this._uiPendingFrame, dirty: this._uiDirty,
    }
    const ok = withU8(e, bytes, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_ui_load(this._handle, ptr, len))))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_gpu_ui_last_error', this._handle, 'interface_load failed'))
    try {
      const rawInfo = callOutString(e, 'pe_gpu_ui_info', 'pe_gpu_ui_info', null, this._handle, [], 16384, false)
      const info = JSON.parse(rawInfo)
      const program = compileUiProgram(info.code)
      const replacing = Boolean(previous && info.replaced)
      const copy = value => value && typeof value === 'object' ? JSON.parse(JSON.stringify(value)) : {}
      this._uiPack = bytes.slice()
      this._uiInfo = info
      this._uiProg = program
      this._uiAppState = copy(replacing ? previous.state : info.initial)
      this._uiLocal = copy(replacing ? previous.local : {})
      this._uiMounted = false
      this._uiPendingFrame = null
      this._uiLastFrame = replacing ? previous.lastFrame : null
      this._uiBoundModel = replacing ? previous.model : null
      this._uiDirty = false
      this._uiFeedbackOverride = null
      if (replacing && program) {
        // Resolve the replacement at the last committed model, with no new
        // input and no platform commands. Never replay a pending click here.
        this._uiLastFrame ??= { model: {}, viewport: { size: [this._info.width, this._info.height] }, events: [] }
        this._uiDirty = true
        this._flushInterfaceFrameOnce(this._game, true)
        this._uiPendingFrame = previous.pending
        this._uiDirty = Boolean(previous.pending)
      }
      if (replacing && typeof e.pe_gpu_ui_finish_mount === 'function') {
        const accepted = Number(guardWasmCall(() => e.pe_gpu_ui_finish_mount(this._handle, 1)))
        if (accepted < 0) throw new Error(readSessionError(e, 'pe_gpu_ui_last_error', this._handle, 'interface mount failed'))
      }
      this._uiBackup = replacing ? previous : null
      return JSON.stringify({
        pass: 'interface', package: info.digest || '', digest: info.digest || '',
        revision: info.revision ?? 1, nodes: info.nodes ?? 0, replaced: Boolean(info.replaced),
        ...(replacing ? { before: previous.info?.digest, after: info.digest, focus: info.focus ?? '', stateRetained: true } : {}),
      })
    } catch (error) {
      if (previous) this._restoreInterface(previous, error, true)
      else this.interface_close()
      throw error
    }
  }

  _restoreInterface(previous, error, mounting = false) {
    const e = activeWasm?.exports
    const reason = String(error?.message ?? error)
    let report
    if (mounting && typeof e?.pe_gpu_ui_finish_mount === 'function') {
      const ok = Number(guardWasmCall(() => e.pe_gpu_ui_finish_mount(this._handle, 0)))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_gpu_ui_last_error', this._handle, reason))
    } else if (typeof e?.pe_gpu_ui_rollback === 'function') {
      const out = withU8(e, reason, (ptr, len) =>
        callOutString(e, 'pe_gpu_ui_rollback', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error', this._handle, [ptr, len], 4096, true))
      report = JSON.parse(out)
    } else {
      // A previously exported client may predate the dedicated undo entry.
      const ok = withU8(e, previous.pack, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_ui_load(this._handle, ptr, len))))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_gpu_ui_last_error', this._handle, reason))
      report = { rejected: this._uiInfo?.digest, restored: previous.info?.digest, reason }
    }
    this._uiPack = previous.pack
    this._uiInfo = previous.info
    this._uiProg = previous.prog
    this._uiAppState = previous.state
    this._uiLocal = previous.local
    this._uiMounted = previous.mounted
    this._uiPendingFrame = previous.pending
    this._uiLastFrame = previous.lastFrame
    this._uiBoundModel = previous.model
    this._uiDirty = previous.dirty
    this._uiFeedback = previous.feedback
    this._uiFeedbackOverride = mounting ? previous.feedbackOverride ?? previous.feedback : null
    if (!mounting) this._uiBackup = null
    return report
  }

  _flushInterfaceFrame(gameOverride = null) {
    const pending = this._uiPendingFrame
    const events = Array.isArray(pending?.events) ? pending.events : pending?.event ? [pending.event] : []
    try {
      if (events.length < 2 || !this._uiProg) return this._flushInterfaceFrameOnce(gameOverride)
      // A handler can replace the visible menu. Resolve each event against
      // the tree that resulted from its predecessor, preserving input order.
      const batch = { input: [], errors: [], commands: [] }
      let feedback = {}
      for (const event of events) {
        this._uiPendingFrame = { ...pending, events: [event] }
        this._flushInterfaceFrameOnce(gameOverride)
        feedback = JSON.parse(this._uiFeedback)
        for (const field of Object.keys(batch)) batch[field].push(...(feedback[field] ?? []))
      }
      this._uiFeedback = this._uiFeedbackOverride = JSON.stringify({ ...feedback, ...batch })
    } catch (error) {
      if (!this._uiBackup) throw error
      const current = this._uiLastFrame
      const report = this._restoreInterface(this._uiBackup, error)
      this._uiLastFrame = current
      this._uiPendingFrame = null
      this._uiDirty = true
      this._flushInterfaceFrameOnce(gameOverride)
      const packet = safeJsonParse(this._uiFeedback, {}) ?? {}
      this._uiFeedback = this._uiFeedbackOverride = JSON.stringify({
        ...packet, input: events.map(() => true), errors: [report.reason], rollback: report,
      })
    }
  }

  _flushInterfaceFrameOnce(gameOverride = null, validating = false) {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_ui_frame !== 'function' || !this._handle || !this._uiProg) return
    const pending = this._uiPendingFrame
    const parsed = pending ?? (this._uiDirty ? this._uiLastFrame : null)
    if (!parsed) return
    this._uiPendingFrame = null
    this._uiDirty = false
    const game = gameOverride ?? this._game
    const model = bindUiModel(parsed.model, game)
    const viewport = parsed.viewport || { size: [this._info.width, this._info.height] }
    const timeMs = Number.isFinite(parsed.timeMs) ? parsed.timeMs : (Number.isFinite(parsed.time) ? parsed.time : 0)
    const incomingEvents = pending
      ? (Array.isArray(parsed.events) ? parsed.events : (parsed.event ? [parsed.event] : []))
      : []
    const runJs = (semanticEvents, routeState) => {
      const locale = routeState?.locale || viewport?.locale || this._uiInfo?.locale || 'en'
      const strings = resolveLocaleStrings(this._uiInfo?.strings, locale)
      const res = this._uiProg({
        game: model,
        state: this._uiAppState,
        local: this._uiLocal,
        events: semanticEvents,
        strings,
        scroll: routeState?.scroll || {},
        viewport,
        timeMs,
        focus: routeState?.focus || '',
        hover: routeState?.hover || '',
        drag: routeState?.drag || '',
        over: routeState?.over || '',
        pointer: routeState?.pointer || [0, 0],
        rtl: routeState?.rtl ?? /^(he|ar|fa|ur|yi)(-|$)/.test(locale),
        reducedMotion: routeState?.reducedMotion ?? !!viewport.reducedMotion,
        soundCursor: null,
      })
      if (res.state && typeof res.state === 'object') this._uiAppState = res.state
      if (res.local && typeof res.local === 'object') this._uiLocal = res.local
      return res
    }
    const sendFrame = (payload) => {
      const enc = JSON.stringify({ ...payload, diegetic: parsed.diegetic ?? null })
      this._uiFeedback = withU8(e, enc, (ptr, len) =>
        callOutString(e, 'pe_gpu_ui_frame', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error', this._handle, [ptr, len], 8192, true)
      )
      // Keep the committed game model on the side that evaluates the
      // program. Only serialize it into the save when a snapshot is read.
      this._uiBoundModel = model
    }
    if (!this._uiMounted) {
      const initOut = runJs([], { locale: viewport?.locale, scroll: {}, focus: this._uiInfo?.focus ?? '' })
      if (validating && initOut.commands?.length) throw new Error('UI replacements cannot emit commands during mounting')
      sendFrame({
        pieces: initOut.tree,
        viewport,
        timeMs,
        windows: initOut.windows,
        commands: initOut.commands,
        state: this._uiAppState,
        local: this._uiLocal,
        opening: model.opening ?? null,
        readOpening: initOut.readOpening,
      })
      this._uiMounted = true
      if (!incomingEvents.length) return
    }
    let routed = { events: [], results: [], errors: [], scroll: {}, locale: viewport?.locale || 'en', focus: '' }
    if (typeof e.pe_gpu_ui_route_events === 'function') {
      const routeReq = JSON.stringify({ events: incomingEvents, viewport, timeMs })
      const rawRoute = withU8(e, routeReq, (ptr, len) =>
        callOutString(e, 'pe_gpu_ui_route_events', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error', this._handle, [ptr, len], 4096, true)
      )
      routed = safeJsonParse(rawRoute, routed) || routed
    }
    const stepOut = runJs(routed.events || [], routed)
    const retained = stepOut.reused && this._uiInfo?.retainedPieces
    sendFrame({
      pieces: retained ? undefined : stepOut.tree,
      reusePieces: retained || undefined,
      viewport,
      timeMs,
      windows: retained ? undefined : stepOut.windows,
      commands: stepOut.commands,
      state: this._uiAppState,
      local: this._uiLocal,
      inputResults: routed.results || [],
      errors: routed.errors || [],
      sourceEvents: routed.events ?? incomingEvents,
      opening: model.opening ?? null,
      readOpening: stepOut.readOpening,
    })
  }

  interface_frame(data) {
    const text = typeof data === 'string' ? data : JSON.stringify(data ?? {})
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_frame === 'function' && this._handle) {
      const parsed = safeJsonParse(text, null)
      const directPieces = parsed && (parsed.pieces !== undefined || parsed.roots !== undefined || parsed.piece !== undefined)
      if (directPieces) this._uiProg?.invalidate()
      if (!directPieces && parsed && this._uiProg) {
        // Store pending frame to be evaluated with live `game` in `draw()` or `interface_layer()`
        // (matching `origin/main:crates/render/src/ui.rs::Overlay::frame`).
        this._uiPendingFrame = parsed
        this._uiLastFrame = { model: parsed.model, viewport: parsed.viewport, diegetic: parsed.diegetic, timeMs: parsed.timeMs ?? parsed.time ?? 0, events: [] }
        this._uiDirty = true
        return
      }
      this._uiFeedback = withU8(e, text, (ptr, len) =>
        callOutString(e, 'pe_gpu_ui_frame', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error', this._handle, [ptr, len], 8192, true)
      )
      return
    }
    const parsed = safeJsonParse(text, {}) || {}
    this._uiState = { ...this._uiState, ...parsed }
    this._uiFeedback = JSON.stringify({ backend: 'wgpu', focus: '', commands: [], semantics: [] })
  }

  interface_tick(timeMs) {
    const t = Number(timeMs) || 0
    this._uiState.timeMs = t
    if (this._uiLastFrame) {
      this._uiLastFrame.timeMs = t
      this._uiDirty = true
    }
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_tick === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_ui_tick(this._handle, t))
    }
  }

  interface_feedback() {
    if (this._uiPendingFrame && this._game) this._flushInterfaceFrame(this._game)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_feedback === 'function' && this._handle) {
      const fb = callOutString(e, 'pe_gpu_ui_feedback', 'pe_gpu_ui_read_out', null, this._handle, [], 8192, false)
      if (fb) {
        this._uiFeedback = this._uiFeedbackOverride ?? fb
        this._uiFeedbackOverride = null
        return this._uiFeedback
      }
    }
    return this._uiFeedback
  }

  interface_snapshot() {
    if (this._uiPendingFrame && this._game) this._flushInterfaceFrame(this._game)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_snapshot === 'function' && this._handle) {
      const raw = callOutString(e, 'pe_gpu_ui_snapshot', 'pe_gpu_ui_read_out', null, this._handle, [], 4096, false)
      if (!this._uiProg || !this._uiBoundModel) return raw
      return JSON.stringify({ ...JSON.parse(raw), model: this._uiBoundModel })
    }
    return JSON.stringify(this._uiState)
  }

  interface_restore(data) {
    const text = typeof data === 'string' ? data : JSON.stringify(data ?? null)
    const parsed = safeJsonParse(text, null)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_restore === 'function' && this._handle) {
      const ok = withU8(e, text, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_ui_restore(this._handle, ptr, len))))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_gpu_ui_last_error', this._handle, 'Invalid interface snapshot'))
      if (parsed && typeof parsed === 'object') {
        if (parsed.state && typeof parsed.state === 'object') this._uiAppState = parsed.state
        if (parsed.local && typeof parsed.local === 'object') this._uiLocal = parsed.local
        if (this._uiProg) {
          this._uiPendingFrame = null
          this._uiFeedbackOverride = null
          this._uiProg.invalidate()
          this._uiBoundModel = parsed.model ?? {}
          this._uiLastFrame = {
            model: this._uiBoundModel,
            viewport: parsed.view ?? this._uiLastFrame?.viewport,
            timeMs: parsed.timeMs ?? 0,
            events: [],
          }
          this._uiDirty = true
          this._flushInterfaceFrame({})
        }
      }
      return
    }
    if (!parsed || typeof parsed !== 'object') throw new Error('Invalid interface snapshot')
    this._uiState = parsed
  }

  interface_close() {
    this._uiPack = null
    this._uiBackup = null
    this._uiFeedbackOverride = null
    this._uiInfo = null
    this._uiProg = null
    this._uiMounted = false
    this._uiAppState = {}
    this._uiLocal = {}
    this._uiPendingFrame = null
    this._uiLastFrame = null
    this._uiBoundModel = null
    this._uiDirty = false
    this._uiFeedback = null
    this._uiApart = false
    this._uiLayerDrawn = false
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_close === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_ui_close(this._handle))
    }
  }

  get interface_apart() {
    return this._uiApart
  }

  set interface_apart(on) {
    this._uiApart = Boolean(on)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_set_apart === 'function' && this._handle) {
      guardWasmCall(() => e.pe_gpu_ui_set_apart(this._handle, this._uiApart ? 1 : 0))
    }
  }

  interface_layer(game, _alpha = 1, show = true) {
    if (!this._uiPack) throw new Error('no UI loaded')
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    this._flushInterfaceFrame(game ?? this._game)
    const wantShow = Boolean(show)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_layer === 'function' && this._handle) {
      this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_ui_layer(h, wantShow ? 1 : 0, wantShow ? 1 : 0, ptr, words))
      if (wantShow) this._uiLayerDrawn = true
      return
    }
    if (wantShow) this._uiLayerDrawn = true
  }

  async interface_pixels() {
    if (!this._uiPack || !this._uiLayerDrawn) throw new Error('no interface layer drawn')
    const e = activeWasm?.exports
    let width = Math.max(1, this._info.width >>> 0)
    let height = Math.max(1, this._info.height >>> 0)
    let pitch = ((width * 4 + 255) >>> 8) << 8
    if (e && typeof e.pe_gpu_ui_layer_info === 'function' && this._handle) {
      const slot = allocBytes(e, 16, 16)
      try {
        const n = guardWasmCall(() => e.pe_gpu_ui_layer_info(this._handle, slot.ptr, 4) >>> 0)
        if (n >= 4) {
          const info = new Uint32Array(e.memory.buffer, slot.ptr, 4)
          if (info[0] > 0 && info[1] > 0) {
            width = info[0] >>> 0
            height = info[1] >>> 0
            pitch = info[2] >>> 0
          }
        }
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
    }
    const raw = await this._driver.flushReadbackById(UI_LAYER_READBACK_ID)
    if (!raw || raw.byteLength < pitch * height) throw new Error('no interface layer drawn')
    const out = new Uint8Array(width * height * 4)
    const rowBytes = width * 4
    // Interface layer renders to FMT_BGRA8UNORM (matching pe_render.UiOverlayPipelines); swap B/R -> premultiplied RGBA.
    for (let y = 0; y < height; y++) {
      const srcOff = y * pitch
      const dstOff = y * rowBytes
      for (let x = 0; x < rowBytes; x += 4) {
        out[dstOff + x] = raw[srcOff + x + 2]
        out[dstOff + x + 1] = raw[srcOff + x + 1]
        out[dstOff + x + 2] = raw[srcOff + x]
        out[dstOff + x + 3] = raw[srcOff + x + 3]
      }
    }
    return out
  }
  interface_tree(start = 0, limit = 64, hidden = false) {
    if (this._uiPendingFrame && this._game) this._flushInterfaceFrame(this._game)
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_tree === 'function' && this._handle) {
      return callOutString(e, 'pe_gpu_ui_tree', 'pe_gpu_ui_read_out', null, this._handle, [start >>> 0, limit >>> 0, hidden ? 1 : 0], 8192, false)
    }
    return JSON.stringify({ nodes: [] })
  }
  interface_item(data) {
    if (this._uiPendingFrame && this._game) this._flushInterfaceFrame(this._game)
    const text = typeof data === 'string' ? data : JSON.stringify(data ?? {})
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_item === 'function' && this._handle) {
      return withU8(e, text, (ptr, len) =>
        callOutString(e, 'pe_gpu_ui_item', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error', this._handle, [ptr, len], 4096, true)
      )
    }
    return JSON.stringify(null)
  }

  viewLayout() {
    const e = activeWasm?.exports
    if (this._scenePainter && this._handle && e?.pe_gpu_view_layout) {
      const layout = callOutString(e, 'pe_gpu_view_layout', 'pe_gpu_read_out', null, this._handle, [], 1024)
      if (layout) return layout
    }
    const display = [this._info.width, this._info.height]
    return JSON.stringify({
      split: false, display,
      views: [{ port: [0, 0, ...display], internal: this._dimensions(), generation: this._frameNumber }],
    })
  }

  _emptyArt1Foundation() {
    if (!Renderer._emptyArt1) {
      const bytes = new Uint8Array(20)
      new DataView(bytes.buffer).setUint32(0, 0x41525431, true)
      Renderer._emptyArt1 = { bytes, digest: blake3Hex(bytes) }
    }
    return Renderer._emptyArt1
  }

  _prewarmLevelPipelines(game, id, manifestText, baseBytes = null, coarseBytes = null, skyBytes = null) {
    const e = activeWasm?.exports
    if (
      !this._scenePainter ||
      !this._handle ||
      !e ||
      typeof e.pe_gpu_open_scene !== 'function' ||
      !this._device ||
      (typeof this._device.createRenderPipelineAsync !== 'function' &&
        typeof this._device.createComputePipelineAsync !== 'function')
    ) {
      return []
    }
    const rawText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
    const useRealBase = baseBytes && toU8(baseBytes).byteLength > 0
    let probeManifestText = rawText
    let probeBase
    if (useRealBase) {
      probeBase = toU8(baseBytes)
    } else {
      const scenery = safeJsonParse(rawText, null)
      if (!scenery || typeof scenery !== 'object') return []
      const art1 = this._emptyArt1Foundation()
      probeBase = art1.bytes
      probeManifestText = JSON.stringify({
        version: scenery.version ?? 1,
        pages: [{
          id: 0,
          name: 'foundation',
          digest: art1.digest,
          vertexCount: 0,
          indexCount: 0,
          visualVertices: 0,
          visualIndices: 0,
          visualBlocks: 0,
          clusterCount: 0,
          bytes: art1.bytes.byteLength,
          sphere: [0, 0, 0, 1],
          priority: 0,
          parts: [],
        }],
        materials: Array.isArray(scenery.materials) ? scenery.materials : [],
        proxies: [],
        lights: [],
        labels: {},
      })
    }

    const srcGame = (game && typeof game === 'object') ? game : this._game
    let probeGame = null
    let probeGameHandle = 0n
    if (srcGame && typeof srcGame.navigationCopy === 'function') {
      try {
        probeGame = srcGame.navigationCopy()
        probeGameHandle = probeGame?._handle || 0n
      } catch {
        probeGame = null
        probeGameHandle = 0n
      }
    }
    if (!probeGameHandle) {
      probeGameHandle = (srcGame && srcGame._handle) || this._gameHandle
    }
    if (!probeGameHandle) return []

    let probeGpu = 0n
    let probeHeaderSlot = null
    try {
      if (probeGame && typeof probeGame.levelStatus === 'function' && typeof probeGame.advance_profiled === 'function' && id) {
        const st = safeJsonParse(probeGame.levelStatus(), null)
        if (st && st.id !== id && st.pending && st.pending.to === id) {
          const curTick = typeof probeGame.tick === 'function' ? probeGame.tick() : 0
          const steps = Math.max(1, Math.min(64, (st.pending.at ?? (curTick + 1)) - curTick))
          for (let i = 0; i < steps; i++) {
            probeGame.advance_profiled(1)
            const nowSt = safeJsonParse(probeGame.levelStatus(), null)
            if (nowSt?.id === id) break
          }
        }
      }

      const w = Math.max(1, (this._info.width ?? 320) >>> 0)
      const h = Math.max(1, (this._info.height ?? 180) >>> 0)
      const rw = Math.max(1, (this._info.resolveWidth ?? w) >>> 0)
      const rh = Math.max(1, (this._info.resolveHeight ?? h) >>> 0)
      const optsJson = JSON.stringify({
        ...(this._info.openOptions || {}),
        tier: this._info.tier ?? (this._info.compact ? 'compact' : 'standard'),
        scale: this._info.scale ?? 1,
        output: this._info.outputRequested ?? 'sdr',
        displayRange: this._info.displayRange ?? 'unknown',
        extendedSurface: this._info.extendedSurface ?? true,
        preferredFormat: this._info.surfaceFormat ?? this._info.preferredFormat ?? 'bgra8unorm',
        antiAliasing: this._info.antiAliasing ?? 'tsr',
      })
      const coarseU8 = coarseBytes ? toU8(coarseBytes) : new Uint8Array(0)
      const skyU8 = skyBytes ? toU8(skyBytes) : new Uint8Array(0)

      probeHeaderSlot = allocBytes(e, HEADER_WORDS * 4, 16)
      probeGpu = withU8(e, probeManifestText, (sPtr, sLen) =>
        withU8(e, probeBase, (bPtr, bLen) =>
          withU8(e, coarseU8, (cPtr, cLen) =>
            withU8(e, skyU8, (kPtr, kLen) =>
              withU8(e, optsJson, (oPtr, oLen) =>
                guardWasmCall(() => e.pe_gpu_open_scene(
                  probeGameHandle,
                  sPtr, sLen,
                  bPtr, bLen,
                  cPtr, cLen,
                  kPtr, kLen,
                  w, h,
                  rw, rh,
                  this._info.compact ? 1 : 0,
                  (this._info.blockFormat ?? this._vFormat ?? 0) >>> 0,
                  BigInt(this._info.bindingLimit ?? 134217728n),
                  this._info.hasSurface ? 1 : 0,
                  oPtr, oLen,
                  probeHeaderSlot.ptr, HEADER_WORDS,
                ))
              )
            )
          )
        )
      )
      if (!probeGpu) return []
      return this._driver.scanAndPrewarmSessionHeader(probeGpu, probeHeaderSlot.ptr)
    } catch {
      return []
    } finally {
      if (probeGpu && typeof e.pe_gpu_close === 'function') {
        try { guardWasmCall(() => e.pe_gpu_close(probeGpu)) } catch {}
      }
      if (probeHeaderSlot) freeBytes(e, probeHeaderSlot.ptr, probeHeaderSlot.cap)
      if (probeGame) {
        try { probeGame.free() } catch {}
      }
    }
  }

  laterPipeline() {
    if (!this._scenePainter || !this._driver) return undefined
    const { exports: e } = requireWasm()
    if (typeof e.pe_gpu_later_pipeline !== 'function') return undefined
    const kind = guardWasmCall(() => e.pe_gpu_later_pipeline(this._handle)) >>> 0
    return kind === 0xffffffff ? undefined : kind
  }
  _prepareSurface(kind, compile) {
    if (this._stagedSurface || this.laterPipeline() !== kind) return
    const { exports: e } = requireWasm()
    const commands = this._driver.collectSurface(this._handle,
      (h, ptr, words) => e.pe_gpu_prepare_pipeline(h, kind, ptr, words), compile)
    this._stagedSurface = { kind, commands, handle: this._handle }
  }
  createPipeline(kind) {
    this._prepareSurface(kind, true)
  }
  admitPipeline(kind) {
    // On browsers without asynchronous pipelines compileLater admits just
    // one program synchronously, without a collection pass.
    if (!this._stagedSurface) this._prepareSurface(kind, false)
    const job = this._stagedSurface
    if (!job || job.kind !== kind) return
    this._stagedSurface = null
    if (!this._driver || job.handle !== this._handle) return
    const { exports: e } = requireWasm()
    this._driver.admitSurface(job.commands)
    guardWasmCall(() => e.pe_gpu_admit_pipeline(this._handle, kind))
  }
  levelPipelines(game, id, manifestText) {
    const promises = this._prewarmLevelPipelines(game, id, manifestText)
    if (!promises.length) return 0
    const token = this._warmNextToken++
    const job = { done: false }
    this._warmJobs.set(token, job)
    Promise.allSettled(promises).then(() => { job.done = true })
    return token
  }
  compiling(kinds) {
    if (!kinds) return false
    const job = this._warmJobs.get(kinds)
    if (!job) return false
    if (job.done) {
      this._warmJobs.delete(kinds)
      return false
    }
    return true
  }

  async prepareLevel(game, id, manifestText, base, coarse, sky) {
    const active = safeJsonParse(game.levelStatus(), null)
    if (!active) throw new Error('no level catalog')
    if (active.id !== id && active.pending?.to !== id) throw new Error('unrequested level')
    const dimensions = this._dimensions()
    if (this._live && this._streamKey && game._streamKey === this._streamKey) {
      return new PreparedLevel({ id, dimensions, streamKey: this._streamKey })
    }
    const promises = this._prewarmLevelPipelines(game, id, manifestText, base, coarse, sky)
    if (promises.length) {
      await Promise.allSettled(promises)
    }
    return new PreparedLevel({ id, dimensions, manifestText, base, coarse, sky })
  }
  commitLevel(game, prepared) {
    if (!prepared || prepared._freed || !prepared._meta) {
      prepared?.free?.()
      return false
    }
    const { id, dimensions, streamKey, manifestText, base, coarse, sky } = prepared._meta
    const active = safeJsonParse(game.levelStatus(), null)
    if (active?.id !== id || dimensions.some((v, i) => v !== this._dimensions()[i]) ||
        (streamKey && (streamKey !== this._streamKey || streamKey !== game._streamKey))) {
      prepared.free()
      throw new Error('staged level no longer matches the current frame')
    }
    if (game && typeof game === 'object') {
      this._game = game
      if (game._handle) this._gameHandle = game._handle
    }
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_replace_scene === 'function' && this._handle && this._gameHandle) {
      const gh = this._gameHandle
      if (streamKey) {
        prepared.free()
        if (!guardWasmCall(() => e.pe_gpu_relocate(this._handle, gh))) {
          throw new Error('failed to relocate streamed level')
        }
        this._driver.resetGpuTimings()
        this._stagedSurface = null
        return true
      }
      const mText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
      const ok = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        withU8(e, mText, (mp, ml) =>
          withU8(e, toU8(base), (bp, bl) =>
            withU8(e, toU8(coarse), (cp, cl) =>
              withU8(e, toU8(sky), (kp, kl) =>
                e.pe_gpu_replace_scene(h, gh, -1n, mp, ml, bp, bl, cp, cl, kp, kl, ptr, words)
              )
            )
          )
        )
      )
      prepared.free()
      if (!ok) {
        throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, 'commitLevel replace_scene failed'))
      }
      this._backgroundPacket = undefined
      this._detailPacket = undefined
      this._driver.resetGpuTimings()
      this._scenery = safeJsonParse(mText, this._scenery)
      this._streamKey = game._streamKey
      this._stagedSurface = null
      this.cellGeneration++
      return false
    }
    prepared.free()
    return false
  }

  cellPages(game) {
    const e = activeWasm?.exports
    const gh = game?._handle ?? this._gameHandle
    if (!this._scenePainter || !e || typeof e.pe_gpu_cell_pages !== 'function' || !this._handle || !gh) {
      return new Uint32Array(0)
    }
    return callOutU32(e, 'pe_gpu_cell_pages', this._handle, [gh], 64)
  }
  cellWants(game) {
    const e = activeWasm?.exports
    const gh = game?._handle ?? this._gameHandle
    if (!this._scenePainter || !e || typeof e.pe_gpu_cell_wants !== 'function' || !this._handle || !gh) {
      return JSON.stringify(null)
    }
    return callOutString(e, 'pe_gpu_cell_wants', 'pe_gpu_read_out', 'pe_gpu_last_error', this._handle, [gh], 16384)
  }
  cellWantsAt(game, x, y, z) {
    const e = activeWasm?.exports
    const gh = game?._handle ?? this._gameHandle
    if (!this._scenePainter || !e || typeof e.pe_gpu_cell_wants_at !== 'function' || !this._handle || !gh) {
      return JSON.stringify({ mode: 'inline', cells: [], pages: [] })
    }
    return callOutString(
      e, 'pe_gpu_cell_wants_at', 'pe_gpu_read_out', 'pe_gpu_last_error',
      this._handle, [gh, Number(x) || 0, Number(y) || 0, Number(z) || 0], 16384,
    )
  }
  cellData(payload) {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_cell_data !== 'function' || !this._handle) return
    const text = typeof payload === 'string' ? payload : decodePlayerText(toU8(payload))
    const ok = withU8(e, text, (pp, pl) => guardWasmCall(() => e.pe_gpu_cell_data(this._handle, pp, pl)) >>> 0)
    if (!ok) {
      throw new Error(readSessionError(e, 'pe_gpu_last_error', this._handle, 'cellData failed'))
    }
  }

  compileBatchProgress() { return this._driver.pipelineProgress() }
  pipelineCacheStats() { return this._driver.cacheStats() }
  flushAsyncPipelines() { return this._driver.flushAsyncPipelines() }
  flushReadbacks() { return this._driver.flushReadbacks() }
  flushErrorScopes() { return this._driver.flushErrorScopes() }
  getSeenOpcodes() { return this._driver.getSeenOpcodes() }

  free() {
    if (!this._handle) return
    const { exports: e } = requireWasm()
    this._presentedArmed = false
    if (this._presentedCopy?.buffer) {
      try { this._presentedCopy.buffer.destroy() } catch {}
      this._presentedCopy = null
    }
    this._warmJobs?.clear()
    this._stagedSurface = null
    this._driver.close()
    guardWasmCall(() => e.pe_gpu_close(this._handle))
    this._handle = 0n
    this._gameHandle = 0n
  }
}

export class PlanarRenderer extends Renderer {
  /**
   * Supports BOTH:
   * 1. Host worker signature: `PlanarRenderer.connect(canvas, compact, width, height)`
   * 2. Direct signature: `PlanarRenderer.connect(canvas, width, height, options)`
   */
  static async connect(canvas, a1, a2, a3, a4) {
    if (typeof a1 === 'boolean') {
      const compact = a1
      const width = (a2 ?? canvas?.width ?? 320) >>> 0
      const height = (a3 ?? canvas?.height ?? 180) >>> 0
      const options = (a4 && typeof a4 === 'object') ? { ...a4, mode: 'planar', compact } : { mode: 'planar', compact }
      return super.connect(canvas, width, height, options)
    }
    const width = (a1 ?? canvas?.width ?? 320) >>> 0
    const height = (a2 ?? canvas?.height ?? 180) >>> 0
    const options = (a3 && typeof a3 === 'object') ? { ...a3, mode: 'planar' } : { mode: 'planar' }
    return super.connect(canvas, width, height, options)
  }
}
// PlanarRenderer draws a single orthographic camera; `web/runtime.mjs` checks `renderer.viewLayout`.
PlanarRenderer.prototype.viewLayout = undefined

function fnv1aHex64(str) {
  let h1 = 0x811c9dc5 >>> 0
  let h2 = 0x01000193 >>> 0
  for (let i = 0; i < str.length; i++) {
    const c = str.charCodeAt(i)
    h1 = Math.imul(h1 ^ (c & 0xff), 0x01000193) >>> 0
    h2 = Math.imul(h2 ^ ((c >>> 8) & 0xff) ^ i, 0x01000193) >>> 0
  }
  return h1.toString(16).padStart(8, '0') + h2.toString(16).padStart(8, '0')
}

/**
 * Asynchronously compiles and instantiates a freestanding 0-import `scripts/game.wasm` module
 * produced by `packages/pe-script/src/game_scripts.blood::compile_game_wasm` (`pe.Frame` ABI).
 * Verifies zero host imports and exact `pe.shape()` parity against `player_bg.wasm`.
 */
export async function instantiateGameWasm(source) {
  let mod
  if (source instanceof WebAssembly.Module) {
    mod = source
  } else if (typeof Response !== 'undefined' && source instanceof Response) {
    if (typeof WebAssembly.compileStreaming === 'function') {
      try { mod = await WebAssembly.compileStreaming(source.clone()) }
      catch { mod = await WebAssembly.compile(await source.arrayBuffer()) }
    } else {
      mod = await WebAssembly.compile(await source.arrayBuffer())
    }
  } else if (source instanceof ArrayBuffer || ArrayBuffer.isView(source)) {
    mod = await WebAssembly.compile(source)
  } else {
    throw new TypeError('instantiateGameWasm expects a WebAssembly.Module, Response, ArrayBuffer, or TypedArray')
  }

  const imports = WebAssembly.Module.imports(mod)
  if (imports.length > 0) {
    throw new Error(`scripts/game.wasm must be 0-import freestanding Wasm32 (found ${imports.length} imports)`)
  }
  const instance = await WebAssembly.instantiate(mod, {})
  const gx = instance.exports
  if (typeof gx.pe_game_shape !== 'function' || typeof gx.pe_game_make !== 'function') {
    throw new Error('scripts/game.wasm is missing required pe_game_shape / pe_game_make exports')
  }

  const shape = BigInt(gx.pe_game_shape())
  const playerExports = activeWasm?.exports
  if (playerExports && typeof playerExports.pe_game_expected_shape === 'function') {
    const expected = BigInt(playerExports.pe_game_expected_shape())
    if (shape !== expected) {
      throw new Error(`scripts/game.wasm ABI shape mismatch (got ${shape}, expected ${expected})`)
    }
  }

  const abiVersion = typeof gx.pe_game_abi_version === 'function' ? (gx.pe_game_abi_version() >>> 0) : 1
  const behaviorCount = typeof gx.pe_game_behavior_count === 'function' ? (gx.pe_game_behavior_count() >>> 0) : 0

  const readBuf = (slot) => {
    if (!slot || typeof gx.pe_game_buf_len !== 'function' || typeof gx.pe_game_buf_byte !== 'function') {
      return new Uint8Array(0)
    }
    try {
      const len = gx.pe_game_buf_len(slot) >>> 0
      if (len && typeof gx.pe_game_buf_read === 'function') {
        const target = allocBytes(gx, len)
        try {
          if ((gx.pe_game_buf_read(slot, target.ptr, len) >>> 0) !== len) throw new Error('game.wasm buffer changed during read')
          return new Uint8Array(gx.memory.buffer, target.ptr, len).slice()
        } finally {
          freeBytes(gx, target.ptr, target.cap)
        }
      }
      const out = new Uint8Array(len)
      for (let i = 0; i < len; i++) out[i] = gx.pe_game_buf_byte(slot, i) & 0xff
      return out
    } finally {
      gx.pe_game_buf_drop?.(slot)
    }
  }

  const readBufText = (slot) => decodePlayerText(readBuf(slot))
  const aboutJson = typeof gx.pe_game_about === 'function' ? readBufText(gx.pe_game_about()) : '{}'

  return {
    module: mod,
    instance,
    exports: gx,
    shape,
    abiVersion,
    behaviorCount,
    aboutJson,
    readBuf,
    readBufText,
    make: () => BigInt(gx.pe_game_make()),
    makeWorld: (live) => (typeof gx.pe_game_make_world === 'function' ? (gx.pe_game_make_world(live) | 0) : 0),
    saveWorld: (live) => (typeof gx.pe_game_save_world === 'function' ? readBufText(gx.pe_game_save_world(live)) : '{}'),
    stepJson: typeof gx.pe_game_step_json === 'function'
      ? (live, reqJson) => withU8(gx, reqJson, (ptr, len) =>
          readBufText(gx.pe_game_step_json(live, ptr, len)))
      : null,
    copy: (live) => (typeof gx.pe_game_copy === 'function' ? BigInt(gx.pe_game_copy(live)) : 0n),
    drop: (live) => { if (live && typeof gx.pe_game_drop === 'function') gx.pe_game_drop(live) },
  }
}

// The freestanding world has a nullable, one-slot timing table. A WebAssembly
// exported function gives the callback its exact () -> i64 type on browsers
// without WebAssembly.Function. The player and all game modules keep zero
// imports. Only the profiler reads this clock.
function bindProfileClock(exports) {
  const table = exports?.pe_profile_clock
  if (!table || table.get(0)) return
  const now = () => BigInt(Math.round(performance.now() * 1e6))
  // (module (import "e" "t" (func $t (result i64))) (export "t" (func $t)))
  const type = new WebAssembly.Module(Uint8Array.from([
    0,97,115,109,1,0,0,0, 1,5,1,96,0,1,126, 2,7,1,1,101,1,116,0,0, 7,5,1,1,116,0,0,
  ]))
  const bridge = new WebAssembly.Instance(type, { e: { t: now } })
  table.set(0, bridge.exports.t)
}

export class Game {
  constructor(worldJson = '{}', codeBytes = new Uint8Array(), navTiles = null, existingHandle = 0n) {
    this._worldText = typeof worldJson === 'string' ? worldJson : JSON.stringify(worldJson ?? {})
    this._world = safeJsonParse(this._worldText, { game: {}, scene: { entities: [] } }) || { game: {}, scene: { entities: [] } }
    this._code = codeBytes instanceof Uint8Array ? codeBytes : new Uint8Array(codeBytes ?? 0)
    this._navTiles = navTiles instanceof Uint8Array ? navTiles : navTiles ? new Uint8Array(navTiles) : null
    this._handle = 0n
    this._gameWasm = null
    this._gameWasmLive = 0n
    this._programs = []
    this._programIndex = 0

    if (existingHandle) {
      this._handle = existingHandle
    } else if (activeWasm?.exports?.pe_game_open) {
      const e = activeWasm.exports
      this._handle = withU8(e, this._worldText, (wPtr, wLen) =>
        withU8(e, this._code, (cPtr, cLen) =>
          guardWasmCall(() => e.pe_game_open(wPtr, wLen, cPtr, cLen))
        )
      )
      if (!this._handle) throw new Error('Failed to open PsychoEngine project in Venom Wasm')
    }

    this._installNavigation()

    // Fallback state used only if `Game` is instantiated before `initSync` in standalone JS tests
    this._tick = 0
    this._ended = false
    this._seed = this._world.game?.seed ?? 1
    this._seat = 0
    this._controls = {}
    this._events = []
    this._receipts = []
    this._params = { ...(this._world.game?.params ?? {}) }
    this._paramPreviews = {}
    this._sequence = null
    this._progress = null
    this._edition = ''
    this._instrumented = false
    this._durations = []
    this._detailTicks = []
    this._guestSteps = []
    // Match Arc identity in the streamed catalog. A separately opened world
    // may use the same names and still refer to completely different bytes.
    this._streamKey = this._world.game?.play?.levels?.cells?.stream ? {} : null
    this._levelId = this._world.game?.scene ?? this._world.scene?.scene ?? 'default'
    this._levelSerial = 0
  }

  _installNavigation() {
    const e = activeWasm?.exports
    if (!this._handle || !this._navTiles?.byteLength || !e?.pe_game_install_navigation) return
    withU8(e, this._navTiles, (ptr, len) =>
      guardWasmCall(() => e.pe_game_install_navigation(this._handle, ptr, len)))
  }

  static with_navigation(worldJson, codeBytes, navTiles) {
    return new Game(worldJson, codeBytes, navTiles)
  }

  _wasm() {
    if (!this._handle) return null
    const e = activeWasm?.exports
    return e && typeof e.pe_game_tick === 'function' ? e : null
  }

  tick() {
    const e = this._wasm()
    if (e) return guardWasmCall(() => e.pe_game_tick(this._handle) >>> 0)
    return this._tick
  }
  ended() {
    const e = this._wasm()
    if (e) return (guardWasmCall(() => e.pe_game_ended(this._handle) >>> 0)) !== 0
    return this._ended
  }
  seat() {
    const e = this._wasm()
    if (e) return guardWasmCall(() => e.pe_game_seat(this._handle) >>> 0)
    return this._seat
  }
  edition() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_edition', 'pe_game_edition', null, this._handle, [], 128, false)
    return this._edition
  }
  horizon() {
    const e = this._wasm()
    if (e) return guardWasmCall(() => e.pe_game_horizon(this._handle) >>> 0)
    return this._tick
  }
  nearest(tick) {
    const e = this._wasm()
    if (e) return guardWasmCall(() => e.pe_game_nearest(this._handle, Math.max(0, tick | 0) >>> 0) >>> 0)
    return Math.max(0, Math.min(this._tick, tick | 0))
  }
  instrument(enabled) {
    this._collectTicks()
    this._instrumented = Boolean(enabled)
    this._configureProfile(false)
  }

  _configureProfile(timing) {
    const e = this._wasm()
    if (!e?.pe_game_profile) return
    const flags = Number(this._instrumented) | (timing ? 2 : 0)
    if (this._profileHandle === this._handle && this._profileFlags === flags) return
    if (flags) bindProfileClock(e)
    guardWasmCall(() => e.pe_game_profile(this._handle, flags))
    this._profileHandle = this._handle
    this._profileFlags = flags
  }

  _callGuestStep(reqJson) {
    if (!this._instrumented) return this._gameWasm.stepJson(this._gameWasmLive, reqJson)
    const start = performance.now()
    const result = this._gameWasm.stepJson(this._gameWasmLive, reqJson)
    const end = performance.now()
    const context = JSON.parse(reqJson)
    const call = context.call ?? context
    const phase = typeof call.mode === 'number' ? [null, 'step', 'reload', 'destroy'][call.mode] : (call.mode || 'step')
    if (!phase) return result // Guest lifecycle and state transfer are outside the frame.
    const tick = call.tick + (!context.call && context.ticks ? 1 : 0)
    // ABI 2 numbers behavior modules in ascending order of their SDK names.
    // A module index of zero always denotes the world.
    if (!this._profileModules) {
      const sdk = this._world.game?.play?.sdk ?? {}
      this._profileModules = ['world', ...Object.keys(sdk.behaviors ?? {}).sort()]
    }
    const module = typeof call.module === 'number' ? this._profileModules[call.module] :
      (call.module?.name || call.module || 'world')
    if (this._guestSteps.length < 4096) this._guestSteps.push({ start, end, tick, module, phase })
    return result
  }

  _collectTicks() {
    const e = this._wasm()
    if (!e?.pe_game_take_tick_spans || !this._profileHandle) return
    const slot = allocBytes(e, 384 * 8 * 8)
    try {
      const n = guardWasmCall(() => e.pe_game_take_tick_spans(this._handle, slot.ptr, 384 * 8))
      if (n > 384 * 8 || n % 8) throw new Error('Invalid simulation profiling interval')
      const values = new Float64Array(e.memory.buffer, slot.ptr, n)
      for (let i = 0; i < n; i += 8) {
        const tick = values[i]
        const row = values.subarray(i + 1, i + 8)
        // Guest calls use the same monotonic origin as the phase clock. They
        // run across the Wasm boundary, before the final committed pass.
        for (const guest of this._guestSteps || []) {
          if (guest.tick !== tick || guest.end > row[3]) continue
          row[0] = Math.min(row[0], guest.start)
          row[1] = Math.min(row[1], guest.start)
          row[2] = Math.max(row[2], guest.end)
        }
        if (this._instrumented && this._detailTicks.length < 384 * 8) this._detailTicks.push(tick, ...row)
        this._lastTiming = row.slice()
        if (this._durations.length < 384 * 7) {
          const [a, b, c, d, f, g, h] = row
          this._durations.push(tick, h-a, c-b, d-a, f-d, g-f, h-g)
        }
      }
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }

  attachGameWasm(compiled) {
    if (!compiled || typeof compiled.make !== 'function') {
      throw new Error('attachGameWasm requires a compiled module from instantiateGameWasm()')
    }
    if (compiled.abiVersion === 2 && (!compiled.stepJson || !this._wasm()?.pe_game_wasm_prepare_step ||
        !this._wasm()?.pe_game_wasm_commit_step)) {
      throw new Error('This player and game.wasm must support typed script calls')
    }
    const live = compiled.make()
    if (!live) throw new Error('scripts/game.wasm pe_game_make() returned null handle')
    const rc = compiled.makeWorld(live)
    if (rc < 0) {
      compiled.drop(live)
      throw new Error(`scripts/game.wasm pe_game_make_world() failed (${rc})`)
    }
    const initState = compiled.saveWorld(live) || '{}'
    const e = this._wasm()
    let infoJson = JSON.stringify({
      attached: true,
      shape: String(compiled.shape),
      abiVersion: compiled.abiVersion,
      behaviorCount: compiled.behaviorCount,
      about: safeJsonParse(compiled.aboutJson, {}),
    })
    if (e && typeof e.pe_game_attach_wasm === 'function') {
      try {
        infoJson = withU8(e, compiled.aboutJson || '{}', (ap, al) =>
          withU8(e, initState, (sp, sl) =>
            callOutString(
              e, 'pe_game_attach_wasm', 'pe_game_read_out', 'pe_game_last_error',
              this._handle, [compiled.shape, compiled.abiVersion >>> 0, compiled.behaviorCount >>> 0, ap, al, sp, sl], 4096, true,
            )
          )
        )
      } catch (err) {
        compiled.drop(live)
        throw err
      }
    }
    this._forgetPrograms()
    if (this._gameWasm && this._gameWasmLive) this._gameWasm.drop(this._gameWasmLive)
    this._gameWasm = compiled
    this._gameWasmLive = live
    return infoJson
  }

  wasmInfo() {
    const e = this._wasm()
    if (e && typeof e.pe_game_wasm_info === 'function') {
      return callOutString(e, 'pe_game_wasm_info', 'pe_game_read_out', null, this._handle, [], 4096, false)
    }
    return JSON.stringify({
      attached: Boolean(this._gameWasm),
      shape: this._gameWasm ? String(this._gameWasm.shape) : '0',
      abiVersion: this._gameWasm?.abiVersion ?? 0,
      behaviorCount: this._gameWasm?.behaviorCount ?? 0,
    })
  }

  advance(ticks = 1) {
    const n = Math.max(0, ticks | 0)
    const e = this._wasm()
    if (e) {
      if (this._gameWasm && this._gameWasmLive && this._gameWasm.stepJson &&
          typeof e.pe_game_wasm_prepare_step === 'function' && typeof e.pe_game_wasm_commit_step === 'function') {
        if (this._gameWasm.abiVersion === 2) {
          const target = this.tick() + n
          while (this.tick() < target && !this.ended()) {
            const before = this.tick()
            // A tick may contain multiple guest hooks and queries. Only a
            // completed packet sequence commits the simulation on the host.
            for (;;) {
              const request = callOutString(e, 'pe_game_wasm_prepare_step', 'pe_game_read_out', 'pe_game_last_error', this._handle, [1], 8192, true)
              if (request === '{}') break
              const reply = this._callGuestStep(request)
              const result = withU8(e, reply, (ptr, len) =>
                Number(guardWasmCall(() => e.pe_game_wasm_commit_step(this._handle, ptr, len))))
              if (result < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'compiled game.wasm step failed'))
            }
            this._setProgramAt(this.tick())
            if (this.tick() <= before && !this.ended()) throw new Error('Script tick made no progress')
          }
          return this.tick()
        }
        const reqJson = callOutString(e, 'pe_game_wasm_prepare_step', 'pe_game_read_out', 'pe_game_last_error', this._handle, [n >>> 0], 8192, true)
        const replyJson = this._callGuestStep(reqJson)
        const ret = withU8(e, replyJson, (rp, rl) => Number(guardWasmCall(() => e.pe_game_wasm_commit_step(this._handle, rp, rl))))
        if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'compiled game.wasm step failed'))
        return ret >>> 0
      }
      const ret = Number(guardWasmCall(() => e.pe_game_advance(this._handle, n >>> 0)))
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'advance failed'))
      this._setProgramAt(ret)
      if (this._gameWasm && this._gameWasmLive && typeof e.pe_game_wasm_sync_state === 'function') {
        const stateJson = this._gameWasm.saveWorld(this._gameWasmLive)
        if (stateJson) {
          withU8(e, stateJson, (sp, sl) => guardWasmCall(() => e.pe_game_wasm_sync_state(this._handle, sp, sl)))
        }
      }
      return ret >>> 0
    }
    if (!this._ended) this._tick += n
    return this._tick
  }

  advance_profiled(n = 1) {
    this._configureProfile(true)
    try {
      return this.advance(Math.min(30, Math.max(0, n | 0)))
    } finally {
      this._configureProfile(false)
    }
  }
  advanceLevelsProfiled(n = 1) {
    this._configureProfile(true)
    try {
      return this._advanceProfiledLevels(n)
    } finally {
      this._configureProfile(false)
    }
  }
  _advanceProfiledLevels(n) {
    const req = Math.min(30, Math.max(0, n | 0))
    const e = this._wasm()
    if (e && typeof e.pe_game_advance_levels_profiled === 'function' && !(this._gameWasm && this._gameWasmLive)) {
      const ret = Number(guardWasmCall(() => e.pe_game_advance_levels_profiled(this._handle, req >>> 0)))
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'advanceLevelsProfiled failed'))
      return ret >>> 0
    }
    const before = this.tick()
    this.advance(req)
    return this.tick() - before
  }

  controls(text) {
    const str = typeof text === 'string' ? text : JSON.stringify(text ?? {})
    const e = this._wasm()
    if (e) {
      const ret = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_controls(this._handle, ptr, len))))
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'controls failed'))
      this._dropAbandonedPrograms()
      return ret >>> 0
    }
    this._controls = safeJsonParse(str, {}) || {}
    return this._tick + 1
  }

  command(text) {
    const str = typeof text === 'string' ? text : JSON.stringify(text ?? {})
    const e = this._wasm()
    if (e) {
      const ret = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_command(this._handle, ptr, len))))
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'command failed'))
      this._dropAbandonedPrograms()
      return ret >>> 0
    }
    const cmd = safeJsonParse(str, null)
    if (cmd) this._events.push({ tick: this._tick, kind: 'command', detail: JSON.stringify(cmd) })
    return this._tick + 1
  }

  digest() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_digest', 'pe_game_read_out', null, this._handle, [], 128, false)
    const payload = `${this._seed}:${this._seat}:${this._tick}:${this._levelId}:${JSON.stringify(this._controls)}:${JSON.stringify(this._params)}`
    if (activeWasm?.exports?.pe_codec_blake3_hex) return blake3Hex(payload).slice(0, 16)
    return fnv1aHex64(payload)
  }

  status() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_status', 'pe_game_read_out', null, this._handle, [], 1024, false)
    return JSON.stringify({
      tick: this._tick,
      ended: this._ended,
      seed: this._seed,
      seat: this._seat,
      digest: this.digest(),
      simulation: { runtime: 'venom-wasm32', tickRate: 60, plugins: COMPILED_PLUGIN_COUNT },
    })
  }

  _uiModel() {
    const e = this._wasm()
    if (typeof e?.pe_game_ui_model === 'function') {
      return callOutString(e, 'pe_game_ui_model', 'pe_game_read_out', null, this._handle, [], 2048, false)
    }
    return this.hud()
  }

  hud() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_hud', 'pe_game_read_out', null, this._handle, [], 2048, false)
    const cam = this._defaultCamera()
    return JSON.stringify({
      tick: this._tick,
      ended: this._ended,
      digest: this.digest(),
      play: { camera: cam, controls: this._controls },
    })
  }

  events(from = 0) {
    const idx = Math.max(0, from | 0)
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_events', 'pe_game_read_out', null, this._handle, [idx >>> 0], 4096, false)
    return JSON.stringify(this._events.slice(idx))
  }

  receipts() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_receipts', 'pe_game_read_out', null, this._handle, [], 2048, false)
    return JSON.stringify(this._receipts)
  }
  ledger() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_ledger', 'pe_game_read_out', null, this._handle, [], 16384, false)
    return JSON.stringify({ tick: this._tick, inputs: [] })
  }
  playState() {
    const e = this._wasm()
    if (e && typeof e.pe_game_play_state === 'function') {
      return callOutString(e, 'pe_game_play_state', 'pe_game_read_out', null, this._handle, [], 4096, false)
    }
    const led = safeJsonParse(this.ledger(), null)
    return JSON.stringify(led?.play?.state ?? {})
  }
  terrain() {
    const e = this._wasm()
    if (e) return callOutF32(e, 'pe_game_terrain', 'pe_game_terrain_read', this._handle, [], 66049)
    return new Float32Array(0)
  }
  last_tick() {
    this._collectTicks()
    return this._lastTiming?.slice() || new Float64Array(7)
  }
  timings() {
    this._collectTicks()
    const out = Float32Array.from(this._durations)
    this._durations.length = 0
    return out
  }
  tick_spans() {
    this._collectTicks()
    const out = Float64Array.from(this._detailTicks)
    this._detailTicks.length = 0
    return out
  }
  metric_samples() {
    this._collectTicks()
    const e = this._wasm()
    if (!e?.pe_game_metric_samples) return JSON.stringify({ enabled: false, rows: [], unavailable: 'No performance sampler in this player' })
    const packet = callOutString(e, 'pe_game_metric_samples', 'pe_game_read_out', null, this._handle, [], 8192)
    if (!this._guestSteps.length) return packet
    const stats = JSON.parse(packet)
    const pending = this._guestSteps.splice(0)
    // Match only committed calls. Preparation retries and rejected ticks
    // never become samples, even if a guest ran successfully first.
    const starts = new Map()
    for (const row of stats.rows) {
      if (row.kind !== 'module') {
        if (starts.has(row.call) && row.timeBasis === 'invocation start') row.at = starts.get(row.call)
        continue
      }
      const at = pending.findIndex(item => item.tick === row.tick && item.module === row.module && item.phase === row.phase)
      if (at < 0) continue
      const [{ start, end }] = pending.splice(at, 1)
      row.at = start
      starts.set(row.call, start)
      row.value = row.selfMs = end - start
      row.costs ??= {}
      row.costs.vm = { ...row.costs.vm, guest: row.value }
    }
    return JSON.stringify(stats)
  }
  budgetTelemetry() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_budget_telemetry', 'pe_game_read_out', null, this._handle, [], 2048, false)
    return JSON.stringify({ tick: this._tick, entities: this._world.scene?.entities?.length ?? 0 })
  }

  /** Renders `frames` of 48 kHz interleaved stereo Float32 PCM from the game's live `packages/sound` mixer. */
  renderAudio(frames = 800) {
    const n = Math.max(0, frames | 0)
    const e = this._wasm()
    if (e && typeof e.pe_game_audio_render === 'function') {
      return callOutF32(e, 'pe_game_audio_render', 'pe_game_audio_read', this._handle, [n >>> 0], Math.max(64, n * 2))
    }
    return new Float32Array(n * 2)
  }

  _defaultCamera() {
    const entities = this._world.scene?.entities ?? []
    const cam = entities.find((ent) => ent?.components?.Camera)
    if (cam) {
      return {
        eye: cam.components.Transform?.translation ?? [0, 4, 10],
        target: cam.components.Camera.target ?? [0, 0, 0],
        fov: cam.components.Camera.fov ?? 60,
        roll: 0,
        cut: false,
      }
    }
    return { eye: [0, 4, 10], target: [0, 0, 0], fov: 60, roll: 0, cut: false }
  }

  game_camera(alpha = 1) {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_camera', 'pe_game_read_out', null, this._handle, [Number(alpha) || 0], 1024, false)
    return JSON.stringify(this._defaultCamera())
  }
  game_views(alpha = 1, width = 320, height = 180) {
    const e = this._wasm()
    if (!e?.pe_game_views || this._sequence) return '[]'
    return callOutString(e, 'pe_game_views', 'pe_game_read_out', null, this._handle,
      [Number(alpha) || 0, width >>> 0, height >>> 0], 1024)
  }
  game_render_targets(alpha = 1) {
    const e = this._wasm()
    if (!e?.pe_game_render_targets) return '{}'
    return callOutString(e, 'pe_game_render_targets', 'pe_game_read_out', null, this._handle, [Number(alpha) || 0])
  }
  missed_cuts(shownTick = -1) {
    const e = this._wasm()
    if (!e?.pe_game_missed_cuts || this._sequence) return ''
    return callOutString(e, 'pe_game_missed_cuts', 'pe_game_read_out', null, this._handle, [Math.max(0, shownTick) >>> 0], 128)
  }
  motion_sample(ids = '[]', alpha = 1) {
    const text = typeof ids === 'string' ? ids : JSON.stringify(ids ?? [])
    const e = this._wasm()
    if (e) {
      return withU8(e, text, (ptr, len) =>
        callOutString(e, 'pe_game_motion_sample', 'pe_game_read_out', 'pe_game_last_error', this._handle, [ptr, len, Number(alpha) || 0], 4096, true)
      )
    }
    return JSON.stringify({ tick: this._tick, actors: {} })
  }

  bindings(layoutJson = '{}', overridesJson = '{}') {
    const e = this._wasm()
    if (e) {
      return withU8(e, String(layoutJson ?? '{}'), (lPtr, lLen) =>
        withU8(e, String(overridesJson ?? '{}'), (rPtr, rLen) =>
          callOutString(e, 'pe_game_bindings', 'pe_game_read_out', 'pe_game_last_error', this._handle, [lPtr, lLen, rPtr, rLen], 4096, true)
        )
      )
    }
    const layout = safeJsonParse(layoutJson, {}) || {}
    const remap = safeJsonParse(overridesJson, {}) || {}
    return JSON.stringify({ layout, remap, bindings: [] })
  }

  takeProgress() {
    const e = this._wasm()
    if (e) {
      const cap = 4096
      const slot = allocBytes(e, cap, 16)
      let ret
      try {
        ret = Number(guardWasmCall(() => e.pe_game_take_progress(this._handle, slot.ptr, cap)))
        if (ret < 0) return null
        if (ret <= cap) return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, ret))
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
      return readCachedString(e, 'pe_game_read_out', this._handle, ret)
    }
    const p = this._progress
    this._progress = null
    return p
  }

  offerProgress(docJson) {
    const text = typeof docJson === 'string' ? docJson : JSON.stringify(docJson ?? null)
    const e = this._wasm()
    if (e) {
      const ok = withU8(e, text, (ptr, len) => Number(guardWasmCall(() => e.pe_game_offer_progress(this._handle, ptr, len))))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid progress document'))
      return
    }
    const doc = safeJsonParse(text, null)
    if (!doc || typeof doc !== 'object') throw new Error('Invalid progress document')
    this._progress = JSON.stringify(doc)
  }

  levelHeader() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_level_header', 'pe_game_read_out', null, this._handle, [], 2048, false)
    const entities = this._world.scene?.entities ?? []
    return JSON.stringify({
      scene: this._levelId,
      ids: entities.map((ent) => ent.id),
      environment: this._world.game?.environment ?? {},
    })
  }

  levelStatus() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_level_status', 'pe_game_read_out', null, this._handle, [], 512, false)
    return JSON.stringify({
      id: this._levelId,
      serial: this._levelSerial,
      pending: null,
      cancelling: false,
      last: null,
      cell: null,
    })
  }

  levelFlags() {
    const e = this._wasm()
    if (e && typeof e.pe_game_level_flags === 'function') {
      return guardWasmCall(() => e.pe_game_level_flags(this._handle) >>> 0)
    }
    return this._ended ? 4 : 0
  }
  prepareLevel() {
    const e = this._wasm()
    if (e && typeof e.pe_game_prepare_level === 'function') {
      guardWasmCall(() => e.pe_game_prepare_level(this._handle))
    }
  }

  navigationCopy() {
    const e = this._wasm()
    if (e && typeof e.pe_game_clone === 'function') {
      const cloned = guardWasmCall(() => e.pe_game_clone(this._handle))
      if (cloned) {
        const copy = new Game(this._worldText, this._code, this._navTiles, cloned)
        copy._streamKey = this._streamKey
        if (this._gameWasm && this._gameWasmLive) {
          const liveCopy = this._gameWasm.copy(this._gameWasmLive)
          if (liveCopy) {
            copy._gameWasm = this._gameWasm
            copy._gameWasmLive = liveCopy
          }
        }
        copy._programIndex = this._programIndex
        copy._edition = this._edition
        copy._programs = this._programs.map((p, index) => ({
          ...p, live: index === this._programIndex ? copy._gameWasmLive : p.guest ? p.guest.copy(p.live) : 0n,
        }))
        return copy
      }
    }
    const copy = new Game(this._worldText, this._code, this._navTiles)
    copy._streamKey = this._streamKey
    copy._tick = this._tick
    copy._ended = this._ended
    copy._seed = this._seed
    copy._seat = this._seat
    copy._controls = { ...this._controls }
    copy._params = { ...this._params }
    copy._paramPreviews = { ...this._paramPreviews }
    copy._levelId = this._levelId
    copy._levelSerial = this._levelSerial
    copy._edition = this._edition
    return copy
  }

  reset(seed, seat) {
    const e = this._wasm()
    if (e) {
      const hasSeed = Number.isInteger(seed) ? 1 : 0
      const hasSeat = Number.isInteger(seat) ? 1 : 0
      const ok = Number(guardWasmCall(() => e.pe_game_reset(this._handle, hasSeed, hasSeed ? (seed >>> 0) : 0, hasSeat, hasSeat ? (seat & 255) : 0)))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'reset failed'))
      this._installNavigation()
      this._forgetPrograms()
      if (this._gameWasm) {
        if (this._gameWasmLive) this._gameWasm.drop(this._gameWasmLive)
        const nextLive = this._gameWasm.make()
        if (nextLive) {
          this._gameWasm.makeWorld(nextLive)
          this._gameWasmLive = nextLive
          if (typeof e.pe_game_wasm_sync_state === 'function') {
            const stateJson = this._gameWasm.saveWorld(nextLive)
            if (stateJson) {
              withU8(e, stateJson, (sp, sl) => guardWasmCall(() => e.pe_game_wasm_sync_state(this._handle, sp, sl)))
            }
          }
        }
      }
      return
    }
    if (Number.isInteger(seed)) this._seed = seed
    if (Number.isInteger(seat)) this._seat = seat
    this._tick = 0
    this._ended = false
    this._controls = {}
    this._events = []
  }

  seek(tick) {
    const t = Math.max(0, tick | 0)
    const e = this._wasm()
    if (e) {
      const at = this._gameWasm?.abiVersion === 2 ? this.nearest(t) : t
      const ret = Number(guardWasmCall(() => e.pe_game_seek(this._handle, at >>> 0)))
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'seek failed'))
      this._setProgramAt(ret)
      if (this._gameWasm?.abiVersion === 2 && t > ret) return this.advance(t - ret)
      return ret >>> 0
    }
    this._tick = t
    return t
  }

  save() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_save', 'pe_game_read_out', null, this._handle, [], 8192, false)
    return JSON.stringify({
      version: 1,
      seed: this._seed,
      seat: this._seat,
      ticks: this._tick,
      level: this._levelId,
      params: this._params,
      inputs: [],
    })
  }

  restore(text) {
    const str = typeof text === 'string' ? text : JSON.stringify(text ?? null)
    const e = this._wasm()
    if (e) {
      if (this._gameWasm?.abiVersion === 2) return this._restoreTyped(str, false)
      const ok = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_restore(this._handle, ptr, len))))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid save record'))
      if (this._programs.length) this._restoredProgram(this._epochCount(str))
      return
    }
    const rec = safeJsonParse(str, null)
    if (!rec || typeof rec !== 'object') throw new Error('Invalid save record')
    if (Number.isInteger(rec.seed)) this._seed = rec.seed
    if (Number.isInteger(rec.seat)) this._seat = rec.seat
    if (Number.isInteger(rec.ticks ?? rec.tick)) this._tick = Math.max(0, rec.ticks ?? rec.tick)
    if (typeof rec.level === 'string') this._levelId = rec.level
    if (rec.params && typeof rec.params === 'object') this._params = { ...rec.params }
  }

  resume(saved) {
    if (typeof saved === 'string') {
      this.restore(saved)
    } else if (saved instanceof Uint8Array || ArrayBuffer.isView(saved)) {
      const obj = safeJsonParse(decodePlayerText(saved), null)
      if (obj?.record) this.restore(obj.record)
    }
  }

  keep() {
    const record = this.save()
    return {
      record: () => record,
      state: (build = '') => getEncoder().encode(JSON.stringify({ build, record })),
      free() {},
    }
  }

  restoreParts(partsJson) {
    const str = typeof partsJson === 'string' ? partsJson : JSON.stringify(partsJson ?? [])
    const e = this._wasm()
    if (e && typeof e.pe_game_restore_parts === 'function') {
      if (this._gameWasm?.abiVersion === 2) return this._restoreTyped(str, true)
      const ok = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_restore_parts(this._handle, ptr, len))))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid recording parts'))
      if (this._programs.length) this._restoredProgram(this._epochCount(str))
      return
    }
    const list = safeJsonParse(str, null)
    if (!Array.isArray(list) || list.length === 0) throw new Error('Invalid recording parts')
    this.restore(list[list.length - 1])
  }

  _restoreTyped(str, parts) {
    const replay = this.beginSave(str, undefined, undefined, parts)
    try {
      while (!replay.advance(120)) { /* retain the same verification as chunked playback */ }
      this.finishSave(replay)
    } finally {
      replay.free()
    }
  }

  beginSave(recordText, _stateBytes, _build, parts = false) {
    const str = typeof recordText === 'string' ? recordText : JSON.stringify(recordText ?? null)
    const e = this._wasm()
    if (e && typeof e.pe_game_replay_open === 'function') {
      const openReplay = parts ? e.pe_game_replay_open_parts : e.pe_game_replay_open
      const rHandle = withU8(e, str, (ptr, len) => guardWasmCall(() => openReplay(this._handle, ptr, len)))
      const game = this
      if (!rHandle) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid save record'))
      let open = true
      const readProgress = () => {
        if (!open) return [0, 0]
        const slot = allocBytes(e, 8, 16)
        try {
          guardWasmCall(() => e.pe_game_replay_progress(rHandle, slot.ptr, 2))
          const u = new Uint32Array(e.memory.buffer, slot.ptr, 2)
          return [u[0], u[1]]
        } finally {
          freeBytes(e, slot.ptr, slot.cap)
        }
      }
      return {
        _replayHandle: rHandle,
        _epochCount: this._programs.length ? this._epochCount(str) : 0,
        _recordText: str,
        _consumed: false,
        advance(maxTicksOrMs = 120) {
          if (!open) return true
          const budget = Math.max(1, Number.isFinite(maxTicksOrMs) ? (maxTicksOrMs | 0) : 120)
          if (game._gameWasm?.abiVersion === 2) {
            for (let tick = 0; tick < budget; tick++) {
              let reply = ''
              for (;;) {
                const request = withU8(e, reply, (ptr, len) =>
                  callOutString(e, 'pe_game_wasm_replay', 'pe_game_read_out', 'pe_game_last_error',
                    game._handle, [rHandle, ptr, len], 8192, true))
                if (request === 'null') return true
                if (request === '{}') break
                if (game._programs.length) {
                  const at = Math.max(0, (JSON.parse(request).call.tick >>> 0) - 1)
                  const program = game._programs[game._programAt(at, this._epochCount)]
                  reply = program.guest.stepJson(program.live, request)
                } else {
                  reply = game._callGuestStep(request)
                }
              }
            }
            return false
          }
          const done = Number(guardWasmCall(() => e.pe_game_replay_advance(rHandle, budget >>> 0)))
          if (done < 0) throw new Error('Replay advance failed')
          return done === 1
        },
        tick: () => readProgress()[0],
        ticks: () => readProgress()[1],
        free() {
          if (!open) return
          open = false
          if (!this._consumed) guardWasmCall(() => e.pe_game_replay_close(rHandle))
        },
      }
    }
    const rec = safeJsonParse(str, null)
    if (!rec || typeof rec !== 'object') throw new Error('Invalid save record')
    const targetTick = Math.max(0, (rec.ticks ?? rec.tick) | 0)
    let curTick = 0
    return {
      _recordText: str,
      advance: (_ms) => { curTick = targetTick; return true },
      tick: () => curTick,
      ticks: () => targetTick,
      free() {},
    }
  }

  finishSave(replay) {
    const e = this._wasm()
    if (replay?._replayHandle && !replay._consumed && e && typeof e.pe_game_replay_finish === 'function') {
      replay._consumed = true
      const ok = Number(guardWasmCall(() => e.pe_game_replay_finish(this._handle, replay._replayHandle)))
      if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Replay verification failed'))
      this._restoredProgram(replay._epochCount)
      return
    }
    if (replay?._recordText) this.restore(replay._recordText)
    replay?.free?.()
  }

  params() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_params', 'pe_game_read_out', null, this._handle, [], 1024, false)
    return JSON.stringify(this._params)
  }

  describe_params() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_describe_params', 'pe_game_read_out', null, this._handle, [], 2048, false)
    const entries = {}
    for (const [k, v] of Object.entries(this._params)) {
      entries[k] = k in this._paramPreviews
        ? { value: this._paramPreviews[k], source: 'preview' }
        : { value: v, source: 'default' }
    }
    return JSON.stringify({ params: entries })
  }

  set_param(name, valueJson) {
    const e = this._wasm()
    if (e) {
      const ret = withU8(e, String(name), (nPtr, nLen) =>
        withU8(e, String(valueJson), (vPtr, vLen) =>
          Number(guardWasmCall(() => e.pe_game_set_param(this._handle, nPtr, nLen, vPtr, vLen)))
        )
      )
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'set_param failed'))
      return ret >>> 0
    }
    this._params[name] = JSON.parse(valueJson)
    return this._tick
  }

  set_param_preview(name, valueJson) {
    const e = this._wasm()
    if (e) {
      const ret = withU8(e, String(name), (nPtr, nLen) =>
        withU8(e, String(valueJson), (vPtr, vLen) =>
          Number(guardWasmCall(() => e.pe_game_set_param_preview(this._handle, nPtr, nLen, vPtr, vLen)))
        )
      )
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'set_param_preview failed'))
      return
    }
    this._paramPreviews[name] = JSON.parse(valueJson)
  }

  clear_param_preview(name = '') {
    const e = this._wasm()
    if (e) {
      withU8(e, String(name ?? ''), (ptr, len) => guardWasmCall(() => e.pe_game_clear_param_preview(this._handle, ptr, len)))
      return
    }
    if (!name) this._paramPreviews = {}
    else delete this._paramPreviews[name]
  }

  trigger(name, detailJson = 'null') {
    const e = this._wasm()
    if (e) {
      const ret = withU8(e, String(name), (nPtr, nLen) =>
        withU8(e, String(detailJson ?? 'null'), (dPtr, dLen) =>
          Number(guardWasmCall(() => e.pe_game_trigger(this._handle, nPtr, nLen, dPtr, dLen)))
        )
      )
      if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'trigger failed'))
      return ret >>> 0
    }
    this._events.push({ tick: this._tick, kind: name, detail: String(detailJson) })
    return this._tick
  }

  load_sequence(text) {
    const seq = safeJsonParse(text, null)
    if (!seq || typeof seq !== 'object') throw new Error('Invalid sequence payload')
    this._sequence = { loaded: true, playing: false, speed: 1, looping: false, seconds: 0, frame: 0, data: seq }
    return this.sequence_status()
  }

  sequence_play() {
    if (this._sequence) this._sequence.playing = true
    return this.sequence_status()
  }

  sequence_pause() {
    if (this._sequence) this._sequence.playing = false
    return this.sequence_status()
  }

  sequence_clear() { this._sequence = null }

  sequence_seek(seconds) {
    if (this._sequence) {
      this._sequence.seconds = Math.max(0, Number(seconds) || 0)
      this._sequence.frame = Math.round(this._sequence.seconds * 60)
    }
    return this.sequence_status()
  }

  sequence_seek_frame(frame) {
    if (this._sequence) {
      this._sequence.frame = Math.max(0, Number(frame) || 0)
      this._sequence.seconds = this._sequence.frame / 60
    }
    return this.sequence_status()
  }

  sequence_set_speed(rate) {
    if (this._sequence) this._sequence.speed = Number(rate) || 1
    return this.sequence_status()
  }

  sequence_set_looping(looping) {
    if (this._sequence) this._sequence.looping = Boolean(looping)
    return this.sequence_status()
  }

  sequence_step(dtSeconds) {
    if (this._sequence && this._sequence.playing) {
      this._sequence.seconds = Math.max(0, this._sequence.seconds + (Number(dtSeconds) || 0) * this._sequence.speed)
      this._sequence.frame = Math.round(this._sequence.seconds * 60)
    }
    return this.sequence_status()
  }

  sequence_status() {
    if (!this._sequence) return JSON.stringify({ loaded: false, playing: false, sample: null })
    const cam = safeJsonParse(this.game_camera(1), this._defaultCamera())
    return JSON.stringify({
      loaded: true,
      playing: this._sequence.playing,
      speed: this._sequence.speed,
      looping: this._sequence.looping,
      sample: {
        frame: this._sequence.frame,
        seconds: this._sequence.seconds,
        alpha: 1,
        shot: this._sequence.data?.shots?.[0]?.id ?? null,
        camera: cam,
        lighting: {},
        cues: [],
        markers: [],
        triggers: [],
      },
    })
  }

  // An edition is immutable once installed. Keep the previous guest alive for
  // rewind and replay, and release abandoned branches when replacing at an
  // earlier tick. Guest handles cannot be shared by navigation copies.
  _program() {
    return {
      world: this._world, text: this._worldText, code: this._code, revision: this._edition,
      guest: this._gameWasm, live: this._gameWasmLive,
    }
  }

  _useProgram(p) {
    this._world = p.world
    this._worldText = p.text
    this._code = p.code
    this._edition = p.revision
    this._gameWasm = p.guest
    this._gameWasmLive = p.live
  }

  _programAt(tick, limit = this._programs.length - 1) {
    let index = 0
    while (index < limit && index + 1 < this._programs.length && this._programs[index + 1].tick <= tick) index++
    return index
  }

  _epochCount(str) {
    const record = JSON.parse(str)
    return (Array.isArray(record) ? record[0] : record)?.epochs?.length ?? 0
  }

  _dropAbandonedPrograms() {
    // A fresh input after rewind cuts the recorded future. A repeated,
    // idempotent command keeps it, so defer to the committed timeline.
    if (this._programIndex + 1 < this._programs.length) {
      this._restoredProgram(this._epochCount(this.save()))
    }
  }

  _restoredProgram(count) {
    if (!this._programs.length) return
    const removed = this._programs.splice(count + 1)
    for (const p of removed) if (p.guest && p.live) p.guest.drop(p.live)
    this._setProgramAt(this.tick())
    if (this._programs.length === 1) this._forgetPrograms()
  }

  _setProgramAt(tick) {
    if (!this._programs.length) return
    const index = this._programAt(tick)
    if (index === this._programIndex) return
    this._programIndex = index
    this._useProgram(this._programs[index])
  }

  _forgetPrograms() {
    this._programs.forEach((p, index) => {
      if (index !== this._programIndex && p.guest && p.live) p.guest.drop(p.live)
    })
    this._programs.length = 0
    this._programIndex = 0
  }

  _rememberProgram(p, tick) {
    if (!this._programs.length) this._programs.push({ ...this._program(), tick: 0 })
    const obsolete = this._programs.splice(this._programIndex + 1)
    for (const old of obsolete) if (old.guest && old.live) old.guest.drop(old.live)
    this._programs.push({ ...p, tick })
    this._programIndex = this._programs.length - 1
    this._useProgram(p)
  }

  async _reloadTyped(p, from) {
    const e = this._wasm()
    if (!e?.pe_game_wasm_reload || !e.pe_game_wasm_reload_continue || this._gameWasm?.abiVersion !== 2) {
      throw new Error('restart_required: this build cannot migrate typed guests')
    }
    // Compilation is the only asynchronous step. Do not install against a
    // different game, tick or edition if live controls ran while compiling.
    const handle = this._handle, tick = this.tick(), current = this._gameWasm
    const guest = await instantiateGameWasm(p.code)
    if (guest.abiVersion !== 2 || !guest.stepJson) throw new Error('restart_required: incompatible game.wasm ABI')
    if (handle !== this._handle || tick !== this.tick() || current !== this._gameWasm) {
      throw new Error('Game changed while the replacement was compiling')
    }
    const live = guest.make()
    if (!live) throw new Error('scripts/game.wasm pe_game_make() returned null handle')
    try {
      const rc = guest.makeWorld(live)
      if (rc < 0) throw new Error('scripts/game.wasm pe_game_make_world() failed (' + rc + ')')
      const initial = guest.saveWorld(live) || '{}'
      const call = (fn, args) => callOutString(e, fn, 'pe_game_read_out', 'pe_game_last_error', handle, args, 8192, true)
      let out = withU8(e, p.text, (wp, wl) =>
        withU8(e, p.code, (cp, cl) =>
          withU8(e, guest.aboutJson || '{}', (ap, al) =>
            withU8(e, initial, (ip, il) =>
              withU8(e, from, (fp, fl) =>
                withU8(e, p.revision, (tp, tl) =>
                  call('pe_game_wasm_reload', [wp, wl, cp, cl, guest.shape, guest.behaviorCount >>> 0, ap, al, ip, il, fp, fl, tp, tl])
                )
              )
            )
          )
        )
      )
      for (;;) {
        const packet = JSON.parse(out)
        if (packet.ok) break
        if (!packet.call) throw new Error('Invalid typed guest migration request')
        const reply = guest.stepJson(live, out)
        out = withU8(e, reply, (rp, rl) => call('pe_game_wasm_reload_continue', [rp, rl]))
      }
      this._rememberProgram({ ...p, guest, live }, tick)
      return out
    } catch (error) {
      if (e.pe_game_wasm_reload_abort) guardWasmCall(() => e.pe_game_wasm_reload_abort(handle))
      guest.drop(live)
      throw error
    }
  }

  reloadProgram(projectJson, code, fromRev = '', toRev = '') {
    const text = typeof projectJson === 'object' && projectJson !== null
      ? JSON.stringify(projectJson) : String(projectJson ?? this._worldText)
    const bytes = code ? new Uint8Array(code) : this._code
    const next = { text, world: JSON.parse(text), code: bytes, revision: String(toRev ?? ''), guest: null, live: 0n }
    const typed = bytes[0] === 0 && bytes[1] === 97 && bytes[2] === 115 && bytes[3] === 109
    if (typed !== Boolean(this._gameWasm)) throw new Error('restart_required: incompatible game script runtimes')
    const from = String(fromRev ?? '')
    if (typed) return this._reloadTyped(next, from)
    const e = this._wasm()
    if (e && !e.pe_game_reload_program) throw new Error('This player cannot reload game scripts')
    const out = e ? withU8(e, text, (wp, wl) =>
      withU8(e, bytes, (cp, cl) =>
        withU8(e, next.revision, (rp, rl) =>
          withU8(e, from, (fp, fl) => {
            const versioned = typeof e.pe_game_reload_program_from === 'function'
            const fn = versioned ? 'pe_game_reload_program_from' : 'pe_game_reload_program'
            const args = versioned ? [wp, wl, cp, cl, rp, rl, fp, fl] : [wp, wl, cp, cl, rp, rl]
            return callOutString(e, fn, 'pe_game_read_out', 'pe_game_last_error', this._handle, args, 1024, true)
          })
        )
      )
    ) : JSON.stringify({ ok: true, tick: this._tick, epoch: 1 })
    this._rememberProgram(next, this.tick())
    return out
  }


  swapScene(projectJson, _fromRev, toRev = '', poseMode = 'preserve') {
    const nextText = String(projectJson ?? this._worldText)
    const e = this._wasm()
    if (e) {
      const out = withU8(e, nextText, (pPtr, pLen) =>
        withU8(e, String(toRev ?? ''), (rPtr, rLen) =>
          withU8(e, String(poseMode ?? 'preserve'), (mPtr, mLen) =>
            callOutString(e, 'pe_game_swap_scene', 'pe_game_read_out', 'pe_game_last_error', this._handle, [pPtr, pLen, rPtr, rLen, mPtr, mLen], 4096, true)
          )
        )
      )
      this._worldText = nextText
      this._world = safeJsonParse(nextText, this._world) || this._world
      if (toRev !== undefined) this._edition = String(toRev)
      return out
    }
    this._worldText = nextText
    this._world = safeJsonParse(nextText, this._world) || this._world
    if (toRev !== undefined) this._edition = String(toRev)
    return JSON.stringify({ ok: true, tick: this._tick })
  }

  settledPoseOps() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_game_settled_pose_ops', 'pe_game_read_out', null, this._handle, [], 4096, false)
    return JSON.stringify([])
  }

  free() {
    this._forgetPrograms()
    if (this._gameWasm && this._gameWasmLive) {
      this._gameWasm.drop(this._gameWasmLive)
      this._gameWasmLive = 0n
    }
    this._gameWasm = null
    if (!this._handle) return
    const e = activeWasm?.exports
    if (e && typeof e.pe_game_close === 'function') {
      guardWasmCall(() => e.pe_game_close(this._handle))
    }
    this._handle = 0n
  }
}

export class CameraController {
  // Verified ART1 geometry is limited by the address space of the guest.
  static foundationLimit() { return 0xffff_ffff }
  constructor(game, renderer, foundationBytes = new Uint8Array()) {
    const e = activeWasm?.exports
    if (!e?.pe_arm_open || !e.pe_arm_solve) throw new Error('CameraController requires the player Wasm module')
    this._handle = guardWasmCall(() => e.pe_arm_open())
    if (!this._handle) throw new Error('Could not allocate a camera controller')
    this._renderer = renderer?._handle ?? 0n
    if (this._renderer && game?._handle && e.pe_arm_bind) {
      try {
        const bound = withU8(e, foundationBytes, (ptr, len) =>
          guardWasmCall(() => e.pe_arm_bind(this._handle, game._handle, this._renderer, ptr, len)))
        if (!bound) throw new Error('Camera controller requires a spatial scene')
      } catch (error) {
        this.free()
        throw error
      }
    }
  }
  solve(game, renderer, requestJson, seconds = 0, cut = false) {
    if (!this._handle) throw new Error('Camera controller was closed')
    if ((renderer?._handle ?? 0n) !== this._renderer) throw new Error('camera scenery changed, rebuild the camera controller')
    const text = typeof requestJson === 'string' ? requestJson : JSON.stringify(requestJson ?? {})
    const e = activeWasm.exports
    return withU8(e, text, (ptr, len) =>
      callOutString(e, 'pe_arm_solve', 'pe_arm_read_out', 'pe_arm_last_error', this._handle,
        [game?._handle ?? 0n, ptr, len, Number(seconds), cut ? 1 : 0], 1024, true)
    )
  }
  free() {
    if (!this._handle) return
    const e = activeWasm?.exports
    if (e?.pe_arm_close) guardWasmCall(() => e.pe_arm_close(this._handle))
    this._handle = 0n
  }
}

// ---------------------------------------------------------------------------
// Input Rules, Gamepad Naming, Deadzone & Haptics (matching `web/input.mjs`)
// ---------------------------------------------------------------------------

function resolvedKey(fn, code) {
  const e = requireWasm().exports
  return withU8(e, code, (ptr, len) => {
    // Four modifier families can expand a chord to sixteen distinct device slots.
    let capacity = 128
    for (;;) {
      const slot = allocBytes(e, capacity, 16)
      try {
        const n = Number(guardWasmCall(() => e[fn](ptr, len, slot.ptr, capacity)))
        if (n < 0) return undefined
        if (n <= capacity) return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, n))
        capacity = n
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
    }
  })
}

export function bindingCode(code) {
  return typeof code === 'string' && code.length ? resolvedKey('pe_binding_code', code) : undefined
}

export function bindingSlots(code) {
  return typeof code === 'string' && code.length ? JSON.parse(resolvedKey('pe_binding_slots', code)) : []
}

export function buttonNames(id = '') {
  const e = requireWasm().exports
  return withU8(e, String(id), (ptr, len) => {
    const slot = allocBytes(e, 512, 16)
    try {
      const n = guardWasmCall(() => e.pe_button_names(ptr, len, slot.ptr, 512) >>> 0)
      return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, n))
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  })
}

export function radial(x, y, deadzone = 0.17) {
  const e = requireWasm().exports
  const slot = allocBytes(e, 16, 16)
  try {
    guardWasmCall(() => e.pe_radial(Number(x), Number(y), Number(deadzone), slot.ptr, 2))
    return new Float64Array(e.memory.buffer, slot.ptr, 2).slice()
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

export function rumbleEffect(strong = 0, weak = 0, ticks = 1) {
  const motor = x => Number.isFinite(x) ? Math.max(0, Math.min(1, x)) : 0
  const duration = Number.isNaN(+ticks) ? 1 : Math.max(1, Math.min(300, +ticks))
  return Float64Array.of(motor(+strong), motor(+weak), Math.round(duration * 1000 / 60))
}

// The browser batches a poll of Gamepad objects and marshals device events.
// Queue, seat, look and haptic state all live in the same player as the keyboard.
export class InputRules {
  constructor() {
    this._e = requireWasm().exports
    this._handle = guardWasmCall(() => this._e.pe_input_rules_open())
    this._pads = []
  }
  _page(op, fields) {
    const e = this._e
    return withU8(e, JSON.stringify({ op, ...fields }), (ptr, len) =>
      callOutString(e, 'pe_input_rules_page', 'pe_input_rules_read_out', 'pe_input_rules_last_error',
        this._handle, [ptr, len], 512, true))
  }
  _apply(fn, value) {
    const e = this._e
    const text = typeof value === 'string' ? value : JSON.stringify(value)
    const ok = withU8(e, text, (ptr, len) => guardWasmCall(() => e[fn](this._handle, ptr, len)))
    if (!ok) throw new Error('Invalid input JSON')
  }
  get dropped() { return Number(this._page('dropped')) }
  get connected() { return this._page('connected') === 'true' }
  modifiers(shift, control, alt, meta) {
    return guardWasmCall(() => this._e.pe_input_rules_modifiers(
      this._handle, +!!shift, +!!control, +!!alt, +!!meta) >>> 0)
  }
  bind(mapping) {
    this._apply('pe_input_rules_bind', mapping)
    return this._page('takeStop') === 'true'
  }
  controls(mapping) { this._apply('pe_input_rules_controls', mapping) }
  bound(code) { return this.boundWith(code, this.modifiers()) }
  boundWith(code, modifiers = 0) {
    const e = this._e
    return !!withU8(e, String(code), (ptr, len) =>
      guardWasmCall(() => e.pe_input_rules_bound(this._handle, ptr, len, modifiers & 65535)))
  }
  key(code, down) { this.keyWith(code, down, this.modifiers()) }
  keyWith(code, down, modifiers = 0) {
    const e = this._e
    withU8(e, String(code), (ptr, len) =>
      guardWasmCall(() => e.pe_input_rules_key(this._handle, ptr, len, +!!down, modifiers & 65535)))
  }
  button(button, pointer, down) { this.buttonWith(button, pointer, down, this.modifiers()) }
  buttonWith(button, pointer, down, modifiers = 0) {
    button |= 0
    if (button < 0) return
    if (pointer == null) {
      guardWasmCall(() => this._e.pe_input_rules_button(this._handle, button, +!!down, modifiers & 65535))
      return
    }
    this._page('button', { button, pointer: String(pointer), down: !!down, modifiers: modifiers & 65535 })
  }
  captureKey(code, down, modifiers = 0) {
    const e = this._e
    const slot = allocBytes(e, 128, 16)
    try {
      const ret = withU8(e, String(code), (ptr, len) =>
        Number(guardWasmCall(() => e.pe_input_rules_capture_key(this._handle, ptr, len, +!!down, modifiers & 65535, slot.ptr, 128))))
      if (ret <= 0) return undefined
      if (ret <= 128) return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, ret))
      return readCachedString(e, 'pe_input_rules_read_out', this._handle, ret)
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
  clearCapture() { guardWasmCall(() => this._e.pe_input_rules_clear_capture(this._handle)) }

  set(source, id, ref = '', sign = 1, action = false, down = false) {
    this._page('set', { source, id, ref, sign, action: !!action, down: !!down })
  }
  source(source) { return this._page('source', { source }) || undefined }
  sources() { return JSON.parse(this._page('sources')) }
  changes() { return this._page('changes') || undefined }
  clearQueue() { this._page('clearQueue') }
  axis(name, level) { this._page('axis', { name, level }) }
  raise(name, value) { this._page('raise', { name, value }) }
  look(dx, dy, locked) { guardWasmCall(() => this._e.pe_input_rules_look(this._handle, dx, dy, +!!locked)) }
  lookPreviewConfig() { return this._page('lookPreviewConfig') || undefined }
  lookPreviewDelta(captured) { return Float64Array.from(JSON.parse(this._page('lookPreviewDelta', { captured: !!captured }))) }
  setSubtick(fraction) { this._page('setSubtick', { fraction }) }
  sampleQueue(analogJson = '{}') {
    const analog = typeof analogJson === 'string' ? JSON.parse(analogJson) : analogJson
    return this._page('sampleQueue', { analog })
  }
  sample(playing = true, menu = false, focused = true, locked = false, captured = false) {
    return callOutString(this._e, 'pe_input_rules_sample', 'pe_input_rules_read_out', null, this._handle,
      [+!!playing, +!!menu, +!!focused, +!!locked, +!!captured], 512) || undefined
  }
  commit() { guardWasmCall(() => this._e.pe_input_rules_commit(this._handle)) }

  pad(index, id, buttons, x, y, lookX, lookY, rumble) {
    this._pads.push({ index: index >>> 0, id, buttons: Array.from(buttons), axes: [x, y, lookX, lookY], rumble: !!rumble })
  }
  poll(menu = false) {
    const pads = this._pads
    this._pads = []
    const routes = this._page('poll', { menu: !!menu, pads })
    return routes ? JSON.parse(routes) : undefined
  }
  levels() {
    return callOutString(this._e, 'pe_input_rules_levels', 'pe_input_rules_read_out', null, this._handle, [], 256)
  }
  controller() { return this._page('controller') }
  resetPads() { this._page('resetPads') }
  dropPad(index) { return this._page('dropPad', { index: index >>> 0 }) === 'true' }
  rumble(seat, strong, weak, ticks) {
    if (seat != null) seat >>>= 0
    return Float64Array.from(JSON.parse(this._page('rumble', {
      seat, strong, weak, ticks: Math.min(300, Math.max(1, +ticks)),
    })))
  }
  rumbleRefused() { this._page('rumbleRefused') }
  inspectPads() { return this._page('inspectPads') }
  acceptHaptics(eventsJson, tick, live, all) {
    const events = typeof eventsJson === 'string' ? JSON.parse(eventsJson) : eventsJson
    return this._page('acceptHaptics', { events, tick, live: !!live, all: !!all })
  }
  hapticsReached(count) { this._page('hapticsReached', { count: count >>> 0 }) }
  inspectHaptics() { return this._page('inspectHaptics') }
  land(id, x, y, control) { this._page('land', { id: id | 0, x, y, control: !!control }) }
  slide(id, x, y, playing, locked) {
    this._page('slide', { id: id | 0, x, y, playing: !!playing, locked: !!locked })
  }
  lift(id) { this._page('lift', { id: id | 0 }) }
  inspectFingers() { return this._page('inspectFingers') }
  menuEvent(event) { this._apply('pe_input_rules_menu_event', event) }
  menuInput(name, value) {
    const text = typeof value === 'string' ? value : JSON.stringify(value)
    const e = this._e
    const ok = withU8(e, String(name), (np, nl) =>
      withU8(e, text, (vp, vl) => guardWasmCall(() => e.pe_input_rules_menu_input(this._handle, np, nl, vp, vl))))
    if (!ok) throw new Error('Invalid menu input JSON')
  }
  clearMenu() { guardWasmCall(() => this._e.pe_input_rules_clear_menu(this._handle)) }
  reset() { guardWasmCall(() => this._e.pe_input_rules_reset(this._handle)) }
  free() {
    if (!this._handle) return
    guardWasmCall(() => this._e.pe_input_rules_close(this._handle))
    this._handle = 0n
    this._pads = []
  }
}

// ---------------------------------------------------------------------------
// Real 48 kHz Stereo Audio Bank & Physics-Backed Acoustic Probe (`packages/sound`)
// ---------------------------------------------------------------------------

export class SoundBank {
  constructor(configJson = '{}') {
    const text = typeof configJson === 'string' ? configJson : JSON.stringify(configJson ?? {})
    this._config = safeJsonParse(text, {}) || {}
    this._samples = new Map()
    this._clips = new Map()
    this._limits = { bytes: 64 * 1024 * 1024, fileBytes: 16 * 1024 * 1024, streamBytes: 64 * 1024 * 1024, streamFileBytes: 16 * 1024 * 1024 }
    this._spatial = Boolean(this._config.graphMix?.spatial)
    this._framesRendered = 0
    this._handle = 0n
    const e = activeWasm?.exports
    if (e && typeof e.pe_sound_open_checked === 'function') {
      const errSlot = allocBytes(e, 1024, 16)
      try {
        this._handle = withU8(e, text, (ptr, len) =>
          guardWasmCall(() => e.pe_sound_open_checked(ptr, len, errSlot.ptr, errSlot.cap))
        )
        if (!this._handle) {
          const raw = new Uint8Array(e.memory.buffer, errSlot.ptr, errSlot.cap)
          let end = raw.indexOf(0)
          if (end < 0) end = raw.length
          const msg = decodePlayerText(raw.subarray(0, end)).trim() || 'Invalid sound bank configuration'
          throw new Error(msg)
        }
      } finally {
        freeBytes(e, errSlot.ptr, errSlot.cap)
      }
    } else if (e && typeof e.pe_sound_open === 'function') {
      this._handle = withU8(e, text, (ptr, len) => guardWasmCall(() => e.pe_sound_open(ptr, len)))
      if (!this._handle) throw new Error('Invalid sound bank configuration')
    }
  }

  _wasm() {
    if (!this._handle) return null
    const e = activeWasm?.exports
    return e && typeof e.pe_sound_stream_buses === 'function' ? e : null
  }

  limitSamples(budgetsJson) {
    const text = typeof budgetsJson === 'string' ? budgetsJson : JSON.stringify(budgetsJson ?? {})
    const b = safeJsonParse(text, null)
    if (b && typeof b === 'object') this._limits = { ...this._limits, ...b }
    const e = this._wasm()
    if (e && typeof e.pe_sound_limit_samples === 'function') {
      const rc = withU8(e, text, (ptr, len) => Number(guardWasmCall(() => e.pe_sound_limit_samples(this._handle, ptr, len))))
      if (rc < 0) throw new Error(readSessionError(e, 'pe_sound_last_error', this._handle, 'Invalid audio sample budgets'))
    }
  }

  bindSample(id, bytes) {
    const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes ?? 0)
    const e = this._wasm()
    if (e) {
      const rc = withU8(e, String(id), (iPtr, iLen) =>
        withU8(e, u8, (wPtr, wLen) => Number(guardWasmCall(() => e.pe_sound_bind_sample(this._handle, iPtr, iLen, wPtr, wLen))))
      )
      if (rc < 0) throw new Error(readSessionError(e, 'pe_sound_last_error', this._handle, `Failed to bind sample ${id}`))
    }
    this._samples.set(String(id), u8)
  }

  bindClip(id, pcm) {
    const f32 = pcm instanceof Float32Array ? pcm : new Float32Array(pcm ?? 0)
    const e = this._wasm()
    if (e) {
      const slot = allocBytes(e, Math.max(4, f32.byteLength), 16)
      try {
        if (f32.length > 0) new Float32Array(e.memory.buffer, slot.ptr, f32.length).set(f32)
        const rc = withU8(e, String(id), (iPtr, iLen) =>
          Number(guardWasmCall(() => e.pe_sound_bind_clip(this._handle, iPtr, iLen, slot.ptr, f32.length)))
        )
        if (rc < 0) throw new Error(readSessionError(e, 'pe_sound_last_error', this._handle, `Failed to bind clip ${id}`))
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
    }
    this._clips.set(String(id), f32)
  }

  inspect() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_sound_inspect', 'pe_sound_read_out', null, this._handle, [], 4096, false)
    const graphsObj = this._config.graphs ?? {}
    const graphs = Object.entries(graphsObj).map(([id, def]) => ({
      id,
      continuous: Boolean(def?.continuous),
      frames: Number(def?.frames) || (def?.duration ? Math.round(def.duration * 48000) : 800),
    }))
    return JSON.stringify({
      rate: 48000,
      samplesPerTick: 800,
      bytes: [...this._samples.values()].reduce((n, b) => n + b.byteLength, 0),
      graphs,
      bindings: this._config.bindings ?? {},
      loops: this._config.loops ?? [],
      graphMix: {
        spatial: this._spatial,
        voices: this._config.graphMix?.voices ?? 32,
        duck: this._config.graphMix?.duck ?? 0.5,
        gains: {
          master: 1, music: 1, ambient: 1, effects: 1, dialogue: 1, ui: 1,
          ...(this._config.graphMix?.gains ?? {}),
        },
        zones: this._config.graphMix?.zones ?? [],
      },
      limits: this._limits,
      impulseBytes: 0,
      samples: this._samples.size ? { ready: true, bytes: [...this._samples.values()].reduce((n, b) => n + b.byteLength, 0), files: Object.fromEntries([...this._samples.keys()].map((k) => [k, { ready: true }])), limits: this._limits } : null,
    })
  }

  clip(id) {
    const e = this._wasm()
    if (e) {
      return withU8(e, String(id), (ptr, len) =>
        callOutF32(e, 'pe_sound_clip', 'pe_sound_read_pcm', this._handle, [ptr, len], 9600, 'pe_sound_last_error', true)
      )
    }
    const existing = this._clips.get(String(id))
    if (existing) return existing.slice()
    const frames = Number(this._config.graphs?.[id]?.frames) || 800
    return new Float32Array(frames * 2)
  }

  clipInfo(id) {
    const e = this._wasm()
    if (e) {
      return withU8(e, String(id), (ptr, len) =>
        callOutString(e, 'pe_sound_clip_info', 'pe_sound_read_out', 'pe_sound_last_error', this._handle, [ptr, len], 512, true)
      )
    }
    const pcm = this._clips.get(String(id))
    const frames = pcm ? (pcm.length >>> 1) : (Number(this._config.graphs?.[id]?.frames) || 800)
    return JSON.stringify({ id: String(id), frames, rate: 48000, channels: 2, levels: { peak: 0, rms: 0, clipped: 0 } })
  }

  impulse() {
    const e = this._wasm()
    if (e && typeof e.pe_sound_impulse === 'function') {
      return callOutF32(e, 'pe_sound_impulse', 'pe_sound_read_pcm', this._handle, [], 384000)
    }
    return new Float32Array(0)
  }

  resetStream() {
    this._framesRendered = 0
    const e = this._wasm()
    if (e) guardWasmCall(() => e.pe_sound_reset_stream(this._handle))
  }

  streamBuses(eventsJson = '[]', frames = 128) {
    const n = Math.max(0, frames | 0)
    const lanes = this._spatial ? 10 : 5
    const e = this._wasm()
    if (e) {
      const text = typeof eventsJson === 'string' ? eventsJson : JSON.stringify(eventsJson ?? [])
      const out = withU8(e, text, (ptr, len) =>
        callOutF32(e, 'pe_sound_stream_buses', 'pe_sound_read_pcm', this._handle, [ptr, len, n >>> 0], Math.max(64, n * lanes * 2), 'pe_sound_last_error', true)
      )
      this._framesRendered += n
      return out
    }
    this._framesRendered += n
    return new Float32Array(n * lanes * 2)
  }

  stream(eventsJson = '[]', frames = 128) {
    const n = Math.max(0, frames | 0)
    const e = this._wasm()
    if (e && typeof e.pe_sound_stream === 'function') {
      const text = typeof eventsJson === 'string' ? eventsJson : JSON.stringify(eventsJson ?? [])
      const out = withU8(e, text, (ptr, len) =>
        callOutF32(e, 'pe_sound_stream', 'pe_sound_read_pcm', this._handle, [ptr, len, n >>> 0], Math.max(64, n * 2), 'pe_sound_last_error', true)
      )
      this._framesRendered += n
      return out
    }
    this._framesRendered += n
    return new Float32Array(n * 2)
  }

  streamInspect() {
    const e = this._wasm()
    if (e) return callOutString(e, 'pe_sound_stream_inspect', 'pe_sound_read_out', null, this._handle, [], 2048, false)
    return JSON.stringify({
      rate: 48000,
      sample: this._framesRendered,
      starts: 0,
      stops: 0,
      edits: 0,
      pending: 0,
      maxActive: 0,
      active: [],
      stolen: 0,
      dropped: 0,
      lastDrop: null,
      parameters: {},
      peak: 0,
      clipped: 0,
    })
  }

  mix(schedule) {
    const e = this._wasm()
    if (e && typeof e.pe_sound_mix === 'function') {
      const text = typeof schedule === 'string' ? schedule : JSON.stringify(schedule ?? {})
      const req = safeJsonParse(text, {}) || {}
      const expected = Math.max(64, ((req.samples | 0) || 48000) * 2)
      return withU8(e, text, (ptr, len) =>
        callOutF32(e, 'pe_sound_mix', 'pe_sound_read_pcm', this._handle, [ptr, len], expected, 'pe_sound_last_error', true)
      )
    }
    return new Float32Array(0)
  }

  mixReport() {
    return this.report()
  }

  report() {
    const e = this._wasm()
    if (e && typeof e.pe_sound_report === 'function') {
      return callOutString(e, 'pe_sound_report', 'pe_sound_read_out', 'pe_sound_last_error', this._handle, [], 4096, true)
    }
    throw new Error('no completed mix')
  }

  free() {
    this._samples.clear()
    this._clips.clear()
    if (!this._handle) return
    const e = activeWasm?.exports
    if (e && typeof e.pe_sound_close === 'function') {
      guardWasmCall(() => e.pe_sound_close(this._handle))
    }
    this._handle = 0n
  }
}

export class SoundProbe {
  constructor(configJson = '{}') {
    const text = typeof configJson === 'string' ? configJson : JSON.stringify(configJson ?? {})
    this._handle = 0n
    const e = activeWasm?.exports
    if (typeof e?.pe_sound_probe_open_checked === 'function') {
      const error = allocBytes(e, 1024, 16)
      try {
        new Uint8Array(e.memory.buffer, error.ptr, error.cap).fill(0)
        this._handle = withU8(e, text, (ptr, len) =>
          guardWasmCall(() => e.pe_sound_probe_open_checked(ptr, len, error.ptr, error.cap))
        )
        if (!this._handle) {
          const bytes = new Uint8Array(e.memory.buffer, error.ptr, error.cap)
          const end = bytes.indexOf(0)
          if (end !== 0) throw new Error(decodePlayerText(bytes.subarray(0, end < 0 ? bytes.length : end)))
        }
      } finally {
        freeBytes(e, error.ptr, error.cap)
      }
    } else if (typeof e?.pe_sound_probe_open === 'function') {
      this._handle = withU8(e, text, (ptr, len) => guardWasmCall(() => e.pe_sound_probe_open(ptr, len)))
    }
  }
  static open(configJson = '{}') {
    const probe = new SoundProbe(configJson)
    return probe._handle ? probe : undefined
  }
  measure(game, x, y, z, soundsJson = '[]', clock) {
    const e = activeWasm?.exports
    if (!this._handle || !e) return '[]'
    const text = typeof soundsJson === 'string' ? soundsJson : JSON.stringify(soundsJson ?? [])
    return withU8(e, text, (ptr, len) => {
      const args = [game?._handle || 0n, Number(x), Number(y), Number(z), ptr, len]
      const timed = typeof e.pe_sound_probe_clocked === 'function'
      if (timed) args.push(clock == null ? 0x100000000n : BigInt(clock >>> 0))
      return callOutString(e, timed ? 'pe_sound_probe_clocked' : 'pe_sound_probe_measure',
        'pe_sound_probe_read_out', 'pe_sound_probe_last_error', this._handle, args, 2048, timed)
    })
  }
  jump() {
    const e = activeWasm?.exports
    if (this._handle && e?.pe_sound_probe_jump) guardWasmCall(() => e.pe_sound_probe_jump(this._handle))
  }
  free() {
    if (!this._handle) return
    const e = activeWasm?.exports
    if (e && typeof e.pe_sound_probe_close === 'function') {
      guardWasmCall(() => e.pe_sound_probe_close(this._handle))
    }
    this._handle = 0n
  }
}
