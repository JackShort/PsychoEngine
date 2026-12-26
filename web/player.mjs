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
    fnName = getDecoder().decode(new Uint8Array(buf, fnPtr, fnLen))
  }
  return { kind, exprId, fnName }
}

function guardWasmCall(fn) {
  try {
    return fn()
  } catch (err) {
    if (err instanceof WebAssembly.RuntimeError) {
      poisoned = true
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

/**
 * Synchronous Wasm initialization accepting `{ module }`, `{ module_or_path }`,
 * `WebAssembly.Module`, `Uint8Array`, or `ArrayBuffer`.
 * Returns `{ module, instance, exports, memory, imports, nameSections }` so
 * `web/runtime.mjs` and `web/materials.mjs` can read `wasm.memory.buffer.byteLength`.
 */
export function initSync(input) {
  const info = verifyZeroImports(input)
  const instance = new WebAssembly.Instance(info.module, {})
  const exportsObj = instance.exports
  if (!(exportsObj.memory instanceof WebAssembly.Memory)) {
    throw new Error('Venom wasm32 module is missing exported linear memory')
  }
  if (typeof exportsObj.__wasm_call_ctors === 'function') {
    exportsObj.__wasm_call_ctors()
  }
  poisoned = false
  activeWasm = {
    module: info.module,
    instance,
    exports: exportsObj,
    memory: exportsObj.memory,
    imports: info.importCount,
    nameSections: info.nameSections,
  }
  return activeWasm
}

export default async function init(input) {
  const raw = unwrapWasmInput(input)
  if (raw instanceof WebAssembly.Module || raw instanceof ArrayBuffer || ArrayBuffer.isView(raw)) {
    return initSync({ module: raw })
  }
  if (typeof Response !== 'undefined' && raw instanceof Response) {
    if (raw.headers?.get('Content-Type') === 'application/wasm' && typeof WebAssembly.compileStreaming === 'function') {
      const mod = await WebAssembly.compileStreaming(raw)
      return initSync({ module: mod })
    }
    return initSync({ module: new Uint8Array(await raw.arrayBuffer()) })
  }
  const url = raw ?? new URL('./player_bg.wasm', import.meta.url)
  const res = await fetch(url)
  if (!res.ok) throw new Error(`Failed to fetch Venom player Wasm (${res.status}): ${url}`)
  if (res.headers?.get('Content-Type') === 'application/wasm' && typeof WebAssembly.compileStreaming === 'function') {
    try {
      const mod = await WebAssembly.compileStreaming(res.clone())
      return initSync({ module: mod })
    } catch {}
  }
  const bytes = await res.arrayBuffer()
  return initSync({ module: new Uint8Array(bytes) })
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
    return getDecoder().decode(new Uint8Array(e.memory.buffer, slot.ptr, wrote))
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
    const hex = getDecoder().decode(new Uint8Array(e.memory.buffer, out.ptr, 64))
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
    return getDecoder().decode(new Uint8Array(e.memory.buffer, outSlot.ptr, len))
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

export function createGpuDriver(device, options = {}) {
  const wasm = requireWasm()
  const e = wasm.exports
  const getSwapchainView = options.getSwapchainView ?? (() => {
    if (options.context) return options.context.getCurrentTexture().createView()
    throw new Error('No swapchain view supplier configured')
  })
  const preferredFormat = options.preferredFormat ?? 'bgra8unorm'

  const resources = new Map()
  const pendingPipelines = new Map()
  const pendingReadbacks = []
  const pendingErrorScopes = []
  const seenOpcodes = new Set()

  const headerSlot = allocBytes(e, HEADER_WORDS * 4, 16)
  const cmdScratch = { ptr: 0, cap: 0 }
  const payScratch = { ptr: 0, cap: 0 }
  let closed = false

  function fmtName(code) {
    return code === 0 ? preferredFormat : (FORMATS[code] ?? preferredFormat)
  }

  function readStr(buf, payBase, off, len) {
    return len === 0 ? '' : getDecoder().decode(new Uint8Array(buf, payBase + off, len))
  }

  // One operation from 40 on. Reads its words in the order in which packages/pe-gpu-abi/src/wide.blood
  // writes them; ffi/wgpu/native/src/stream.rs reads the same.
  function wide(op, at, end, cmds, f32, buf, payBase, passes) {
    const u = () => {
      if (at >= end) throw new Error(`GPU operation ${op} ends early`)
      return cmds[at++]
    }
    const f = () => { u(); return f32[at - 1] }
    const text = () => { const off = u(); return readStr(buf, payBase, off, u()) }
    const name = (table, code) => {
      const found = table[code]
      if (found === undefined) throw new Error(`GPU operation ${op} holds an unknown code ${code}`)
      return found
    }
    const format = (code) => (code === 0 ? preferredFormat : name(FORMATS, code))
    const rest = (n) => n || undefined
    const constants = () => {
      const out = {}
      for (let n = u(); n > 0; n--) {
        const key = text()
        const bits = new Uint32Array([u(), u()])
        out[key] = new Float64Array(bits.buffer)[0]
      }
      return out
    }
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
        resources.set(id, device.createBindGroupLayout({ entries }))
        return
      }
      case OP.WIDE_RENDER_PIPELINE: {
        const id = u(), layout = u()
        const desc = { layout: layout ? resources.get(layout) : 'auto', label: text() }
        const stage = () => ({ module: resources.get(u()), entryPoint: text(), constants: constants() })
        desc.vertex = { ...stage(), buffers: [] }
        const fragment = stage()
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
        makePipeline(id, desc, 'createRenderPipeline')
        return
      }
      case OP.WIDE_COMPUTE_PIPELINE: {
        const id = u(), layout = u()
        makePipeline(id, {
          layout: layout ? resources.get(layout) : 'auto',
          compute: { module: resources.get(u()), entryPoint: text(), constants: constants() },
          label: text(),
        }, 'createComputePipeline')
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
        const occlusion = resources.get(u())
        if (occlusion) desc.occlusionQuerySet = occlusion
        passes.render = passes.encoder().beginRenderPass(desc)
        return
      }
      case OP.WIDE_COMPUTE_PASS:
        passes.compute = passes.encoder().beginComputePass({ label: text(), ...clock() })
        return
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

  function makePipeline(id, desc, how) {
    if (!options.useAsyncPipelines || typeof device[`${how}Async`] !== 'function') {
      resources.set(id, device[how](desc))
      return
    }
    pendingPipelines.set(id, device[`${how}Async`](desc).then((made) => {
      resources.set(id, made)
      pendingPipelines.delete(id)
      return made
    }))
  }

  function replayStream(header, cmds, f32, payloadU8, buf, payBase) {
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
          resources.set(id, device.createShaderModule({ label, code }))
          break
        }
        case OP.CREATE_BIND_GROUP_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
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
          resources.set(id, device.createBindGroupLayout({ entries }))
          break
        }
        case OP.CREATE_PIPELINE_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const bindGroupLayouts = []
          for (let j = 0; j < count; j++) bindGroupLayouts.push(resources.get(cmds[ip + 3 + j]))
          resources.set(id, device.createPipelineLayout({ bindGroupLayouts }))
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
          const modObj = resources.get(shaderId)
          const desc = {
            layout: layoutId === 0 ? 'auto' : resources.get(layoutId),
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
          if (asyncFlag && typeof device.createRenderPipelineAsync === 'function' && options.useAsyncPipelines) {
            const p = device.createRenderPipelineAsync(desc).then((pipe) => {
              resources.set(id, pipe)
              pendingPipelines.delete(id)
              return pipe
            })
            pendingPipelines.set(id, p)
          } else {
            resources.set(id, device.createRenderPipeline(desc))
          }
          break
        }
        case OP.CREATE_COMPUTE_PIPELINE: {
          const id = cmds[ip + 1], layoutId = cmds[ip + 2], shaderId = cmds[ip + 3]
          const entryPoint = readStr(buf, payBase, cmds[ip + 4], cmds[ip + 5])
          const asyncFlag = cmds[ip + 6] & 1
          const desc = {
            layout: layoutId === 0 ? 'auto' : resources.get(layoutId),
            compute: { module: resources.get(shaderId), entryPoint },
          }
          if (asyncFlag && typeof device.createComputePipelineAsync === 'function' && options.useAsyncPipelines) {
            const p = device.createComputePipelineAsync(desc).then((pipe) => {
              resources.set(id, pipe)
              pendingPipelines.delete(id)
              return pipe
            })
            pendingPipelines.set(id, p)
          } else {
            resources.set(id, device.createComputePipeline(desc))
          }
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
          if (obj && typeof obj.destroy === 'function') obj.destroy()
          resources.delete(id)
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
          renderPass = encoderObj.beginRenderPass(desc)
          break
        }
        case OP.BEGIN_COMPUTE_PASS: {
          encoderObj ??= device.createCommandEncoder()
          const label = readStr(buf, payBase, cmds[ip + 1], cmds[ip + 2])
          computePass = encoderObj.beginComputePass({ label })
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

  function executeSessionFrame(handle, callFn) {
    if (closed) throw new Error('GPU driver is closed')
    const ok = guardWasmCall(() => callFn(handle, headerSlot.ptr, HEADER_WORDS) >>> 0)
    if (!ok) throw new Error('Wasm GPU frame call returned failure')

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

  function close() {
    if (closed) return
    closed = true
    freeBytes(e, headerSlot.ptr, headerSlot.cap)
    freeBytes(e, cmdScratch.ptr, cmdScratch.cap)
    freeBytes(e, payScratch.ptr, payScratch.cap)
    resources.clear()
  }

  return {
    executeSessionFrame,
    flushAsyncPipelines,
    flushReadbacks,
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

export class Renderer {
  constructor(handle, driver, device, info = {}) {
    this._handle = handle
    this._driver = driver
    this._device = device
    this._info = {
      mode: 'spatial',
      width: 320,
      height: 180,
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
    this._residentMaterials = []
    this._uiPack = null
    this._uiState = { model: null, viewport: null, timeMs: 0 }
    this._uiFeedback = null
    this._views = []
    this._tilesFound = true
    this._vFormat = detectVirtualFormat(device)
  }

  /**
   * Supports BOTH:
   * 1. Direct Venom signature: `Renderer.connect(canvas, width, height, options)`
   * 2. Host worker signature (`web/runtime.mjs` / `web/network-render.mjs`):
   *    `Renderer.connect(canvas, game, sceneryJson, base, compact, width, height, scale, fixedProducts, resolveWidth, resolveHeight, optionsJson, pipelineBatch)`
   */
  static async connect(canvas, a1, a2, ...rest) {
    let width, height, scale = 1, compact = false, resolveWidth, resolveHeight, options = {}, scenery = null
    if (typeof a1 === 'number') {
      width = a1 >>> 0
      height = (a2 ?? 180) >>> 0
      options = (rest[0] && typeof rest[0] === 'object') ? rest[0] : {}
    } else {
      scenery = safeJsonParse(a2, { materials: [], pages: [] })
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

    const { exports: e } = requireWasm()
    const device = options.device ?? await (async () => {
      if (!globalThis.navigator?.gpu) throw new Error('WebGPU is unavailable in this browser.')
      const adapter = await globalThis.navigator.gpu.requestAdapter()
      if (!adapter) throw new Error('No WebGPU adapter available.')
      return adapter.requestDevice()
    })()
    const context = canvas && typeof canvas.getContext === 'function' ? canvas.getContext('webgpu') : options.context
    const preferredFormat = options.preferredFormat ?? globalThis.navigator?.gpu?.getPreferredCanvasFormat?.() ?? 'bgra8unorm'
    const handle = guardWasmCall(() => e.pe_gpu_open(width >>> 0, height >>> 0))
    const driver = createGpuDriver(device, {
      context,
      preferredFormat,
      getSwapchainView: options.getSwapchainView,
      useAsyncPipelines: Boolean(options.useAsyncPipelines),
    })
    const renderer = new this(handle, driver, device, {
      mode: options.mode ?? (this === PlanarRenderer ? 'planar' : 'spatial'),
      width,
      height,
      scale,
      compact,
      resolveWidth: resolveWidth ?? width,
      resolveHeight: resolveHeight ?? height,
      preferredFormat,
      tier: options.tier ?? (compact ? 'compact' : 'standard'),
      output: options.output ?? 'auto',
      displayRange: options.displayRange ?? 'standard',
    })
    if (scenery?.materials?.length) {
      renderer._residentMaterials = Array.from({ length: scenery.materials.length }, () => 0)
    }
    return renderer
  }

  /**
   * Supports BOTH direct `draw(dtSec = 1/60)` and host `draw(game, optionsJson)`.
   */
  draw(arg0 = 1 / 60, arg1) {
    const { exports: e } = requireWasm()
    let dtSec = 1 / 60
    if (typeof arg0 === 'number') {
      dtSec = Number.isFinite(arg0) && arg0 > 0 ? arg0 : 1 / 60
    } else if (arg1 !== undefined) {
      const opts = safeJsonParse(arg1, null)
      if (opts) {
        if (Array.isArray(opts.views)) {
          this._views = opts.views.map((v, i) => ({
            index: i,
            port: v.port ?? [0, 0, this._info.width, this._info.height],
          }))
        } else {
          this._views = []
        }
        if (Number.isFinite(opts.seconds)) {
          if (this._lastSeconds !== null && opts.seconds > this._lastSeconds) {
            dtSec = Math.min(0.25, Math.max(1 / 240, opts.seconds - this._lastSeconds))
          }
          this._lastSeconds = opts.seconds
        }
      }
    }
    const t0 = typeof performance !== 'undefined' ? performance.now() : 0
    const res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_frame(h, dtSec, ptr, words))
    this._lastDrawMs = typeof performance !== 'undefined' ? Math.max(0, performance.now() - t0) : 0
    this._frameNumber++
    this._lastHeader = res.header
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
    if (Number.isFinite(resolveWidth)) this._info.resolveWidth = resolveWidth >>> 0
    if (Number.isFinite(resolveHeight)) this._info.resolveHeight = resolveHeight >>> 0
    const e = activeWasm?.exports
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
    const bytes = getEncoder().encode(String(code))
    const slot = allocBytes(e, bytes.length, 16)
    try {
      new Uint8Array(e.memory.buffer, slot.ptr, bytes.length).set(bytes)
      return (guardWasmCall(() => e.pe_input_key(this._handle, slot.ptr, bytes.length, down ? 1 : 0, mods >>> 0)) >>> 0) === 1
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }

  pushPointerDelta(dx, dy) {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_input_pointer !== 'function' || !this._handle) return false
    return (guardWasmCall(() => e.pe_input_pointer(this._handle, Number(dx) || 0, Number(dy) || 0)) >>> 0) === 1
  }

  frame_number() { return this._frameNumber }
  matrix() { return identityMatrix4() }
  cpu() { return [this._lastDrawMs] }
  timings() { return new Float32Array([this._lastDrawMs, 0, 0, 0]) }
  pass_spans() { return new Float32Array(0) }
  span_width() { return 0 }
  instrument(enabled) { this._instrumented = Boolean(enabled) }

  setAntiAliasing(mode) {
    if (!['off', 'fxaa', 'taa', 'tsr'].includes(mode)) return false
    this._info.antiAliasing = mode
    return true
  }

  set_debug_draw(on) {
    this._info.debugDraw = Boolean(on)
  }

  debug_draw_report() {
    return JSON.stringify({ enabled: this._info.debugDraw, lines: 0 })
  }

  outputReport() {
    return JSON.stringify({
      mode: this._info.output ?? 'auto',
      displayRange: this._info.displayRange ?? 'standard',
      format: this._info.preferredFormat ?? 'bgra8unorm',
    })
  }

  report() {
    const w = this._info.width ?? 0
    const h = this._info.height ?? 0
    const internalW = Math.max(1, Math.round(w * (this._info.scale ?? 1)))
    const internalH = Math.max(1, Math.round(h * (this._info.scale ?? 1)))
    return JSON.stringify({
      abiVersion: ABI_VERSION,
      runtime: 'venom-wasm32',
      mode: this._info.mode ?? 'spatial',
      plane: this._info.mode === 'planar' ? { width: w, height: h } : null,
      device: this._info.preferredFormat ?? 'bgra8unorm',
      profile: this._info.tier ?? 'standard',
      width: w,
      height: h,
      frame: this._frameNumber,
      resources: this._driver.resourceCount(),
      memoryEstimate: activeWasm?.memory?.buffer?.byteLength ?? 0,
      tier: { name: this._info.tier ?? 'standard', gpuBudgetMiB: 512 },
      memoryPools: { geometryBytes: 0, textureBytes: 0 },
      scalableTargetBytes: internalW * internalH * 16,
      lighting: { bytes: 0, probes: 0 },
      localLights: 0,
      pluginLights: 0,
      grade: {},
      optics: {},
      localShadows: 0,
      localLightShadowModes: {},
      sunCascadeRefresh: 0,
      shading: { antiAliasing: this._info.antiAliasing, upscaling: { scale: this._info.scale }, sunShadows: { cascades: 5 } },
      opaqueTriangles: this._lastHeader?.drawCalls ?? 0,
      overdraw: 1,
      timing: { cpuMs: this._lastDrawMs, draws: this._lastHeader?.drawCalls ?? 0, dispatches: this._lastHeader?.computeDispatches ?? 0 },
      internal: { width: internalW, height: internalH },
      jitter: [0, 0],
      sky: { ready: true },
      terrainLayers: 0,
      effects: { plugins: COMPILED_PLUGIN_COUNT },
      graphics: { abiVersion: ABI_VERSION, opcodes: OPCODE_COUNT },
      atmosphere: { active: true },
      materials: { slots: this._residentMaterials.length, resident: this._residentMaterials },
      geometry: { residentPages: 1 },
      output: { format: this._info.preferredFormat, mode: this._info.output ?? 'auto', displayRange: this._info.displayRange ?? 'standard' },
      interface: { loaded: this._uiPack !== null, backend: 'wgpu' },
      inheritedMaterials: false,
      virtualTexture: { enabled: false },
    })
  }

  sky(_bytes) {}
  materials(_bytes) {}
  materialSlice(_slot, _edge, _bytes, _offset = 0) { return 0 }
  backgroundSlice(_bytes, _offset = 0) { return 0 }
  page(_id, _bytes) {}
  requests() { return new Uint32Array(0) }
  released() { return new Uint32Array(0) }
  residentMaterials() { return this._residentMaterials.slice() }
  materialDemand() { return [] }
  materialGoals() { return [] }

  virtualFormat() { return this._vFormat }
  virtualRequests() { return new Uint32Array(0) }
  virtualRoom() { return 0 }
  virtualTiles(_slot, _packet) {}
  seekTiles() { this._tilesFound = true }
  tilesFound() { return this._tilesFound }

  interface_load(packed) {
    this._uiPack = packed instanceof Uint8Array ? packed : new Uint8Array(packed ?? 0)
  }
  interface_frame(data) {
    const parsed = safeJsonParse(data, {}) || {}
    this._uiState = { ...this._uiState, ...parsed }
    this._uiFeedback = JSON.stringify({ backend: 'wgpu', focus: null, commands: [] })
  }
  interface_tick(timeMs) {
    this._uiState.timeMs = Number(timeMs) || 0
  }
  interface_feedback() { return this._uiFeedback }
  interface_snapshot() { return JSON.stringify(this._uiState) }
  interface_restore(data) {
    const parsed = safeJsonParse(data, null)
    if (!parsed || typeof parsed !== 'object') throw new Error('Invalid interface snapshot')
    this._uiState = parsed
  }
  interface_close() { this._uiPack = null; this._uiFeedback = null }
  interface_tree(_start = 0, _limit = 64, _hidden = false) { return JSON.stringify({ nodes: [] }) }
  interface_item(_data) { return JSON.stringify(null) }

  viewLayout() {
    return JSON.stringify({
      views: this._views.length
        ? this._views
        : [{ index: 0, port: [0, 0, this._info.width, this._info.height] }],
    })
  }

  laterPipeline() { return undefined }
  createPipeline(_kind) {}
  admitPipeline(_kind) {}
  levelPipelines(_game, _id, _manifestText) { return 0 }
  compiling(_kinds) { return false }

  async prepareLevel(_game, id, manifestText, base, coarse, sky) {
    return new PreparedLevel({ id, manifestText, base, coarse, sky })
  }
  commitLevel(_game, prepared) {
    prepared?.free?.()
    return false
  }

  cellPages(_game) { return new Uint32Array(0) }
  cellWants(_game) { return JSON.stringify(null) }
  cellWantsAt(_game, _x, _y, _z) { return JSON.stringify({ mode: 'inline', cells: [], pages: [] }) }
  cellData(_payload) {}

  compileBatchProgress() { return this._driver.pipelineProgress() }
  flushAsyncPipelines() { return this._driver.flushAsyncPipelines() }
  flushReadbacks() { return this._driver.flushReadbacks() }
  flushErrorScopes() { return this._driver.flushErrorScopes() }
  getSeenOpcodes() { return this._driver.getSeenOpcodes() }

  free() {
    if (!this._handle) return
    const { exports: e } = requireWasm()
    this._driver.close()
    guardWasmCall(() => e.pe_gpu_close(this._handle))
    this._handle = 0n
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

export class Game {
  constructor(worldJson = '{}', codeBytes = new Uint8Array(), navTiles = null) {
    this._worldText = typeof worldJson === 'string' ? worldJson : JSON.stringify(worldJson ?? {})
    this._world = safeJsonParse(this._worldText, { game: {}, scene: { entities: [] } }) || { game: {}, scene: { entities: [] } }
    this._code = codeBytes instanceof Uint8Array ? codeBytes : new Uint8Array(codeBytes ?? 0)
    this._navTiles = navTiles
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
    this._levelId = this._world.game?.scene ?? this._world.scene?.scene ?? 'default'
    this._levelSerial = 0
  }

  static with_navigation(worldJson, codeBytes, navTiles) {
    return new Game(worldJson, codeBytes, navTiles)
  }

  tick() { return this._tick }
  ended() { return this._ended }
  seat() { return this._seat }
  edition() { return this._edition }
  horizon() { return this._tick }
  nearest(tick) { return Math.max(0, Math.min(this._tick, tick | 0)) }
  instrument(enabled) { this._instrumented = Boolean(enabled) }

  advance(ticks = 1) {
    const n = Math.max(0, ticks | 0)
    if (!this._ended) this._tick += n
    return this._tick
  }

  advance_profiled(n = 1) { return this.advance(n) }
  advanceLevelsProfiled(n = 1) {
    const before = this._tick
    this.advance(n)
    return this._tick - before
  }

  controls(text) {
    this._controls = safeJsonParse(text, {}) || {}
  }

  command(text) {
    const cmd = safeJsonParse(text, null)
    if (cmd) this._events.push({ tick: this._tick, kind: 'command', detail: JSON.stringify(cmd) })
  }

  digest() {
    const payload = `${this._seed}:${this._seat}:${this._tick}:${this._levelId}:${JSON.stringify(this._controls)}:${JSON.stringify(this._params)}`
    if (activeWasm?.exports?.pe_codec_blake3_hex) {
      return blake3Hex(payload).slice(0, 16)
    }
    return fnv1aHex64(payload)
  }

  status() {
    return JSON.stringify({
      tick: this._tick,
      ended: this._ended,
      seed: this._seed,
      seat: this._seat,
      digest: this.digest(),
      simulation: { runtime: 'venom-wasm32', tickRate: 60, plugins: COMPILED_PLUGIN_COUNT },
    })
  }

  hud() {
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
    return JSON.stringify(this._events.slice(idx))
  }

  receipts() { return JSON.stringify(this._receipts) }
  ledger() { return JSON.stringify({ tick: this._tick, inputs: [] }) }
  terrain() { return new Float32Array(0) }
  timings() { return new Float32Array(4) }
  tick_spans() { return new Float32Array(0) }
  metric_samples() { return JSON.stringify([]) }
  budgetTelemetry() { return JSON.stringify({ tick: this._tick, entities: this._world.scene?.entities?.length ?? 0 }) }

  _defaultCamera() {
    const entities = this._world.scene?.entities ?? []
    const cam = entities.find((ent) => ent?.components?.Camera)
    if (cam) {
      return {
        eye: cam.components.Transform?.translation ?? [0, 4, 10],
        target: [0, 0, 0],
        fov: cam.components.Camera.fov ?? 60,
        roll: 0,
        cut: false,
      }
    }
    return { eye: [0, 4, 10], target: [0, 0, 0], fov: 60, roll: 0, cut: false }
  }

  game_camera(_alpha = 1) { return JSON.stringify(this._defaultCamera()) }
  game_views(_alpha = 1, _width = 320, _height = 180) { return JSON.stringify([]) }
  game_render_targets(_alpha = 1) { return JSON.stringify({}) }
  missed_cuts(_shownTick = -1) { return 'null' }
  motion_sample(_ids, _alpha = 1) { return JSON.stringify([]) }

  bindings(layoutJson, overridesJson) {
    const layout = safeJsonParse(layoutJson, {}) || {}
    const remap = safeJsonParse(overridesJson, {}) || {}
    return JSON.stringify({ layout, remap, bindings: [] })
  }

  takeProgress() {
    const p = this._progress
    this._progress = null
    return p
  }

  offerProgress(docJson) {
    const doc = safeJsonParse(docJson, null)
    if (!doc || typeof doc !== 'object') throw new Error('Invalid progress document')
    this._progress = JSON.stringify(doc)
  }

  levelHeader() {
    const entities = this._world.scene?.entities ?? []
    return JSON.stringify({
      scene: this._levelId,
      ids: entities.map((ent) => ent.id),
      environment: this._world.game?.environment ?? {},
    })
  }

  levelStatus() {
    return JSON.stringify({
      id: this._levelId,
      serial: this._levelSerial,
      pending: null,
      cancelling: false,
      last: null,
      cell: null,
    })
  }

  levelFlags() { return 0 }
  prepareLevel() {}

  navigationCopy() {
    const copy = new Game(this._worldText, this._code, this._navTiles)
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
    if (Number.isInteger(seed)) this._seed = seed
    if (Number.isInteger(seat)) this._seat = seat
    this._tick = 0
    this._ended = false
    this._controls = {}
    this._events = []
  }

  seek(tick) {
    const t = Math.max(0, tick | 0)
    this._tick = t
  }

  save() {
    return JSON.stringify({
      version: 1,
      seed: this._seed,
      seat: this._seat,
      tick: this._tick,
      level: this._levelId,
      params: this._params,
      inputs: [],
    })
  }

  restore(text) {
    const rec = safeJsonParse(text, null)
    if (!rec || typeof rec !== 'object') throw new Error('Invalid save record')
    if (Number.isInteger(rec.seed)) this._seed = rec.seed
    if (Number.isInteger(rec.seat)) this._seat = rec.seat
    if (Number.isInteger(rec.tick)) this._tick = Math.max(0, rec.tick)
    if (typeof rec.level === 'string') this._levelId = rec.level
    if (rec.params && typeof rec.params === 'object') this._params = { ...rec.params }
  }

  resume(saved) {
    if (typeof saved === 'string') this.restore(saved)
  }

  keep() {
    const record = this.save()
    return {
      record: () => record,
      state: (build = '') => getEncoder().encode(JSON.stringify({ build, record })),
      free() {},
    }
  }

  beginSave(recordText, _stateBytes, _build) {
    const rec = safeJsonParse(recordText, null)
    if (!rec || typeof rec !== 'object') throw new Error('Invalid save record')
    const targetTick = Math.max(0, rec.tick | 0)
    let curTick = targetTick
    return {
      _recordText: recordText,
      advance: (_ms) => { curTick = targetTick; return true },
      tick: () => curTick,
      ticks: () => targetTick,
      free() {},
    }
  }

  finishSave(replay) {
    if (replay?._recordText) this.restore(replay._recordText)
    replay?.free?.()
  }

  params() { return JSON.stringify(this._params) }

  describe_params() {
    const entries = {}
    for (const [k, v] of Object.entries(this._params)) {
      entries[k] = k in this._paramPreviews
        ? { value: this._paramPreviews[k], source: 'preview' }
        : { value: v, source: 'default' }
    }
    return JSON.stringify({ params: entries })
  }

  set_param(name, valueJson) {
    this._params[name] = JSON.parse(valueJson)
    return this._tick
  }

  set_param_preview(name, valueJson) {
    this._paramPreviews[name] = JSON.parse(valueJson)
  }

  clear_param_preview(name = '') {
    if (!name) this._paramPreviews = {}
    else delete this._paramPreviews[name]
  }

  trigger(name, detailJson = 'null') {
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
        camera: this._defaultCamera(),
        lighting: {},
        cues: [],
        markers: [],
        triggers: [],
      },
    })
  }

  reloadProgram(projectJson, code, _fromRev, toRev) {
    this._worldText = String(projectJson ?? this._worldText)
    this._world = safeJsonParse(this._worldText, this._world) || this._world
    if (code) this._code = code instanceof Uint8Array ? code : new Uint8Array(code)
    if (toRev !== undefined) this._edition = String(toRev)
    return JSON.stringify({ ok: true, tick: this._tick })
  }

  swapScene(projectJson, _fromRev, toRev, _poseMode) {
    this._worldText = String(projectJson ?? this._worldText)
    this._world = safeJsonParse(this._worldText, this._world) || this._world
    if (toRev !== undefined) this._edition = String(toRev)
    return JSON.stringify({ ok: true, tick: this._tick })
  }

  settledPoseOps() { return JSON.stringify([]) }

  free() {}
}

export class CameraController {
  static foundationLimit() { return 64 * 1024 * 1024 }
  constructor(_game, _renderer, foundationBytes = new Uint8Array()) {
    this._foundationBytes = foundationBytes?.byteLength ?? 0
    this._lastEye = null
  }
  solve(_game, _renderer, requestJson, _seconds = 0, cut = false) {
    const req = safeJsonParse(requestJson, {}) || {}
    if (req.arm?.invalid) throw new Error('invalid camera arm request')
    const eye = Array.isArray(req.eye) && req.eye.length === 3 ? req.eye.slice() : [0, 4, 10]
    const target = Array.isArray(req.target) && req.target.length === 3 ? req.target.slice() : [0, 0, 0]
    const fov = Number.isFinite(req.fov) ? Math.max(5, Math.min(155, req.fov)) : 60
    const roll = Number.isFinite(req.roll) ? req.roll : 0
    this._lastEye = eye
    return JSON.stringify({
      status: 'ok',
      reset: Boolean(cut),
      resolved: { eye, target, fov, roll },
    })
  }
  free() { this._lastEye = null }
}

// ---------------------------------------------------------------------------
// Input Rules, Gamepad Naming, Deadzone & Haptics (matching `web/input.mjs`)
// ---------------------------------------------------------------------------

const VALID_KEY_PART = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,95}$/
const RESERVED_KEY = /(^|\+)(Escape|Tab|F\d+|CapsLock|NumLock|ContextMenu|Unidentified)$/
const MOD_ALIASES = Object.freeze({
  Control: ['ControlLeft', 'ControlRight'],
  Shift: ['ShiftLeft', 'ShiftRight'],
  Alt: ['AltLeft', 'AltRight'],
  Meta: ['MetaLeft', 'MetaRight'],
})

export function bindingCode(code) {
  if (typeof code !== 'string' || !code.length) return undefined
  const parts = code.split('+')
  if (!parts.every((p) => VALID_KEY_PART.test(p))) return undefined
  if (RESERVED_KEY.test(code)) return undefined
  return code
}

export function bindingSlots(code) {
  const valid = bindingCode(code)
  if (!valid) return []
  if (Object.hasOwn(MOD_ALIASES, valid)) return MOD_ALIASES[valid].slice()
  return [valid]
}

const BUTTON_PRESETS = Object.freeze({
  playstation: ['Cross', 'Circle', 'Square', 'Triangle', 'L1', 'R1', 'L2', 'R2', 'Create', 'Options', 'L3', 'R3', 'Up', 'Down', 'Left', 'Right', 'PS'],
  nintendo: ['B', 'A', 'Y', 'X', 'L', 'R', 'ZL', 'ZR', 'Minus', 'Plus', 'L3', 'R3', 'Up', 'Down', 'Left', 'Right', 'Home'],
  xbox: ['A', 'B', 'X', 'Y', 'LB', 'RB', 'LT', 'RT', 'View', 'Menu', 'LS', 'RS', 'Up', 'Down', 'Left', 'Right', 'Xbox'],
  generic: ['South', 'East', 'West', 'North', 'L1', 'R1', 'L2', 'R2', 'Select', 'Start', 'L3', 'R3', 'Up', 'Down', 'Left', 'Right', 'Home'],
})

function detectControllerFamily(id) {
  const lower = String(id || '').toLowerCase()
  if (/dualsense|dualshock|playstation|sony|054c/.test(lower)) return 'playstation'
  if (/nintendo|switch|joy-con|pro controller|057e/.test(lower)) return 'nintendo'
  if (/xbox|xinput|microsoft|045e/.test(lower)) return 'xbox'
  return 'generic'
}

export function buttonNames(id = '') {
  const family = detectControllerFamily(id)
  return JSON.stringify({ family, buttons: BUTTON_PRESETS[family] })
}

export function radial(x, y, deadzone = 0.17) {
  const nx = Number(x) || 0
  const ny = Number(y) || 0
  const dz = Math.max(0, Math.min(0.99, Number(deadzone) || 0))
  const m = Math.hypot(nx, ny)
  if (m <= dz || m === 0) return Float64Array.of(0, 0)
  const s = Math.min(1, (m - dz) / (1 - dz)) / m
  return Float64Array.of(nx * s, ny * s)
}

export function rumbleEffect(strong = 0, weak = 0, ticks = 1) {
  const s = Math.max(0, Math.min(1, Number(strong) || 0))
  const w = Math.max(0, Math.min(1, Number(weak) || 0))
  const t = Math.max(0, Number(ticks) || 0)
  const ms = Math.round((t * 1000) / 60)
  return Float64Array.of(s, w, ms)
}

export class InputRules {
  constructor() {
    this._sources = new Map()
    this._bindings = new Map()
    this._changes = []
    this._edges = new Map()
    this._pads = new Map()
    this._axes = {}
    this._dropped = 0
    this._lastPad = null
    this._hapticsSeen = new Set()
    this._hapticsReached = 0
    this._hapticsRefused = 0
    this._hapticsLast = null
    this._fingers = new Map()
    this._menuQueue = []
    this._capture = null
  }

  get dropped() { return this._dropped }
  get connected() { return this._pads.size }

  modifiers(shift, control, alt, meta) {
    return (shift ? 1 : 0) | (control ? 2 : 0) | (alt ? 4 : 0) | (meta ? 8 : 0)
  }

  bind(mapping) {
    const parsed = safeJsonParse(mapping, null)
    this._bindings.clear()
    const list = Array.isArray(parsed) ? parsed : (parsed?.bindings ?? [])
    for (const b of list) {
      if (!b || !b.id) continue
      for (const k of b.keys ?? []) {
        for (const slot of bindingSlots(k)) this._bindings.set(slot, b)
      }
    }
  }

  controls(mapping) { this.bind(mapping) }
  bound(code) { return this._bindings.has(String(code ?? '')) }
  boundWith(code, _modifiers = 0) { return this.bound(code) }

  key(code, down) { return this.keyWith(code, down, 0) }
  keyWith(code, down, _modifiers = 0) {
    const b = this._bindings.get(String(code ?? ''))
    if (!b) return false
    this.set('key:' + code, b.id, b.ref ?? '', b.sign ?? 1, Boolean(b.action), Boolean(down))
    return true
  }

  button(button, pointer, down) { return this.buttonWith(button, pointer, down, 0) }
  buttonWith(button, pointer, down, _modifiers = 0) {
    const src = `ptr:${pointer}:${button}`
    this.set(src, 'mouse' + button, '', 1, true, Boolean(down))
  }

  captureKey(code, down, _modifiers = 0) {
    if (!down) return null
    const valid = bindingCode(code)
    this._capture = valid ?? null
    return this._capture
  }
  clearCapture() { this._capture = null }

  set(source, id, ref = '', sign = 1, action = false, down = false) {
    const src = String(source)
    const entry = { id: String(id), ref: String(ref || ''), sign: Number(sign) || 1, action: Boolean(action), value: down ? 1 : 0 }
    if (down) {
      this._sources.set(src, entry)
      this._edges.set(entry.id, entry.action ? 1 : entry.sign)
    } else {
      this._sources.delete(src)
    }
    this._changes.push([src, entry.ref, entry.id, Boolean(down), entry.value])
  }

  source(source) {
    const entry = this._sources.get(String(source))
    return entry ? JSON.stringify(entry) : undefined
  }
  sources() { return [...this._sources.keys()] }

  changes() {
    if (!this._changes.length) return undefined
    const out = JSON.stringify(this._changes)
    this._changes.length = 0
    return out
  }

  clearQueue() {
    this._sources.clear()
    this._edges.clear()
    this._changes.length = 0
  }

  axis(name, level) { this._axes[String(name)] = Number(level) || 0 }
  raise(name, value) { this._axes[String(name)] = Number(value) || 0 }
  look(dx, dy, _locked) {
    this._axes.lookDX = (this._axes.lookDX || 0) + (Number(dx) || 0)
    this._axes.lookDY = (this._axes.lookDY || 0) + (Number(dy) || 0)
  }

  sampleQueue(analogJson = '{}') {
    const out = { ...(safeJsonParse(analogJson, {}) || {}), ...this._axes }
    for (const entry of this._sources.values()) {
      out[entry.id] = entry.action ? 1 : Math.max(-1, Math.min(1, (out[entry.id] || 0) + entry.sign))
    }
    for (const [id, val] of this._edges) {
      if (!(id in out)) out[id] = val
    }
    return JSON.stringify(out)
  }

  sample(_playing, _menu, _focused, _locked, _captured) {
    return this.sampleQueue('{}')
  }

  commit() {
    this._edges.clear()
    this._axes = {}
  }

  pad(index, id, buttons, x, y, lookX, lookY, rumble) {
    const family = detectControllerFamily(id)
    const info = {
      index: index | 0,
      id: String(id || ''),
      family,
      buttons: Array.from(buttons ?? []),
      axes: [Number(x) || 0, Number(y) || 0, Number(lookX) || 0, Number(lookY) || 0],
      rumble: Boolean(rumble),
    }
    this._pads.set(info.index, info)
    this._lastPad = { family, buttons: BUTTON_PRESETS[family], inUse: true }
  }

  poll(_menu = false) { return [] }
  levels() { return JSON.stringify(this._axes) }
  controller() { return JSON.stringify(this._lastPad) }
  resetPads() { this._pads.clear(); this._lastPad = null }
  dropPad(index) { return this._pads.delete(index | 0) }

  rumble(_seat, strong, weak, ticks) {
    const [s, w, ms] = rumbleEffect(strong, weak, ticks)
    const out = []
    for (const p of this._pads.values()) {
      if (p.rumble && ms > 0) out.push(p.index, s, w, ms)
    }
    return Float64Array.from(out)
  }

  rumbleRefused() { this._hapticsRefused++ }
  inspectPads() { return JSON.stringify({ connected: this._pads.size, pads: [...this._pads.values()] }) }

  acceptHaptics(eventsJson, _tick, live, all) {
    const events = safeJsonParse(eventsJson, []) || []
    if (!live || all) return '[]'
    const accepted = []
    for (const ev of events) {
      if (!ev || this._hapticsSeen.has(ev.id)) continue
      this._hapticsSeen.add(ev.id)
      const detail = safeJsonParse(ev.detail, {}) || {}
      accepted.push(detail)
      this._hapticsLast = detail
    }
    return JSON.stringify(accepted)
  }

  hapticsReached(count) { this._hapticsReached += Math.max(0, count | 0) }
  inspectHaptics() {
    return JSON.stringify({ reached: this._hapticsReached, refused: this._hapticsRefused, last: this._hapticsLast })
  }

  land(id, x, y, _control) { this._fingers.set(id, { x, y }) }
  slide(id, x, y, _playing, _locked) { this._fingers.set(id, { x, y }) }
  lift(id) { this._fingers.delete(id) }
  inspectFingers() { return JSON.stringify([...this._fingers.entries()]) }
  menuEvent(event) { this._menuQueue.push(event) }
  menuInput(name, value) { this._menuQueue.push({ name, value }) }
  clearMenu() { this._menuQueue.length = 0 }
  reset() { this.clearQueue(); this.resetPads(); this.clearMenu(); this._fingers.clear() }
  free() { this.reset() }
}

// ---------------------------------------------------------------------------
// Procedural Audio Bank & Acoustic Occlusion Probe (`web/audio-*.mjs`)
// ---------------------------------------------------------------------------

export class SoundBank {
  constructor(configJson = '{}') {
    this._config = safeJsonParse(configJson, {}) || {}
    this._samples = new Map()
    this._clips = new Map()
    this._limits = { bytes: 64 * 1024 * 1024, fileBytes: 16 * 1024 * 1024, streamBytes: 64 * 1024 * 1024, streamFileBytes: 16 * 1024 * 1024 }
    this._spatial = Boolean(this._config.graphMix?.spatial)
    this._framesRendered = 0
  }

  limitSamples(budgetsJson) {
    const b = safeJsonParse(budgetsJson, null)
    if (b && typeof b === 'object') this._limits = { ...this._limits, ...b }
  }

  bindSample(id, bytes) {
    this._samples.set(String(id), bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes ?? 0))
  }

  bindClip(id, pcm) {
    this._clips.set(String(id), pcm instanceof Float32Array ? pcm : new Float32Array(pcm ?? 0))
  }

  inspect() {
    const graphsObj = this._config.graphs ?? {}
    const graphs = Object.entries(graphsObj).map(([id, def]) => ({
      id,
      continuous: Boolean(def?.continuous),
      frames: Number(def?.frames) || 800,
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
      samples: this._samples.size ? { files: Object.fromEntries([...this._samples.keys()].map((k) => [k, true])), limits: this._limits } : null,
    })
  }

  clip(id) {
    const existing = this._clips.get(String(id))
    if (existing) return existing.slice()
    const frames = Number(this._config.graphs?.[id]?.frames) || 800
    return new Float32Array(frames * 2)
  }

  clipInfo(id) {
    const pcm = this._clips.get(String(id))
    const frames = pcm ? (pcm.length >>> 1) : (Number(this._config.graphs?.[id]?.frames) || 800)
    return JSON.stringify({ id: String(id), frames, rate: 48000, channels: 2, levels: { peak: 0, rms: 0, clipped: 0 } })
  }

  impulse() { return new Float32Array(0) }
  resetStream() { this._framesRendered = 0 }

  streamBuses(_eventsJson, frames = 128) {
    const n = Math.max(0, frames | 0)
    const lanes = this._spatial ? 10 : 5
    this._framesRendered += n
    return new Float32Array(n * lanes * 2)
  }

  stream(eventsJson, frames = 128) { return this.streamBuses(eventsJson, frames) }

  streamInspect() {
    return JSON.stringify({
      runtime: 'venom-wasm32',
      spatial: this._spatial,
      framesRendered: this._framesRendered,
      voices: 0,
    })
  }

  mix(_schedule) { return new Float32Array(0) }
  report() { return this.streamInspect() }
  free() { this._samples.clear(); this._clips.clear() }
}

export class SoundProbe {
  constructor(configJson = '{}') {
    this._config = safeJsonParse(configJson, {}) || {}
  }
  static open(configJson = '{}') {
    return new SoundProbe(configJson)
  }
  measure(_game, _x, _y, _z, _soundsJson, _clock) {
    return '[]'
  }
  jump() {}
  free() {}
}
