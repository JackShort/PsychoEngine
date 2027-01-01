// PsychoEngine Venom WebAssembly Player & 36-Opcode WebGPU Command-Buffer Driver.
// Drop-in zero-dependency replacement for `./player.js` imported by `web/runtime.mjs`,
// `web/materials.mjs`, `web/delivery.mjs`, `web/pipelines.mjs`, `web/audio-worklet.mjs`,
// `web/audio-graphs.mjs`, `web/input.mjs`, `web/levels.mjs`, and `web/network*.mjs`.
//
// Zero external dependencies, zero `wasm-bindgen`, and strictly 0 host imports
// required by the freestanding Venom `wasm32-unknown-unknown` binary.

export function computeLetterboxRect(videoWidth, videoHeight, targetWidth, targetHeight) {
  if (!(videoWidth > 0 && videoHeight > 0 && targetWidth > 0 && targetHeight > 0)) return [0, 0, 1, 1]
  const videoAspect = videoWidth / videoHeight
  const targetAspect = targetWidth / targetHeight
  if (Math.abs(videoAspect - targetAspect) < 1e-4) return [0, 0, 1, 1]
  if (targetAspect > videoAspect) {
    const w = videoAspect / targetAspect
    return [(1 - w) * 0.5, 0, w, 1]
  }
  const h = targetAspect / videoAspect
  return [0, (1 - h) * 0.5, 1, h]
}

export const ABI_VERSION = 2
export const HEADER_WORDS = 12
export const OPCODE_COUNT = 36
export const COMPILED_PLUGIN_COUNT = 15

const WEB_UPSCALER_WGSL = /* wgsl */ `
struct UpscaleParams {
  in_size: vec2<u32>,
  out_size: vec2<u32>,
  jitter: vec2<f32>,
  sharpness: f32,
  flags: u32,
};
@group(0) @binding(0) var<uniform> params: UpscaleParams;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var history_tex: texture_2d<f32>;
@group(0) @binding(3) var motion_tex: texture_2d<f32>;
@group(0) @binding(4) var out_tex: texture_storage_2d<rgba16float, write>;

fn sample_bilinear_clamped(tex: texture_2d<f32>, uv: vec2<f32>, dims: vec2<u32>) -> vec4<f32> {
  let fdim = vec2<f32>(dims);
  let p = clamp(uv * fdim - vec2<f32>(0.5), vec2<f32>(0.0), max(fdim - vec2<f32>(1.0), vec2<f32>(0.0)));
  let i0 = vec2<i32>(floor(p));
  let i1 = min(i0 + vec2<i32>(1), vec2<i32>(dims) - vec2<i32>(1));
  let f = fract(p);
  let c00 = textureLoad(tex, i0, 0);
  let c10 = textureLoad(tex, vec2<i32>(i1.x, i0.y), 0);
  let c01 = textureLoad(tex, vec2<i32>(i0.x, i1.y), 0);
  let c11 = textureLoad(tex, i1, 0);
  return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  if (gid.x >= params.out_size.x || gid.y >= params.out_size.y) { return; }
  let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(params.out_size);
  let in_uv = clamp(uv - params.jitter / max(vec2<f32>(params.in_size), vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
  let cur = sample_bilinear_clamped(color_tex, in_uv, params.in_size);
  let base_i = clamp(vec2<i32>(in_uv * vec2<f32>(params.in_size)), vec2<i32>(0), max(vec2<i32>(params.in_size) - vec2<i32>(1), vec2<i32>(0)));
  let n0 = textureLoad(color_tex, clamp(base_i + vec2<i32>(-1, 0), vec2<i32>(0), vec2<i32>(params.in_size) - vec2<i32>(1)), 0).rgb;
  let n1 = textureLoad(color_tex, clamp(base_i + vec2<i32>( 1, 0), vec2<i32>(0), vec2<i32>(params.in_size) - vec2<i32>(1)), 0).rgb;
  let n2 = textureLoad(color_tex, clamp(base_i + vec2<i32>( 0,-1), vec2<i32>(0), vec2<i32>(params.in_size) - vec2<i32>(1)), 0).rgb;
  let n3 = textureLoad(color_tex, clamp(base_i + vec2<i32>( 0, 1), vec2<i32>(0), vec2<i32>(params.in_size) - vec2<i32>(1)), 0).rgb;
  let cmin = min(cur.rgb, min(min(n0, n1), min(n2, n3)));
  let cmax = max(cur.rgb, max(max(n0, n1), max(n2, n3)));
  var rgb = cur.rgb;
  let temporal = (params.flags & 1u) != 0u;
  let reset = (params.flags & 2u) != 0u;
  if (temporal && !reset) {
    let mv = textureLoad(motion_tex, base_i, 0).xy;
    let prev_uv = uv - mv;
    if (prev_uv.x >= 0.0 && prev_uv.x <= 1.0 && prev_uv.y >= 0.0 && prev_uv.y <= 1.0) {
      let hist = clamp(sample_bilinear_clamped(history_tex, prev_uv, params.out_size).rgb, cmin, cmax);
      rgb = mix(hist, cur.rgb, 0.14);
    }
  }
  let sharp = clamp(params.sharpness, 0.0, 1.0);
  if (sharp > 0.001) {
    let avg = (n0 + n1 + n2 + n3) * 0.25;
    rgb = clamp(rgb + (rgb - avg) * (sharp * 0.45), vec3<f32>(0.0), vec3<f32>(65504.0));
  }
  textureStore(out_tex, vec2<i32>(gid.xy), vec4<f32>(rgb, cur.a));
}
`

const WEB_EXTERNAL_VIDEO_WGSL = /* wgsl */ `
struct ExtVideoParams {
  viewport_rect: vec4<f32>,
  border_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> params: ExtVideoParams;
@group(0) @binding(1) var video_tex: texture_external;
@group(0) @binding(2) var video_samp: sampler;
struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> VsOut {
  var pts = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
  let p = pts[i];
  return VsOut(vec4<f32>(p, 0.0, 1.0), vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5));
}
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
  let r = params.viewport_rect;
  let u = (in.uv.x - r.x) / max(r.z, 1e-5);
  let v = (in.uv.y - r.y) / max(r.w, 1e-5);
  if (u < 0.0 || u > 1.0 || v < 0.0 || v > 1.0) { return params.border_color; }
  return textureSampleBaseClampToEdge(video_tex, video_samp, vec2<f32>(u, v));
}
`

const WEB_VIDEO_2D_WGSL = /* wgsl */ `
struct ExtVideoParams {
  viewport_rect: vec4<f32>,
  border_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> params: ExtVideoParams;
@group(0) @binding(1) var video_tex: texture_2d<f32>;
@group(0) @binding(2) var video_samp: sampler;
struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> VsOut {
  var pts = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
  let p = pts[i];
  return VsOut(vec4<f32>(p, 0.0, 1.0), vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5));
}
@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
  let r = params.viewport_rect;
  let u = (in.uv.x - r.x) / max(r.z, 1e-5);
  let v = (in.uv.y - r.y) / max(r.w, 1e-5);
  let c = textureSampleLevel(video_tex, video_samp, clamp(vec2<f32>(u, v), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
  if (u < 0.0 || u > 1.0 || v < 0.0 || v > 1.0) { return params.border_color; }
  return c;
}
`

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
  SCENE_READY: 68,
  CREATE_UPSCALER: 69,
  DISPATCH_UPSCALER: 70,
  DESTROY_UPSCALER: 71,
  PIPELINE_LATER: 77,
})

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
  // 11 to 35: the same numbers as `pe::format` in ffi/wgpu/dawn/objects.cpp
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

// Names for the other numbers of the wide operations, matching ffi/wgpu/dawn/objects.cpp and pipelines.cpp.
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

let _decoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null
if (_decoder) _decoder.decode()
let _encoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null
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
      // A runtime allocation failure can leave the allocator locked. Preserve
      // the first trap even if notifying the worker pool fails.
      const trap = readLastTrap()
      try { activeWasm?.exports?.pe_prepare_stopped?.() } catch {}
      if (trap) {
        const reason = trap.kind === 7 ? 'out of memory' : err.message
        throw new Error(`Venom Wasm trap (kind=${trap.kind}, expr=${trap.exprId}, fn=${trap.fnName}): ${reason}`, { cause: err })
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
  // The poisoned instance must be replaced. Re-entering from a finally
  // block can mask the original failure with another trap in blood_free.
  if (poisoned && e === activeWasm?.exports) return
  if (ptr && cap > 0) e.blood_free(ptr, cap)
}

/** Room for uploads that stays between two pictures */
const PAYLOAD_KEPT = 32 * 1024 * 1024

function growScratch(e, slot, needBytes) {
  if (needBytes <= slot.cap) return
  if (slot.ptr) e.blood_free(slot.ptr, slot.cap)
  // The upload buffer lives for the lifetime of the driver. A single large
  // frame should not keep nearly twice its size in linear memory. Above
  // 1 MiB, grow by 25% or directly to the request, in whole Wasm pages.
  let next = Math.max(256, slot.cap * 2)
  if (needBytes >= 1024 * 1024) {
    next = Math.ceil(Math.max(needBytes, slot.cap * 1.25) / 65536) * 65536
  } else {
    while (next < needBytes) next *= 2
  }
  slot.ptr = 0
  slot.cap = 0
  if (next > 0xffffffff) next = needBytes
  if (next > 0xffffffff) throw new RangeError('Scratch request exceeds Wasm32 memory')
  const ptr = e.blood_alloc(next, 16) >>> 0
  if (!ptr) throw new Error(`blood_alloc(${next}, 16) returned null`)
  slot.ptr = ptr
  slot.cap = next
}

function unwrapWasmInput(input) {
  if (input && typeof input === 'object' && !(input instanceof WebAssembly.Module) &&
      !(input instanceof ArrayBuffer) && !ArrayBuffer.isView(input) && !(input instanceof URL)) {
    const proto = Object.getPrototypeOf(input)
    const isPlain = proto === Object.prototype || proto === null
    if ('module' in input && input.module !== undefined && (isPlain || !(typeof Response !== 'undefined' && input instanceof Response))) {
      return input.module
    }
    if ('module_or_path' in input && input.module_or_path !== undefined && (isPlain || !(typeof Response !== 'undefined' && input instanceof Response))) {
      return input.module_or_path
    }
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

function attachPlayerWrappers(wasmObj) {
  wasmObj.setSpeakerSpatialMode = (speakerOrHandle, mode) =>
    callSpeakerSpatialMode(wasmObj.exports, speakerOrHandle, mode)
  wasmObj.syncGameAcoustics = (speakerOrHandle, gameOrHandle) =>
    callSpeakerSyncGameAcoustics(wasmObj.exports, speakerOrHandle, gameOrHandle)
  wasmObj.gameAcousticsSnapshotJson = (gameOrHandle) =>
    callGameAcousticsSnapshotJson(wasmObj.exports, gameOrHandle)
  wasmObj.applySpeakerAcousticsJson = (speakerOrHandle, snapshotJson) =>
    callSpeakerApplyAcousticsJson(wasmObj.exports, speakerOrHandle, snapshotJson)
  wasmObj.enableSpeakerVoip = (speakerOrHandle, order = 1, maxSeats = 16) =>
    callSpeakerVoipEnable(wasmObj.exports, speakerOrHandle, order, maxSeats)
  wasmObj.setSpeakerVoipSeat = (speakerOrHandle, seatId, x, y, z, gain = 1, muted = false) =>
    callSpeakerVoipSeat(wasmObj.exports, speakerOrHandle, seatId, x, y, z, gain, muted)
  wasmObj.submitSpeakerVoipPcm = (speakerOrHandle, seatId, pcm) =>
    callSpeakerVoipSubmit(wasmObj.exports, speakerOrHandle, seatId, pcm)
  wasmObj.registerGpuVideo = (rendererOrHandle, trackId, width, height, targetOrOpts) =>
    callGpuVideoRegister(wasmObj.exports, rendererOrHandle, trackId, width, height, targetOrOpts)
  wasmObj.unregisterGpuVideo = (rendererOrHandle, trackId) =>
    callGpuVideoUnregister(wasmObj.exports, rendererOrHandle, trackId)
  wasmObj.noteGpuVideoFrame = (rendererOrHandle, trackId, ptsNs) =>
    callGpuVideoNoteFrame(wasmObj.exports, rendererOrHandle, trackId, ptsNs)
  return wasmObj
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
  activeWasm = attachPlayerWrappers({
    module: info.module,
    instance,
    exports: exportsObj,
    memory: mem,
    thread_stack_size: typeof thread_stack_size === 'number' ? thread_stack_size : undefined,
    imports: info.importCount,
    nameSections: info.nameSections,
  })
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
  activeWasm = attachPlayerWrappers({
    module: info.module,
    instance,
    exports: exportsObj,
    memory: mem,
    thread_stack_size: typeof thread_stack_size === 'number' ? thread_stack_size : undefined,
    imports: info.importCount,
    nameSections: info.nameSections,
  })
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

// Merge the engine's diagnostic fields into the caller's existing report.
// Optional fields stay absent for features that did not execute.
function applyGpuTimings(report, values) {
  if (report.customMaterials) {
    Object.assign(report.customMaterials, values.compilation)
    for (const m of report.customMaterials.masters) {
      Object.assign(m, Object.hasOwn(values.masters, m.id) ? values.masters[m.id] : values.uncompiled)
    }
  }
  for (const layer of report.sunShadowAttribution?.cascades ?? []) {
    Object.assign(layer, values.cascades[layer.index])
  }
  for (const stage of report.graphics?.stages ?? []) {
    if (stage.executing && Object.hasOwn(values.stages, stage.id)) stage.timing = values.stages[stage.id]
  }
  for (const [path, value] of Object.entries(values.fields)) {
    const keys = path.split('.'), field = keys.pop()
    let parent = report
    for (const key of keys) parent = parent?.[key]
    if (parent && typeof parent === 'object') parent[field] = value
  }
}

// Static ABI shared with the Rust browser player. Device objects stay in
// JavaScript. Recovery and startup decisions use the compiled engine.
export class GpuPolicy {
  static delay() { return requireWasm().exports.pe_gpu_loss_delay() }
  static materials(enabled, ready, total, failed, elapsed, timeout) {
    return requireWasm().exports.pe_gpu_materials_wait(enabled,ready,total,failed,elapsed,timeout)
  }
  static view(pages, maps, light, elapsed, timeout) {
    return requireWasm().exports.pe_gpu_view_wait(pages,maps,light,elapsed,timeout)
  }
  static connection(age, lossAge, opened, report) {
    return requireWasm().exports.pe_gpu_connection(age, lossAge, opened, report)
  }
  static recover(reason, terminal, unavailable, opened, attempts, since) {
    const e = requireWasm().exports
    return withU8(e, reason, (p,n) => e.pe_gpu_recover(p,n,terminal,unavailable,opened,attempts,since))
  }
  static second(unavailable, seen) { return !!requireWasm().exports.pe_gpu_second(unavailable, seen) }
  static later(frame) { return !!requireWasm().exports.pe_gpu_later(frame) }
  static stuck(idle) { return !!requireWasm().exports.pe_gpu_worker_stuck(idle) }
  static hold(known, found, elapsed, prior) { return requireWasm().exports.pe_gpu_hold(known,found,elapsed,prior) }
}

const EMPTY_U32 = new Uint32Array(0)
const EMPTY_F32 = new Float32Array(0)
const EMPTY_U8 = new Uint8Array(0)
const SHARED_UPLOAD_STEADY_CAP = 2 * 1024 * 1024
const GPU_SYNC_SUBMITTED_SEQ = 0
const GPU_SYNC_SUBMITTED_DRAW = 1
const GPU_SYNC_FAILED = 2
// Grows with every message and every part of a long picture that the worker finishes.
const GPU_SYNC_STEPS = 3
const GPU_POOL_SLOTS = 2
const GPU_POOL_INIT_CMDS = 16 * 1024
const GPU_POOL_INIT_PAY = 64 * 1024
const GPU_BACKPRESSURE_WAIT_SLICE_MS = 50
// How often this side looks whether a worker with work comes further.
const GPU_LOOK_MS = 1000

const GPU_CAP_LIMIT_KEYS = [
  'maxTextureDimension1D',
  'maxTextureDimension2D',
  'maxTextureDimension3D',
  'maxTextureArrayLayers',
  'maxBindGroups',
  'maxBindGroupsPlusVertexBuffers',
  'maxBindingsPerBindGroup',
  'maxDynamicUniformBuffersPerPipelineLayout',
  'maxDynamicStorageBuffersPerPipelineLayout',
  'maxSampledTexturesPerShaderStage',
  'maxSamplersPerShaderStage',
  'maxStorageBuffersPerShaderStage',
  'maxStorageTexturesPerShaderStage',
  'maxUniformBuffersPerShaderStage',
  'maxUniformBufferBindingSize',
  'maxStorageBufferBindingSize',
  'minUniformBufferOffsetAlignment',
  'minStorageBufferOffsetAlignment',
  'maxVertexBuffers',
  'maxBufferSize',
  'maxVertexAttributes',
  'maxVertexBufferArrayStride',
  'maxInterStageShaderVariables',
  'maxColorAttachments',
  'maxColorAttachmentBytesPerSample',
  'maxComputeWorkgroupStorageSize',
  'maxComputeInvocationsPerWorkgroup',
  'maxComputeWorkgroupSizeX',
  'maxComputeWorkgroupSizeY',
  'maxComputeWorkgroupSizeZ',
  'maxComputeWorkgroupsPerDimension',
]

const GPU_CAP_FEATURE_KEYS = [
  'shader-f16',
  'texture-compression-bc',
  'texture-compression-astc',
  'texture-compression-etc2',
  'timestamp-query',
  'primitive-index',
  'indirect-first-instance',
]

function gpuMasterOffset(label) {
  if (label.length > 16 && label.startsWith('custom material ')) return 16
  if (label.length > 12 && label.startsWith('custom gbuf ')) return 12
  return 0
}

function isOwnedGpuKind(kind) {
  return kind === OP.CREATE_BUFFER || kind === OP.CREATE_TEXTURE || kind === OP.CREATE_QUERY_SET
}

function gpuKeyText(cmds, ip, len, payloadU8, at, out) {
  if (at + 2 > len) return -1
  const start = cmds[ip + at] >>> 0
  const n = cmds[ip + at + 1] >>> 0
  if (start + n > payloadU8.byteLength || out.length + 1 + n > 4096) return -1
  out.push(n)
  for (let j = 0; j < n; j++) out.push(payloadU8[start + j])
  return at + 2
}

function gpuKeyStage(cmds, ip, len, payloadU8, at, out) {
  at += 1
  at = gpuKeyText(cmds, ip, len, payloadU8, at, out)
  if (at < 0 || at >= len || out.length >= 4096) return -1
  const constants = cmds[ip + at] >>> 0
  out.push(constants)
  at += 1
  for (let c = 0; c < constants; c++) {
    at = gpuKeyText(cmds, ip, len, payloadU8, at, out)
    if (at < 0 || at + 2 > len || out.length + 2 > 4096) return -1
    out.push(cmds[ip + at] >>> 0, cmds[ip + at + 1] >>> 0)
    at += 2
  }
  return at
}

/**
 * Pure-JS equivalent of `pe_gpu_cache_key` (targets/player-web/src/gpu_keys.blood),
 * allowing the dedicated GPU submit worker to compute identical pipeline/layout
 * cache keys without a Wasm instance.
 */
export function computeGpuCacheKey(preferredFormat, cmds, ip, payloadU8, layout = 0, moduleId = 0, fragment = 0) {
  const hdr = cmds[ip] >>> 0
  const op = hdr & 0xffff
  const len = hdr >>> 16
  if (len < 3 || ip + len > cmds.length) return null
  const out = [op, layout >>> 0, moduleId >>> 0, fragment >>> 0]
  let at = 2
  let end = len
  if (op === OP.CREATE_BIND_GROUP_LAYOUT || op === OP.WIDE_LAYOUT) {
    // Immediate descriptor words only.
  } else {
    if (!moduleId || (cmds[ip + 2] !== 0 && !layout)) return null
    if (op === OP.CREATE_RENDER_PIPELINE || op === OP.CREATE_COMPUTE_PIPELINE) {
      at = 4
      at = gpuKeyText(cmds, ip, len, payloadU8, at, out)
      if (at < 0) return null
      if (op === OP.CREATE_RENDER_PIPELINE) {
        at = gpuKeyText(cmds, ip, len, payloadU8, at, out)
        if (at < 0) return null
      }
      end -= 1 // omit compile mode
    } else if (op === OP.WIDE_RENDER_PIPELINE) {
      at = 5 // omit optional label before stages
      at = gpuKeyStage(cmds, ip, len, payloadU8, at, out)
      if (at < 0 || at >= end || (cmds[ip + at] !== 0 && !fragment)) return null
      at = gpuKeyStage(cmds, ip, len, payloadU8, at, out)
      if (at < 0) return null
    } else if (op === OP.WIDE_COMPUTE_PIPELINE) {
      at = 3
      at = gpuKeyStage(cmds, ip, len, payloadU8, at, out)
      if (at < 0) return null
      end -= 2 // omit trailing label
    } else {
      return null
    }
  }
  if (at > end || out.length + (end - at) > 4096) return null
  for (let i = at; i < end; i++) out.push(cmds[ip + i] >>> 0)
  return preferredFormat + '/' + out.join(',')
}

function extractReadbackReqIds(cmds, words) {
  const ids = []
  let ip = 0
  while (ip < words) {
    const hdr = cmds[ip] >>> 0
    const op = hdr & 0xffff
    const len = hdr >>> 16
    if (!len || ip + len > words) break
    if (op === OP.MAP_ASYNC || op === OP.READBACK_LATER) {
      ids.push(cmds[ip + 1] >>> 0)
    }
    ip += len
  }
  return ids
}

function growTransferCapacity(current, need) {
  let next = Math.max(4096, current)
  if (need >= 1024 * 1024) {
    next = Math.ceil(Math.max(need, next * 1.25) / 65536) * 65536
  } else {
    while (next < need) next *= 2
  }
  return next
}

function serializeGpuCaps(obj) {
  const limits = {}
  const srcLimits = obj?.limits ?? {}
  for (const key of GPU_CAP_LIMIT_KEYS) {
    if (srcLimits[key] !== undefined) limits[key] = Number(srcLimits[key])
  }
  const features = []
  for (const f of GPU_CAP_FEATURE_KEYS) {
    if (obj?.features?.has?.(f)) features.push(f)
  }
  const rawInfo = obj?.info ?? obj?.adapterInfo ?? {}
  const info = {
    description: rawInfo.description ?? '',
    vendor: rawInfo.vendor ?? '',
    architecture: rawInfo.architecture ?? '',
    device: rawInfo.device ?? '',
    isFallbackAdapter: Boolean(rawInfo.isFallbackAdapter ?? obj?.isFallbackAdapter),
  }
  return {
    limits,
    features,
    info,
    isFallbackAdapter: info.isFallbackAdapter,
    asyncRender: typeof obj?.createRenderPipelineAsync === 'function',
    asyncCompute: typeof obj?.createComputePipelineAsync === 'function',
  }
}

function hydrateGpuCaps(caps) {
  const features = new Set(caps?.features ?? [])
  const out = {
    limits: { ...(caps?.limits ?? {}) },
    features,
    info: { ...(caps?.info ?? {}) },
    isFallbackAdapter: Boolean(caps?.isFallbackAdapter),
  }
  if (caps?.asyncRender) out.createRenderPipelineAsync = () => {}
  if (caps?.asyncCompute) out.createComputePipelineAsync = () => {}
  return out
}

function bindMessagePort(port, onMsg, onErr) {
  if (typeof port.on === 'function' && typeof port.addEventListener !== 'function') {
    port.on('message', onMsg)
    if (onErr) {
      port.on('error', onErr)
      port.on('messageerror', onErr)
      port.on('exit', (code) => { if (code !== 0) onErr(new Error(`GPU submit worker exited (${code})`)) })
    }
    return () => {
      port.off?.('message', onMsg)
      if (onErr) { port.off?.('error', onErr); port.off?.('messageerror', onErr) }
    }
  }
  const handleMsg = (e) => onMsg(e && typeof e === 'object' && 'data' in e ? e.data : e)
  const handleErr = (e) => {
    e?.preventDefault?.()
    onErr?.(e instanceof Error ? e : new Error(e?.message || 'GPU submit worker error'))
  }
  port.onmessage = handleMsg
  if (onErr) {
    port.onerror = handleErr
    port.onmessageerror = handleErr
  }
  port.start?.()
  return () => {
    if (port.onmessage === handleMsg) port.onmessage = null
    if (onErr) {
      if (port.onerror === handleErr) port.onerror = null
      if (port.onmessageerror === handleErr) port.onmessageerror = null
    }
  }
}

// A picture sends hundreds of pieces of data. Every `writeBuffer` goes through the browser's queue to its
// graphics process and blocks while that queue is full, so the pieces waited for one another and for all
// the work before them. Now the data of a stream goes over at once, in memory that both sides
// see, and the card copies each piece to its place in front of the commands that follow.
const STAGE_LEAST = 65536
const STAGE_MOST = 32 * 1048576
const STAGE_STEP = 4 * 1048576
const STAGES_KEPT = 4

export function createUploads(device) {
  const MAP_WRITE_COPY_SRC = 0x0006
  const free = []
  let data = null, stage = null, encoder = null, closed = false
  // Whether a device can do this shows with the first stage
  let able = typeof device?.createCommandEncoder === 'function'
  // About the most that recent streams needed. A stage far beyond it, from loading, is not kept.
  let usual = 0
  // The copy that the next piece may continue
  let to = null, toAt = 0, from = 0, size = 0
  const waiting = new Set()

  function take(need) {
    usual = Math.max(need, usual * 0.98)
    const at = free.findIndex(b => b.size >= need)
    if (at >= 0) return free.splice(at, 1)[0]
    // One that is too small makes room for a larger one.
    free.shift()?.destroy()
    return device.createBuffer({ label: 'uploads', size: Math.ceil(need / STAGE_STEP) * STAGE_STEP, usage: MAP_WRITE_COPY_SRC, mappedAtCreation: true })
  }
  // The data of a stream lies in `length` bytes from `base` on.
  function begin(bytes, base = 0, length = bytes.length) {
    data = base || length !== bytes.length ? bytes.subarray(base, base + length) : bytes
  }
  function staged() {
    if (stage) return true
    if (!able || data.length < STAGE_LEAST || data.length > STAGE_MOST) return false
    const buffer = take(data.length)
    if (typeof buffer?.getMappedRange !== 'function') {
      able = false
      buffer?.destroy?.()
      return false
    }
    new Uint8Array(buffer.getMappedRange(0, (data.length + 3) & ~3)).set(data)
    buffer.unmap()
    stage = buffer
    return true
  }
  function emit() {
    if (size) encoder.copyBufferToBuffer(stage, from, to, toAt, size)
    size = 0
  }
  function write(id, buffer, at, offset, length) {
    if (!length) return
    if (!staged()) {
      device.queue.writeBuffer(buffer, at, data, offset, length)
      return
    }
    if (size && to === buffer && toAt + size === at && from + size === offset) {
      size += length
      return
    }
    encoder ??= device.createCommandEncoder({ label: 'uploads' })
    emit()
    to = buffer; toAt = at; from = offset; size = length
    waiting.add(id)
  }
  // Data comes before all commands that are submitted after it was written.
  function submit(commands) {
    const list = commands ? [commands] : []
    if (encoder) {
      emit()
      list.unshift(encoder.finish())
      encoder = null
      waiting.clear()
    }
    if (list.length) device.queue.submit(list)
  }
  function end() {
    try { submit(null) } finally {
      const used = stage
      stage = data = to = encoder = null
      size = 0
      waiting.clear()
      if (used) {
        const gone = () => { try { used.destroy() } catch {} }
        used.mapAsync(globalThis.GPUMapMode?.WRITE ?? 2).then(() => {
          if (closed || free.length >= STAGES_KEPT || used.size > 2 * usual + STAGE_STEP) gone()
          else free.push(used)
        }, gone)
      }
    }
  }
  return {
    begin, write, submit, end,
    // A buffer that goes away takes its data first.
    release(id) { if (waiting.has(id)) submit(null) },
    close() {
      closed = true
      for (const b of free.splice(0)) try { b.destroy() } catch {}
    },
  }
}

/**
 * Shared pure-JS 36+wide-opcode WebGPU execution engine.
 * Used identically by both the in-thread `createGpuDriver` and the dedicated
 * GPU Submit Worker (`createGpuSubmitWorkerHost`) with zero duplicated opcode logic.
 */
const _wideConstF64 = new Float64Array(1)
const _wideConstU32 = new Uint32Array(_wideConstF64.buffer)

function computeSweepLineGpuPasses(sample) {
  if (!sample || !sample.raw || !sample.records?.length) return null
  const { frame, prior = 0, records, raw } = sample
  const intervals = []
  let minStart = 0xffffffffffffffffn
  let maxEnd = 0n
  let sumRawNs = 0
  for (let i = 0; i < records.length; i++) {
    const at = prior + i * 2
    if (at + 1 >= raw.length) break
    const a = raw[at]
    const b = raw[at + 1]
    if (a === 0n || b < a) continue
    if (a < minStart) minStart = a
    if (b > maxEnd) maxEnd = b
    const dur = Number(b - a)
    sumRawNs += dur
    intervals.push({ label: records[i] || `pass_${i}`, a, b, dur })
  }
  if (!intervals.length || maxEnd <= minStart) return null
  const origin = minStart
  const ptsSet = new Set()
  const rel = new Array(intervals.length)
  for (let i = 0; i < intervals.length; i++) {
    const iv = intervals[i]
    const s = Number(iv.a - origin)
    const e = Number(iv.b - origin)
    rel[i] = { label: iv.label, s, e, dur: iv.dur, exclusive: 0, attributed: 0 }
    ptsSet.add(s)
    ptsSet.add(e)
  }
  const pts = Array.from(ptsSet).sort((x, y) => x - y)
  let unionNs = 0
  const active = []
  for (let k = 0; k + 1 < pts.length; k++) {
    const t0 = pts[k], t1 = pts[k + 1]
    const dt = t1 - t0
    if (dt <= 0) continue
    active.length = 0
    for (let i = 0; i < rel.length; i++) {
      if (rel[i].s <= t0 && rel[i].e >= t1) active.push(i)
    }
    const cnt = active.length
    if (cnt === 0) continue
    unionNs += dt
    if (cnt === 1) {
      const idx = active[0]
      rel[idx].exclusive += dt
      rel[idx].attributed += dt
    } else {
      const share = dt / cnt
      for (let j = 0; j < cnt; j++) rel[active[j]].attributed += share
    }
  }
  const totalMs = Number(maxEnd - origin) * 1e-6
  const unionMs = unionNs * 1e-6
  const sumRawMs = sumRawNs * 1e-6
  const passes = rel.map(p => ({
    label: p.label,
    beginMs: p.s * 1e-6,
    endMs: p.e * 1e-6,
    rawMs: p.dur * 1e-6,
    exclusiveMs: p.exclusive * 1e-6,
    attributedMs: p.attributed * 1e-6,
  }))
  return {
    frame,
    totalMs,
    unionMs,
    sumRawMs,
    overlapRatio: unionMs > 0 ? sumRawMs / unionMs : 1,
    passes,
  }
}

function createGpuExecutor(device, options = {}) {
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
  const [slotCount, queryCount, queryBytes, resolveUsage, readUsage, timestampBytes] =
    options.queryLayout ?? (hasTimestamps ? [8, 512, 4096, 0x0204, 0x0009, 8] : [0, 512, 4096, 0x0204, 0x0009, 8])
  const TS_READ_MODE = globalThis.GPUMapMode?.READ ?? 1
  let tsSlots = null
  let activeTiming = null
  let timingGeneration = 0
  let traceGeneration = 0

  function releaseQuerySlot(slot) {
    for (const handle of [slot.querySet, slot.resolveBuf, slot.readBuf]) {
      try { handle?.destroy() } catch {}
    }
  }

  function ensureTsSlots() {
    if (tsSlots || !hasTimestamps || !slotCount) return tsSlots
    tsSlots = []
    for (let i = 0; i < slotCount; i++) {
      const slot = { busy: false }
      try {
        slot.querySet = device.createQuerySet({ type: 'timestamp', count: queryCount })
        slot.resolveBuf = device.createBuffer({ size: queryBytes, usage: resolveUsage })
        slot.readBuf = device.createBuffer({ size: queryBytes, usage: readUsage })
        tsSlots.push(slot)
      } catch {
        releaseQuerySlot(slot)
        break
      }
    }
    return tsSlots
  }

  function attachPassTiming(desc, offset) {
    const t = activeTiming
    if (!t || t.plan[t.at] !== offset || desc.timestampWrites) return
    const index = t.plan[t.at + 1]
    t.at += 2
    if (t.used) {
      t.records.push(desc.label)
      desc.timestampWrites = { querySet: t.slot.querySet, beginningOfPassWriteIndex: index, endOfPassWriteIndex: index + 1 }
    } else {
      desc.timestampWrites = { querySet: t.slot.querySet, endOfPassWriteIndex: index }
    }
  }

  const cache = getDeviceCache(device)
  const uploads = createUploads(device)
  const resources = new Map()
  const resArr = []
  const RES_ARR_LIMIT = 65536
  const isRealGpuDevice = typeof globalThis.GPUDevice === 'function' && device instanceof globalThis.GPUDevice
  let dynOffsetScratch = null
  let latestPassSample = null
  let lastReplayDecodeMs = 0
  let lastReplaySubmitMs = 0

  function getRes(id) {
    return id < RES_ARR_LIMIT ? resArr[id] : resources.get(id)
  }
  function setRes(id, handle) {
    resources.set(id, handle)
    if (id < RES_ARR_LIMIT) resArr[id] = handle
  }
  function putObj(resMap, id, handle) {
    resMap.set(id, handle)
    if (resMap === resources && id < RES_ARR_LIMIT) resArr[id] = handle
  }

  // Bounded exact-verified 256-slot FNV-1a ASCII intern table for per-frame pass labels & short strings.
  const strCache = new Array(256)
  function readStrFast(u8, base, off, len) {
    if (len === 0) return ''
    const start = base + off
    if (len <= 96 && start + len <= u8.byteLength) {
      let h = 2166136261 >>> 0
      let ascii = true
      for (let i = 0; i < len; i++) {
        const c = u8[start + i]
        if (c >= 0x80) { ascii = false; break }
        h = Math.imul(h ^ c, 16777619) >>> 0
      }
      if (ascii) {
        const slot = h & 255
        const hit = strCache[slot]
        if (hit && hit.hash === h && hit.len === len) {
          const hb = hit.bytes
          let same = true
          for (let i = 0; i < len; i++) {
            if (hb[i] !== u8[start + i]) { same = false; break }
          }
          if (same) return hit.str
        }
        let str = ''
        for (let i = 0; i < len; i++) str += String.fromCharCode(u8[start + i])
        strCache[slot] = { hash: h, len, bytes: u8.slice(start, start + len), str }
        return str
      }
    }
    return decodePlayerText(u8.subarray(start, start + len))
  }

  const destroyable = new Set()
  const isOwnedKind = options.isOwnedKindFn ?? isOwnedGpuKind
  function bindResource(kind, id, handle) {
    setRes(id, handle)
    if (isOwnedKind(kind)) destroyable.add(id)
  }
  function releaseResource(id) {
    pendingPipelines.delete(id)
    uploads.release(id)
    if (destroyable.delete(id)) getRes(id)?.destroy()
    resources.delete(id)
    if (id < RES_ARR_LIMIT) resArr[id] = undefined
    shaderKeyById.delete(id)
    bglKeyById.delete(id)
    plKeyById.delete(id)
  }
  const shaderKeyById = new Map()
  const customPrograms = new WeakMap()
  let batchStart = null
  function beginCustom(desc) {
    const master = customPrograms.get(desc)
    if (master === undefined) return null
    const start = performance.now()
    batchStart ??= start
    return { master, start, batchStart }
  }
  function finishCustom(measurement) {
    if (!measurement || closed) return
    options.onCustomCompile?.({ ...measurement, finish: performance.now() })
  }
  const bglKeyById = new Map()
  const plKeyById = new Map()
  const pendingPipelines = new Map()
  let preparingSurface = null
  const pendingReadbacks = []
  const readbacksByToken = new Map()
  let nextReadbackToken = 0
  const pendingErrorScopes = []
  const seenOpcodeFlags = new Uint8Array(128)
  const seenOpcodesHi = new Set()
  let presentedCopy = null
  let closed = false

  function listSeenOpcodes() {
    const out = []
    for (let i = 0; i < 128; i++) if (seenOpcodeFlags[i]) out.push(i)
    if (seenOpcodesHi.size > 0) {
      for (const op of seenOpcodesHi) out.push(op)
      out.sort((a, b) => a - b)
    }
    return out
  }

  function cacheKey(cmds, ip, payloadU8, layout = 0, vertex = 0, fragment = 0) {
    if (options.cacheKeyFn) return options.cacheKeyFn(cmds, ip, layout, vertex, fragment)
    return computeGpuCacheKey(preferredFormat, cmds, ip, payloadU8, layout, vertex, fragment)
  }

  function getOrCreateShader(id, code, label, offset, resMap, sKeyMap) {
    let entry = cache.shaders.get(code)
    if (entry) {
      cache.stats.shaderHits++
    } else {
      cache.stats.shaderMisses++
      const obj = device.createShaderModule({ label, code })
      entry = { obj, keyId: cache.nextId++ }
      cache.shaders.set(code, entry)
    }
    putObj(resMap, id, entry.obj)
    sKeyMap.set(id, { key: entry.keyId, master: offset ? label.slice(offset) : undefined })
  }

  function getOrCreateBgl(id, entries, resMap, bKeyMap, key) {
    if (key === null) {
      cache.stats.bglMisses++
      putObj(resMap, id, device.createBindGroupLayout({ entries }))
      bKeyMap.delete(id)
      return
    }
    let entry = cache.bindGroupLayouts.get(key)
    if (entry) {
      cache.stats.bglHits++
    } else {
      cache.stats.bglMisses++
      const obj = device.createBindGroupLayout({ entries })
      entry = { obj, keyId: cache.nextId++ }
      cache.bindGroupLayouts.set(key, entry)
    }
    putObj(resMap, id, entry.obj)
    bKeyMap.set(id, entry.keyId)
  }

  function getOrCreatePl(id, bglIds, resMap, bKeyMap, pKeyMap) {
    const ids = bglIds.map(id => bKeyMap.get(id))
    const key = ids.includes(undefined) ? null : ids.join(',')
    if (key !== null) {
      let entry = cache.pipelineLayouts.get(key)
      if (entry) {
        cache.stats.plHits++
      } else {
        cache.stats.plMisses++
        const bindGroupLayouts = new Array(bglIds.length)
        for (let j = 0; j < bglIds.length; j++) bindGroupLayouts[j] = resMap.get(bglIds[j])
        const obj = device.createPipelineLayout({ bindGroupLayouts })
        entry = { obj, keyId: cache.nextId++ }
        cache.pipelineLayouts.set(key, entry)
      }
      putObj(resMap, id, entry.obj)
      pKeyMap.set(id, entry.keyId)
      return
    }
    cache.stats.plMisses++
    const bindGroupLayouts = new Array(bglIds.length)
    for (let j = 0; j < bglIds.length; j++) bindGroupLayouts[j] = resMap.get(bglIds[j])
    putObj(resMap, id, device.createPipelineLayout({ bindGroupLayouts }))
  }

  function fmtName(code) {
    return code === 0 ? preferredFormat : (FORMATS[code] ?? preferredFormat)
  }

  function makeWideReaders(op, at, end, cmds, f32, uploadU8, uploadPayBase) {
    let cur = at
    const u = () => {
      if (cur >= end) throw new Error(`GPU operation ${op} ends early`)
      return cmds[cur++]
    }
    const f = () => { u(); return f32[cur - 1] }
    const text = () => { const off = u(); return readStrFast(uploadU8, uploadPayBase, off, u()) }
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
        _wideConstU32[0] = u()
        _wideConstU32[1] = u()
        out[key] = _wideConstF64[0]
      }
      return out
    }
    const identity = (layout, vertex, fragment) => cacheKey(cmds, at - 1, uploadU8, layout, vertex, fragment)
    return { u, f, text, name, format, constants, identity }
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
    const layoutKey = layout ? pKeyMap.get(layout) : 0
    const vertex = sKeyMap.get(vs.modId)
    const pixel = fragment.module ? sKeyMap.get(fs.modId) : null
    const master = vertex?.master ?? pixel?.master
    if (master !== undefined) customPrograms.set(desc, master)
    const key = r.identity(layoutKey, vertex?.key, fragment.module ? pixel?.key : null)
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
    const layoutKey = layout ? pKeyMap.get(layout) : 0
    const csKey = sKeyMap.get(modId)?.key
    const key = r.identity(layoutKey, csKey)
    return { id, desc, key }
  }

  function queueReadback(reqId, buffer, offset, size) {
    const token = ++nextReadbackToken
    const entry = { token, reqId, buffer, offset, size }
    pendingReadbacks.push(entry)
    readbacksByToken.set(token, entry)
  }

  // Portable WebGPU temporal/spatial compute upscaler fallback for OP_CREATE/DISPATCH/DESTROY_UPSCALER (69..71)
  const upscalers = new Map()
  let upscalerPipe = null
  let upscalerDummyMotion = null
  let upscalerDummyMotionView = null

  function ensureWebUpscalerPipe() {
    if (upscalerPipe) return upscalerPipe
    const mod = device.createShaderModule({ label: 'pe_web_upscaler', code: WEB_UPSCALER_WGSL })
    upscalerPipe = device.createComputePipeline({
      label: 'pe_web_upscaler_pipe',
      layout: 'auto',
      compute: { module: mod, entryPoint: 'main' },
    })
    upscalerDummyMotion = device.createTexture({
      label: 'pe_web_upscaler_dummy_motion',
      size: { width: 1, height: 1, depthOrArrayLayers: 1 },
      format: 'rgba16float',
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
    })
    upscalerDummyMotionView = upscalerDummyMotion.createView()
    return upscalerPipe
  }

  function destroyWebUpscaler(id) {
    const inst = upscalers.get(id)
    if (!inst) return
    upscalers.delete(id)
    try { inst.historyTex?.destroy() } catch {}
    try { inst.stagingOut?.destroy() } catch {}
    try { inst.paramsBuf?.destroy() } catch {}
  }

  function createWebUpscaler(id, cfg) {
    destroyWebUpscaler(id)
    const pipe = ensureWebUpscalerPipe()
    const historyTex = device.createTexture({
      label: `pe_upscaler_hist_${id}`,
      size: { width: cfg.outW, height: cfg.outH, depthOrArrayLayers: 1 },
      format: 'rgba16float',
      usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC,
    })
    const stagingOut = device.createTexture({
      label: `pe_upscaler_out_${id}`,
      size: { width: cfg.outW, height: cfg.outH, depthOrArrayLayers: 1 },
      format: 'rgba16float',
      usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.COPY_SRC | GPUTextureUsage.TEXTURE_BINDING,
    })
    const paramsBuf = device.createBuffer({
      label: `pe_upscaler_params_${id}`,
      size: 32,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    })
    const paramsU32 = new Uint32Array(8)
    const paramsF32 = new Float32Array(paramsU32.buffer)
    upscalers.set(id, {
      ...cfg,
      pipe,
      historyTex,
      historyView: historyTex.createView(),
      stagingOut,
      stagingOutView: stagingOut.createView(),
      paramsBuf,
      paramsU32,
      paramsF32,
      cachedBg: null,
      cachedColorObj: null,
      cachedMotionObj: null,
      cachedOutObj: null,
      hasHistory: false,
    })
  }

  function resolveTexView(resId, fallbackView = null) {
    if (!resId) return fallbackView
    const obj = getRes(resId)
    if (!obj) return fallbackView
    if (typeof obj.createView === 'function') return obj.createView()
    return obj
  }

  function dispatchWebUpscaler(id, args, encoderObj) {
    const inst = upscalers.get(id)
    if (!inst) return encoderObj
    const colorObj = getRes(args.colorTex)
    const outObj = getRes(args.outputTex)
    if (!colorObj || !outObj) return encoderObj
    const motionObj = args.motionTex ? getRes(args.motionTex) : null
    const isTemporal = inst.kind !== 1 && Boolean(args.motionTex)
    const flags = (isTemporal ? 1 : 0) | ((args.reset || !inst.hasHistory) ? 2 : 0)
    const u32 = inst.paramsU32
    const f32v = inst.paramsF32
    u32[0] = inst.inW >>> 0
    u32[1] = inst.inH >>> 0
    u32[2] = inst.outW >>> 0
    u32[3] = inst.outH >>> 0
    f32v[4] = Number.isFinite(args.jitterX) ? args.jitterX : 0
    f32v[5] = Number.isFinite(args.jitterY) ? args.jitterY : 0
    f32v[6] = Number.isFinite(args.sharpness) ? args.sharpness : 0.2
    u32[7] = flags >>> 0
    device.queue.writeBuffer(inst.paramsBuf, 0, u32)

    const outCanStore = typeof outObj.createView === 'function' && (outObj.usage & GPUTextureUsage.STORAGE_BINDING) !== 0 && outObj.format === 'rgba16float'
    let bg = inst.cachedBg
    if (!bg || inst.cachedColorObj !== colorObj || inst.cachedMotionObj !== motionObj || inst.cachedOutObj !== outObj) {
      const colorView = typeof colorObj.createView === 'function' ? colorObj.createView() : colorObj
      const motionView = motionObj
        ? (typeof motionObj.createView === 'function' ? motionObj.createView() : motionObj)
        : upscalerDummyMotionView
      const writeView = outCanStore ? outObj.createView() : inst.stagingOutView
      bg = device.createBindGroup({
        layout: inst.pipe.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: inst.paramsBuf } },
          { binding: 1, resource: colorView },
          { binding: 2, resource: inst.historyView },
          { binding: 3, resource: motionView },
          { binding: 4, resource: writeView },
        ],
      })
      inst.cachedBg = bg
      inst.cachedColorObj = colorObj
      inst.cachedMotionObj = motionObj
      inst.cachedOutObj = outObj
    }
    const enc = encoderObj ?? device.createCommandEncoder()
    const cp = enc.beginComputePass({ label: 'pe_web_upscaler' })
    cp.setPipeline(inst.pipe)
    cp.setBindGroup(0, bg)
    cp.dispatchWorkgroups(Math.ceil(inst.outW / 8), Math.ceil(inst.outH / 8), 1)
    cp.end()
    const srcTex = outCanStore ? outObj : inst.stagingOut
    if (!outCanStore && typeof outObj.createView === 'function' && outObj.format === 'rgba16float') {
      enc.copyTextureToTexture(
        { texture: inst.stagingOut },
        { texture: outObj },
        { width: Math.min(inst.outW, outObj.width >>> 0), height: Math.min(inst.outH, outObj.height >>> 0), depthOrArrayLayers: 1 },
      )
    }
    enc.copyTextureToTexture(
      { texture: srcTex },
      { texture: inst.historyTex },
      { width: inst.outW, height: inst.outH, depthOrArrayLayers: 1 },
    )
    inst.hasHistory = true
    return enc
  }

  // Browser <video>/WebCodecs external-texture presenter (`web/video.mjs` optional)
  const videoManager = options.videoManager ?? null
  const extVideoPipes = new Map()
  const extVideo2dPipes = new Map()
  const extVideoUniformF32 = new Float32Array([0, 0, 1, 1, 0, 0, 0, 1])
  let extVideoMod = null
  let extVideo2dMod = null
  let extVideoSampler = null
  let extVideoParamsBuf = null
  let extVideo2dTex = null
  let extVideo2dView = null
  let extVideo2dW = 0
  let extVideo2dH = 0

  function ensureExtVideoCommon() {
    extVideoSampler ??= device.createSampler({ magFilter: 'linear', minFilter: 'linear' })
    extVideoParamsBuf ??= device.createBuffer({
      label: 'pe_ext_video_params',
      size: 32,
      usage: (globalThis.GPUBufferUsage?.UNIFORM ?? 0x0040) | (globalThis.GPUBufferUsage?.COPY_DST ?? 0x0008),
    })
  }

  function ensureExtVideoPipe(targetFormat) {
    const fmt = targetFormat || 'bgra8unorm'
    let pipe = extVideoPipes.get(fmt)
    if (pipe) return pipe
    ensureExtVideoCommon()
    extVideoMod ??= device.createShaderModule({ label: 'pe_ext_video', code: WEB_EXTERNAL_VIDEO_WGSL })
    pipe = device.createRenderPipeline({
      label: `pe_ext_video_${fmt}`,
      layout: 'auto',
      vertex: { module: extVideoMod, entryPoint: 'vs' },
      fragment: { module: extVideoMod, entryPoint: 'fs', targets: [{ format: fmt }] },
      primitive: { topology: 'triangle-list' },
    })
    extVideoPipes.set(fmt, pipe)
    return pipe
  }

  function ensureExtVideo2dPipe(targetFormat) {
    const fmt = targetFormat || 'bgra8unorm'
    let pipe = extVideo2dPipes.get(fmt)
    if (pipe) return pipe
    ensureExtVideoCommon()
    extVideo2dMod ??= device.createShaderModule({ label: 'pe_ext_video_2d', code: WEB_VIDEO_2D_WGSL })
    pipe = device.createRenderPipeline({
      label: `pe_ext_video_2d_${fmt}`,
      layout: 'auto',
      vertex: { module: extVideo2dMod, entryPoint: 'vs' },
      fragment: { module: extVideo2dMod, entryPoint: 'fs', targets: [{ format: fmt }] },
      primitive: { topology: 'triangle-list' },
    })
    extVideo2dPipes.set(fmt, pipe)
    return pipe
  }

  function ensureExtVideo2dTexture(w, h) {
    const nw = Math.max(1, w | 0)
    const nh = Math.max(1, h | 0)
    if (extVideo2dTex && extVideo2dW === nw && extVideo2dH === nh) return extVideo2dTex
    try { extVideo2dTex?.destroy() } catch {}
    extVideo2dTex = device.createTexture({
      label: 'pe_ext_video_2d_staging',
      size: { width: nw, height: nh, depthOrArrayLayers: 1 },
      format: 'rgba8unorm',
      usage: (globalThis.GPUTextureUsage?.TEXTURE_BINDING ?? 0x04) |
        (globalThis.GPUTextureUsage?.COPY_DST ?? 0x02) |
        (globalThis.GPUTextureUsage?.RENDER_ATTACHMENT ?? 0x10),
    })
    extVideo2dView = extVideo2dTex.createView()
    extVideo2dW = nw
    extVideo2dH = nh
    return extVideo2dTex
  }

  function submitVideoPass(pipe, texResource, srcW, srcH, targetOpts = {}) {
    const dstView = targetOpts.view ?? getSwapchainView()
    if (!dstView) return false
    const dstW = Math.max(1, Number(targetOpts.width) || Number(options.context?.canvas?.width) || 1)
    const dstH = Math.max(1, Number(targetOpts.height) || Number(options.context?.canvas?.height) || 1)
    const rect = targetOpts.rect ?? computeLetterboxRect(srcW || dstW, srcH || dstH, dstW, dstH)
    extVideoUniformF32[0] = rect[0]
    extVideoUniformF32[1] = rect[1]
    extVideoUniformF32[2] = rect[2]
    extVideoUniformF32[3] = rect[3]
    device.queue.writeBuffer(extVideoParamsBuf, 0, extVideoUniformF32)
    const bg = device.createBindGroup({
      layout: pipe.getBindGroupLayout(0),
      entries: [
        { binding: 0, resource: { buffer: extVideoParamsBuf } },
        { binding: 1, resource: texResource },
        { binding: 2, resource: extVideoSampler },
      ],
    })
    const enc = device.createCommandEncoder({ label: 'pe_ext_video_present' })
    const rp = enc.beginRenderPass({
      label: 'pe_ext_video_pass',
      colorAttachments: [{
        view: dstView,
        loadOp: targetOpts.clear === false ? 'load' : 'clear',
        storeOp: 'store',
        clearValue: { r: 0, g: 0, b: 0, a: 1 },
      }],
    })
    rp.setPipeline(pipe)
    rp.setBindGroup(0, bg)
    rp.draw(3, 1, 0, 0)
    rp.end()
    device.queue.submit([enc.finish()])
    return true
  }

  function presentExternalVideo(manager, id, targetOpts = {}) {
    const fmt = targetOpts.format ?? options.presentationFormat ?? 'bgra8unorm'
    const directSource = targetOpts?.source ?? null
    if (directSource) {
      const srcW = Number(directSource.displayWidth ?? directSource.codedWidth ?? directSource.videoWidth ?? directSource.width) || Number(targetOpts.srcWidth) || 0
      const srcH = Number(directSource.displayHeight ?? directSource.codedHeight ?? directSource.videoHeight ?? directSource.height) || Number(targetOpts.srcHeight) || 0
      const isBitmap = typeof ImageBitmap !== 'undefined' && directSource instanceof ImageBitmap
      if (!isBitmap && typeof device.importExternalTexture === 'function') {
        let ext = null
        try { ext = device.importExternalTexture({ source: directSource }) } catch {}
        if (ext) return submitVideoPass(ensureExtVideoPipe(fmt), ext, srcW, srcH, targetOpts)
      }
      if (srcW > 0 && srcH > 0 && typeof device.queue?.copyExternalImageToTexture === 'function') {
        const tex = ensureExtVideo2dTexture(srcW, srcH)
        device.queue.copyExternalImageToTexture(
          { source: directSource, flipY: Boolean(targetOpts.flipY) },
          { texture: tex, premultipliedAlpha: Boolean(targetOpts.premultipliedAlpha) },
          [srcW, srcH],
        )
        return submitVideoPass(ensureExtVideo2dPipe(fmt), extVideo2dView, srcW, srcH, targetOpts)
      }
      return false
    }
    const mgr = manager ?? videoManager
    if (!mgr) return false
    const stats = typeof mgr.getStats === 'function' ? mgr.getStats(id) : null
    const ext = typeof mgr.acquireExternalTexture === 'function' ? mgr.acquireExternalTexture(id, device) : null
    if (ext) {
      return submitVideoPass(ensureExtVideoPipe(fmt), ext, stats?.width || 0, stats?.height || 0, targetOpts)
    }
    const fallbackSrc = mgr._entries?.get?.(id)?.activeFrame ?? null
    if (fallbackSrc) {
      return presentExternalVideo(null, null, {
        ...targetOpts,
        source: fallbackSrc,
        srcWidth: stats?.width || 0,
        srcHeight: stats?.height || 0,
      })
    }
    return false
  }

  function copyVideoToTextureId(manager, id, textureResId, copyOpts = {}) {
    const tex = getRes(textureResId)
    if (!tex) return false
    const directSource = copyOpts?.source ?? null
    if (directSource) {
      if (!device?.queue || typeof device.queue.copyExternalImageToTexture !== 'function') return false
      const srcW = Number(directSource.displayWidth ?? directSource.codedWidth ?? directSource.videoWidth ?? directSource.width) || Number(tex.width) || 0
      const srcH = Number(directSource.displayHeight ?? directSource.codedHeight ?? directSource.videoHeight ?? directSource.height) || Number(tex.height) || 0
      if (srcW <= 0 || srcH <= 0) return false
      const copyW = Math.min(srcW, Number(tex.width) || srcW)
      const copyH = Math.min(srcH, Number(tex.height) || srcH)
      device.queue.copyExternalImageToTexture(
        { source: directSource, flipY: Boolean(copyOpts.flipY) },
        { texture: tex, premultipliedAlpha: Boolean(copyOpts.premultipliedAlpha) },
        [copyW, copyH],
      )
      return true
    }
    const mgr = manager ?? videoManager
    if (!mgr || typeof mgr.copyToTexture2D !== 'function') return false
    return mgr.copyToTexture2D(id, device, tex, copyOpts)
  }

  function wideCodeName(op, table, code) {
    const found = table[code]
    if (found === undefined) throw new Error(`GPU operation ${op} holds an unknown code ${code}`)
    return found
  }

  function makePipeline(id, desc, how, key, asyncAllowed = true) {
    const isRender = how === 'createRenderPipeline'
    const pipeMap = isRender ? cache.renderPipelines : cache.computePipelines
    if (preparingSurface) {
      preparingSurface.commands.push({ id, desc, how, key })
      if (preparingSurface.compile && !pipeMap.has(key)) {
        if (preparingSurface.asyncPrewarm) prewarmPipeline(desc, how, key, preparingSurface.started)
        else device[how](desc)
      }
      return
    }
    if (key !== null && key !== undefined) {
      const hit = pipeMap.get(key)
      if (hit !== undefined) {
        if (isRender) cache.stats.renderHits++
        else cache.stats.computeHits++
        setRes(id, hit)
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
          }
          if (!closed && pendingPipelines.get(id) === p) setRes(id, made)
        }
        return made
      }).finally(() => {
        if (pendingPipelines.get(id) === p) pendingPipelines.delete(id)
        if (cache.inFlight.get(key) === p) cache.inFlight.delete(key)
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
    setRes(id, made)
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
    const entries = new Array(count)
    for (let j = 0; j < count; j++) {
      const b = ip + 3 + j * 4
      const binding = cmds[b], visibility = cmds[b + 1], kind = cmds[b + 2]
      const entry = { binding, visibility }
      if (kind === 1) entry.buffer = { type: 'uniform' }
      else if (kind === 3) entry.texture = { sampleType: 'float' }
      else if (kind === 4) entry.sampler = { type: 'filtering' }
      else entry.buffer = { type: 'read-only-storage' }
      entries[j] = entry
    }
    return entries
  }

  function decodeClassicRenderPipeline(cmds, ip, uploadU8, uploadPayBase, resMap, sKeyMap, pKeyMap) {
    const id = cmds[ip + 1], layoutId = cmds[ip + 2], shaderId = cmds[ip + 3]
    const vs = readStrFast(uploadU8, uploadPayBase, cmds[ip + 4], cmds[ip + 5])
    const fs = readStrFast(uploadU8, uploadPayBase, cmds[ip + 6], cmds[ip + 7])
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
    const layoutKey = layoutId === 0 ? 0 : pKeyMap.get(layoutId)
    const shader = sKeyMap.get(shaderId)
    if (shader?.master !== undefined) customPrograms.set(desc, shader.master)
    const key = cacheKey(cmds, ip, uploadU8, layoutKey, shader?.key, shader?.key)
    return { id, desc, key, asyncFlag }
  }

  function decodeClassicComputePipeline(cmds, ip, uploadU8, uploadPayBase, resMap, sKeyMap, pKeyMap) {
    const id = cmds[ip + 1], layoutId = cmds[ip + 2], shaderId = cmds[ip + 3]
    const entryPoint = readStrFast(uploadU8, uploadPayBase, cmds[ip + 4], cmds[ip + 5])
    const asyncFlag = cmds[ip + 6] & 1
    const desc = {
      layout: layoutId === 0 ? 'auto' : resMap.get(layoutId),
      compute: { module: resMap.get(shaderId), entryPoint },
    }
    const layoutKey = layoutId === 0 ? 0 : pKeyMap.get(layoutId)
    const csKey = sKeyMap.get(shaderId)?.key
    const key = cacheKey(cmds, ip, uploadU8, layoutKey, csKey)
    return { id, desc, key, asyncFlag }
  }

  function replayStream(cmds, f32, uploadU8, buf, payBase, started, cmdBase = 0, cmdEnd = cmds.length, uploadPayBase = 0,
    uploadBytes = uploadU8.length - uploadPayBase, continuing = false) {
    uploads.begin(uploadU8, uploadPayBase, uploadBytes)
    try {
      return replayCommands(cmds, f32, uploadU8, buf, payBase, started, cmdBase, cmdEnd, uploadPayBase, continuing)
    } finally {
      uploads.end()
    }
  }

  function replayCommands(cmds, f32, uploadU8, buf, payBase, started, cmdBase, cmdEnd, uploadPayBase, continuing) {
    const tReplay0 = started ? 0 : (typeof performance !== 'undefined' ? performance.now() : 0)
    let submitMs = 0
    batchStart = null
    const isShared = typeof SharedArrayBuffer !== 'undefined' && buf instanceof SharedArrayBuffer
    // A replacement packet may reference shader and layout IDs from the
    // current session. Apply retirements to copies until the real replay.
    const objects = started ? new Map(continuing ? resources : undefined) : resources
    const modules = started ? new Map(continuing ? shaderKeyById : undefined) : shaderKeyById
    const groups = started ? new Map(continuing ? bglKeyById : undefined) : bglKeyById
    const layouts = started ? new Map(continuing ? plKeyById : undefined) : plKeyById
    const onStep = options.onStep
    let encoderObj = null
    let computePass = null
    let renderPass = null
    let ip = cmdBase
    let decoded = 0
    while (ip < cmdEnd) {
      const hdr = cmds[ip]
      const op = hdr & 0xffff
      const words = hdr >>> 16
      if (!started) {
        if (op < 128) seenOpcodeFlags[op] = 1
        else seenOpcodesHi.add(op)
      }
      decoded++
      if (onStep && (decoded & 63) === 0) onStep()

      switch (op) {
        case OP.CREATE_BUFFER: {
          const id = cmds[ip + 1], size = cmds[ip + 2], usage = cmds[ip + 3]
          const label = readStrFast(uploadU8, uploadPayBase, cmds[ip + 4], cmds[ip + 5])
          bindResource(OP.CREATE_BUFFER, id, device.createBuffer({ label, size, usage }))
          break
        }
        case OP.CREATE_TEXTURE: {
          const id = cmds[ip + 1], width = cmds[ip + 2], height = cmds[ip + 3]
          const depthOrArrayLayers = cmds[ip + 4], mipLevelCount = cmds[ip + 5]
          const sampleCount = cmds[ip + 6], format = fmtName(cmds[ip + 7]), usage = cmds[ip + 8]
          bindResource(OP.CREATE_TEXTURE, id, device.createTexture({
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
          setRes(id, getRes(texId).createView({ format, baseMipLevel, mipLevelCount, dimension }))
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
          setRes(id, device.createSampler(desc))
          break
        }
        case OP.CREATE_SHADER_MODULE: {
          const id = cmds[ip + 1]
          const code = readStrFast(uploadU8, uploadPayBase, cmds[ip + 2], cmds[ip + 3])
          const labelOff = cmds[ip + 4], labelLen = cmds[ip + 5]
          const label = readStrFast(uploadU8, uploadPayBase, labelOff, labelLen)
          const offset = options.masterOffsetFn
            ? options.masterOffsetFn(payBase, labelOff, labelLen, label)
            : gpuMasterOffset(label)
          getOrCreateShader(id, code, label, offset, objects, modules)
          break
        }
        case OP.CREATE_BIND_GROUP_LAYOUT:
        case OP.WIDE_LAYOUT: {
          const { id, entries } = op === OP.WIDE_LAYOUT
            ? decodeWideLayout(makeWideReaders(op, ip + 1, ip + words, cmds, f32, uploadU8, uploadPayBase))
            : { id: cmds[ip + 1], entries: decodeClassicBglEntries(cmds, ip, cmds[ip + 2]) }
          getOrCreateBgl(id, entries, objects, groups, cacheKey(cmds, ip, uploadU8))
          break
        }
        case OP.CREATE_PIPELINE_LAYOUT: {
          const id = cmds[ip + 1], count = cmds[ip + 2]
          const bglIds = new Array(count)
          for (let j = 0; j < count; j++) bglIds[j] = cmds[ip + 3 + j]
          getOrCreatePl(id, bglIds, objects, groups, layouts)
          break
        }
        case OP.CREATE_BIND_GROUP: {
          const id = cmds[ip + 1], ownerId = cmds[ip + 2], ownerKind = cmds[ip + 3]
          const groupIndex = cmds[ip + 4], count = cmds[ip + 5]
          const layout = ownerKind === 0
            ? getRes(ownerId)
            : getRes(ownerId).getBindGroupLayout(groupIndex)
          const entries = new Array(count)
          for (let j = 0; j < count; j++) {
            const b = ip + 6 + j * 5
            const binding = cmds[b], resKind = cmds[b + 1], resId = cmds[b + 2]
            const obj = getRes(resId)
            if (resKind === 1) {
              const offset = cmds[b + 3], size = cmds[b + 4]
              entries[j] = { binding, resource: size > 0 ? { buffer: obj, offset, size } : { buffer: obj, offset } }
            } else {
              entries[j] = { binding, resource: obj }
            }
          }
          setRes(id, device.createBindGroup({ layout, entries }))
          break
        }
        case OP.CREATE_RENDER_PIPELINE:
        case OP.CREATE_COMPUTE_PIPELINE:
        case OP.WIDE_RENDER_PIPELINE:
        case OP.WIDE_COMPUTE_PIPELINE: {
          const render = op === OP.CREATE_RENDER_PIPELINE || op === OP.WIDE_RENDER_PIPELINE
          const how = render ? 'createRenderPipeline' : 'createComputePipeline'
          const complete = op === OP.WIDE_RENDER_PIPELINE || op === OP.WIDE_COMPUTE_PIPELINE
          const { id, desc, key, asyncFlag = true } = complete
            ? (render ? decodeWideRenderPipeline : decodeWideComputePipeline)(
              makeWideReaders(op, ip + 1, ip + words, cmds, f32, uploadU8, uploadPayBase), objects, modules, layouts)
            : (render ? decodeClassicRenderPipeline : decodeClassicComputePipeline)(
              cmds, ip, uploadU8, uploadPayBase, objects, modules, layouts)
          if (started) prewarmPipeline(desc, how, key, started)
          else makePipeline(id, desc, how, key, Boolean(asyncFlag))
          break
        }
        case OP.CREATE_QUERY_SET: {
          const id = cmds[ip + 1], type = QUERY_TYPES[cmds[ip + 2]] ?? 'timestamp', count = cmds[ip + 3]
          bindResource(OP.CREATE_QUERY_SET, id, device.createQuerySet({ type, count }))
          break
        }
        case OP.DESTROY_RESOURCE: {
          const id = cmds[ip + 2]
          if (started) {
            objects.delete(id)
            modules.delete(id)
            groups.delete(id)
            layouts.delete(id)
          } else releaseResource(id)
          break
        }
        case OP.CONFIGURE_SURFACE: {
          const width = cmds[ip + 1], height = cmds[ip + 2], format = fmtName(cmds[ip + 3])
          const alphaMode = cmds[ip + 4] === 1 ? 'premultiplied' : 'opaque'
          if (options.context && typeof options.context.configure === 'function') {
            sizePresentationCanvas(options.context.canvas, width, height)
            options.context.configure({ device, format, alphaMode })
          }
          break
        }
        case OP.WRITE_BUFFER: {
          const bufId = cmds[ip + 1], dstOff = cmds[ip + 2], payOff = cmds[ip + 3], byteLen = cmds[ip + 4]
          uploads.write(bufId, getRes(bufId), dstOff, payOff, byteLen)
          break
        }
        case OP.WRITE_TEXTURE: {
          const texId = cmds[ip + 1], mipLevel = cmds[ip + 2], x = cmds[ip + 3], y = cmds[ip + 4]
          const width = cmds[ip + 5], height = cmds[ip + 6], bytesPerRow = cmds[ip + 7]
          const payOff = uploadPayBase + cmds[ip + 8], byteLen = cmds[ip + 9]
          const slice = uploadU8.subarray(payOff, payOff + byteLen)
          device.queue.writeTexture(
            { texture: getRes(texId), mipLevel, origin: { x, y, z: 0 } },
            slice,
            { offset: 0, bytesPerRow, rowsPerImage: height },
            { width, height, depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.SUBMIT:
        case OP.SUBMIT_UNSEEN: {
          if (encoderObj) {
            if (activeTiming && !activeTiming.resolved && activeTiming.used > 0 && activeTiming.at >= activeTiming.plan.length) {
              const byteLen = activeTiming.used * timestampBytes
              encoderObj.resolveQuerySet(activeTiming.slot.querySet, 0, activeTiming.used, activeTiming.slot.resolveBuf, 0)
              encoderObj.copyBufferToBuffer(activeTiming.slot.resolveBuf, 0, activeTiming.slot.readBuf, 0, byteLen)
              activeTiming.resolved = true
            }
            const ts0 = !started && typeof performance !== 'undefined' ? performance.now() : 0
            uploads.submit(encoderObj.finish())
            if (ts0) submitMs += performance.now() - ts0
            encoderObj = null
          }
          break
        }
        case OP.BEGIN_RENDER_PASS: {
          encoderObj ??= device.createCommandEncoder()
          const cId = cmds[ip + 1], cLoad = cmds[ip + 2]
          const dId = cmds[ip + 7], dLoad = cmds[ip + 8]
          const label = readStrFast(uploadU8, uploadPayBase, cmds[ip + 10], cmds[ip + 11])
          const desc = {
            label,
            colorAttachments: [{
              view: cId === 0 ? getSwapchainView() : getRes(cId),
              loadOp: cLoad ? 'clear' : 'load',
              storeOp: 'store',
              clearValue: { r: f32[ip + 3], g: f32[ip + 4], b: f32[ip + 5], a: f32[ip + 6] },
            }],
          }
          if (dId !== 0) {
            desc.depthStencilAttachment = {
              view: getRes(dId),
              depthLoadOp: dLoad ? 'clear' : 'load',
              depthStoreOp: 'store',
              depthClearValue: f32[ip + 9],
            }
          }
          if (activeTiming) attachPassTiming(desc, ip - cmdBase)
          renderPass = encoderObj.beginRenderPass(desc)
          break
        }
        case OP.BEGIN_COMPUTE_PASS: {
          encoderObj ??= device.createCommandEncoder()
          const label = readStrFast(uploadU8, uploadPayBase, cmds[ip + 1], cmds[ip + 2])
          const cdesc = { label }
          if (activeTiming) attachPassTiming(cdesc, ip - cmdBase)
          computePass = encoderObj.beginComputePass(cdesc)
          break
        }
        case OP.WIDE_RENDER_PASS: {
          const end = ip + words
          let cur = ip + 1
          if (cur + 3 > end) throw new Error('GPU operation 44 ends early')
          const label = readStrFast(uploadU8, uploadPayBase, cmds[cur], cmds[cur + 1])
          cur += 2
          const colorCount = cmds[cur++]
          if (cur + colorCount * 8 + 11 > end) throw new Error('GPU operation 44 ends early')
          const colorAttachments = new Array(colorCount)
          for (let ci = 0; ci < colorCount; ci++) {
            const viewId = cmds[cur++], resolveId = cmds[cur++]
            const isClear = cmds[cur++] === 1
            const storeOp = cmds[cur++] === 1 ? 'store' : 'discard'
            const r = f32[cur++], g = f32[cur++], b = f32[cur++], a = f32[cur++]
            const view = viewId !== 0xffffffff ? (viewId ? getRes(viewId) : getSwapchainView()) : undefined
            if (view) {
              const target = isClear
                ? { view, loadOp: 'clear', storeOp, clearValue: { r, g, b, a } }
                : { view, loadOp: 'load', storeOp }
              if (resolveId) target.resolveTarget = getRes(resolveId)
              colorAttachments[ci] = target
            } else {
              colorAttachments[ci] = null
            }
          }
          const desc = { label, colorAttachments }
          const depthViewId = cmds[cur++], depthLoad = cmds[cur++], depthStore = cmds[cur++]
          const depthClearValue = f32[cur++]
          const stencilLoad = cmds[cur++], stencilStore = cmds[cur++], stencilClearValue = cmds[cur++]
          if (depthViewId) {
            const depthView = getRes(depthViewId)
            if (depthView) {
              const depth = { view: depthView, depthClearValue, stencilClearValue }
              if (depthLoad) {
                depth.depthLoadOp = wideCodeName(44, W.load, depthLoad)
                depth.depthStoreOp = depthStore ? 'store' : 'discard'
              } else {
                depth.depthReadOnly = true
              }
              if (stencilLoad) {
                depth.stencilLoadOp = wideCodeName(44, W.load, stencilLoad)
                depth.stencilStoreOp = stencilStore ? 'store' : 'discard'
              }
              desc.depthStencilAttachment = depth
            }
          }
          const qsId = cmds[cur++], tsBegin = cmds[cur++], tsEnd = cmds[cur++]
          if (qsId) {
            const qs = getRes(qsId)
            if (qs) {
              desc.timestampWrites = {
                querySet: qs,
                beginningOfPassWriteIndex: tsBegin === 0xffffffff ? undefined : tsBegin,
                endOfPassWriteIndex: tsEnd === 0xffffffff ? undefined : tsEnd,
              }
            }
          }
          if (activeTiming) attachPassTiming(desc, ip - cmdBase)
          const occId = cmds[cur++]
          if (occId) {
            const occ = getRes(occId)
            if (occ) desc.occlusionQuerySet = occ
          }
          encoderObj ??= device.createCommandEncoder()
          renderPass = encoderObj.beginRenderPass(desc)
          break
        }
        case OP.WIDE_COMPUTE_PASS: {
          if (ip + 6 > ip + words) throw new Error('GPU operation 45 ends early')
          const label = readStrFast(uploadU8, uploadPayBase, cmds[ip + 1], cmds[ip + 2])
          const cdesc = { label }
          const qsId = cmds[ip + 3]
          if (qsId) {
            const qs = getRes(qsId)
            if (qs) {
              const tsBegin = cmds[ip + 4], tsEnd = cmds[ip + 5]
              cdesc.timestampWrites = {
                querySet: qs,
                beginningOfPassWriteIndex: tsBegin === 0xffffffff ? undefined : tsBegin,
                endOfPassWriteIndex: tsEnd === 0xffffffff ? undefined : tsEnd,
              }
            }
          }
          if (activeTiming) attachPassTiming(cdesc, ip - cmdBase)
          encoderObj ??= device.createCommandEncoder()
          computePass = encoderObj.beginComputePass(cdesc)
          break
        }
        case OP.END_PASS: {
          if (cmds[ip + 1] === 1) {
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
            getRes(cmds[ip + 1]), cmds[ip + 2],
            getRes(cmds[ip + 3]), cmds[ip + 4],
            cmds[ip + 5],
          )
          break
        }
        case OP.COPY_TEXTURE_TO_BUFFER: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToBuffer(
            { texture: getRes(cmds[ip + 1]), mipLevel: cmds[ip + 2] },
            { buffer: getRes(cmds[ip + 3]), offset: cmds[ip + 4], bytesPerRow: cmds[ip + 5], rowsPerImage: cmds[ip + 6] },
            { width: cmds[ip + 7], height: cmds[ip + 8], depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.COPY_TEXTURE_TO_TEXTURE: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToTexture(
            { texture: getRes(cmds[ip + 1]), mipLevel: cmds[ip + 2], origin: { x: cmds[ip + 5], y: cmds[ip + 6], z: 0 } },
            { texture: getRes(cmds[ip + 3]), mipLevel: cmds[ip + 4], origin: { x: 0, y: 0, z: 0 } },
            { width: cmds[ip + 7], height: cmds[ip + 8], depthOrArrayLayers: 1 },
          )
          break
        }
        case OP.CLEAR_BUFFER: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.clearBuffer(getRes(cmds[ip + 1]), cmds[ip + 2], cmds[ip + 3] || undefined)
          break
        }
        case OP.RESOLVE_QUERY_SET: {
          encoderObj ??= device.createCommandEncoder()
          encoderObj.resolveQuerySet(
            getRes(cmds[ip + 1]), cmds[ip + 2], cmds[ip + 3],
            getRes(cmds[ip + 4]), cmds[ip + 5],
          )
          break
        }
        case OP.SET_PIPELINE: {
          const pipe = getRes(cmds[ip + 2])
          if (cmds[ip + 1] === 1) computePass.setPipeline(pipe)
          else renderPass.setPipeline(pipe)
          break
        }
        case OP.SET_BIND_GROUP: {
          const passKind = cmds[ip + 1], groupIdx = cmds[ip + 2], bg = getRes(cmds[ip + 3])
          const dynCount = cmds[ip + 4]
          const pass = passKind === 1 ? computePass : renderPass
          if (dynCount > 0) {
            if (isRealGpuDevice) {
              if (!isShared) {
                pass.setBindGroup(groupIdx, bg, cmds, ip + 5, dynCount)
              } else {
                if (!dynOffsetScratch || dynOffsetScratch.length < dynCount) {
                  dynOffsetScratch = new Uint32Array(Math.max(16, dynCount))
                }
                for (let di = 0; di < dynCount; di++) dynOffsetScratch[di] = cmds[ip + 5 + di]
                pass.setBindGroup(groupIdx, bg, dynOffsetScratch, 0, dynCount)
              }
            } else {
              const dyn = isShared
                ? cmds.slice(ip + 5, ip + 5 + dynCount)
                : cmds.subarray(ip + 5, ip + 5 + dynCount)
              pass.setBindGroup(groupIdx, bg, dyn)
            }
          } else {
            pass.setBindGroup(groupIdx, bg)
          }
          break
        }
        case OP.SET_VERTEX_BUFFER: {
          renderPass.setVertexBuffer(cmds[ip + 1], getRes(cmds[ip + 2]), cmds[ip + 3], cmds[ip + 4] || undefined)
          break
        }
        case OP.SET_INDEX_BUFFER: {
          renderPass.setIndexBuffer(getRes(cmds[ip + 1]), cmds[ip + 2] ? 'uint32' : 'uint16', cmds[ip + 3], cmds[ip + 4] || undefined)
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
          const bufObj = getRes(cmds[ip + 2]), off = cmds[ip + 3]
          if (cmds[ip + 1]) renderPass.drawIndexedIndirect(bufObj, off)
          else renderPass.drawIndirect(bufObj, off)
          break
        }
        case OP.DISPATCH_WORKGROUPS: {
          computePass.dispatchWorkgroups(cmds[ip + 1], cmds[ip + 2], cmds[ip + 3])
          break
        }
        case OP.MULTI_DRAW_INDIRECT: {
          if (ip + 5 > ip + words) throw new Error('GPU operation 49 ends early')
          const indexed = cmds[ip + 1] !== 0, buffer = getRes(cmds[ip + 2]), from = cmds[ip + 3], n = cmds[ip + 4]
          if (indexed) {
            for (let i = 0; i < n; i++) renderPass.drawIndexedIndirect(buffer, from + i * 20)
          } else {
            for (let i = 0; i < n; i++) renderPass.drawIndirect(buffer, from + i * 16)
          }
          break
        }
        case OP.DISPATCH_INDIRECT: {
          if (ip + 3 > ip + words) throw new Error('GPU operation 50 ends early')
          computePass.dispatchWorkgroupsIndirect(getRes(cmds[ip + 1]), cmds[ip + 2])
          break
        }
        case OP.BLEND_CONSTANT: {
          if (ip + 5 > ip + words) throw new Error('GPU operation 51 ends early')
          renderPass.setBlendConstant({ r: f32[ip + 1], g: f32[ip + 2], b: f32[ip + 3], a: f32[ip + 4] })
          break
        }
        case OP.STENCIL_REFERENCE: {
          if (ip + 2 > ip + words) throw new Error('GPU operation 52 ends early')
          renderPass.setStencilReference(cmds[ip + 1])
          break
        }
        case OP.OCCLUSION_QUERY: {
          if (ip + 3 > ip + words) throw new Error('GPU operation 53 ends early')
          if (cmds[ip + 1] === 1) renderPass.beginOcclusionQuery(cmds[ip + 2])
          else renderPass.endOcclusionQuery()
          break
        }
        case OP.IMAGE_TO_BUFFER: {
          if (ip + 14 > ip + words) throw new Error('GPU operation 46 ends early')
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToBuffer(
            { texture: getRes(cmds[ip + 1]), mipLevel: cmds[ip + 2], origin: { x: cmds[ip + 3], y: cmds[ip + 4], z: cmds[ip + 5] }, aspect: wideCodeName(46, W.aspect, cmds[ip + 9]) },
            { buffer: getRes(cmds[ip + 10]), offset: cmds[ip + 11], bytesPerRow: cmds[ip + 12] || undefined, rowsPerImage: cmds[ip + 13] || undefined },
            { width: cmds[ip + 6], height: cmds[ip + 7], depthOrArrayLayers: cmds[ip + 8] || 1 },
          )
          break
        }
        case OP.BUFFER_TO_IMAGE: {
          if (ip + 14 > ip + words) throw new Error('GPU operation 47 ends early')
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyBufferToTexture(
            { buffer: getRes(cmds[ip + 1]), offset: cmds[ip + 2], bytesPerRow: cmds[ip + 3] || undefined, rowsPerImage: cmds[ip + 4] || undefined },
            { texture: getRes(cmds[ip + 5]), mipLevel: cmds[ip + 6], origin: { x: cmds[ip + 7], y: cmds[ip + 8], z: cmds[ip + 9] }, aspect: wideCodeName(47, W.aspect, cmds[ip + 13]) },
            { width: cmds[ip + 10], height: cmds[ip + 11], depthOrArrayLayers: cmds[ip + 12] || 1 },
          )
          break
        }
        case OP.IMAGE_TO_IMAGE: {
          if (ip + 14 > ip + words) throw new Error('GPU operation 48 ends early')
          encoderObj ??= device.createCommandEncoder()
          encoderObj.copyTextureToTexture(
            { texture: getRes(cmds[ip + 1]), mipLevel: cmds[ip + 2], origin: { x: cmds[ip + 3], y: cmds[ip + 4], z: cmds[ip + 5] } },
            { texture: getRes(cmds[ip + 6]), mipLevel: cmds[ip + 7], origin: { x: cmds[ip + 8], y: cmds[ip + 9], z: cmds[ip + 10] } },
            { width: cmds[ip + 11], height: cmds[ip + 12], depthOrArrayLayers: cmds[ip + 13] || 1 },
          )
          break
        }
        case OP.WIDE_WRITE_TEXTURE: {
          if (ip + 14 > ip + words) throw new Error('GPU operation 62 ends early')
          const to = { texture: getRes(cmds[ip + 1]), mipLevel: cmds[ip + 2], origin: { x: cmds[ip + 3], y: cmds[ip + 4], z: cmds[ip + 5] }, aspect: wideCodeName(62, W.aspect, cmds[ip + 11]) }
          const extent = { width: cmds[ip + 6], height: cmds[ip + 7], depthOrArrayLayers: cmds[ip + 8] || 1 }
          const bytesPerRow = cmds[ip + 9] || undefined, rowsPerImage = cmds[ip + 10] || undefined
          const off = uploadPayBase + cmds[ip + 12], byteLen = cmds[ip + 13]
          device.queue.writeTexture(to, uploadU8.subarray(off, off + byteLen), { offset: 0, bytesPerRow, rowsPerImage }, extent)
          break
        }
        case OP.WIDE_TEXTURE: {
          if (ip + 12 > ip + words) throw new Error('GPU operation 40 ends early')
          const id = cmds[ip + 1]
          const extent = { width: cmds[ip + 2], height: cmds[ip + 3], depthOrArrayLayers: cmds[ip + 4] || 1 }
          const mipLevelCount = cmds[ip + 5] || 1, sampleCount = cmds[ip + 6] || 1
          const fmtCode = cmds[ip + 7]
          const own = fmtCode === 0 ? preferredFormat : wideCodeName(40, FORMATS, fmtCode)
          const usage = cmds[ip + 8]
          const other = own.endsWith('-srgb') ? own.slice(0, -5) : `${own}-srgb`
          bindResource(OP.CREATE_TEXTURE, id, device.createTexture({
            size: extent, mipLevelCount, sampleCount, format: own, usage: usage & 0x7fffffff,
            viewFormats: usage >>> 31 ? [other] : [], dimension: wideCodeName(40, W.dimension, cmds[ip + 9]),
            label: readStrFast(uploadU8, uploadPayBase, cmds[ip + 10], cmds[ip + 11]),
          }))
          break
        }
        case OP.WIDE_VIEW: {
          if (ip + 11 > ip + words) throw new Error('GPU operation 41 ends early')
          const id = cmds[ip + 1], texture = getRes(cmds[ip + 2]), code = cmds[ip + 3]
          setRes(id, texture.createView({
            format: code === NONE ? undefined : (code === 0 ? preferredFormat : wideCodeName(41, FORMATS, code)),
            dimension: VIEW_DIMS[cmds[ip + 4]], aspect: wideCodeName(41, W.aspect, cmds[ip + 5]),
            baseMipLevel: cmds[ip + 6], mipLevelCount: cmds[ip + 7] || undefined,
            baseArrayLayer: cmds[ip + 8], arrayLayerCount: cmds[ip + 9] || undefined, usage: cmds[ip + 10] || undefined,
          }))
          break
        }
        case OP.WIDE_SAMPLER: {
          if (ip + 12 > ip + words) throw new Error('GPU operation 42 ends early')
          const id = cmds[ip + 1]
          setRes(id, device.createSampler({
            addressModeU: wideCodeName(42, ADDRESS_MODES, cmds[ip + 2]),
            addressModeV: wideCodeName(42, ADDRESS_MODES, cmds[ip + 3]),
            addressModeW: wideCodeName(42, ADDRESS_MODES, cmds[ip + 4]),
            magFilter: wideCodeName(42, FILTER_MODES, cmds[ip + 5]),
            minFilter: wideCodeName(42, FILTER_MODES, cmds[ip + 6]),
            mipmapFilter: wideCodeName(42, FILTER_MODES, cmds[ip + 7]),
            lodMinClamp: f32[ip + 8], lodMaxClamp: f32[ip + 9],
            compare: COMPARE_OPS[cmds[ip + 10]], maxAnisotropy: cmds[ip + 11] || 1,
          }))
          break
        }
        case OP.SCENE_READY:
        case OP.PIPELINE_LATER: // Every pipeline that is asked for ahead compiles without a wait here.
          break
        case OP.CREATE_UPSCALER: {
          if (ip + 11 > ip + words) throw new Error('GPU operation 69 ends early')
          createWebUpscaler(cmds[ip + 1], {
            kind: cmds[ip + 2],
            inW: Math.max(1, cmds[ip + 3]), inH: Math.max(1, cmds[ip + 4]),
            outW: Math.max(1, cmds[ip + 5]), outH: Math.max(1, cmds[ip + 6]),
            colorFmt: cmds[ip + 7], depthFmt: cmds[ip + 8], motionFmt: cmds[ip + 9], mode: cmds[ip + 10],
          })
          break
        }
        case OP.DISPATCH_UPSCALER: {
          if (ip + 11 > ip + words) throw new Error('GPU operation 70 ends early')
          encoderObj = dispatchWebUpscaler(cmds[ip + 1], {
            colorTex: cmds[ip + 2], depthTex: cmds[ip + 3], motionTex: cmds[ip + 4],
            exposureTex: cmds[ip + 5], outputTex: cmds[ip + 6],
            jitterX: f32[ip + 7], jitterY: f32[ip + 8], reset: cmds[ip + 9], sharpness: f32[ip + 10],
          }, encoderObj)
          break
        }
        case OP.DESTROY_UPSCALER: {
          if (ip + 2 > ip + words) throw new Error('GPU operation 71 ends early')
          destroyWebUpscaler(cmds[ip + 1])
          break
        }
        case OP.READBACK_LATER: {
          if (ip + 5 > ip + words) throw new Error('GPU operation 65 ends early')
          queueReadback(cmds[ip + 1], getRes(cmds[ip + 2]), cmds[ip + 3], cmds[ip + 4])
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
          queueReadback(cmds[ip + 1], getRes(cmds[ip + 2]), cmds[ip + 3], cmds[ip + 4])
          break
        }
        default:
          throw new Error(`Unhandled WebGPU opcode ${op}`)
      }
      ip += words
    }

    if (!started && tReplay0) {
      const totalReplayMs = performance.now() - tReplay0
      lastReplaySubmitMs = submitMs
      lastReplayDecodeMs = Math.max(0, totalReplayMs - submitMs)
    }
    return { decoded, readbacks: pendingReadbacks.length, errorScopes: pendingErrorScopes.length, decodeMs: lastReplayDecodeMs, submitMs: lastReplaySubmitMs }
  }

  function clearPresentedCapture() {
    if (presentedCopy?.buffer) {
      try { presentedCopy.buffer.destroy() } catch {}
    }
    presentedCopy = null
  }

  function capturePresentedTexture(tex, layout) {
    if (!tex || !layout) return false
    clearPresentedCapture()
    const w = Math.max(1, (tex.width ?? layout.width) >>> 0)
    const h = Math.max(1, (tex.height ?? layout.height) >>> 0)
    const buffer = device.createBuffer({ label: 'presented readback', size: layout.size, usage: layout.usage })
    try {
      const enc = device.createCommandEncoder()
      enc.copyTextureToBuffer(
        { texture: tex, mipLevel: 0, origin: { x: 0, y: 0, z: 0 } },
        { buffer, offset: 0, bytesPerRow: layout.pitch, rowsPerImage: h },
        { width: w, height: h, depthOrArrayLayers: 1 },
      )
      device.queue.submit([enc.finish()])
      presentedCopy = { buffer, width: w, height: h, pitch: layout.pitch, size: layout.size, mode: layout.mode, elements: layout.elements }
      return true
    } catch (error) {
      try { buffer.destroy() } catch {}
      throw error
    }
  }

  function executeBufferStream({
    cmds,
    f32,
    uploadU8,
    buf,
    payBase = 0,
    cmdBase = 0,
    cmdEnd = cmds.length,
    uploadPayBase = 0,
    uploadBytes = uploadU8.length - uploadPayBase,
    timingPlan = null,
    capturePresented = null,
    onAfterFrame = null,
  }) {
    if (closed) throw new Error('GPU driver is closed')
    frameTex = null
    frameView = null
    if (timingPlan) {
      const slots = ensureTsSlots()
      const slot = slots?.[timingPlan.slotIndex]
      if (slot) {
        slot.busy = true
        activeTiming = {
          slotIndex: timingPlan.slotIndex,
          frame: timingPlan.frame,
          generation: timingPlan.generation,
          traceGeneration: timingPlan.traceGeneration,
          spans: timingPlan.spans,
          slot,
          plan: timingPlan.plan,
          at: 3,
          used: timingPlan.used,
          prior: timingPlan.prior,
          records: [],
          custom: timingPlan.custom,
          resolved: false,
        }
      }
    }
    try {
      const replay = replayStream(cmds, f32, uploadU8, buf, payBase, null, cmdBase, cmdEnd, uploadPayBase, uploadBytes)
      if (capturePresented && frameTex) {
        capturePresentedTexture(frameTex, capturePresented)
      }
      if (typeof onAfterFrame === 'function') {
        onAfterFrame(frameTex)
      }
      if (activeTiming) {
        const timing = activeTiming
        activeTiming = null
        if (timing.used > 0) {
          const byteLen = timing.used * timestampBytes
          if (!timing.resolved) {
            const tsEnc = device.createCommandEncoder()
            tsEnc.resolveQuerySet(timing.slot.querySet, 0, timing.used, timing.slot.resolveBuf, 0)
            tsEnc.copyBufferToBuffer(timing.slot.resolveBuf, 0, timing.slot.readBuf, 0, byteLen)
            const ts0 = typeof performance !== 'undefined' ? performance.now() : 0
            device.queue.submit([tsEnc.finish()])
            if (ts0) {
              const extraSubmit = performance.now() - ts0
              lastReplaySubmitMs += extraSubmit
              replay.submitMs = lastReplaySubmitMs
            }
          }
          timing.slot.readBuf.mapAsync(TS_READ_MODE, 0, byteLen).then(() => {
            let raw = null
            try {
              if (!closed && timing.generation === timingGeneration) {
                raw = new BigUint64Array(timing.slot.readBuf.getMappedRange(0, byteLen)).slice()
              }
            } finally {
              try { timing.slot.readBuf.unmap() } catch {}
              timing.slot.busy = false
            }
            if (raw && !closed && timing.generation === timingGeneration) {
              latestPassSample = { frame: timing.frame, prior: timing.prior, records: timing.records, raw }
            }
            options.onTimingSample?.({
              slotIndex: timing.slotIndex,
              frame: timing.frame,
              generation: timing.generation,
              traceGeneration: timing.traceGeneration,
              spans: timing.spans,
              prior: timing.prior,
              records: timing.records,
              custom: timing.custom,
              raw,
            })
          }, () => {
            timing.slot.busy = false
            options.onTimingSample?.({
              slotIndex: timing.slotIndex,
              frame: timing.frame,
              generation: timing.generation,
              raw: null,
            })
          })
        } else {
          timing.slot.busy = false
        }
      }
      return replay
    } finally {
      if (activeTiming) {
        const abortedSlot = activeTiming.slotIndex
        activeTiming.slot.busy = false
        activeTiming = null
        options.onTimingAbort?.(abortedSlot)
      }
      frameTex = null
      frameView = null
    }
  }

  async function readPresentedPixels() {
    const copy = presentedCopy
    presentedCopy = null
    if (!copy || !copy.buffer) return null
    const readMode = globalThis.GPUMapMode?.READ ?? 1
    try {
      await copy.buffer.mapAsync(readMode, 0, copy.size)
      const bytes = new Uint8Array(copy.buffer.getMappedRange(0, copy.size)).slice()
      copy.buffer.unmap()
      return { bytes, width: copy.width, height: copy.height, pitch: copy.pitch, mode: copy.mode, elements: copy.elements }
    } finally {
      try { copy.buffer.destroy() } catch {}
    }
  }

  function takeReadbackById(reqId) {
    let found = null
    const keep = []
    while (pendingReadbacks.length > 0) {
      const req = pendingReadbacks.shift()
      if (req.reqId === reqId) {
        if (found) readbacksByToken.delete(found.token)
        found = req
      } else {
        keep.push(req)
      }
    }
    for (const req of keep) pendingReadbacks.push(req)
    if (found) readbacksByToken.delete(found.token)
    return found
  }

  function takeReadbackByToken(token) {
    const req = readbacksByToken.get(token)
    if (!req) return null
    readbacksByToken.delete(token)
    const idx = pendingReadbacks.indexOf(req)
    if (idx >= 0) pendingReadbacks.splice(idx, 1)
    return req
  }

  function dropReadbacksByTokens(tokens) {
    if (!tokens?.length) return
    const drop = new Set(tokens)
    for (const tok of drop) readbacksByToken.delete(tok)
    let keep = 0
    for (let i = 0; i < pendingReadbacks.length; i++) {
      if (!drop.has(pendingReadbacks[i].token)) pendingReadbacks[keep++] = pendingReadbacks[i]
    }
    pendingReadbacks.length = keep
  }

  async function mapReadback(req) {
    if (!req || !req.buffer || typeof req.buffer.mapAsync !== 'function') return null
    const readMode = globalThis.GPUMapMode?.READ ?? 1
    await req.buffer.mapAsync(readMode, req.offset, req.size)
    const mapped = new Uint8Array(req.buffer.getMappedRange(req.offset, req.size)).slice()
    req.buffer.unmap()
    return mapped
  }

  async function flushReadbacks() {
    const out = []
    while (pendingReadbacks.length > 0) {
      const req = pendingReadbacks.shift()
      readbacksByToken.delete(req.token)
      const bytes = await mapReadback(req)
      if (bytes !== null) out.push({ reqId: req.reqId, bytes })
    }
    return out
  }

  async function flushReadbacksByTokens(tokens) {
    const out = []
    for (const tok of tokens) {
      const req = takeReadbackByToken(tok)
      if (!req) continue
      const bytes = await mapReadback(req)
      if (bytes !== null) out.push({ reqId: req.reqId, bytes })
    }
    return out
  }

  async function flushAsyncPipelines() {
    if (pendingPipelines.size === 0) return []
    return Promise.all([...pendingPipelines.values()])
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
    clearPresentedCapture()
    for (const uid of Array.from(upscalers.keys())) destroyWebUpscaler(uid)
    try { upscalerDummyMotion?.destroy() } catch {}
    upscalerDummyMotion = null
    upscalerDummyMotionView = null
    upscalerPipe = null
    videoManager?.dispose?.()
    try { extVideoParamsBuf?.destroy() } catch {}
    extVideoParamsBuf = null
    extVideoPipes.clear()
    try { extVideo2dTex?.destroy() } catch {}
    extVideo2dTex = null
    extVideo2dView = null
    extVideo2dW = 0
    extVideo2dH = 0
    extVideo2dPipes.clear()
    if (tsSlots) {
      for (const slot of tsSlots) releaseQuerySlot(slot)
      tsSlots = null
    }
    for (const id of destroyable) {
      try { releaseResource(id) } catch {}
    }
    uploads.close()
    pendingPipelines.clear()
    pendingReadbacks.length = 0
    readbacksByToken.clear()
    pendingErrorScopes.length = 0
    resources.clear()
    resArr.length = 0
    strCache.fill(undefined)
    latestPassSample = null
    dynOffsetScratch = null
    shaderKeyById.clear()
    bglKeyById.clear()
    plKeyById.clear()
  }

  return {
    device,
    hasTimestamps: () => hasTimestamps,
    ensureTsSlots,
    getTsBusyMask: () => (tsSlots ? tsSlots.reduce((mask, slot, i) => slot.busy ? mask | (1 << i) : mask, 0) : 0),
    replayStream,
    executeBufferStream,
    setPreparingSurface(val) { preparingSurface = val },
    admitSurface(commands) {
      for (const { id, desc, how, key } of commands) makePipeline(id, desc, how, key, false)
    },
    resizeCanvas(w, h) {
      sizePresentationCanvas(options.context?.canvas, w, h)
    },
    clearPresentedCapture,
    videoManager,
    presentExternalVideo,
    copyVideoToTextureId,
    readPresentedPixels,
    resetTimings(tracesOnly, nextTimingGen, nextTraceGen) {
      if (!tracesOnly) {
        timingGeneration = nextTimingGen ?? (timingGeneration + 1)
        latestPassSample = null
      }
      traceGeneration = nextTraceGen ?? (traceGeneration + 1)
    },
    latestGpuPassTimings: () => computeSweepLineGpuPasses(latestPassSample),
    lastReplayTiming: () => ({ decodeMs: lastReplayDecodeMs, submitMs: lastReplaySubmitMs }),
    pendingReadbacks,
    takeReadbackById,
    takeReadbackByToken,
    dropReadbacksByTokens,
    mapReadback,
    flushReadbacks,
    flushReadbacksByTokens,
    flushAsyncPipelines,
    flushErrorScopes,
    getResource: (id) => getRes(id),
    cacheStats: () => ({ ...cache.stats, inFlight: cache.inFlight.size }),
    pipelineProgress: () => ({ waiting: pendingPipelines.size }),
    getSeenOpcodes: listSeenOpcodes,
    resourceCount: () => resources.size,
    getStats: () => ({
      resourceCount: resources.size,
      waitingPipelines: pendingPipelines.size,
      cacheStats: { ...cache.stats, inFlight: cache.inFlight.size },
      seenOpcodes: listSeenOpcodes(),
    }),
    close,
  }
}

// WebGPU reports many creation and submission errors asynchronously. Listen
// on the actual device owner, without consuming events or popping user scopes.
function watchGpuFault(device, receive) {
  if (typeof device?.addEventListener !== 'function') return null
  let watching = true
  function stop() {
    if (!watching) return
    watching = false
    device.removeEventListener?.('uncapturederror', fault)
  }
  function fault({ error }) {
    if (!watching || !error) return
    stop()
    const name = error.name || error.constructor?.name
    const kind = name?.startsWith('GPU') ? name : 'GPUError'
    receive((kind + (error.message ? ': ' + error.message : '')).slice(0, 4096))
  }
  device.addEventListener('uncapturederror', fault)
  return stop
}

// A frame can fail during setup, before the owning Wasm session is attached.
// Keep the first message for that owner, including during pipeline warmup.
function gpuFaultRelay(e, device, first = '') {
  let owner = 0n
  function publish() {
    if (!owner || !first || poisoned || activeWasm?.exports !== e || typeof e.pe_gpu_uncaptured !== 'function') return
    try {
      withU8(e, first, (p, n) => e.pe_gpu_uncaptured(owner, p, n))
    } catch {
      // A failed allocation can also leave Wasm without scratch space.
      // The browser copy remains available to the diagnostic report.
    }
  }
  function receive(message) {
    if (first || !message) return
    first = message
    publish()
  }
  const stop = watchGpuFault(device, receive)
  return {
    receive,
    bind(handle) { owner = handle; publish() },
    read: () => first,
    close() { owner = 0n; stop?.() },
  }
}

export function createGpuDriver(device, options = {}) {
  const wasm = requireWasm()
  const e = wasm.exports
  const faults = options.faults ?? gpuFaultRelay(e, device)
  const preferredFormat = options.preferredFormat ?? 'bgra8unorm'
  const hasTimestamps = Boolean(
    device?.features?.has?.('timestamp-query') &&
    typeof device?.createQuerySet === 'function' &&
    typeof device?.createBuffer === 'function'
  )
  const queryLayout = gpuLayout(e, 'pe_gpu_query_layout', [hasTimestamps], 6)
  const queryCount = queryLayout[1]
  const meter = e.pe_gpu_timing_open()
  let timingGeneration = 0
  let traceGeneration = 0
  let closed = false

  const headerSlot = allocBytes(e, HEADER_WORDS * 4, 16)
  const planScratch = allocBytes(e, (3 + queryCount) * 4, 16)
  const keyScratch = allocBytes(e, 16 * 1024, 16)
  const cmdScratch = { ptr: 0, cap: 0 }
  const payScratch = { ptr: 0, cap: 0 }
  const tsRawScratch = { ptr: 0, cap: 0 }
  const tsMetaScratch = { ptr: 0, cap: 0 }
  let activePayPtr = 0
  let activePayCap = 0
  let sharedUploadScratch = null
  let memBuf = null
  let memU32 = EMPTY_U32
  let memF32 = EMPTY_F32
  let memU8 = EMPTY_U8
  let memIsShared = false
  let lastWasmPrepareMs = 0
  let lastDecodeMs = 0
  let lastSubmitMs = 0

  function refreshMemoryViews() {
    const buf = e.memory.buffer
    if (buf !== memBuf) {
      memBuf = buf
      memU32 = new Uint32Array(buf)
      memF32 = new Float32Array(buf)
      memU8 = new Uint8Array(buf)
      memIsShared = typeof SharedArrayBuffer !== 'undefined' && buf instanceof SharedArrayBuffer
    }
    return buf
  }

  function decodeHeaderFast(headerPtr) {
    refreshMemoryViews()
    const w = headerPtr >>> 2
    return {
      abiVersion: memU32[w],
      cmdWords: memU32[w + 1],
      payloadBytes: memU32[w + 2],
      cmdCount: memU32[w + 3],
      frameNum: memU32[w + 4],
      drawCalls: memU32[w + 5],
      computeDispatches: memU32[w + 6],
      liveResources: memU32[w + 7],
      readbackCount: memU32[w + 8],
      errorScopeCount: memU32[w + 9],
      flags: memU32[w + 10],
      checksum: memU32[w + 11],
    }
  }

  const completedCustom = []
  function flushCustom() {
    if (closed) return
    for (const { master, batchStart, start, finish } of completedCustom) {
      withU8(e, master, (p, n) => e.pe_gpu_compile_event(meter, p, n, batchStart, start, finish))
    }
    completedCustom.length = 0
  }

  const executor = createGpuExecutor(device, {
    ...options,
    preferredFormat,
    queryLayout,
    isOwnedKindFn: (kind) => e.pe_gpu_owned(kind),
    masterOffsetFn: (payBase, off, len) => e.pe_gpu_master_offset(payBase + off, len),
    cacheKeyFn: (cmds, ip, layout = 0, vertex = 0, fragment = 0) => {
      const n = e.pe_gpu_cache_key(cmds.byteOffset + ip * 4, cmds[ip] >>> 16,
        activePayPtr, activePayCap, layout, vertex, fragment, keyScratch.ptr, keyScratch.cap >>> 2)
      if (!n) return null
      refreshMemoryViews()
      const base = keyScratch.ptr >>> 2
      return preferredFormat + '/' + memU32.subarray(base, base + n).join(',')
    },
    onCustomCompile: (ev) => {
      if (closed) return
      if (!completedCustom.length) queueMicrotask(flushCustom)
      completedCustom.push(ev)
    },
    onTimingSample: (sample) => {
      if (closed || !sample.raw || sample.generation !== timingGeneration) return
      const labels = JSON.stringify({ labels: sample.records, prior: sample.prior, custom: sample.custom, slot: sample.slotIndex })
      const rawByteLen = sample.raw.byteLength
      growScratch(e, tsRawScratch, rawByteLen)
      const metaMax = labels.length * 3 + 16
      growScratch(e, tsMetaScratch, metaMax)
      refreshMemoryViews()
      memU8.set(new Uint8Array(sample.raw.buffer, sample.raw.byteOffset, rawByteLen), tsRawScratch.ptr)
      let metaLen = 0
      if (!memIsShared) {
        const res = getEncoder().encodeInto(labels, memU8.subarray(tsMetaScratch.ptr, tsMetaScratch.ptr + tsMetaScratch.cap))
        metaLen = res.written
      } else {
        const enc = getEncoder().encode(labels)
        growScratch(e, tsMetaScratch, enc.byteLength)
        refreshMemoryViews()
        memU8.set(enc, tsMetaScratch.ptr)
        metaLen = enc.byteLength
      }
      e.pe_gpu_timing_submit(meter, sample.frame, tsRawScratch.ptr, sample.raw.length, tsMetaScratch.ptr, metaLen,
        sample.spans && sample.traceGeneration === traceGeneration)
    },
    onTimingAbort: () => {
      if (!closed) e.pe_gpu_query_abort(meter)
    },
  })

  function nonSharedUploadView(payloadU8) {
    if (payloadU8.byteLength === 0) return EMPTY_U8
    const isShared = typeof SharedArrayBuffer !== 'undefined' && payloadU8.buffer instanceof SharedArrayBuffer
    if (!isShared) return payloadU8
    const need = payloadU8.byteLength
    if (!sharedUploadScratch || sharedUploadScratch.byteLength < need) {
      let next = Math.max(4096, sharedUploadScratch ? sharedUploadScratch.byteLength : 0)
      if (need >= 1024 * 1024) {
        next = Math.ceil(Math.max(need, next * 1.25) / 65536) * 65536
      } else {
        while (next < need) next *= 2
      }
      sharedUploadScratch = new Uint8Array(next)
    } else if (sharedUploadScratch.byteLength > SHARED_UPLOAD_STEADY_CAP && need <= SHARED_UPLOAD_STEADY_CAP) {
      sharedUploadScratch = new Uint8Array(SHARED_UPLOAD_STEADY_CAP)
    }
    sharedUploadScratch.set(payloadU8)
    return sharedUploadScratch.subarray(0, need)
  }

  const planCopy = new Uint32Array(3 + queryCount)
  function buildTimingPlan(frameOpts, cmdPtr, words, payPtr, payloadBytes) {
    const slots = executor.ensureTsSlots()
    if (!slots?.length) return null
    const busy = executor.getTsBusyMask()
    const index = e.pe_gpu_query_plan(meter, frameOpts.timingFrame, !!frameOpts.spans, busy, slots.length,
      cmdPtr, words, payPtr, payloadBytes, planScratch.ptr, 3 + queryCount)
    if (index < 0) return null
    refreshMemoryViews()
    const base = planScratch.ptr >>> 2
    const planLen = 3 + 2 * memU32[base + 2]
    for (let pi = 0; pi < planLen; pi++) planCopy[pi] = memU32[base + pi]
    return {
      slotIndex: index,
      frame: frameOpts.timingFrame,
      generation: timingGeneration,
      traceGeneration,
      spans: !!frameOpts.spans,
      plan: planCopy.subarray(0, planLen),
      used: planCopy[0],
      prior: planCopy[1],
      custom: frameOpts.custom?.map(p => p.id),
    }
  }

  function readStreamForReplay(handle, headerPtr, started) {
    const header = decodeHeaderFast(headerPtr)
    if (header.abiVersion !== ABI_VERSION) {
      throw new Error(`ABI version mismatch: expected ${ABI_VERSION}, got ${header.abiVersion}`)
    }
    let cmdPtr = cmdScratch.ptr
    let payPtr = payScratch.ptr
    let payCap = payScratch.cap
    let directViews = false
    if (!started && typeof e.pe_gpu_stream_views === 'function') {
      const ok = guardWasmCall(() => e.pe_gpu_stream_views(handle, keyScratch.ptr, 4) >>> 0)
      if (ok) {
        refreshMemoryViews()
        const mb = keyScratch.ptr >>> 2
        if (memU32[mb + 1] === header.cmdWords && memU32[mb + 3] === header.payloadBytes) {
          cmdPtr = memU32[mb]
          payPtr = memU32[mb + 2]
          payCap = header.payloadBytes
          directViews = true
        }
      }
    }
    if (!directViews && header.cmdWords > 0) {
      growScratch(e, cmdScratch, header.cmdWords * 4)
      cmdPtr = cmdScratch.ptr
      const got = guardWasmCall(() => e.pe_gpu_read_cmds(handle, cmdScratch.ptr, cmdScratch.cap >>> 2) >>> 0)
      if (got !== header.cmdWords) throw new Error(`Command word read mismatch: ${got} != ${header.cmdWords}`)
    }
    const words = guardWasmCall(() => e.pe_gpu_prepare_packets(cmdPtr, header.cmdWords, header.cmdCount, !!started) >>> 0)
    if (words === 0xffffffff) throw new Error('Malformed or unsupported GPU command stream')
    if (!words && started) return { header, words: 0, cmdPtr: 0, payPtr: 0, payCap: 0 }
    if (!directViews && header.payloadBytes > 0) {
      growScratch(e, payScratch, header.payloadBytes)
      payPtr = payScratch.ptr
      payCap = payScratch.cap
      const got = guardWasmCall(() => e.pe_gpu_read_payload(handle, payScratch.ptr, payScratch.cap) >>> 0)
      if (got !== header.payloadBytes) throw new Error(`Payload byte read mismatch: ${got} != ${header.payloadBytes}`)
    }
    return { header, words, cmdPtr, payPtr, payCap }
  }

  function replaySessionHeader(handle, headerPtr = headerSlot.ptr, started = null, frameOpts = null) {
    if (closed) throw new Error('GPU driver is closed')
    const { header, words, cmdPtr, payPtr, payCap } = readStreamForReplay(handle, headerPtr, started)
    if (!words && started) return started
    activePayPtr = payPtr
    activePayCap = payCap
    const timingPlan = frameOpts?.timingFrame && hasTimestamps
      ? buildTimingPlan(frameOpts, cmdPtr, words, payPtr, header.payloadBytes)
      : null
    const buf = refreshMemoryViews()
    const cmdBase = words > 0 ? (cmdPtr >>> 2) : 0
    const cmdEnd = cmdBase + words
    const cmds = words > 0 ? memU32 : EMPTY_U32
    const f32 = words > 0 ? memF32 : EMPTY_F32
    let uploadU8
    let uploadPayBase
    if (header.payloadBytes === 0) {
      uploadU8 = EMPTY_U8
      uploadPayBase = 0
    } else if (!memIsShared) {
      uploadU8 = memU8
      uploadPayBase = payPtr
    } else {
      uploadU8 = nonSharedUploadView(memU8.subarray(payPtr, payPtr + header.payloadBytes))
      uploadPayBase = 0
    }
    if (started) {
      executor.replayStream(cmds, f32, uploadU8, buf, payPtr, started, cmdBase, cmdEnd, uploadPayBase, header.payloadBytes, frameOpts?.continuing)
      // Opening a scene uploads all of it. No picture needs that much room again.
      if (payScratch.cap > PAYLOAD_KEPT) {
        freeBytes(e, payScratch.ptr, payScratch.cap)
        payScratch.ptr = payScratch.cap = activePayPtr = activePayCap = 0
      }
      return started
    }
    const replay = executor.executeBufferStream({
      cmds,
      f32,
      uploadU8,
      buf,
      payBase: payPtr,
      cmdBase,
      cmdEnd,
      uploadPayBase,
      uploadBytes: header.payloadBytes,
      timingPlan,
      capturePresented: frameOpts?.capturePresented ?? null,
      onAfterFrame: frameOpts?.onAfterFrame ?? null,
    })
    lastDecodeMs = replay.decodeMs ?? 0
    lastSubmitMs = replay.submitMs ?? 0
    // Opening a scene uploads all of it. No picture needs that much room again.
    if (payScratch.cap > PAYLOAD_KEPT) {
      freeBytes(e, payScratch.ptr, payScratch.cap)
      payScratch.ptr = payScratch.cap = activePayPtr = activePayCap = 0
    }
    return { ok: true, header, replay, seenOpcodes: executor.getSeenOpcodes().length }
  }

  function executeSessionFrame(handle, callFn, frameOpts = null) {
    if (closed) throw new Error('GPU driver is closed')
    const tPrep0 = frameOpts?.isDraw && typeof performance !== 'undefined' ? performance.now() : 0
    const ok = guardWasmCall(() => callFn(handle, headerSlot.ptr, HEADER_WORDS) >>> 0)
    if (tPrep0) lastWasmPrepareMs = performance.now() - tPrep0
    if (!ok) {
      const msg = typeof e.pe_gpu_last_error === 'function'
        ? readSessionError(e, 'pe_gpu_last_error', handle, 'Wasm GPU frame call returned failure')
        : 'Wasm GPU frame call returned failure'
      // The call may have made or destroyed something before it failed.
      if (e.pe_gpu_refused?.(handle, headerSlot.ptr, HEADER_WORDS)) replaySessionHeader(handle, headerSlot.ptr)
      throw new Error(msg)
    }
    const res = replaySessionHeader(handle, headerSlot.ptr, null, frameOpts)
    if (frameOpts?.scene) {
      res.live = !!e.pe_gpu_draw_state(handle, frameOpts.timingFrame ? meter : 0n)
    }
    return res
  }

  function scanAndPrewarmSessionHeader(handle, customHeaderPtr = headerSlot.ptr) {
    return closed ? [] : replaySessionHeader(handle, customHeaderPtr, [])
  }

  function close() {
    if (closed) return
    closed = true
    faults.close()
    e.pe_gpu_timing_close(meter)
    executor.close()
    freeBytes(e, headerSlot.ptr, headerSlot.cap)
    freeBytes(e, planScratch.ptr, planScratch.cap)
    freeBytes(e, keyScratch.ptr, keyScratch.cap)
    freeBytes(e, cmdScratch.ptr, cmdScratch.cap)
    freeBytes(e, payScratch.ptr, payScratch.cap)
    freeBytes(e, tsRawScratch.ptr, tsRawScratch.cap)
    freeBytes(e, tsMetaScratch.ptr, tsMetaScratch.cap)
    sharedUploadScratch = null
    memBuf = null
    memU32 = EMPTY_U32
    memF32 = EMPTY_F32
    memU8 = EMPTY_U8
  }

  const inFlightPainterReadbacks = new Set()

  function pumpPainterReadbacks(onResult, first = Infinity, live = false) {
    const pendingReadbacks = executor.pendingReadbacks
    if (closed || pendingReadbacks.length === 0) return
    let keep = 0
    for (let i = 0; i < pendingReadbacks.length; ++i) {
      const req = pendingReadbacks[i]
      const route = e.pe_gpu_readback_route(req.reqId, i >= first, live)
      if (route === 2) continue
      if (route === 1) {
        pendingReadbacks[keep++] = req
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
    pendingReadbacks.length = keep
  }

  async function waitPainterReadbacks() {
    if (inFlightPainterReadbacks.size > 0) {
      await Promise.all([...inFlightPainterReadbacks])
    }
  }

  function drainTimings(read, Type) {
    const count = read(meter, 0, 0) >>> 0
    if (!count) return new Type(0)
    const out = allocBytes(e, count * Type.BYTES_PER_ELEMENT, 16)
    try {
      const written = read(meter, out.ptr, count) >>> 0
      return new Type(e.memory.buffer, out.ptr, written).slice()
    } finally {
      freeBytes(e, out.ptr, out.cap)
    }
  }

  return {
    isWorkerThread: false,
    bindGpuFault: faults.bind,
    gpuFault: faults.read,
    headerPtr: () => headerSlot.ptr,
    replaySessionHeader,
    scanAndPrewarmSessionHeader,
    collectSurface(handle, prepare, compile) {
      const commands = []
      executor.setPreparingSurface({ commands, compile, asyncPrewarm: false, started: [] })
      try { executeSessionFrame(handle, prepare) }
      finally { executor.setPreparingSurface(null) }
      return commands
    },
    admitSurface(commands) {
      executor.admitSurface(commands)
    },
    executeSessionFrame,
    resizeCanvas: (w, h) => executor.resizeCanvas(w, h),
    clearPresentedCapture: () => executor.clearPresentedCapture(),
    readPresentedPixels: () => executor.readPresentedPixels(),
    supportsAsyncPipelines: () => Boolean(
      device && (typeof device.createRenderPipelineAsync === 'function' || typeof device.createComputePipelineAsync === 'function')
    ),
    copyPresentedBitmap: () => null,
    waitSubmitReady: () => null,
    flushSubmit: () => Promise.resolve(),
    hasTimestamps: () => hasTimestamps,
    lastDrawTiming: () => ({ wasmPrepareMs: lastWasmPrepareMs, decodeMs: lastDecodeMs, submitMs: lastSubmitMs }),
    latestGpuPassTimings: () => executor.latestGpuPassTimings(),
    drainGpuTimings: () => drainTimings(e.pe_gpu_timing_rows, Float32Array),
    drainGpuSpans: () => drainTimings(e.pe_gpu_timing_spans, Float64Array),
    latestPresentTiming: () => safeJsonParse(readStringExport('pe_gpu_timing_present', [meter]), null),
    applyGpuTimings(report) {
      flushCustom()
      applyGpuTimings(report, JSON.parse(readStringExport('pe_gpu_timing_report', [meter])))
    },
    resetGpuTimings: (tracesOnly = false) => {
      if (!tracesOnly) timingGeneration++
      traceGeneration++
      executor.resetTimings(tracesOnly, timingGeneration, traceGeneration)
      e.pe_gpu_timing_reset(meter, tracesOnly)
    },
    cacheStats: () => executor.cacheStats(),
    flushAsyncPipelines: () => executor.flushAsyncPipelines(),
    flushReadbacks: () => executor.flushReadbacks(),
    flushReadbackById: (reqId) => executor.mapReadback(executor.takeReadbackById(reqId)),
    takeReadbackById: (reqId) => executor.takeReadbackById(reqId),
    mapReadback: (req) => executor.mapReadback(req),
    pendingReadbackCount: () => executor.pendingReadbacks.length,
    pumpPainterReadbacks,
    waitPainterReadbacks,
    getResource: (id) => executor.getResource(id),
    flushErrorScopes: () => executor.flushErrorScopes(),
    pipelineProgress: () => executor.pipelineProgress(),
    getSeenOpcodes: () => executor.getSeenOpcodes(),
    resourceCount: () => executor.resourceCount(),
    videoManager: executor.videoManager,
    presentExternalVideo: (mgr, id, opts) => executor.presentExternalVideo(mgr, id, opts),
    copyVideoToTextureId: (mgr, id, texId, opts) => executor.copyVideoToTextureId(mgr, id, texId, opts),
    close,
  }
}

// ---------------------------------------------------------------------------
// Dedicated GPU Submit Worker Host (`runtime.mjs?gpu`) & Prepare-Thread Client
// ---------------------------------------------------------------------------

/**
 * Runs inside the dedicated GPU Submit Worker (`runtime.mjs?gpu`) or on a
 * MessagePort/worker_threads host in tests. Owns `OffscreenCanvas`, `GPUAdapter`,
 * `GPUDevice`, `GPUCanvasContext`, and replays all WebGPU command streams through
 * the exact shared `createGpuExecutor`.
 */
export function createGpuSubmitWorkerHost(port, options = {}) {
  let ownedCanvas = options.canvas ?? null
  let stereoCopy = null
  const sync = options.syncSab ? new Int32Array(options.syncSab) : null
  const sessions = new Map()
  const post = (msg, transfer = []) => {
    if (transfer.length) port.postMessage(msg, transfer)
    else port.postMessage(msg)
  }

  function step() {
    if (sync) Atomics.add(sync, GPU_SYNC_STEPS, 1)
  }

  function replyOk(rpcId, value, transfer = []) {
    post({ type: 'rpcResult', rpcId, value }, transfer)
  }

  function replyErr(rpcId, err, transfer = [], extra = null) {
    post({
      type: 'rpcError',
      rpcId,
      message: String(err?.message ?? err),
      unavailable: Boolean(err?.unavailable),
      ...(extra || {}),
    }, transfer)
  }

  function notifyFailed() {
    if (!sync) return
    Atomics.store(sync, GPU_SYNC_FAILED, 1)
    Atomics.notify(sync, GPU_SYNC_FAILED)
    Atomics.notify(sync, GPU_SYNC_SUBMITTED_SEQ)
    Atomics.notify(sync, GPU_SYNC_SUBMITTED_DRAW)
  }

  function getSession(sessionId) {
    const s = sessions.get(sessionId)
    if (!s || s.closed) throw new Error('GPU submit session is closed')
    if (s.lostReason) throw new Error('device_lost: ' + s.lostReason)
    return s
  }

  function closeSession(sessionId) {
    const s = sessions.get(sessionId)
    if (!s || s.closed) return
    s.closed = true
    s.presentedBitmap?.close()
    s.presentedBitmap = null
    sessions.delete(sessionId)
    s.stopGpuFault?.()
    try { s.executor?.close() } catch {}
    try { s.context?.unconfigure?.() } catch {}
    if (s.ownsDevice) {
      try { s.device?.destroy?.() } catch {}
    }
    s.stagedSurfaces.clear()
  }

  async function handleOpenAdapter(msg) {
    const { rpcId, sessionId, preferredFormatHint } = msg
    const canvas = ownedCanvas
    const context = options.context ?? (canvas && typeof canvas.getContext === 'function' ? canvas.getContext('webgpu') : null)
    const gpu = options.gpu ?? globalThis.navigator?.gpu
    const preferredFormat = preferredFormatHint ?? gpu?.getPreferredCanvasFormat?.() ?? 'bgra8unorm'
    const session = {
      id: sessionId,
      adapter: null,
      device: null,
      ownsDevice: false,
      context,
      executor: null,
      stagedSurfaces: new Map(),
      lostReason: null,
      closed: false,
    }
    sessions.set(sessionId, session)
    try {
      let adapter = options.adapter ?? null
      if (!adapter && !options.device) {
        if (!gpu) throw Object.assign(new Error('WebGPU is unavailable in this browser.'), { unavailable: true })
        adapter = await gpu.requestAdapter()
        if (!adapter) throw Object.assign(new Error('No WebGPU adapter available.'), { unavailable: true })
      }
      if (session.closed) {
        replyErr(rpcId, new Error('GPU submit session closed during adapter request'))
        return
      }
      session.adapter = adapter
      if (adapter) post({ type: 'adapterSeen', sessionId })
      const capsSource = adapter ?? options.device
      replyOk(rpcId, {
        adapterCaps: serializeGpuCaps(capsSource),
        preferredFormat,
        configurable: typeof context?.configure === 'function',
        hasSurface: Boolean(context),
      })
    } catch (err) {
      sessions.delete(sessionId)
      replyErr(rpcId, err)
    }
  }

  async function handleOpenDevice(msg) {
    const { rpcId, sessionId, descriptor } = msg
    const session = sessions.get(sessionId)
    if (!session || session.closed) {
      replyErr(rpcId, new Error('GPU submit session is closed'))
      return
    }
    try {
      let device = options.device ?? null
      let ownsDevice = false
      if (!device) {
        if (!session.adapter) throw Object.assign(new Error('No WebGPU adapter available.'), { unavailable: true })
        device = await session.adapter.requestDevice(descriptor)
        ownsDevice = true
      }
      if (session.closed) {
        if (ownsDevice) try { device?.destroy?.() } catch {}
        replyErr(rpcId, new Error('GPU submit session closed during device request'))
        return
      }
      session.device = device
      session.ownsDevice = ownsDevice
      session.stopGpuFault = watchGpuFault(device, message => {
        if (session.closed || session.lostReason) return
        // The client registers its session when configureSurface resolves.
        if (session.configured) post({ type: 'gpuFault', sessionId, message })
        else session.openingFault = message
      })
      post({ type: 'deviceOpened', sessionId })
      if (device?.lost && typeof device.lost.then === 'function') {
        device.lost.then((info) => {
          if (session.closed) return
          const reason = `${info?.reason ?? 'unknown'} ${info?.message ?? ''}`.trim()
          session.lostReason = reason
          session.stopGpuFault?.()
          notifyFailed()
          post({ type: 'deviceLost', sessionId, reason })
        }, () => {})
      }
      replyOk(rpcId, { deviceCaps: serializeGpuCaps(device) })
    } catch (err) {
      session.stopGpuFault?.()
      replyErr(rpcId, err)
    }
  }

  function handleConfigureSurface(msg) {
    const { rpcId, sessionId, width, height, surfaces, useAsyncPipelines, queryLayout } = msg
    const session = sessions.get(sessionId)
    if (!session || session.closed) {
      replyErr(rpcId, new Error('GPU submit session is closed'))
      return
    }
    if (session.lostReason) {
      replyErr(rpcId, new Error('device_lost: ' + session.lostReason))
      return
    }
    try {
      const { device, context } = session
      sizePresentationCanvas(context?.canvas ?? ownedCanvas, width, height)
      let surface = null
      let failure = null
      for (const candidate of surfaces) {
        try {
          context?.configure?.({ device, ...candidate.descriptor })
          surface = candidate
          break
        } catch (error) {
          failure = error
        }
      }
      if (!surface) {
        session.stopGpuFault?.()
        if (session.ownsDevice) try { device.destroy?.() } catch {}
        sessions.delete(sessionId)
        replyErr(rpcId, failure ?? new Error('No WebGPU surface available.'))
        return
      }
      const surfaceFormat = surface.descriptor.format
      session.executor = createGpuExecutor(device, {
        context,
        getSwapchainView: options.getSwapchainView,
        preferredFormat: surfaceFormat,
        useAsyncPipelines: Boolean(useAsyncPipelines),
        queryLayout,
        onStep: step,
        onCustomCompile: (ev) => {
          if (!session.closed) post({ type: 'compileEvent', sessionId, ...ev })
        },
        onTimingSample: (sample) => {
          if (session.closed) return
          const transfer = sample.raw ? [sample.raw.buffer] : []
          post({ type: 'timing', sessionId, ...sample }, transfer)
        },
      })
      const slots = session.executor.ensureTsSlots()
      if (sync) {
        Atomics.store(sync, GPU_SYNC_SUBMITTED_SEQ, 0)
        Atomics.store(sync, GPU_SYNC_SUBMITTED_DRAW, 0)
        Atomics.store(sync, GPU_SYNC_FAILED, 0)
      }
      replyOk(rpcId, {
        surface,
        openingFault: session.openingFault,
        hasTimestamps: session.executor.hasTimestamps(),
        availableQuerySlots: slots?.length ?? 0,
      })
      session.configured = true
    } catch (err) {
      session.stopGpuFault?.()
      replyErr(rpcId, err)
    }
  }

  function copyOwnedCanvas() {
    stereoCopy ??= new OffscreenCanvas(ownedCanvas.width, ownedCanvas.height)
    if (stereoCopy.width !== ownedCanvas.width || stereoCopy.height !== ownedCanvas.height) {
      stereoCopy.width = ownedCanvas.width
      stereoCopy.height = ownedCanvas.height
    }
    stereoCopy.getContext('2d', { alpha: false }).drawImage(ownedCanvas, 0, 0)
    return stereoCopy.transferToImageBitmap()
  }

  function handleFrame(msg) {
    const { sessionId, seq, drawSeq, isDraw, cmdsBuf, cmdWords, payBuf, payloadBytes, timingPlan, capturePresented, copyPresented } = msg
    const transfer = []
    if (cmdsBuf) transfer.push(cmdsBuf)
    if (payBuf) transfer.push(payBuf)
    const session = sessions.get(sessionId)
    if (!session || session.closed) {
      if (sync) {
        Atomics.store(sync, GPU_SYNC_SUBMITTED_SEQ, seq)
        if (isDraw && drawSeq) Atomics.store(sync, GPU_SYNC_SUBMITTED_DRAW, drawSeq)
        Atomics.notify(sync, GPU_SYNC_SUBMITTED_SEQ)
        Atomics.notify(sync, GPU_SYNC_SUBMITTED_DRAW)
      }
      post({ type: 'frameDone', sessionId, seq, drawSeq, isDraw, cmdsBuf, payBuf, stats: null }, transfer)
      return
    }
    if (session.lostReason) {
      notifyFailed()
      post({ type: 'frameError', sessionId, seq, drawSeq, isDraw, message: 'device_lost: ' + session.lostReason, cmdsBuf, payBuf }, transfer)
      return
    }
    try {
      const cmds = cmdWords > 0 ? new Uint32Array(cmdsBuf, 0, cmdWords) : EMPTY_U32
      const f32 = cmdWords > 0 ? new Float32Array(cmdsBuf, 0, cmdWords) : EMPTY_F32
      const uploadU8 = payloadBytes > 0 ? new Uint8Array(payBuf, 0, payloadBytes) : EMPTY_U8
      session.executor.executeBufferStream({
        cmds,
        f32,
        uploadU8,
        buf: payBuf,
        payBase: 0,
        timingPlan,
        capturePresented,
      })
      // Later the browser may have taken this picture off the canvas.
      if (copyPresented && ownedCanvas) {
        session.presentedBitmap?.close()
        session.presentedBitmap = copyOwnedCanvas()
      }
      if (sync) {
        Atomics.store(sync, GPU_SYNC_SUBMITTED_SEQ, seq)
        if (isDraw && drawSeq) Atomics.store(sync, GPU_SYNC_SUBMITTED_DRAW, drawSeq)
        Atomics.notify(sync, GPU_SYNC_SUBMITTED_SEQ)
        if (isDraw && drawSeq) Atomics.notify(sync, GPU_SYNC_SUBMITTED_DRAW)
      }
      post({
        type: 'frameDone',
        sessionId,
        seq,
        drawSeq,
        isDraw,
        cmdsBuf,
        payBuf,
        stats: session.executor.getStats(),
      }, transfer)
    } catch (err) {
      if (timingPlan && timingPlan.used > 0 && !session.closed) {
        post({ type: 'timing', sessionId, slotIndex: timingPlan.slotIndex, frame: timingPlan.frame, generation: timingPlan.generation, raw: null })
      }
      if (sync) {
        Atomics.store(sync, GPU_SYNC_SUBMITTED_SEQ, seq)
        if (isDraw && drawSeq) Atomics.store(sync, GPU_SYNC_SUBMITTED_DRAW, drawSeq)
        Atomics.store(sync, GPU_SYNC_FAILED, 1)
        Atomics.notify(sync, GPU_SYNC_SUBMITTED_SEQ)
        Atomics.notify(sync, GPU_SYNC_SUBMITTED_DRAW)
      }
      post({
        type: 'frameError',
        sessionId,
        seq,
        drawSeq,
        isDraw,
        message: String(err?.message ?? err),
        cmdsBuf,
        payBuf,
      }, transfer)
    }
  }

  function handleMessage(msg) {
    if (!msg || typeof msg !== 'object') return
    step()
    switch (msg.type) {
      case 'ping':
        post({ type: 'pong' })
        return
      case 'openAdapter':
        handleOpenAdapter(msg)
        return
      case 'openDevice':
        handleOpenDevice(msg)
        return
      case 'configureSurface':
        handleConfigureSurface(msg)
        return
      case 'frame':
        handleFrame(msg)
        return
      case 'prewarm': {
        const { rpcId, sessionId, cmdsBuf, cmdWords, payBuf, payloadBytes } = msg
        const transfer = []
        if (cmdsBuf) transfer.push(cmdsBuf)
        if (payBuf) transfer.push(payBuf)
        try {
          const session = getSession(sessionId)
          const cmds = cmdWords > 0 ? new Uint32Array(cmdsBuf, 0, cmdWords) : EMPTY_U32
          const f32 = cmdWords > 0 ? new Float32Array(cmdsBuf, 0, cmdWords) : EMPTY_F32
          const uploadU8 = payloadBytes > 0 ? new Uint8Array(payBuf, 0, payloadBytes) : EMPTY_U8
          const started = []
          session.executor.replayStream(cmds, f32, uploadU8, payBuf, 0, started, 0, cmdWords, 0, payloadBytes, msg.continuing)
          Promise.allSettled(started).then(() => {
            if (session.closed) replyErr(rpcId, new Error('GPU submit session closed'), transfer, { cmdsBuf, payBuf })
            else replyOk(rpcId, { count: started.length, stats: session.executor.getStats(), cmdsBuf, payBuf }, transfer)
          })
        } catch (err) {
          replyErr(rpcId, err, transfer, { cmdsBuf, payBuf })
        }
        return
      }
      case 'collectSurface': {
        const { rpcId, sessionId, surfaceToken, compile, cmdsBuf, cmdWords, payBuf, payloadBytes } = msg
        const transfer = []
        if (cmdsBuf) transfer.push(cmdsBuf)
        if (payBuf) transfer.push(payBuf)
        try {
          const session = getSession(sessionId)
          const cmds = cmdWords > 0 ? new Uint32Array(cmdsBuf, 0, cmdWords) : EMPTY_U32
          const f32 = cmdWords > 0 ? new Float32Array(cmdsBuf, 0, cmdWords) : EMPTY_F32
          const uploadU8 = payloadBytes > 0 ? new Uint8Array(payBuf, 0, payloadBytes) : EMPTY_U8
          const commands = []
          const started = []
          session.executor.setPreparingSurface({ commands, compile: Boolean(compile), asyncPrewarm: true, started })
          try {
            session.executor.replayStream(cmds, f32, uploadU8, payBuf, 0, null)
          } finally {
            session.executor.setPreparingSurface(null)
          }
          session.stagedSurfaces.set(surfaceToken, commands)
          Promise.allSettled(started).then(() => {
            if (session.closed) replyErr(rpcId, new Error('GPU submit session closed'), transfer, { cmdsBuf, payBuf })
            else replyOk(rpcId, { count: commands.length, stats: session.executor.getStats(), cmdsBuf, payBuf }, transfer)
          })
        } catch (err) {
          replyErr(rpcId, err, transfer, { cmdsBuf, payBuf })
        }
        return
      }
      case 'discardSurface': {
        sessions.get(msg.sessionId)?.stagedSurfaces.delete(msg.surfaceToken)
        return
      }
      case 'admitSurface': {
        const session = sessions.get(msg.sessionId)
        if (!session || session.closed || session.lostReason) return
        const commands = session.stagedSurfaces.get(msg.surfaceToken)
        session.stagedSurfaces.delete(msg.surfaceToken)
        if (commands) session.executor.admitSurface(commands)
        return
      }
      case 'resizeCanvas': {
        const session = sessions.get(msg.sessionId)
        if (session && !session.closed) session.executor?.resizeCanvas(msg.width, msg.height)
        else if (ownedCanvas) sizePresentationCanvas(ownedCanvas, msg.width, msg.height)
        return
      }
      case 'clearPresented': {
        const session = sessions.get(msg.sessionId)
        if (session && !session.closed) session.executor?.clearPresentedCapture()
        return
      }
      case 'readPresented': {
        const { rpcId, sessionId } = msg
        try {
          const session = getSession(sessionId)
          session.executor.readPresentedPixels().then((res) => {
            if (!res) replyOk(rpcId, null)
            else replyOk(rpcId, res, [res.bytes.buffer])
          }, (err) => replyErr(rpcId, err))
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'copyBitmap': {
        const { rpcId, sessionId } = msg
        try {
          const session = getSession(sessionId)
          if (!ownedCanvas) {
            replyOk(rpcId, null)
            return
          }
          const bmp = session.presentedBitmap ?? copyOwnedCanvas()
          session.presentedBitmap = null
          replyOk(rpcId, bmp, [bmp])
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'pumpReadbacks': {
        const session = sessions.get(msg.sessionId)
        if (!session || session.closed || !session.executor) return
        if (msg.dropTokens?.length) session.executor.dropReadbacksByTokens(msg.dropTokens)
        for (const token of msg.mapTokens ?? []) {
          const req = session.executor.takeReadbackByToken(token)
          if (!req || !req.buffer || typeof req.buffer.mapAsync !== 'function') {
            post({ type: 'painterReadback', sessionId: msg.sessionId, token, bytes: new Uint8Array(0) })
            continue
          }
          session.executor.mapReadback(req).then((bytes) => {
            if (session.closed) return
            const out = bytes ?? new Uint8Array(0)
            post({ type: 'painterReadback', sessionId: msg.sessionId, token, bytes: out }, out.byteLength ? [out.buffer] : [])
          }, () => {
            if (!session.closed) post({ type: 'painterReadback', sessionId: msg.sessionId, token, bytes: new Uint8Array(0) })
          })
        }
        return
      }
      case 'dropReadbacks': {
        const session = sessions.get(msg.sessionId)
        if (session && !session.closed) session.executor?.dropReadbacksByTokens(msg.tokens)
        return
      }
      case 'mapReadback': {
        const { rpcId, sessionId, token } = msg
        try {
          const session = getSession(sessionId)
          const req = session.executor.takeReadbackByToken(token)
          session.executor.mapReadback(req).then((bytes) => {
            if (bytes === null) replyOk(rpcId, null)
            else replyOk(rpcId, bytes, bytes.byteLength ? [bytes.buffer] : [])
          }, (err) => replyErr(rpcId, err))
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'flushReadbacks': {
        const { rpcId, sessionId, tokens } = msg
        try {
          const session = getSession(sessionId)
          session.executor.flushReadbacksByTokens(tokens).then((rows) => {
            const transfer = rows.filter(r => r.bytes?.byteLength).map(r => r.bytes.buffer)
            replyOk(rpcId, rows, transfer)
          }, (err) => replyErr(rpcId, err))
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'flushAsyncPipelines': {
        const { rpcId, sessionId } = msg
        try {
          const session = getSession(sessionId)
          session.executor.flushAsyncPipelines().then((items) => {
            replyOk(rpcId, { count: items.length, stats: session.executor.getStats() })
          }, (err) => replyErr(rpcId, err))
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'flushErrorScopes': {
        const { rpcId, sessionId } = msg
        try {
          const session = getSession(sessionId)
          session.executor.flushErrorScopes().then((rows) => {
            const out = rows.map(({ scopeId, error }) => ({
              scopeId,
              error: error ? { message: String(error.message ?? error), name: error.constructor?.name ?? 'GPUError' } : null,
            }))
            replyOk(rpcId, out)
          }, (err) => replyErr(rpcId, err))
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'presentExternalVideo': {
        const { sessionId, source, srcWidth, srcHeight, targetOpts } = msg
        try {
          const session = sessions.get(sessionId)
          if (session && !session.closed && !session.lostReason && source) {
            session.executor?.presentExternalVideo(null, null, {
              ...(targetOpts || {}),
              source,
              srcWidth: srcWidth || targetOpts?.srcWidth || 0,
              srcHeight: srcHeight || targetOpts?.srcHeight || 0,
            })
          }
        } catch {} finally {
          if (source && typeof source.close === 'function') {
            try { source.close() } catch {}
          }
        }
        return
      }
      case 'copyVideoToTextureId': {
        const { sessionId, source, textureResId, copyOpts } = msg
        try {
          const session = sessions.get(sessionId)
          if (session && !session.closed && !session.lostReason && source && textureResId) {
            session.executor?.copyVideoToTextureId(null, null, textureResId, {
              ...(copyOpts || {}),
              source,
            })
          }
        } catch {} finally {
          if (source && typeof source.close === 'function') {
            try { source.close() } catch {}
          }
        }
        return
      }
      case 'resetTimings': {
        const session = sessions.get(msg.sessionId)
        if (session && !session.closed) {
          session.executor?.resetTimings(msg.tracesOnly, msg.timingGeneration, msg.traceGeneration)
        }
        return
      }
      case 'sync': {
        const { rpcId, sessionId } = msg
        try {
          const session = getSession(sessionId)
          replyOk(rpcId, { stats: session.executor.getStats() })
        } catch (err) {
          replyErr(rpcId, err)
        }
        return
      }
      case 'close':
        closeSession(msg.sessionId)
        return
      case 'shutdown':
        for (const id of [...sessions.keys()]) closeSession(id)
        ownedCanvas = null
        stereoCopy = null
        unbind()
        return
    }
  }

  const unbind = bindMessagePort(port, handleMessage)
  return {
    handleMessage,
    dispose() {
      for (const id of [...sessions.keys()]) closeSession(id)
      unbind()
    },
  }
}

const canvasGpuHosts = new WeakMap()

/**
 * Attaches a persistent GPU Submit Worker to an `OffscreenCanvas` (or test port)
 * so reconnects (`quality`, `output`) reuse the same worker that holds the
 * transferred `OffscreenCanvas` without neutering it.
 *
 * A worker that fails or stops responding is ended, and the canvas is gone with
 * it. `hooks.onWorkerLost(reason, started)` tells so. Only another worker with
 * another canvas can follow.
 */
export function attachGpuSubmitWorker(canvas, worker, hooks = {}) {
  const existing = canvas && typeof canvas === 'object' ? canvasGpuHosts.get(canvas) : null
  if (existing) {
    existing.hooks = { ...existing.hooks, ...hooks }
    return existing
  }
  const useSab = hooks.useSharedSync !== false && typeof SharedArrayBuffer !== 'undefined'
  const syncSab = useSab ? new SharedArrayBuffer(64) : null
  const sync = syncSab ? new Int32Array(syncSab) : null
  const pendingRpcs = new Map()
  const sessions = new Map()
  let nextRpcId = 1
  let nextSessionId = 1
  let workerDeadError = null
  // `idle` is the time without a step while there was a session or a question,
  // counted only while this side was awake. A computer that slept or a page
  // that was frozen does not make the worker look stuck.
  let watch, looked = 0, steps = 0, heard = 0, idle = 0

  // 2-slot ping-pong transferable ArrayBuffer pool shared across frames on this worker.
  const pool = [
    { cmdsBuf: new ArrayBuffer(GPU_POOL_INIT_CMDS), payBuf: new ArrayBuffer(GPU_POOL_INIT_PAY) },
    { cmdsBuf: new ArrayBuffer(GPU_POOL_INIT_CMDS), payBuf: new ArrayBuffer(GPU_POOL_INIT_PAY) },
  ]
  const poolMetrics = { allocations: 0, reuses: 0 }

  function acquireBuffers(needCmdBytes, needPayBytes) {
    let slot = pool.pop()
    if (slot) {
      poolMetrics.reuses++
      if (slot.cmdsBuf.byteLength < needCmdBytes) {
        slot.cmdsBuf = new ArrayBuffer(growTransferCapacity(slot.cmdsBuf.byteLength, needCmdBytes))
        poolMetrics.allocations++
      }
      if (slot.payBuf.byteLength < needPayBytes) {
        slot.payBuf = new ArrayBuffer(growTransferCapacity(slot.payBuf.byteLength, needPayBytes))
        poolMetrics.allocations++
      } else if (slot.payBuf.byteLength > SHARED_UPLOAD_STEADY_CAP && needPayBytes <= SHARED_UPLOAD_STEADY_CAP) {
        slot.payBuf = new ArrayBuffer(SHARED_UPLOAD_STEADY_CAP)
      }
      return slot
    }
    poolMetrics.allocations++
    return {
      cmdsBuf: new ArrayBuffer(Math.max(GPU_POOL_INIT_CMDS, growTransferCapacity(GPU_POOL_INIT_CMDS, needCmdBytes))),
      payBuf: new ArrayBuffer(Math.max(GPU_POOL_INIT_PAY, growTransferCapacity(GPU_POOL_INIT_PAY, needPayBytes))),
    }
  }

  function recycleBuffers(cmdsBuf, payBuf) {
    if (!cmdsBuf || !payBuf || cmdsBuf.byteLength === 0 || payBuf.byteLength === 0) return
    if (pool.length < GPU_POOL_SLOTS) {
      pool.push({ cmdsBuf, payBuf })
    }
  }

  function failAll(err) {
    workerDeadError = err
    if (sync) {
      Atomics.store(sync, GPU_SYNC_FAILED, 1)
      Atomics.notify(sync, GPU_SYNC_FAILED)
      Atomics.notify(sync, GPU_SYNC_SUBMITTED_SEQ)
      Atomics.notify(sync, GPU_SYNC_SUBMITTED_DRAW)
    }
    for (const [id, rpc] of pendingRpcs) {
      pendingRpcs.delete(id)
      rpc.reject(err)
    }
    for (const s of sessions.values()) s.onFatal(err)
  }

  function end(reason) {
    if (workerDeadError) return
    clearInterval(watch)
    failAll(new Error('device_lost: ' + reason))
    worker.terminate?.()
    host.hooks.onWorkerLost?.(reason, heard > 0)
  }

  function look() {
    if (workerDeadError) return
    const at = performance.now()
    const now = heard + (sync ? Atomics.load(sync, GPU_SYNC_STEPS) : 0)
    idle = now === steps ? idle + Math.min(at - looked, GPU_LOOK_MS) : 0
    looked = at
    steps = now
    if (GpuPolicy.stuck(idle)) end('The graphics worker stopped responding.')
  }

  // A worker that only waits for the browser still answers.
  function attend() {
    if (watch !== undefined) return
    looked = performance.now()
    idle = 0
    watch = setInterval(() => {
      if (!sessions.size && !pendingRpcs.size) {
        clearInterval(watch)
        watch = undefined
        return
      }
      look()
      if (!workerDeadError) worker.postMessage({ type: 'ping' })
    }, GPU_LOOK_MS)
    watch.unref?.()
  }

  const host = {
    worker,
    syncSab,
    sync,
    hooks,
    activeSessionId: 0,
    poolMetrics,
    acquireBuffers,
    recycleBuffers,
    look,
    allocSessionId: () => nextSessionId++,
    registerSession(sessionId, handlers) {
      sessions.set(sessionId, handlers)
      host.activeSessionId = sessionId
      attend()
    },
    unregisterSession(sessionId) {
      sessions.delete(sessionId)
    },
    post(msg, transfer = []) {
      if (workerDeadError) throw workerDeadError
      if (transfer.length) worker.postMessage(msg, transfer)
      else worker.postMessage(msg)
    },
    rpc(msg, transfer = []) {
      if (workerDeadError) return Promise.reject(workerDeadError)
      attend()
      const rpcId = nextRpcId++
      return new Promise((resolve, reject) => {
        pendingRpcs.set(rpcId, { resolve, reject, sessionId: msg.sessionId ?? 0 })
        try {
          if (transfer.length) worker.postMessage({ ...msg, rpcId }, transfer)
          else worker.postMessage({ ...msg, rpcId })
        } catch (err) {
          pendingRpcs.delete(rpcId)
          reject(err)
        }
      })
    },
    rejectSessionRpcs(sessionId, err) {
      for (const [id, rpc] of pendingRpcs) {
        if (rpc.sessionId === sessionId) {
          pendingRpcs.delete(id)
          rpc.reject(err)
        }
      }
    },
  }

  bindMessagePort(worker, (msg) => {
    if (!msg || typeof msg !== 'object') return
    heard++
    switch (msg.type) {
      case 'frameDone': {
        recycleBuffers(msg.cmdsBuf, msg.payBuf)
        sessions.get(msg.sessionId)?.onFrameDone(msg)
        return
      }
      case 'frameError': {
        recycleBuffers(msg.cmdsBuf, msg.payBuf)
        sessions.get(msg.sessionId)?.onFrameError(msg)
        return
      }
      case 'rpcResult': {
        if (msg.value?.cmdsBuf && msg.value?.payBuf) {
          recycleBuffers(msg.value.cmdsBuf, msg.value.payBuf)
        }
        const rpc = pendingRpcs.get(msg.rpcId)
        if (rpc) {
          pendingRpcs.delete(msg.rpcId)
          rpc.resolve(msg.value)
        }
        return
      }
      case 'rpcError': {
        if (msg.cmdsBuf && msg.payBuf) {
          recycleBuffers(msg.cmdsBuf, msg.payBuf)
        }
        const rpc = pendingRpcs.get(msg.rpcId)
        if (rpc) {
          pendingRpcs.delete(msg.rpcId)
          const err = new Error(msg.message || 'GPU submit worker error')
          if (msg.unavailable) err.unavailable = true
          rpc.reject(err)
        }
        return
      }
      case 'painterReadback':
        sessions.get(msg.sessionId)?.onPainterReadback(msg)
        return
      case 'timing':
        sessions.get(msg.sessionId)?.onTiming(msg)
        return
      case 'compileEvent':
        sessions.get(msg.sessionId)?.onCompileEvent(msg)
        return
      case 'gpuFault':
        sessions.get(msg.sessionId)?.onGpuFault(msg.message)
        return
      case 'adapterSeen':
        if (msg.sessionId === host.activeSessionId) host.hooks.onAdapterSeen?.()
        return
      case 'deviceOpened': {
        const s = sessions.get(msg.sessionId)
        let resolveLost
        const lostPromise = new Promise((r) => { resolveLost = r })
        if (s) s.resolveLost = resolveLost
        if (msg.sessionId === host.activeSessionId) host.hooks.onDeviceOpened?.(lostPromise)
        return
      }
      case 'deviceLost': {
        const s = sessions.get(msg.sessionId)
        const err = new Error('device_lost: ' + msg.reason)
        if (s) {
          s.resolveLost?.({ reason: msg.reason, message: '' })
          s.onDeviceLost(err)
        }
        host.rejectSessionRpcs(msg.sessionId, err)
        if (msg.sessionId === host.activeSessionId) host.hooks.onDeviceLost?.(msg.reason)
        return
      }
    }
  }, (err) => {
    end(`The graphics worker failed. ${err?.message ?? err}`)
  })

  // Bootstrap the worker once with the transferred OffscreenCanvas and sync SAB.
  if (hooks.skipBootstrap !== true) {
    const hasOffscreen = typeof OffscreenCanvas !== 'undefined' && canvas instanceof OffscreenCanvas
    const bootTransfer = hasOffscreen ? [canvas] : []
    host.post({ op: 'gpu-worker', canvas: hasOffscreen ? canvas : null, syncSab }, bootTransfer)
  }

  if (canvas && typeof canvas === 'object') {
    canvasGpuHosts.set(canvas, host)
  }
  return host
}

function createGpuWorkerDriver(host, sessionId, openInfo) {
  const wasm = requireWasm()
  const e = wasm.exports
  const faults = gpuFaultRelay(e, null, openInfo.openingFault)
  const hasTimestamps = Boolean(openInfo.hasTimestamps)
  const availableQuerySlots = openInfo.availableQuerySlots ?? 0
  const queryLayout = openInfo.queryLayout
  const queryCount = queryLayout[1]
  const meter = e.pe_gpu_timing_open()
  let timingGeneration = 0
  let traceGeneration = 0
  let tsBusyMask = 0
  let closed = false
  let lostError = null
  let asyncError = null

  const headerSlot = allocBytes(e, HEADER_WORDS * 4, 16)
  const planScratch = allocBytes(e, (3 + queryCount) * 4, 16)
  const keyScratch = allocBytes(e, 16 * 1024, 16)
  const cmdScratch = { ptr: 0, cap: 0 }
  const payScratch = { ptr: 0, cap: 0 }

  let sentSeq = 0
  let sentDrawSeq = 0
  let completedSeq = 0
  let completedDrawSeq = 0
  let maxInFlightDraws = 0
  let maxInFlightTotal = 0
  let nextReadbackToken = 0
  let nextSurfaceToken = 1
  const pendingReadbackMeta = []
  const inFlightPainterReadbacks = new Map()
  const readyWaiters = []

  let bitmapArmed = false
  let cachedStats = {
    resourceCount: 0,
    waitingPipelines: 0,
    cacheStats: {
      shaderHits: 0, shaderMisses: 0,
      bglHits: 0, bglMisses: 0,
      plHits: 0, plMisses: 0,
      renderHits: 0, renderMisses: 0,
      computeHits: 0, computeMisses: 0,
      prewarmStarted: 0, prewarmReady: 0,
      inFlight: 0,
    },
    seenOpcodes: [],
  }

  const sync = host.sync
  const canBlockingWait = Boolean(sync && typeof document === 'undefined' && typeof Atomics?.wait === 'function')

  function wakeReadyWaiters() {
    if (!readyWaiters.length) return
    if (sentDrawSeq - completedDrawSeq < 1 || closed || lostError) {
      const list = readyWaiters.splice(0)
      for (const resolve of list) resolve()
    }
  }

  function rejectInFlightReadbacks() {
    for (const [token, entry] of inFlightPainterReadbacks) {
      inFlightPainterReadbacks.delete(token)
      entry.resolve()
    }
  }

  host.registerSession(sessionId, {
    onGpuFault: faults.receive,
    onFrameDone(msg) {
      if (msg.seq > completedSeq) completedSeq = msg.seq
      if (msg.isDraw && msg.drawSeq > completedDrawSeq) completedDrawSeq = msg.drawSeq
      if (msg.stats) cachedStats = msg.stats
      wakeReadyWaiters()
    },
    onFrameError(msg) {
      if (msg.seq > completedSeq) completedSeq = msg.seq
      if (msg.isDraw && msg.drawSeq > completedDrawSeq) completedDrawSeq = msg.drawSeq
      if (!asyncError) asyncError = new Error(msg.message || 'GPU submit worker frame error')
      wakeReadyWaiters()
    },
    onPainterReadback(msg) {
      const entry = inFlightPainterReadbacks.get(msg.token)
      if (!entry) return
      inFlightPainterReadbacks.delete(msg.token)
      try {
        if (!closed) entry.onResult(entry.reqId, msg.bytes ?? new Uint8Array(0))
      } finally {
        entry.resolve()
      }
    },
    onTiming(msg) {
      tsBusyMask &= ~(1 << msg.slotIndex)
      if (closed || !msg.raw || msg.generation !== timingGeneration) return
      const labels = JSON.stringify({ labels: msg.records, prior: msg.prior, custom: msg.custom, slot: msg.slotIndex })
      withU8(e, msg.raw, p => withU8(e, labels, (q, n) =>
        e.pe_gpu_timing_submit(meter, msg.frame, p, msg.raw.length, q, n,
          msg.spans && msg.traceGeneration === traceGeneration)))
    },
    onCompileEvent(msg) {
      if (closed) return
      withU8(e, msg.master, (p, n) => e.pe_gpu_compile_event(meter, p, n, msg.batchStart, msg.start, msg.finish))
    },
    onDeviceLost(err) {
      lostError = err
      rejectInFlightReadbacks()
      wakeReadyWaiters()
    },
    onFatal(err) {
      lostError ??= err
      rejectInFlightReadbacks()
      wakeReadyWaiters()
    },
  })

  function checkAlive() {
    if (closed) throw new Error('GPU driver is closed')
    if (lostError) throw lostError
    if (asyncError) {
      const err = asyncError
      asyncError = null
      throw err
    }
  }

  function waitBackpressure(isDraw) {
    if (!canBlockingWait) return
    const idx = isDraw ? GPU_SYNC_SUBMITTED_DRAW : GPU_SYNC_SUBMITTED_SEQ
    const target = isDraw ? sentDrawSeq : Math.max(0, sentSeq - 3)
    if (target <= 0) return
    // No message arrives meanwhile, so this also looks for progress itself.
    let next = performance.now() + GPU_LOOK_MS
    for (;;) {
      const cur = Atomics.load(sync, idx)
      if (cur >= target) return
      if (lostError) throw lostError
      if (Atomics.load(sync, GPU_SYNC_FAILED)) return
      if (performance.now() >= next) {
        host.look()
        next = performance.now() + GPU_LOOK_MS
        continue
      }
      Atomics.wait(sync, idx, cur, GPU_BACKPRESSURE_WAIT_SLICE_MS)
    }
  }

  function readStreamForWorker(handle, headerPtr, started) {
    const header = decodeHeader(e.memory.buffer, headerPtr)
    if (header.abiVersion !== ABI_VERSION) {
      throw new Error(`ABI version mismatch: expected ${ABI_VERSION}, got ${header.abiVersion}`)
    }
    let cmdPtr = cmdScratch.ptr
    let payPtr = payScratch.ptr
    let directViews = false
    if (!started && typeof e.pe_gpu_stream_views === 'function') {
      const ok = guardWasmCall(() => e.pe_gpu_stream_views(handle, keyScratch.ptr, 4) >>> 0)
      if (ok) {
        const meta = new Uint32Array(e.memory.buffer, keyScratch.ptr, 4)
        if (meta[1] === header.cmdWords && meta[3] === header.payloadBytes) {
          cmdPtr = meta[0]
          payPtr = meta[2]
          directViews = true
        }
      }
    }
    if (!directViews && header.cmdWords > 0) {
      growScratch(e, cmdScratch, header.cmdWords * 4)
      cmdPtr = cmdScratch.ptr
      const got = guardWasmCall(() => e.pe_gpu_read_cmds(handle, cmdScratch.ptr, cmdScratch.cap >>> 2) >>> 0)
      if (got !== header.cmdWords) throw new Error(`Command word read mismatch: ${got} != ${header.cmdWords}`)
    }
    const words = guardWasmCall(() => e.pe_gpu_prepare_packets(cmdPtr, header.cmdWords, header.cmdCount, !!started) >>> 0)
    if (words === 0xffffffff) throw new Error('Malformed or unsupported GPU command stream')
    if (!words && started) return { header, words: 0, cmdPtr: 0, payPtr: 0 }
    if (!directViews && header.payloadBytes > 0) {
      growScratch(e, payScratch, header.payloadBytes)
      payPtr = payScratch.ptr
      const got = guardWasmCall(() => e.pe_gpu_read_payload(handle, payScratch.ptr, payScratch.cap) >>> 0)
      if (got !== header.payloadBytes) throw new Error(`Payload byte read mismatch: ${got} != ${header.payloadBytes}`)
    }
    return { header, words, cmdPtr, payPtr }
  }

  function buildTimingPlan(frameOpts, cmdPtr, words, payPtr, payloadBytes) {
    if (!hasTimestamps || !availableQuerySlots) return null
    const index = e.pe_gpu_query_plan(meter, frameOpts.timingFrame, !!frameOpts.spans, tsBusyMask, availableQuerySlots,
      cmdPtr, words, payPtr, payloadBytes, planScratch.ptr, 3 + queryCount)
    if (index < 0) return null
    const view = new Uint32Array(e.memory.buffer, planScratch.ptr, 3 + queryCount)
    const plan = view.slice(0, 3 + 2 * view[2])
    const used = plan[0]
    if (used > 0) tsBusyMask |= (1 << index)
    return {
      slotIndex: index,
      frame: frameOpts.timingFrame,
      generation: timingGeneration,
      traceGeneration,
      spans: !!frameOpts.spans,
      plan,
      used,
      prior: plan[1],
      custom: frameOpts.custom?.map(p => p.id),
    }
  }

  function packStreamBuffers(cmdPtr, words, payPtr, payloadBytes) {
    const cmdBytes = words * 4
    const slot = host.acquireBuffers(cmdBytes, payloadBytes)
    const buf = e.memory.buffer
    if (words > 0) {
      new Uint32Array(slot.cmdsBuf, 0, words).set(new Uint32Array(buf, cmdPtr, words))
    }
    if (payloadBytes > 0) {
      new Uint8Array(slot.payBuf, 0, payloadBytes).set(new Uint8Array(buf, payPtr, payloadBytes))
    }
    return slot
  }

  function replaySessionHeader(handle, headerPtr = headerSlot.ptr, started = null, frameOpts = null) {
    checkAlive()
    const { header, words, cmdPtr, payPtr } = readStreamForWorker(handle, headerPtr, started)
    if (!words && started) return started
    if (started) {
      const slot = packStreamBuffers(cmdPtr, words, payPtr, header.payloadBytes)
      const p = host.rpc({
        type: 'prewarm',
        continuing: frameOpts?.continuing,
        sessionId,
        cmdsBuf: slot.cmdsBuf,
        cmdWords: words,
        payBuf: slot.payBuf,
        payloadBytes: header.payloadBytes,
      }, [slot.cmdsBuf, slot.payBuf]).then((res) => {
        if (res?.stats) cachedStats = res.stats
        return res
      })
      started.push(p)
      return started
    }

    const isDraw = Boolean(frameOpts?.isDraw)
    const timingPlan = frameOpts?.timingFrame && hasTimestamps
      ? buildTimingPlan(frameOpts, cmdPtr, words, payPtr, header.payloadBytes)
      : null

    if (header.readbackCount > 0 && words > 0) {
      const cmdsView = new Uint32Array(e.memory.buffer, cmdPtr, words)
      for (const reqId of extractReadbackReqIds(cmdsView, words)) {
        pendingReadbackMeta.push({ reqId, token: ++nextReadbackToken })
      }
    }

    // Backpressure runs AFTER Wasm prepare (`callFn`) so the previous frame's
    // GPU submit overlaps completely with this frame's CPU prepare.
    try {
      waitBackpressure(isDraw)
      checkAlive()

      const slot = packStreamBuffers(cmdPtr, words, payPtr, header.payloadBytes)
      const seq = ++sentSeq
      const drawSeq = isDraw ? ++sentDrawSeq : 0
      const doneDraws = sync ? Atomics.load(sync, GPU_SYNC_SUBMITTED_DRAW) : completedDrawSeq
      const doneTotal = sync ? Atomics.load(sync, GPU_SYNC_SUBMITTED_SEQ) : completedSeq
      const curDraws = Math.max(0, sentDrawSeq - doneDraws)
      const curTotal = Math.max(0, sentSeq - doneTotal)
      if (curDraws > maxInFlightDraws) maxInFlightDraws = curDraws
      if (curTotal > maxInFlightTotal) maxInFlightTotal = curTotal

      host.post({
        type: 'frame',
        sessionId,
        seq,
        drawSeq,
        isDraw,
        cmdsBuf: slot.cmdsBuf,
        cmdWords: words,
        payBuf: slot.payBuf,
        payloadBytes: header.payloadBytes,
        timingPlan,
        capturePresented: frameOpts?.capturePresented ?? null,
        copyPresented: isDraw && bitmapArmed,
      }, [slot.cmdsBuf, slot.payBuf])
      if (isDraw) bitmapArmed = false
    } catch (err) {
      if (timingPlan) {
        if (timingPlan.used > 0) tsBusyMask &= ~(1 << timingPlan.slotIndex)
        e.pe_gpu_query_abort(meter)
      }
      throw err
    }

    return {
      ok: true,
      header,
      replay: {
        decoded: header.cmdCount,
        readbacks: pendingReadbackMeta.length,
        errorScopes: header.errorScopeCount,
      },
      seenOpcodes: cachedStats.seenOpcodes.length,
    }
  }

  function executeSessionFrame(handle, callFn, frameOpts = null) {
    checkAlive()
    const ok = guardWasmCall(() => callFn(handle, headerSlot.ptr, HEADER_WORDS) >>> 0)
    if (!ok) {
      const msg = typeof e.pe_gpu_last_error === 'function'
        ? readSessionError(e, 'pe_gpu_last_error', handle, 'Wasm GPU frame call returned failure')
        : 'Wasm GPU frame call returned failure'
      // The call may have made or destroyed something before it failed.
      if (e.pe_gpu_refused?.(handle, headerSlot.ptr, HEADER_WORDS)) replaySessionHeader(handle, headerSlot.ptr)
      throw new Error(msg)
    }
    const res = replaySessionHeader(handle, headerSlot.ptr, null, frameOpts)
    if (frameOpts?.scene) {
      res.live = !!e.pe_gpu_draw_state(handle, frameOpts.timingFrame ? meter : 0n)
    }
    return res
  }

  function scanAndPrewarmSessionHeader(handle, customHeaderPtr = headerSlot.ptr) {
    return closed ? [] : replaySessionHeader(handle, customHeaderPtr, [])
  }

  function takeReadbackById(reqId) {
    let found = null
    const dropped = []
    const keep = []
    while (pendingReadbackMeta.length > 0) {
      const req = pendingReadbackMeta.shift()
      if (req.reqId === reqId) {
        if (found) dropped.push(found.token)
        found = req
      } else {
        keep.push(req)
      }
    }
    for (const req of keep) pendingReadbackMeta.push(req)
    if (dropped.length && !closed && !lostError) {
      try { host.post({ type: 'dropReadbacks', sessionId, tokens: dropped }) } catch {}
    }
    return found
  }

  async function mapReadback(req) {
    if (!req) return null
    checkAlive()
    return host.rpc({ type: 'mapReadback', sessionId, token: req.token })
  }

  async function flushReadbacks() {
    if (!pendingReadbackMeta.length) return []
    checkAlive()
    const tokens = pendingReadbackMeta.splice(0).map(r => r.token)
    return host.rpc({ type: 'flushReadbacks', sessionId, tokens })
  }

  function pumpPainterReadbacks(onResult, first = Infinity, live = false) {
    if (closed || lostError || pendingReadbackMeta.length === 0) return
    let keep = 0
    const dropTokens = []
    const mapTokens = []
    for (let i = 0; i < pendingReadbackMeta.length; ++i) {
      const req = pendingReadbackMeta[i]
      const route = e.pe_gpu_readback_route(req.reqId, i >= first, live)
      if (route === 2) {
        dropTokens.push(req.token)
        continue
      }
      if (route === 1) {
        pendingReadbackMeta[keep++] = req
        continue
      }
      mapTokens.push(req.token)
      let resolve
      const promise = new Promise((r) => { resolve = r })
      inFlightPainterReadbacks.set(req.token, { reqId: req.reqId, onResult, resolve, promise })
    }
    pendingReadbackMeta.length = keep
    if (dropTokens.length || mapTokens.length) {
      host.post({ type: 'pumpReadbacks', sessionId, dropTokens, mapTokens })
    }
  }

  async function waitPainterReadbacks() {
    if (inFlightPainterReadbacks.size > 0) {
      await Promise.all([...inFlightPainterReadbacks.values()].map(x => x.promise))
    }
  }

  function drainTimings(read, Type) {
    const count = read(meter, 0, 0) >>> 0
    if (!count) return new Type(0)
    const out = allocBytes(e, count * Type.BYTES_PER_ELEMENT, 16)
    try {
      const written = read(meter, out.ptr, count) >>> 0
      return new Type(e.memory.buffer, out.ptr, written).slice()
    } finally {
      freeBytes(e, out.ptr, out.cap)
    }
  }

  function close() {
    if (closed) return
    closed = true
    host.rejectSessionRpcs(sessionId, new Error('GPU driver is closed'))
    host.unregisterSession(sessionId)
    faults.close()
    rejectInFlightReadbacks()
    wakeReadyWaiters()
    try { host.post({ type: 'close', sessionId }) } catch {}
    e.pe_gpu_timing_close(meter)
    freeBytes(e, headerSlot.ptr, headerSlot.cap)
    freeBytes(e, planScratch.ptr, planScratch.cap)
    freeBytes(e, keyScratch.ptr, keyScratch.cap)
    freeBytes(e, cmdScratch.ptr, cmdScratch.cap)
    freeBytes(e, payScratch.ptr, payScratch.cap)
    pendingReadbackMeta.length = 0
  }

  function extractTransferableVideoSource(manager, id, opts) {
    if (opts?.source) {
      const s = opts.source
      const w = Number(s.displayWidth ?? s.codedWidth ?? s.videoWidth ?? s.width) || Number(opts.srcWidth) || 0
      const h = Number(s.displayHeight ?? s.codedHeight ?? s.videoHeight ?? s.height) || Number(opts.srcHeight) || 0
      if (typeof s.clone === 'function') {
        return { source: s.clone(), transfer: true, owned: true, width: w, height: h }
      }
      const isTransferable = (typeof VideoFrame !== 'undefined' && s instanceof VideoFrame) ||
        (typeof ImageBitmap !== 'undefined' && s instanceof ImageBitmap)
      return { source: s, transfer: isTransferable, owned: isTransferable, width: w, height: h }
    }
    if (!manager) return null
    if (typeof manager.takeTransferableFrame === 'function') {
      return manager.takeTransferableFrame(id)
    }
    const entry = manager._entries?.get?.(id)
    if (!entry) return null
    if (entry.kind === 'webcodecs' && entry.activeFrame) {
      const f = entry.activeFrame
      const w = Number(f.displayWidth ?? f.codedWidth ?? f.width) || 0
      const h = Number(f.displayHeight ?? f.codedHeight ?? f.height) || 0
      if (typeof f.clone === 'function') {
        return { source: f.clone(), transfer: true, owned: true, width: w, height: h }
      }
      const isBitmap = typeof ImageBitmap !== 'undefined' && f instanceof ImageBitmap
      if (isBitmap) {
        entry.activeFrame = null
        return { source: f, transfer: true, owned: true, width: w, height: h }
      }
      return { source: f, transfer: false, owned: false, width: w, height: h }
    }
    if (entry.kind === 'video' && entry.video && typeof VideoFrame === 'function') {
      const video = entry.video
      if (typeof video.readyState === 'number' && video.readyState < 2) return null
      try {
        const vf = new VideoFrame(video)
        return {
          source: vf,
          transfer: true,
          owned: true,
          width: vf.displayWidth || Number(video.videoWidth) || 0,
          height: vf.displayHeight || Number(video.videoHeight) || 0,
        }
      } catch {
        return null
      }
    }
    return null
  }

  return {
    isWorkerThread: true,
    videoManager: null,
    presentExternalVideo(manager, id, targetOpts = {}) {
      if (closed || lostError) return false
      const extracted = extractTransferableVideoSource(manager, id, targetOpts)
      if (!extracted?.source) return false
      const { source: _ignored, ...cleanOpts } = targetOpts || {}
      const transfer = extracted.transfer ? [extracted.source] : []
      try {
        host.post({
          type: 'presentExternalVideo',
          sessionId,
          source: extracted.source,
          srcWidth: extracted.width || 0,
          srcHeight: extracted.height || 0,
          targetOpts: cleanOpts,
        }, transfer)
        return true
      } catch {
        if (extracted.owned && typeof extracted.source.close === 'function') {
          try { extracted.source.close() } catch {}
        }
        return false
      }
    },
    copyVideoToTextureId(manager, id, textureResId, copyOpts = {}) {
      if (closed || lostError || !textureResId) return false
      const extracted = extractTransferableVideoSource(manager, id, copyOpts)
      if (!extracted?.source) return false
      const { source: _ignored, ...cleanOpts } = copyOpts || {}
      const transfer = extracted.transfer ? [extracted.source] : []
      try {
        host.post({
          type: 'copyVideoToTextureId',
          sessionId,
          source: extracted.source,
          textureResId: textureResId >>> 0,
          copyOpts: cleanOpts,
        }, transfer)
        return true
      } catch {
        if (extracted.owned && typeof extracted.source.close === 'function') {
          try { extracted.source.close() } catch {}
        }
        return false
      }
    },
    bindGpuFault: faults.bind,
    gpuFault: faults.read,
    headerPtr: () => headerSlot.ptr,
    replaySessionHeader,
    scanAndPrewarmSessionHeader,
    collectSurface(handle, prepare, compile) {
      checkAlive()
      const ok = guardWasmCall(() => prepare(handle, headerSlot.ptr, HEADER_WORDS) >>> 0)
      if (!ok) throw new Error(readSessionError(e, 'pe_gpu_last_error', handle, 'collectSurface failed'))
      const { header, words, cmdPtr, payPtr } = readStreamForWorker(handle, headerSlot.ptr, null)
      const slot = packStreamBuffers(cmdPtr, words, payPtr, header.payloadBytes)
      const surfaceToken = nextSurfaceToken++
      const promise = host.rpc({
        type: 'collectSurface',
        sessionId,
        surfaceToken,
        compile: Boolean(compile),
        cmdsBuf: slot.cmdsBuf,
        cmdWords: words,
        payBuf: slot.payBuf,
        payloadBytes: header.payloadBytes,
      }, [slot.cmdsBuf, slot.payBuf]).then((res) => {
        if (res?.stats) cachedStats = res.stats
        return res
      }, () => null)
      return { surfaceToken, promise }
    },
    admitSurface(commands) {
      if (!commands?.surfaceToken) return
      checkAlive()
      host.post({ type: 'admitSurface', sessionId, surfaceToken: commands.surfaceToken })
    },
    discardSurface(commands) {
      if (!commands?.surfaceToken || closed || lostError) return
      host.post({ type: 'discardSurface', sessionId, surfaceToken: commands.surfaceToken })
    },
    executeSessionFrame,
    resizeCanvas(w, h) {
      if (!closed && !lostError) host.post({ type: 'resizeCanvas', sessionId, width: w, height: h })
    },
    clearPresentedCapture() {
      if (!closed && !lostError) host.post({ type: 'clearPresented', sessionId })
    },
    async readPresentedPixels() {
      checkAlive()
      return host.rpc({ type: 'readPresented', sessionId })
    },
    supportsAsyncPipelines: () => Boolean(openInfo.asyncRender || openInfo.asyncCompute),
    armPresentedBitmap() {
      bitmapArmed = true
    },
    copyPresentedBitmap() {
      if (closed || lostError) return Promise.reject(lostError ?? new Error('GPU driver is closed'))
      return host.rpc({ type: 'copyBitmap', sessionId })
    },
    waitSubmitReady() {
      if (closed || lostError || canBlockingWait) return null
      if (sentDrawSeq - completedDrawSeq < 1) return null
      return new Promise((resolve) => { readyWaiters.push(resolve) })
    },
    async flushSubmit() {
      checkAlive()
      const res = await host.rpc({ type: 'sync', sessionId })
      if (res?.stats) cachedStats = res.stats
      return res
    },
    poolStats: () => ({
      allocations: host.poolMetrics.allocations,
      reuses: host.poolMetrics.reuses,
      maxInFlightDraws,
      maxInFlightTotal,
      currentInFlightDraws: Math.max(0, sentDrawSeq - (sync ? Atomics.load(sync, GPU_SYNC_SUBMITTED_DRAW) : completedDrawSeq)),
      framesSubmitted: sentSeq,
      drawsSubmitted: sentDrawSeq,
      framesCompleted: sync ? Atomics.load(sync, GPU_SYNC_SUBMITTED_SEQ) : completedSeq,
      drawsCompleted: sync ? Atomics.load(sync, GPU_SYNC_SUBMITTED_DRAW) : completedDrawSeq,
      blockingBackpressure: canBlockingWait,
    }),
    hasTimestamps: () => hasTimestamps,
    lastDrawTiming: () => null,
    latestGpuPassTimings: () => null,
    drainGpuTimings: () => drainTimings(e.pe_gpu_timing_rows, Float32Array),
    drainGpuSpans: () => drainTimings(e.pe_gpu_timing_spans, Float64Array),
    latestPresentTiming: () => safeJsonParse(readStringExport('pe_gpu_timing_present', [meter]), null),
    applyGpuTimings(report) {
      applyGpuTimings(report, JSON.parse(readStringExport('pe_gpu_timing_report', [meter])))
    },
    resetGpuTimings: (tracesOnly = false) => {
      if (!tracesOnly) timingGeneration++
      traceGeneration++
      if (!closed && !lostError) {
        host.post({ type: 'resetTimings', sessionId, tracesOnly, timingGeneration, traceGeneration })
      }
      e.pe_gpu_timing_reset(meter, tracesOnly)
    },
    cacheStats: () => ({ ...cachedStats.cacheStats }),
    async flushAsyncPipelines() {
      checkAlive()
      const res = await host.rpc({ type: 'flushAsyncPipelines', sessionId })
      if (res?.stats) cachedStats = res.stats
      return []
    },
    flushReadbacks,
    flushReadbackById: (reqId) => mapReadback(takeReadbackById(reqId)),
    takeReadbackById,
    mapReadback,
    pendingReadbackCount: () => pendingReadbackMeta.length,
    pumpPainterReadbacks,
    waitPainterReadbacks,
    getResource: () => undefined,
    async flushErrorScopes() {
      checkAlive()
      return host.rpc({ type: 'flushErrorScopes', sessionId })
    },
    pipelineProgress: () => ({ waiting: cachedStats.waitingPipelines }),
    getSeenOpcodes: () => [...cachedStats.seenOpcodes],
    resourceCount: () => cachedStats.resourceCount,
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

function gpuLayout(e, call, args, words) {
  const slot = allocBytes(e, words * 4, 16)
  try {
    if (!e[call](...args, slot.ptr, words)) throw Error('unsupported GPU layout: ' + call)
    return new Uint32Array(e.memory.buffer, slot.ptr, words).slice()
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

// Copy browser WebIDL properties explicitly. WebGPU interfaces expose them
// on their prototypes, so JSON.stringify(device.limits) usually yields {}.
// WebGPU configures the attached canvas. GPUCanvasConfiguration has no
// width or height, so leaving the backing store untouched draws into its
// default 300x150 buffer. Reassigning either dimension clears it.
function sizePresentationCanvas(canvas, width, height) {
  if (!canvas) return
  if (canvas.width !== width) canvas.width = width
  if (canvas.height !== height) canvas.height = height
}

// The family of the system, which says what drives the card below WebGPU.
function gpuSystem() {
  const nav = globalThis.navigator
  const name = `${nav?.userAgentData?.platform ?? nav?.platform ?? ''}`
  if (/mac|iphone|ipad|ios/i.test(name)) return 'apple'
  if (/^win/i.test(name)) return 'windows'
  return 'other'
}

// What the scene painter hears of the device that it draws with.
function sceneOptions(options, plan, surface, scale, features) {
  const can = name => Boolean(features?.has?.(name))
  return {
    ...options,
    submitWorker: undefined,
    submitWorkerUrl: undefined,
    shaderF16: can('shader-f16'),
    drawsOnce: plan.drawsOnce,
    indirectFirstInstance: can('indirect-first-instance'),
    tier: plan.tier,
    scale,
    output: plan.requested,
    displayRange: plan.displayRange,
    extendedSurface: surface.extendedSurface,
    preferredFormat: surface.descriptor.format,
    maxTextureDimension2D: plan.maxTextureDimension2D,
    maxTextureArrayLayers: plan.maxTextureArrayLayers,
  }
}

// Open the device that a renderer draws with. Until `configureSurface` answers
// nothing else knows of the session, so whoever stops half way closes it.
async function openGpuSession(host, ask, e) {
  const { options, compact, pages, scene, resolveWidth, resolveHeight } = ask
  const sessionId = host.allocSessionId()
  // Its hooks hear of the adapter and the device before the renderer registers.
  host.activeSessionId = sessionId
  try {
    const adapterRes = await host.rpc({ type: 'openAdapter', sessionId, preferredFormatHint: options.preferredFormat })
    currentRenderer(e)
    const adapterObj = hydrateGpuCaps(adapterRes.adapterCaps)
    const context = adapterRes.configurable ? { configure() {} } : null
    const preferredFormat = options.preferredFormat ?? adapterRes.preferredFormat
    const request = gpuDevicePlan(adapterObj, options, compact, preferredFormat, context, pages)
    const deviceRes = await host.rpc({ type: 'openDevice', sessionId, descriptor: request.descriptor })
    currentRenderer(e)
    const deviceObj = hydrateGpuCaps(deviceRes.deviceCaps)
    const plan = gpuDevicePlan(deviceObj, options, compact, preferredFormat, context)
    const size = shownSize(e, ask, plan)
    const queryLayout = gpuLayout(e, 'pe_gpu_query_layout', [Boolean(deviceObj.features.has('timestamp-query'))], 6)
    const cfgRes = await host.rpc({
      type: 'configureSurface',
      sessionId,
      width: size.width,
      height: size.height,
      surfaces: plan.surfaces,
      useAsyncPipelines: Boolean(options.useAsyncPipelines),
      queryLayout: Array.from(queryLayout),
    })
    currentRenderer(e)
    return { sessionId, adapterRes, adapterObj, deviceRes, deviceObj, plan, queryLayout, cfgRes, ...size }
  } catch (error) {
    try { host.post({ type: 'close', sessionId }) } catch {}
    throw error
  }
}

function shownSize(e, ask, plan) {
  let { width, height, resolveWidth, resolveHeight } = ask
  let rw = Math.max(1, (resolveWidth ?? width) >>> 0), rh = Math.max(1, (resolveHeight ?? height) >>> 0)
  if (ask.scene && typeof e.pe_gpu_open_scene === 'function') {
    ;[width, height, rw, rh] = gpuLayout(e, 'pe_display_targets',
      [width, height, resolveWidth ?? 0, resolveHeight ?? 0, plan.maxTextureDimension2D], 4)
  }
  return { width, height, rw, rh }
}

// The session that `openGpuEarly` began for this canvas, if it fits. Only the
// size of the window may have changed since.
async function takeGpuSession(host, ask, e) {
  const early = host.early
  host.early = null
  const opened = early && early.key === deviceAsk(ask) ? await early.session.catch(() => null) : null
  if (!opened) {
    early?.session.then(({ sessionId }) => host.post({ type: 'close', sessionId })).catch(() => {})
    return openGpuSession(host, ask, e)
  }
  const size = shownSize(e, ask, opened.plan)
  if (size.width !== opened.width || size.height !== opened.height)
    host.post({ type: 'resizeCanvas', sessionId: opened.sessionId, width: size.width, height: size.height })
  return { ...opened, ...size }
}
const deviceAsk = ({ options, compact, scene }) =>
  JSON.stringify({ ...options, submitWorker: undefined, submitWorkerUrl: undefined, compact, scene })

/**
 * Open the device of a scene and start its programs while the game itself still
 * opens. The renderer that connects next takes this device. `programs` are the
 * lists that the export recorded, one for each kind of device, and the one for
 * this device is used, if there is one. Resolves once the card is at work.
 */
export async function openGpuEarly(canvas, { width, height, resolveWidth, resolveHeight, scale = 1, compact = false, options = {}, pages, programs = {} }) {
  const host = canvas && typeof canvas === 'object' ? canvasGpuHosts.get(canvas) : null
  if (!host || host.early || options.device != null || options.submitThread === false) return null
  const { exports: e } = requireWasm()
  if (typeof e.pe_gpu_programs_key !== 'function') return null
  const ask = { options, compact: Boolean(compact), pages, scene: true, resolveWidth, resolveHeight, width: Math.max(1, width >>> 0), height: Math.max(1, height >>> 0) }
  const session = openGpuSession(host, ask, e)
  host.early = { key: deviceAsk(ask), session }
  const opened = await session
  const { plan, deviceObj, cfgRes, sessionId } = opened
  if (!plan.prewarm) return null
  const asked = JSON.stringify(sceneOptions(options, plan, cfgRes.surface, scale, deviceObj?.features))
  const key = withU8(e, asked, (ptr, len) => {
    const out = allocBytes(e, 256, 16)
    try { return decodePlayerText(new Uint8Array(e.memory.buffer, out.ptr, e.pe_gpu_programs_key(ptr, len, ask.compact ? 1 : 0, out.ptr, 256) >>> 0)) }
    finally { freeBytes(e, out.ptr, out.cap) }
  })
  const list = programs[key]
  if (!list) return { key, started: false }
  // The mark, the number of commands and of their words, then both streams.
  const head = new Uint32Array(list.buffer.slice(list.byteOffset, list.byteOffset + 12))
  if (head[0] !== 0x4c524750) throw Error('This is no list of programs')
  const cmdsBuf = list.buffer.slice(list.byteOffset + 12, list.byteOffset + 12 + head[2] * 4)
  const payBuf = list.buffer.slice(list.byteOffset + 12 + head[2] * 4, list.byteOffset + list.byteLength)
  host.rpc({ type: 'prewarm', sessionId, cmdsBuf, cmdWords: head[2], payBuf, payloadBytes: payBuf.byteLength }, [cmdsBuf, payBuf])
    .catch(error => console.warn('Programs could not be started early: ' + error.message))
  return { key, started: true }
}

function gpuDevicePlan(device, options, compact, preferredFormat, context, pages) {
  const e = requireWasm().exports
  const l = device.limits ?? {}
  const caps = {
    textures: options.textures, output: options.output, displayRange: options.displayRange,
    headroom: options.headroom, tier: options.tier, compact, preferredFormat,
    configurable: typeof context?.configure === 'function',
    asyncRender: typeof device.createRenderPipelineAsync === 'function',
    asyncCompute: typeof device.createComputePipelineAsync === 'function',
    maxTextureDimension2D: l.maxTextureDimension2D, maxTextureArrayLayers: l.maxTextureArrayLayers,
    maxStorageBuffersPerShaderStage: l.maxStorageBuffersPerShaderStage,
    maxSampledTexturesPerShaderStage: l.maxSampledTexturesPerShaderStage,
    maxColorAttachments: l.maxColorAttachments, maxBindGroups: l.maxBindGroups,
    maxColorAttachmentBytesPerSample: l.maxColorAttachmentBytesPerSample, system: gpuSystem(),
    maxComputeWorkgroupStorageSize: l.maxComputeWorkgroupStorageSize,
    maxBufferSize: l.maxBufferSize, maxStorageBufferBindingSize: l.maxStorageBufferBindingSize,
  }
  for (const f of GPU_CAP_FEATURE_KEYS) {
    caps[f] = Boolean(device.features?.has?.(f))
  }
  const rows = new Uint32Array((pages?.length ?? 0) * 3)
  let i = 0
  for (const page of pages ?? []) {
    rows[i++] = page.visualVertices
    rows[i++] = page.visualIndices
    rows[i++] = page.visualBlocks
  }
  const plan = withU8(e, JSON.stringify(caps), (ptr, len) => withU8(e, rows, rp => {
    const args = [ptr, len, rp, rows.length]
    const cap = e.pe_gpu_device_plan(...args, 0, 0) >>> 0
    const out = allocBytes(e, cap, 16)
    try {
      const size = e.pe_gpu_device_plan(...args, out.ptr, cap) >>> 0
      if (!size || size > cap) throw Error('bad WebGPU descriptor length')
      return JSON.parse(decodePlayerText(new Uint8Array(e.memory.buffer, out.ptr, size)))
    } finally {
      freeBytes(e, out.ptr, out.cap)
    }
  }))
  if (plan.error) throw Error(plan.error)
  return plan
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
    indirectFirstInstanceEnabled: enabled('indirect-first-instance'),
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

function identityMatrix4() {
  return new Float32Array([
    1, 0, 0, 0,
    0, 1, 0, 0,
    0, 0, 1, 0,
    0, 0, 0, 1,
  ])
}

// A worker owns its WebAssembly instance. Keep its scheduling functions
// with the streaming state that handed it the scene and GPU handles.
export function levelPolicy() {
  const e = requireWasm().exports
  return {
    StreamBook, StreamArchive,
    pe_level_observe: e.pe_level_observe,
    pe_level_prefetch: e.pe_level_prefetch,
    pe_level_quote: metadata => withU8(e,metadata,(p,n)=>guardWasmCall(()=>e.pe_level_quote(p,n))),
    pe_level_retry: e.pe_level_retry,
    pe_level_batch: e.pe_level_batch,
    pe_level_tick: e.pe_level_tick,
    pe_level_result: e.pe_level_result,
    pe_level_page: e.pe_level_page,
    pe_level_cell: e.pe_level_cell,
    pe_level_defaults: e.pe_level_defaults,
  }
}

export class PreparedLevel {
  constructor(meta) {
    this._meta = meta
  }
  free() {
    const meta = this._meta
    this._meta = null
    if (meta?.ticket) meta.e.pe_level_drop(meta.ticket)
    if (meta?.staged) meta.renderer.dropLevel(meta.staged)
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
  if (typeof data === 'string') {
    const strLen = data.length
    if (strLen === 0) return fn(0, 0)
    if (strLen >= 4096 && !(typeof SharedArrayBuffer !== 'undefined' && e.memory.buffer instanceof SharedArrayBuffer)) {
      const slot = allocBytes(e, strLen, 16)
      try {
        const view = new Uint8Array(e.memory.buffer, slot.ptr, strLen)
        const res = getEncoder().encodeInto(data, view)
        if (res.read === strLen) return fn(slot.ptr, res.written)
      } finally {
        freeBytes(e, slot.ptr, slot.cap)
      }
    }
  }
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

// Hands the foundation of a scene over in parts. Lent whole, it would lie in
// the memory of the module twice while the scene opens, and that memory never
// shrinks again. False if the module only takes it lent.
function giveBase(e, game, bytes) {
  if (typeof e.pe_game_give_base !== 'function' || !bytes?.byteLength) return false
  const total = bytes.byteLength
  const step = Math.min(total, 4 << 20)
  const slot = allocBytes(e, step, 16)
  try {
    for (let at = 0; at < total; at += step) {
      const part = bytes.subarray(at, Math.min(at + step, total))
      new Uint8Array(e.memory.buffer, slot.ptr, part.byteLength).set(part)
      const here = guardWasmCall(() => e.pe_game_give_base(game, total, at === 0 ? 1 : 0, slot.ptr, part.byteLength) >>> 0)
      if (here !== at + part.byteLength) return false
    }
    return true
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

function openProject(e, wPtr, wLen, cPtr, cLen) {
  if (typeof e.pe_game_begin_open !== 'function') {
    return guardWasmCall(() => e.pe_game_open(wPtr, wLen, cPtr, cLen))
  }
  const ticket = guardWasmCall(() => e.pe_game_begin_open(wPtr, wLen, cPtr, cLen))
  let handle
  try {
    const reason = readSessionError(e, 'pe_game_open_error', ticket, '')
    if (reason) throw new Error(reason)
  } finally {
    handle = guardWasmCall(() => e.pe_game_finish_open(ticket))
  }
  return handle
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

const AA_MODE_CODES = Object.freeze({ off: 0, fxaa: 1, taa: 2, tsr: 2 })

// The same numeric session can exist in two independently initialized modules.
function currentRenderer(owner) {
  if (owner !== requireWasm().exports) throw new Error('Renderer belongs to a previous Wasm instance')
  return owner
}

export class Renderer {
  get _handle() {
    if (this._admittingLevel) throw Error('level admission is in progress')
    if (this._sessionHandle) currentRenderer(this._exports)
    return this._sessionHandle
  }

  constructor(handle, driver, device, info = {}) {
    this._exports = requireWasm().exports
    this._sessionHandle = handle
    this._driver = driver
    driver?.bindGpuFault?.(handle)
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
    this._lastHeader = null
    this._lastDrawMs = 0
    this._lastDrawTiming = { wasmPrepareMs: 0, decodeMs: 0, submitMs: 0, totalDrawMs: 0 }
    this._drawOptsSlot = { ptr: 0, cap: 0 }
    this._instrumented = false
    this._scenery = null
    this._liveView = false
    this._uiPack = null
    this._uiBackup = null
    this._uiFeedbackOverride = null
    this._uiInfo = null
    this._uiProg = null
    this._uiMounted = false
    this._uiState = { model: null, viewport: null, timeMs: 0 }
    this._uiPendingFrame = null
    this._uiLastFrame = null
    this._uiDirty = false
    this._uiFeedback = null
    this._uiApart = false
    this._uiLayerDrawn = false
    this._tilesFound = true
    this._vFormat = info.blockFormat ?? 0
    if (this._scenePainter) bindProfileClock(activeWasm?.exports)
    this._readbackQueue = Promise.resolve()
    this._readbackDepth = 0
    this._gameHandle = 0n
    this._game = null
    this._surveyActive = false
    this._warmJobs = new Map()
    this._stagedSurface = null
    this._stagedLevel = null
    this.surfaceGeneration = 0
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
      compact = Boolean(options.compact)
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
    let rw = Math.max(1, (resolveWidth ?? width) >>> 0)
    let rh = Math.max(1, (resolveHeight ?? height) >>> 0)
    const mode = options.mode ?? (this === PlanarRenderer ? 'planar' : 'spatial')

    const { exports: e } = requireWasm()
    if (attachedGame?._exports) currentRenderer(attachedGame._exports)

    const existingHost = canvas && typeof canvas === 'object' ? canvasGpuHosts.get(canvas) : null
    const wantSubmitThread = options.device == null && options.submitThread !== false && (
      Boolean(existingHost) ||
      (options.submitThread === true && (
        Boolean(options.submitWorker) ||
        (typeof Worker !== 'undefined' && typeof OffscreenCanvas !== 'undefined' && canvas instanceof OffscreenCanvas)
      ))
    )

    let adapter = null
    let context = null
    let device = options.device
    let plan
    let surface
    let driver
    let hasSurface

    if (wantSubmitThread) {
      let host = existingHost
      if (!host) {
        if (options.submitWorker) {
          host = attachGpuSubmitWorker(canvas, options.submitWorker, {
            skipBootstrap: options.submitWorkerBootstrapped === true,
            useSharedSync: options.useSharedSync,
          })
        } else {
          const workerUrl = options.submitWorkerUrl ?? new URL('./runtime.mjs?gpu', import.meta.url)
          const worker = new Worker(workerUrl, { type: 'module', name: 'PsychoEngine gpu submit' })
          host = attachGpuSubmitWorker(canvas, worker, { useSharedSync: options.useSharedSync })
        }
      }
      const ask = { options, compact, pages: scenery?.pages, scene: mode !== 'planar' && Boolean(attachedGame?._handle), width, height, resolveWidth, resolveHeight }
      const opened = await takeGpuSession(host, ask, e)
      const { sessionId, adapterRes, adapterObj, deviceRes, deviceObj, queryLayout, cfgRes } = opened
      ;({ plan, width, height, rw, rh } = opened)
      adapter = adapterObj
      device = deviceObj
      surface = cfgRes.surface
      hasSurface = Boolean(adapterRes.hasSurface)
      driver = createGpuWorkerDriver(host, sessionId, {
        openingFault: cfgRes.openingFault,
        hasTimestamps: cfgRes.hasTimestamps,
        availableQuerySlots: cfgRes.availableQuerySlots,
        queryLayout,
        asyncRender: Boolean(deviceRes.deviceCaps?.asyncRender),
        asyncCompute: Boolean(deviceRes.deviceCaps?.asyncCompute),
      })
    } else {
      context = canvas && typeof canvas.getContext === 'function' ? canvas.getContext('webgpu') : options.context
      const preferredFormat = options.preferredFormat ?? globalThis.navigator?.gpu?.getPreferredCanvasFormat?.()
      if (device == null) {
        if (!globalThis.navigator?.gpu) throw new Error('WebGPU is unavailable in this browser.')
        adapter = await globalThis.navigator.gpu.requestAdapter()
        currentRenderer(e)
        if (!adapter) throw new Error('No WebGPU adapter available.')
        const request = gpuDevicePlan(adapter, options, compact, preferredFormat, context, scenery?.pages)
        device = await adapter.requestDevice(request.descriptor)
        try { currentRenderer(e) } catch (error) {
          device.destroy?.()
          throw error
        }
      }
      // The opened device can expose a subset of the adapter's capabilities.
      plan = gpuDevicePlan(device, options, compact, preferredFormat, context)
      let failure
      if (mode !== 'planar' && attachedGame?._handle && typeof e.pe_gpu_open_scene === 'function') {
        ;[width, height, rw, rh] = gpuLayout(e, 'pe_display_targets',
          [width, height, resolveWidth ?? 0, resolveHeight ?? 0, plan.maxTextureDimension2D], 4)
      }
      sizePresentationCanvas(context?.canvas ?? canvas, width, height)
      const faults = gpuFaultRelay(e, device)
      for (const candidate of plan.surfaces) {
        try {
          context?.configure?.({ device, ...candidate.descriptor })
          surface = candidate
          break
        } catch (error) {
          failure = error
        }
      }
      if (!surface) {
        faults.close()
        if (adapter) device.destroy?.()
        throw failure ?? Error('No WebGPU surface available.')
      }
      driver = createGpuDriver(device, {
        faults,
        context,
        preferredFormat: surface.descriptor.format,
        getSwapchainView: options.getSwapchainView,
        useAsyncPipelines: Boolean(options.useAsyncPipelines),
      })
      hasSurface = Boolean(context || options.getSwapchainView)
    }
    const { descriptor: { format: surfaceFormat }, copySrc, extendedSurface } = surface
    const { blockFormat } = plan
    const deviceReport = describeWebGpuDevice(adapter, device, hasSurface, blockFormat)
    const bindingLimit = BigInt(plan.bindingLimit)
    const openPayload = sceneOptions(options, plan, surface, scale, device?.features)
    const optsJson = JSON.stringify(openPayload)

    let handle = 0n
    let scenePainter = false
    if (mode === 'planar') {
      handle = guardWasmCall(() => e.pe_gpu_open_plane(width >>> 0, height >>> 0, compact ? 1 : 0))
      if (!handle) {
        driver.close()
        throw new Error('Could not open the orthographic display')
      }
    } else if (attachedGame?._handle && typeof e.pe_gpu_open_scene === 'function') {
      const given = giveBase(e, attachedGame._handle, baseBytes)
      handle = withU8(e, sceneryText, (sPtr, sLen) =>
        withU8(e, given ? null : baseBytes, (bPtr, bLen) =>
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
      try {
        if (plan.prewarm) await Promise.allSettled(driver.scanAndPrewarmSessionHeader(handle))
        currentRenderer(e)
        driver.replaySessionHeader(handle)
        scenePainter = true
      } catch (error) {
        try { e.pe_gpu_close(handle) } finally { driver.close() }
        throw error
      }
    } else if (attachedGame?._handle && typeof e.pe_gpu_open_for_game === 'function') {
      handle = guardWasmCall(() => e.pe_gpu_open_for_game(width >>> 0, height >>> 0, attachedGame._handle))
    } else {
      handle = guardWasmCall(() => e.pe_gpu_open(width >>> 0, height >>> 0))
    }

    const renderer = new this(handle, driver, device, {
      mode,
      scenePainter,
      maxTextureDimension2D: plan.maxTextureDimension2D,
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
      tier: plan.tier,
      output: surface.output,
      outputRequested: plan.requested,
      outputReason: surface.reason,
      outputHdr: surface.hdr,
      outputHeadroom: plan.headroom,
      outputHeadroomSource: plan.headroomSource,
      displayRange: plan.displayRange,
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
    if (!this._scenePainter) return this._stockReport().internal
    return Array.from(gpuLayout(requireWasm().exports, 'pe_gpu_surface_size', [this._handle], 4))
  }

  _readbackIds() {
    if (!this._tickets) {
      const [cluster, ui, hdr, samples, sight, value] = gpuLayout(requireWasm().exports, 'pe_gpu_readback_ids', [], 6)
      this._tickets = { cluster, ui, hdr, samples, sight, value }
    }
    return this._tickets
  }

  _pumpPainterReadbacks(first, live) {
    const e = activeWasm?.exports
    if (!e || typeof e.pe_gpu_hear !== 'function' || !this._handle) return
    const generation = this.cellGeneration
    this._driver.pumpPainterReadbacks((reqId, bytes) => {
      // The new painter already owns the slots while its pipelines compile,
      // before publication increments cellGeneration. A submit worker can
      // still reply for the old ring then. Never borrow the guarded handle
      // or return old bytes (including a failed map) to the new owner.
      if (this._admittingLevel || this.cellGeneration !== generation ||
          !this._sessionHandle || activeWasm?.exports !== e) return
      this._hearPainterReadback(e, reqId, bytes)
    }, first, live)
  }

  _hearPainterReadback(e, reqId, bytes) {
    try {
      withU8(e, bytes, (ptr, len) => guardWasmCall(() => e.pe_gpu_hear(this._handle, reqId >>> 0, ptr, len)))
    } catch {}
  }

  _withDrawOpts(e, text, fn) {
    if (!text) return fn(0, 0)
    const strLen = text.length
    const isShared = typeof SharedArrayBuffer !== 'undefined' && e.memory.buffer instanceof SharedArrayBuffer
    if (!isShared) {
      const need = strLen * 3 + 4
      growScratch(e, this._drawOptsSlot, need)
      const view = new Uint8Array(e.memory.buffer, this._drawOptsSlot.ptr, this._drawOptsSlot.cap)
      const enc = getEncoder().encodeInto(text, view)
      if (enc.read === strLen) return fn(this._drawOptsSlot.ptr, enc.written)
    }
    const bytes = getEncoder().encode(text)
    if (bytes.length === 0) return fn(0, 0)
    growScratch(e, this._drawOptsSlot, bytes.length)
    new Uint8Array(e.memory.buffer, this._drawOptsSlot.ptr, bytes.length).set(bytes)
    return fn(this._drawOptsSlot.ptr, bytes.length)
  }

  /**
   * Supports BOTH direct `draw(dtSec = 1/60)` and host `draw(game, optionsJson)`.
   * 100% real Wasm `pe_render.Painter` + `WebPresentBlit` + `WebLiveInspector` — zero JS shortcuts.
   */
  draw(arg0 = 1 / 60, arg1, worker, clock) {
    const { exports: e } = requireWasm()
    let dtSec = 1 / 60
    let gameHandle = this._gameHandle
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
      }
    }

    // Flush pending/dirty portable UI frame with the live `game` before drawing (matches Rust `Overlay::record`).
    if (this._info.mode === 'planar') {
      // A stable HUD can share its view while the game camera and sprites
      // still interpolate between consecutive committed samples.
      this._uiAlpha = safeJsonParse(arg1)?.alpha
      this._uiDirty = true
      this._uiLastFrame ??= { model: {}, viewport: { size: [this._info.width, this._info.height] }, events: [] }
    }
    if ((this._uiPendingFrame || this._uiDirty) && this._game) {
      this._flushInterfaceFrame(this._game)
    }

    const t0 = typeof performance !== 'undefined' ? performance.now() : 0
    const rbMark = this._driver.pendingReadbackCount()
    const nextFrame = this._frameNumber + 1
    let capturePresented = null
    if (this._presentedArmed) {
      const w = Math.max(1, (this._info.width) >>> 0)
      const h = Math.max(1, (this._info.height) >>> 0)
      const fmt = this._info.surfaceFormat || this._info.preferredFormat || 'bgra8unorm'
      const limit = BigInt(this._device?.limits?.maxBufferSize ?? this._info.deviceReport?.limits?.maxBufferSize ?? 0xffffffff)
      const [mode, pitch, size, usage, elements] = withU8(e, fmt, (p, n) =>
        gpuLayout(e, 'pe_gpu_capture_layout', [w, h, p, n, limit], 5))
      capturePresented = { width: w, height: h, pitch, size, usage, mode, elements }
      this._presentedArmed = false
    }
    const frameOpts = {
      isDraw: true,
      timingFrame: this._filmShadows ? 0 : nextFrame,
      scene: !!gameHandle,
      spans: this._instrumented,
      custom: this._game?._worldGame ? this._game._worldGame()?.gpu?.passes : this._game?._world?.game?.gpu?.passes,
      capturePresented,
    }
    let res
    if (this._info.mode === 'planar') {
      if (!gameHandle) throw new Error('Planar rendering requires an attached game')
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        e.pe_gpu_draw_plane(h, gameHandle, this._info.hasSurface ? 1 : 0, ptr, words),
        frameOpts,
      )
    } else if (worker) {
      let join
      try {
        res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
          this._withDrawOpts(e, optsText, (p, n) => {
            const picture = e.pe_gpu_stage_picture(h, gameHandle, 1, p, n)
            if (!picture) return 0
            try {
              join = worker.batch(gameHandle, clock, this._game)
            } catch (error) {
              // Consume the sample and restore painter state on a rejected handoff.
              e.pe_gpu_draw_picture(h, picture, ptr, words)
              throw error
            }
            return e.pe_gpu_draw_picture(h, picture, ptr, words)
          }), frameOpts)
      } finally {
        join?.()
      }
      this._scenePainter = true
    } else if (gameHandle && typeof e.pe_gpu_draw_scene === 'function') {
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        this._withDrawOpts(e, optsText, (oPtr, oLen) => e.pe_gpu_draw_scene(h, gameHandle, 1, oPtr, oLen, ptr, words)),
        frameOpts,
      )
      this._scenePainter = true
    } else if (gameHandle && typeof e.pe_gpu_frame_game === 'function') {
      res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) =>
        e.pe_gpu_frame_game(h, gameHandle, 1, dtSec, ptr, words),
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

    this._liveView = !!res.live
    this._pumpPainterReadbacks(rbMark, this._liveView)

    const totalDrawMs = typeof performance !== 'undefined' ? Math.max(0.01, performance.now() - t0) : 0.01
    this._lastDrawMs = totalDrawMs
    const dt = this._driver?.lastDrawTiming?.()
    if (dt) {
      this._lastDrawTiming.wasmPrepareMs = dt.wasmPrepareMs
      this._lastDrawTiming.decodeMs = dt.decodeMs
      this._lastDrawTiming.submitMs = dt.submitMs
      this._lastDrawTiming.totalDrawMs = totalDrawMs
    } else {
      this._lastDrawTiming.wasmPrepareMs = totalDrawMs
      this._lastDrawTiming.decodeMs = 0
      this._lastDrawTiming.submitMs = 0
      this._lastDrawTiming.totalDrawMs = totalDrawMs
    }
    return res
  }

  lastDrawTiming() {
    return { ...this._lastDrawTiming }
  }

  gpuPassTimings() {
    return this._driver?.latestGpuPassTimings?.() ?? null
  }

  drawAll36Demo() {
    const { exports: e } = requireWasm()
    const res = this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_frame_all36(h, ptr, words), { isDraw: true })
    this._frameNumber++
    this._lastHeader = res.header
    return res
  }

  resize(width, height, scale, resolveWidth, resolveHeight) {
    const e = activeWasm?.exports
    let w = Math.max(1, width >>> 0)
    let h = Math.max(1, height >>> 0)
    let rw = Number.isFinite(resolveWidth) ? Math.max(1, resolveWidth >>> 0) : w
    let rh = Number.isFinite(resolveHeight) ? Math.max(1, resolveHeight >>> 0) : h
    if (this._scenePainter && e && this._handle) {
      ;[w, h, rw, rh] = gpuLayout(e, 'pe_display_targets',
        [w, h, resolveWidth ?? 0, resolveHeight ?? 0, this._info.maxTextureDimension2D], 4)
    }
    // Portable interface sessions have a Wasm viewport without a canvas.
    this._driver?.resizeCanvas(w, h)
    this._info.width = w
    this._info.height = h
    if (Number.isFinite(scale)) this._info.scale = scale
    this._info.resolveWidth = rw
    this._info.resolveHeight = rh
    if (this._scenePainter && e && typeof e.pe_gpu_resize_scene === 'function' && this._handle) {
      this._driver.executeSessionFrame(this._handle, (hd, ptr, words) =>
        e.pe_gpu_resize_scene(hd, w, h, rw, rh, this._info.scale, ptr, words)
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
  pass_spans() { return this._driver.drainGpuSpans() }
  span_width() { return requireWasm().exports.pe_gpu_timing_width() }
  instrument(enabled) {
    if (this._instrumented === Boolean(enabled)) return
    this._instrumented = Boolean(enabled)
    this._driver.resetGpuTimings(true)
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

  _stockReport() {
    const e = requireWasm().exports, info = this._info
    const opts = JSON.stringify({ ...info.openOptions, scale: info.scale, antiAliasing: info.antiAliasing })
    return withU8(e, opts, (p, n) => JSON.parse(readStringExport('pe_gpu_stock_report',
      [this._handle, info.compact, info.resolveWidth, info.resolveHeight, info.mode === 'planar', p, n])))
  }

  outputReport() {
    const e = requireWasm().exports
    const output = this._scenePainter
      ? JSON.parse(callOutString(e, 'pe_gpu_output_report', 'pe_gpu_read_out', null, this._handle, [], 1024, false))
      : this._stockReport().output
    const timing = this._driver.latestPresentTiming()
    if (timing) output.timing = timing
    return JSON.stringify(output)
  }

  capturePresented() {
    if (!this._info.copySrc) {
      throw new Error('this surface cannot be read back')
    }
    this._driver.clearPresentedCapture()
    this._presentedArmed = true
  }

  async presentedPixels() {
    return this._enqueueReadback(async () => {
      const copy = await this._driver.readPresentedPixels()
      if (!copy || !copy.bytes) {
        throw new Error('no frame was presented since capturePresented')
      }
      const e = requireWasm().exports
      return withU8(e, copy.bytes, (p, n) => {
        const slot = allocBytes(e, copy.elements * 4, 16)
        try {
          if (!e.pe_gpu_capture_rgb(copy.width, copy.height, copy.mode, copy.pitch, p, n, slot.ptr, copy.elements)) {
            throw Error('invalid presented readback')
          }
          return new Float32Array(e.memory.buffer, slot.ptr, copy.elements).slice()
        } finally {
          freeBytes(e, slot.ptr, slot.cap)
        }
      })
    })
  }

  frameReport() {
    return this.report(true)
  }

  report(bounded = false) {
    const e = currentRenderer(this._exports)
    const measured = this._scenePainter || this._info.mode === 'planar'
    const report = measured
      ? JSON.parse(callOutString(e, 'pe_gpu_report', 'pe_gpu_read_out', null, this._handle, [bounded ? 1 : 0], 8192, false))
      : this._stockReport()
    if (this._info.deviceReport) {
      report.device = this._info.deviceReport
      report.deviceLimits = report.device.limits
    }
    report.resources = this._driver.resourceCount()
    // Stock renderers and older Wasm packages may lack the session field.
    const fault = this._driver.gpuFault?.()
    if (fault && !report.gpuFault) report.gpuFault = fault
    this._driver.applyGpuTimings(report)
    if (!measured) report.memoryEstimate = e.memory.buffer.byteLength
    report.timing = {
      cpuMs: this._lastDrawMs,
      draws: this._lastHeader?.drawCalls ?? 0,
      dispatches: this._lastHeader?.computeDispatches ?? 0,
    }
    const timing = this._driver.latestPresentTiming()
    if (report.output && timing) report.output.timing = timing
    if (this._uiPack !== null) {
      report.interface = {
        ...report.interface,
        loaded: true,
        backend: 'wgpu',
        pass: this._info.mode === 'planar' ? report.interface?.pass ?? 'sprites and interface' : 'interface',
        package: this._uiInfo?.digest ?? '',
        nodes: report.interface?.nodes ?? this._uiInfo?.nodes ?? 0,
        cpuMs: this._lastInterfaceMs ?? 0,
      }
    }
    return JSON.stringify(report)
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
    const limit = this._device?.limits?.maxTextureDimension2D ?? this._info.maxTextureDimension2D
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
      const req = this._driver.takeReadbackById(this._readbackIds().hdr)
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
    const [first, end] = gpuLayout(e, 'pe_gpu_upload_window', [false, data.byteLength, offset], 2)
    const window = data.subarray(first, end)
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
    const data = toU8(bytes)
    offset >>>= 0
    if (offset && this._backgroundPacket !== bytes) {
      throw new Error(this._backgroundPacket ? 'stale or out-of-order background rows' : 'no pending background upload')
    }
    const [first, end] = gpuLayout(e, 'pe_gpu_upload_window', [true, data.byteLength, offset], 2)
    const chunk = data.subarray(first, end)
    const next = withU8(e, chunk, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_background_slice(
      this._handle, ptr, len, data.byteLength, offset,
      this._device?.limits?.maxTextureDimension2D ?? this._info.maxTextureDimension2D,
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

  // What the last picture lacks. `known` is false until the card has told of
  // a picture since the last page came, `light` true while bounced light of
  // pictures drawn with `hurry` still changes.
  viewLacks() {
    const e = activeWasm?.exports
    if (!this._scenePainter || !e || typeof e.pe_gpu_view_lacks !== 'function' || !this._handle) {
      return { known: true, light: false, pages: [] }
    }
    const [marks = 0, ...pages] = callOutU32(e, 'pe_gpu_view_lacks', this._handle, [], 256)
    return { known: !(marks & 1), light: !!(marks & 2), pages }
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
    const e = requireWasm().exports
    const [from, count] = gpuLayout(e, 'pe_gpu_cluster_window', [Number(start), Number(limit ?? 4096)], 2)
    if (!this._scenePainter) return readStringExport('pe_gpu_stock_clusters', [from, this._frameNumber])
    return this._enqueueReadback(async () => {
      const driver = this._driver
      await driver.waitPainterReadbacks()
      const size = guardWasmCall(() => e.pe_gpu_cluster_snapshot_prepare(this._handle, driver.headerPtr(), HEADER_WORDS))
      driver.replaySessionHeader(this._handle)
      try {
        const req = size > 0n ? driver.takeReadbackById(this._readbackIds().cluster) : null
        const bytes = req ? await driver.mapReadback(req) : null
        const report = withU8(e, bytes ?? new Uint8Array(0), (p, n) =>
          callOutString(e, 'pe_gpu_cluster_snapshot_decode', 'pe_gpu_read_out', null, this._handle, [from, count, p, n], 16384))
        if (!report) throw Error('cluster audit unavailable')
        return report
      } finally {
        if (this._handle) driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_cluster_snapshot_release(h, ptr, words))
      }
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
    return this._readHdrRegion(2)
  }

  async _readHdrRegion(mode, x = 0, y = 0, width, height, view = 0) {
    return this._enqueueReadback(async () => {
      const e = requireWasm().exports
      if (!this._scenePainter || !this._handle) throw new Error('expected a presented game frame')
      // Reject invalid WebIDL numbers before conversion to the u32 ABI.
      if (!Number.isInteger(view) || view < 0 || view > 0xffffffff) throw new Error('no such view')
      for (const n of [x, y, width, height]) {
        if (n !== undefined && (!Number.isInteger(n) || n < 0 || n >= 0xffffffff)) {
          throw new Error('invalid capture region')
        }
      }
      const driver = this._driver, handle = this._handle
      await driver.waitPainterReadbacks()
      if (driver !== this._driver || handle !== this._handle) throw new Error('renderer was closed')
      let byteLen = 0
      try {
        driver.executeSessionFrame(handle, (h, ptr, words) => {
          byteLen = e.pe_gpu_region(h, mode, view, x, y, width ?? 0xffffffff, height ?? 0xffffffff, ptr, words) >>> 0
          return byteLen
        })
        const raw = await driver.mapReadback(driver.takeReadbackById(this._readbackIds().hdr))
        if (raw?.byteLength !== byteLen) throw new Error('missing GPU readback for HDR region')
        if (mode === 2) {
          return withU8(e, raw, (ptr, len) => gpuLayout(e, 'pe_gpu_object_ids', [ptr, len / 4], len / 12))
        }
        return new Float32Array(raw.buffer, raw.byteOffset, byteLen / 4)
      } finally {
        if (byteLen && handle === this._handle && driver === this._driver) {
          driver.executeSessionFrame(handle, (h, ptr, words) => e.pe_gpu_read_hdr_release(h, ptr, words))
        }
      }
    })
  }

  async viewPixels(view, resolved = false) {
    return this._readHdrRegion(resolved ? 4 : 3, 0, 0, undefined, undefined, view)
  }

  async resolvedPixels(x = 0, y = 0, width, height) {
    return this._readHdrRegion(1, x, y, width, height)
  }

  async linearPixels(x = 0, y = 0, width, height) {
    return this._readHdrRegion(0, x, y, width, height)
  }

  liveCompiling() {
    return this._liveView && (this._driver?.pipelineProgress().waiting ?? 0) > 0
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
      const sightReq = this._driver.takeReadbackById(this._readbackIds().sight)
      const valReq = this._driver.takeReadbackById(this._readbackIds().value)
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
    this._replaceSurfaceOwner()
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
    // replace_models also delegates to the full scene replacement.
    this._replaceSurfaceOwner()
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
    const e = requireWasm().exports
    const driver = this._driver, handle = this._handle
    if (!handle || !this._scenePainter) throw new Error('expected a presented game frame')
    const text = typeof pointsJson === 'string' ? pointsJson : JSON.stringify(pointsJson)
    let ticket = 0n
    try {
      driver.executeSessionFrame(handle, (h, ptr, words) => withU8(e, text, (p, n) => {
        ticket = e.pe_gpu_samples_begin(h, p, n, ptr, words)
        return !!ticket
      }))
      // Claim this request before another draw can consume the queued map.
      const bytes = await driver.mapReadback(driver.takeReadbackById(this._readbackIds().samples))
      if (!bytes) throw new Error('missing resolved sample readback')
      const report = withU8(e, bytes, (p, n) => readStringExport('pe_gpu_samples_decode', [ticket, p, n]))
      if (!report) throw new Error('incomplete or non-finite HDR sample')
      return report
    } finally {
      if (ticket) {
        if (handle === this._handle && driver === this._driver) {
          driver.executeSessionFrame(handle, (h, ptr, words) => e.pe_gpu_samples_release(h, ticket, ptr, words))
        } else e.pe_gpu_samples_release(0n, ticket, 0, 0)
      }
    }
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
      feedback: this._uiFeedback, feedbackOverride: this._uiFeedbackOverride,
      lastFrame: this._uiLastFrame, pending: this._uiPendingFrame, dirty: this._uiDirty,
    }
    const ok = withU8(e, bytes, (ptr, len) => Number(guardWasmCall(() => e.pe_gpu_ui_load(this._handle, ptr, len))))
    if (ok < 0) {
      const reason = readSessionError(e, 'pe_gpu_ui_last_error', this._handle, 'interface_load failed')
      if (reason.startsWith('Invalid UI syntax')) throw new SyntaxError(reason)
      throw new Error(reason)
    }
    try {
      const rawInfo = callOutString(e, 'pe_gpu_ui_info', 'pe_gpu_ui_info', null, this._handle, [], 16384, false)
      const info = JSON.parse(rawInfo)
      const program = Boolean(info.program)
      const replacing = Boolean(previous && info.replaced)
      this._uiPack = bytes.slice()
      this._uiInfo = info
      this._uiProg = program
      this._uiMounted = false
      this._uiPendingFrame = null
      this._uiLastFrame = replacing ? previous.lastFrame : null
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
    this._uiMounted = previous.mounted
    this._uiPendingFrame = previous.pending
    this._uiLastFrame = previous.lastFrame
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
    // The portable interface program, game model, events, state and layout
    // run in the same WebAssembly instance. Pass only the host frame and handles.
    const started = globalThis.performance?.now()
    const game = gameOverride ?? this._game
    const frame = JSON.stringify({
      program: true, validating, model: parsed.model ?? {}, alpha: this._uiAlpha,
      viewport: parsed.viewport ?? { size: [this._info.width, this._info.height] },
      timeMs: parsed.timeMs ?? parsed.time ?? 0, diegetic: parsed.diegetic ?? null,
      events: pending ? (parsed.events ?? (parsed.event ? [parsed.event] : [])) : [],
    })
    this._uiFeedback = withU8(e, frame, (ptr, len) =>
      callOutString(e, 'pe_gpu_ui_frame_game', 'pe_gpu_ui_read_out', 'pe_gpu_ui_last_error',
        this._handle, [game?._handle ?? 0n, ptr, len], 8192, true))
    if (started != null) this._lastInterfaceMs = Math.max(0, performance.now() - started)
    this._uiMounted = true
  }

  interface_frame(data) {
    const text = typeof data === 'string' ? data : JSON.stringify(data ?? {})
    const e = activeWasm?.exports
    if (e && typeof e.pe_gpu_ui_frame === 'function' && this._handle) {
      const parsed = safeJsonParse(text, null)
      const directPieces = parsed && (parsed.pieces !== undefined || parsed.roots !== undefined || parsed.piece !== undefined)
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
      return raw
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
        if (this._uiProg) {
          this._uiPendingFrame = null
          this._uiFeedbackOverride = null
          this._uiLastFrame = {
            model: parsed.model ?? {},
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
    this._uiPendingFrame = null
    this._uiLastFrame = null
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
    const raw = await this._driver.flushReadbackById(this._readbackIds().ui)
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
    const e = requireWasm().exports
    if (this._scenePainter) {
      return callOutString(e, 'pe_gpu_view_layout', 'pe_gpu_read_out', null, this._handle, [], 1024)
    }
    const { display, internal } = this._stockReport()
    return readStringExport('pe_gpu_stock_layout', [...display, ...internal, this._frameNumber])
  }

  // Opens the scene of a level that the game waits for beside the one on screen, once and for all: what is
  // read here for its programs is what the card gets later. Null where that isn't possible, as in a
  // streamed world.
  _stageLevel(game, id, manifestText, base, coarse, sky) {
    const e = activeWasm?.exports
    const handle = game?._handle
    if (!handle || typeof e?.pe_gpu_stage_scene !== 'function') return null
    const header = allocBytes(e, HEADER_WORDS * 4, 16)
    try {
      const given = giveBase(e, handle, toU8(base))
      const staged = withU8(e, id, (ip, il) => withU8(e, manifestText, (sp, sl) => withU8(e, given ? null : base, (bp, bl) =>
        withU8(e, coarse, (cp, cl) => withU8(e, sky, (kp, kl) => guardWasmCall(() =>
          e.pe_gpu_stage_scene(this._handle, handle, ip, il, sp, sl, bp, bl, cp, cl, kp, kl, header.ptr, HEADER_WORDS)))))))
      if (!staged) return null
      let promises = []
      // Without them the card compiles as it gets the scene.
      try { promises = this._driver.scanAndPrewarmSessionHeader(this._handle, header.ptr) } catch {}
      return this._stagedLevel = { token: this._warmNextToken++, id, base, promises }
    } finally {
      // No picture can be drawn before the recording is out of the way.
      if (!poisoned) guardWasmCall(() => e.pe_gpu_park_scene(this._handle))
      freeBytes(e, header.ptr, header.cap)
    }
  }

  _prewarmLevelPipelines(game, id, manifestText, baseBytes = null, coarseBytes = null, skyBytes = null) {
    const e = activeWasm?.exports
    const canAsync = this._driver?.supportsAsyncPipelines?.() ?? Boolean(
      this._device && (typeof this._device.createRenderPipelineAsync === 'function' ||
        typeof this._device.createComputePipelineAsync === 'function')
    )
    if (
      !this._scenePainter ||
      !this._handle ||
      !e ||
      typeof e.pe_gpu_open_scene !== 'function' ||
      !canAsync
    ) {
      return []
    }
    // The engine opens the real prepared foundation, including every mesh
    // part. With no resident bytes, leave compilation to scene admission.
    const probeBase = toU8(baseBytes)
    if (!probeBase.byteLength) return []
    const probeManifestText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText)
    const ahead = this._stageLevel(game, id, probeManifestText, baseBytes, toU8(coarseBytes), toU8(skyBytes))
    if (ahead) return ahead.promises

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
      if (probeGameHandle && probeGame?._handle === probeGameHandle) {
        // A separate guest module can require an owner-thread callback.
        // The engine bounds and authorizes each tick of this private copy.
        withU8(e, id, (ptr, len) => {
          let budget = 0, index = 0
          while ((budget = e.pe_level_preview(probeGameHandle, ptr, len, index, budget))) {
            probeGame.advance_profiled(1)
            index++
          }
        })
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
      const given = giveBase(e, probeGameHandle, probeBase)
      probeGpu = withU8(e, probeManifestText, (sPtr, sLen) =>
        withU8(e, given ? null : probeBase, (bPtr, bLen) =>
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
    if (this._admittingLevel || !this._scenePainter || !this._driver) return undefined
    const { exports: e } = requireWasm()
    if (typeof e.pe_gpu_later_pipeline !== 'function') return undefined
    const kind = guardWasmCall(() => e.pe_gpu_later_pipeline(this._handle)) >>> 0
    return kind === 0xffffffff ? undefined : kind
  }
  _replaceSurfaceOwner() {
    // A new painter can ask for the same kind with different shader
    // constants. Retire the old submit worker token along with its lease.
    const old = this._stagedSurface
    this._stagedSurface = null
    this.surfaceGeneration++
    if (old) this._driver?.discardSurface?.(old.commands)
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
    return this._stagedSurface?.commands?.promise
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
  levelPipelines(game, id, manifestText, base, coarse, sky) {
    this.dropLevel(this._stagedLevel?.token)
    const promises = this._prewarmLevelPipelines(game, id, manifestText, base, coarse, sky)
    if (!promises.length && !this._stagedLevel) return 0
    const token = this._stagedLevel?.token ?? this._warmNextToken++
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

  // The scene that was staged with this number is not wanted any more.
  dropLevel(token) {
    if (!token || this._stagedLevel?.token !== token) return
    this._stagedLevel = null
    const e = activeWasm?.exports
    if (!poisoned && this._sessionHandle && e === this._exports) guardWasmCall(() => e.pe_gpu_drop_scene(this._sessionHandle))
  }

  async prepareLevel(game, id, manifestText, base, coarse, sky, opening = false) {
    const {exports:e} = requireWasm()
    const same = !!(this._live && this._streamKey && game._streamKey === this._streamKey)
    const ticket = withU8(e, id, (ptr, len) =>
      e.pe_level_stage(game._handle, ptr, len, same, ...this._dimensions()))
    if (!ticket) throw new Error(readSessionError(e, 'pe_game_last_error', game._handle, 'level preparation failed'))
    let staged
    try {
      if (e.pe_level_streamed(ticket)) return new PreparedLevel({e, ticket, streamKey: this._streamKey})
      if (opening && this._live === false && game !== this._game && this._scenePainter &&
          this._driver?.supportsAsyncPipelines?.() && e.pe_level_matches(game._handle, ticket, false, ...this._dimensions())) {
        return new PreparedLevel({e, ticket, manifestText, base, coarse, sky, opening})
      }
      let ahead = this._stagedLevel
      if (ahead?.id !== id || ahead.base !== base) {
        this.dropLevel(ahead?.token)
        const promises = this._prewarmLevelPipelines(game, id, manifestText, base, coarse, sky)
        ahead = this._stagedLevel
        if (!ahead && promises.length) await Promise.allSettled(promises)
      }
      staged = ahead?.token
      if (staged) {
        if (ahead.promises.length) await Promise.allSettled(ahead.promises)
        // The card gets it now. Somebody else may have staged another one meanwhile.
        if (this._stagedLevel?.token === staged) {
          this._driver.executeSessionFrame(this._handle, (h, ptr, words) => e.pe_gpu_admit_scene(h, ptr, words))
        }
      }
      return new PreparedLevel({e, ticket, manifestText, base, coarse, sky, staged, renderer: this})
    } catch (error) {
      e.pe_level_drop(ticket)
      this.dropLevel(staged)
      throw error
    }
  }
  // The worker's serialized navigation holds the painter across this
  // await. Scan a scratch copy; replay the unmodified replacement stream
  // once, using the same exact device-cache keys as a normal admission.
  async _admitOpening(header = this._driver.headerPtr()) {
    const handle = this._sessionHandle, driver = this._driver
    try {
      const jobs = driver.replaySessionHeader(handle, header, [], {continuing:true})
      if (jobs.length) await Promise.allSettled(jobs)
    } catch {
      // The complete replay still validates every packet and can compile
      // a program synchronously if speculative preparation was unavailable.
    }
    if (this._sessionHandle !== handle || this._driver !== driver) throw Error('renderer changed during level admission')
    currentRenderer(this._exports)
    if (driver.replaySessionHeader(handle, header)?.ok === false) throw Error('level replay failed')
    return false
  }

  commitLevel(game, prepared) {
    if (!prepared?._meta) return false
    const { ticket, streamKey, manifestText, base, coarse, sky, opening, staged } = prepared._meta
    const same = !!(streamKey && streamKey === this._streamKey && streamKey === game._streamKey)
    const api = requireWasm().exports
    const valid = prepared._meta.e === api &&
      api.pe_level_matches(game._handle, ticket, same, ...this._dimensions())
    const ahead = !!staged && valid && this._stagedLevel?.token === staged
    if (ahead) this._stagedLevel = null
    prepared.free()
    if (!valid) throw new Error('staged level no longer matches the current frame')
    // Navigation releases a rejected private game. Keep both references
    // on the current owner until the engine accepts its replacement.
    const gh = game?._handle || this._gameHandle
    const accept = () => {
      if (game && typeof game === 'object') {
        this._game = game
        this._gameHandle = gh
      }
    }
    const e = activeWasm?.exports
    if (this._scenePainter && e && typeof e.pe_gpu_replace_scene === 'function' && this._handle && gh) {
      if (streamKey) {
        if (!guardWasmCall(() => e.pe_gpu_relocate(this._handle, gh))) {
          throw new Error('failed to relocate streamed level')
        }
        accept()
        this._driver.resetGpuTimings()
        // A streamed relocation retains the same painter.
        return true
      }
      const mText = typeof manifestText === 'string' ? manifestText : JSON.stringify(manifestText ?? {})
      const replace = (h, ptr, words) =>
        withU8(e, mText, (mp, ml) =>
          withU8(e, toU8(base), (bp, bl) =>
            withU8(e, toU8(coarse), (cp, cl) =>
              withU8(e, toU8(sky), (kp, kl) =>
                e.pe_gpu_replace_scene(h, gh, -1n, mp, ml, bp, bl, cp, cl, kp, kl, ptr, words)
              )
            )
          )
        )
      const handle=this._handle, driver=this._driver
      let installed=false
      const install=(h,ptr,words)=>{
        // A scene that doesn't fit any more, because the picture has another size by now, opens anew.
        const ok=ahead && e.pe_gpu_take_scene(h,gh,ptr,words) || replace(h,ptr,words)
        installed=!!ok
        return ok
      }
      const finish=()=>{
        this._backgroundPacket=undefined
        this._detailPacket=undefined
        driver.resetGpuTimings()
        this._scenery=safeJsonParse(mText,this._scenery)
        this._streamKey=game._streamKey
        this.cellGeneration++
        accept()
        return false
      }
      const failed=reason=>{
        // Once native code accepts a replacement its outgoing leases can
        // already be retired. Never point a partially replayed painter at
        // either game. The worker reconnects with the last published scene.
        if (!installed || handle!==this._sessionHandle || driver!==this._driver) throw reason
        this._lastHeader=null
        this._uiPendingFrame=null
        const fault=new Error(reason?.message || String(reason),{cause:reason})
        fault.levelRendererRetired=true
        try { this.free() } catch (closeError) { fault.closeError=closeError }
        throw fault
      }
      if (opening) {
        const admit=async()=>{
          // Scratch compilation can throw or yield. Its frame must never
          // fall back to the driver's shared header from the last picture.
          const slot=allocBytes(e,HEADER_WORDS*4)
          this._admittingLevel=true
          try {
            if (!guardWasmCall(()=>install(handle,slot.ptr,HEADER_WORDS))) {
              throw new Error(readSessionError(e,'pe_gpu_last_error',handle,'commitLevel replace_scene failed'))
            }
            this._replaceSurfaceOwner()
            this._lastHeader=null
            await this._admitOpening(slot.ptr)
            return finish()
          } catch (error) { return failed(error) }
          finally {
            this._admittingLevel=false
            freeBytes(e,slot.ptr,slot.cap)
          }
        }
        return admit()
      }
      try {
        if (!driver.executeSessionFrame(handle,install)) {
          throw new Error(readSessionError(e,'pe_gpu_last_error',handle,'commitLevel replace_scene failed'))
        }
        this._replaceSurfaceOwner()
        this._lastHeader=null
        return finish()
      } catch (error) { return failed(error) }
    }
    accept()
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
  cellArchive() { return new StreamArchive() }
  cellReceive(archive,path,bytes) {
    const e = archive.e
    return withU8(e,path,(p,n)=>withU8(e,bytes,(k,m)=>
      !!guardWasmCall(()=>e.pe_gpu_cell_receive(this._handle,archive.handle,p,n,k,m))))
  }
  cellRestore(archive,page,key) {
    const e = archive.e
    return withU8(e,page,(p,n)=>withU8(e,key,(k,m)=>
      !!guardWasmCall(()=>e.pe_gpu_cell_restore(this._handle,archive.handle,p,n,k,m))))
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
  get usesSubmitThread() { return Boolean(this._driver?.isWorkerThread) }
  /** Have the next picture copied as it is drawn, for `copyPresentedBitmap`. Without, that copies what the canvas still shows. */
  armPresentedBitmap() { this._driver?.armPresentedBitmap?.() }
  copyPresentedBitmap() { return this._driver?.copyPresentedBitmap?.() ?? null }
  waitSubmitReady() { return this._driver?.waitSubmitReady?.() ?? null }
  flushSubmit() { return this._driver?.flushSubmit?.() ?? Promise.resolve() }
  submitPoolStats() { return this._driver?.poolStats?.() ?? null }
  presentVideoSurfaces(manager, _tick = 0) {
    const exec = this._driver?.executor ?? this._driver
    if (!exec || !manager || manager.size === 0) return 0
    let presented = 0
    for (const id of manager.ids()) {
      const st = manager.getStats(id)
      if (!st || st.skipped) continue
      if (st.targetTextureId) {
        if (exec.copyVideoToTextureId?.(manager, id, st.targetTextureId)) presented++
      } else if (st.targetMode === 'fullscreen') {
        if (exec.presentExternalVideo?.(manager, id, { clear: true })) presented++
      }
    }
    return presented
  }

  registerGpuVideo(trackId, width, height, targetOrOpts) {
    if (!this._sessionHandle) return 0
    const e = currentRenderer(this._exports)
    return callGpuVideoRegister(e, this, trackId, width, height, targetOrOpts)
  }

  unregisterGpuVideo(trackId) {
    if (!this._sessionHandle) return false
    const e = currentRenderer(this._exports)
    return callGpuVideoUnregister(e, this, trackId)
  }

  noteGpuVideoFrame(trackId, ptsNs) {
    if (!this._sessionHandle) return false
    const e = currentRenderer(this._exports)
    return callGpuVideoNoteFrame(e, this, trackId, ptsNs)
  }

  free() {
    const handle = this._sessionHandle
    if (!handle) return
    const e = this._exports
    const optsSlot = this._drawOptsSlot
    this._sessionHandle = 0n
    this._exports = null
    this._gameHandle = 0n
    this._drawOptsSlot = { ptr: 0, cap: 0 }
    this._presentedArmed = false
    if (this._presentedCopy?.buffer) {
      try { this._presentedCopy.buffer.destroy() } catch {}
      this._presentedCopy = null
    }
    this._warmJobs?.clear()
    this._stagedSurface = null
    try {
      this._driver.close()
    } finally {
      // A stale renderer still owns resources. Release them in its original
      // module without attributing traps to the newly active player.
      if (e !== activeWasm?.exports) {
        freeBytes(e, optsSlot.ptr, optsSlot.cap)
        e.pe_gpu_close(handle)
      } else if (!poisoned) {
        freeBytes(e, optsSlot.ptr, optsSlot.cap)
        guardWasmCall(() => e.pe_gpu_close(handle))
      }
    }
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

const GAME_META_FALLBACK = Symbol('game_meta_fallback')

function skipJsonWs(text, i, n) {
  while (i < n) {
    const c = text.charCodeAt(i)
    if (c === 32 || c === 9 || c === 10 || c === 13) i++
    else break
  }
  return i
}

function skipJsonString(text, i, n) {
  i++
  while (i < n) {
    const c = text.charCodeAt(i)
    if (c === 34) return i + 1
    if (c === 92) i += 2
    else i++
  }
  return -1
}

function skipJsonValue(text, i, n) {
  i = skipJsonWs(text, i, n)
  if (i >= n) return -1
  const c = text.charCodeAt(i)
  if (c === 34) return skipJsonString(text, i, n)
  if (c === 123 || c === 91) {
    let depth = 0
    while (i < n) {
      const ch = text.charCodeAt(i)
      if (ch === 34) {
        i = skipJsonString(text, i, n)
        if (i < 0) return -1
        continue
      }
      if (ch === 123 || ch === 91) depth++
      else if (ch === 125 || ch === 93) {
        depth--
        if (depth === 0) return i + 1
      }
      i++
    }
    return -1
  }
  while (i < n) {
    const ch = text.charCodeAt(i)
    if (ch === 44 || ch === 125 || ch === 93 || ch === 32 || ch === 9 || ch === 10 || ch === 13) return i
    i++
  }
  return n
}

// Extracts only the top-level `"game"` member from serialized project JSON
// without eagerly parsing multi-megabyte `"scene"` entity payloads.
function extractTopLevelGame(text) {
  if (typeof text !== 'string') return GAME_META_FALLBACK
  const n = text.length
  let i = skipJsonWs(text, 0, n)
  if (i >= n || text.charCodeAt(i) !== 123) return undefined
  i = skipJsonWs(text, i + 1, n)
  if (i < n && text.charCodeAt(i) === 125) return undefined
  while (i < n) {
    if (text.charCodeAt(i) !== 34) return GAME_META_FALLBACK
    const keyStart = i + 1
    const keyEnd = skipJsonString(text, i, n)
    if (keyEnd < 0) return GAME_META_FALLBACK
    const rawKeyLen = (keyEnd - 1) - keyStart
    let isGame = false
    if (rawKeyLen === 4 &&
        text.charCodeAt(keyStart) === 103 &&
        text.charCodeAt(keyStart + 1) === 97 &&
        text.charCodeAt(keyStart + 2) === 109 &&
        text.charCodeAt(keyStart + 3) === 101) {
      isGame = true
    } else if (rawKeyLen > 4) {
      const esc = text.indexOf('\\', keyStart)
      if (esc !== -1 && esc < keyEnd - 1) {
        try {
          isGame = JSON.parse(text.slice(i, keyEnd)) === 'game'
        } catch {
          return GAME_META_FALLBACK
        }
      }
    }
    i = skipJsonWs(text, keyEnd, n)
    if (i >= n || text.charCodeAt(i) !== 58) return GAME_META_FALLBACK
    const valStart = skipJsonWs(text, i + 1, n)
    const valEnd = skipJsonValue(text, valStart, n)
    if (valEnd < 0) return GAME_META_FALLBACK
    if (isGame) {
      try {
        return JSON.parse(text.slice(valStart, valEnd))
      } catch {
        return GAME_META_FALLBACK
      }
    }
    i = skipJsonWs(text, valEnd, n)
    if (i >= n) return GAME_META_FALLBACK
    const sep = text.charCodeAt(i)
    if (sep === 125) return undefined
    if (sep !== 44) return GAME_META_FALLBACK
    i = skipJsonWs(text, i + 1, n)
  }
  return GAME_META_FALLBACK
}

export class Game {
  constructor(worldJson = '{}', codeBytes = new Uint8Array(), navTiles = null, existingHandle = 0n) {
    this._worldText = typeof worldJson === 'string' ? worldJson : JSON.stringify(worldJson ?? {})
    this._worldCache = undefined
    this._gameMeta = undefined
    this._code = codeBytes instanceof Uint8Array ? codeBytes : new Uint8Array(codeBytes ?? 0)
    this._navTiles = navTiles instanceof Uint8Array ? navTiles : navTiles ? new Uint8Array(navTiles) : null
    const e = requireWasm().exports
    if (typeof e.pe_game_open !== 'function' || typeof e.pe_game_tick !== 'function') {
      throw new Error('This player does not include the game runtime')
    }
    this._exports = e
    this._handle = 0n
    this._saveSlot = { ptr: 0, cap: 0 }
    this._saveHint = 8192
    this._gameWasm = null
    this._gameWasmLive = 0n
    this._programs = []
    this._programIndex = 0

    if (existingHandle) {
      this._handle = existingHandle
    } else {
      this._handle = withU8(e, this._worldText, (wPtr, wLen) =>
        withU8(e, this._code, (cPtr, cLen) =>
          openProject(e, wPtr, wLen, cPtr, cLen)
        )
      )
      if (!this._handle) throw new Error('Failed to open PsychoEngine project in Venom Wasm')
    }

    this._installNavigation()

    this._edition = ''
    this._instrumented = false
    this._durations = []
    this._detailTicks = []
    this._guestSteps = []
    // Match Arc identity in the streamed catalog. A separately opened world
    // may use the same names and still refer to completely different bytes.
    this._streamKey = this._worldGame()?.play?.levels?.cells?.stream ? {} : null
  }

  get _world() {
    if (this._worldCache === undefined) {
      this._worldCache = safeJsonParse(this._worldText, { game: {}, scene: { entities: [] } }) || { game: {}, scene: { entities: [] } }
    }
    return this._worldCache
  }

  set _world(value) {
    this._worldCache = value
    this._gameMeta = value?.game ?? undefined
  }

  _worldGame() {
    if (this._worldCache !== undefined) return this._worldCache?.game
    if (this._gameMeta === undefined) {
      const extracted = extractTopLevelGame(this._worldText)
      this._gameMeta = extracted === GAME_META_FALLBACK ? (this._world?.game ?? null) : (extracted ?? null)
    }
    return this._gameMeta ?? undefined
  }

  _installNavigation() {
    const e = this._exports
    if (!this._handle || !this._navTiles?.byteLength || !e?.pe_game_install_navigation) return
    withU8(e, this._navTiles, (ptr, len) =>
      guardWasmCall(() => e.pe_game_install_navigation(this._handle, ptr, len)))
  }

  static with_navigation(worldJson, codeBytes, navTiles) {
    return new Game(worldJson, codeBytes, navTiles)
  }

  _wasm() {
    if (!this._handle) throw new Error('Game has been freed')
    if (this._exports !== requireWasm().exports) throw new Error('Game belongs to a previous Wasm instance')
    return this._exports
  }

  tick() {
    const e = this._wasm()
    return guardWasmCall(() => e.pe_game_tick(this._handle) >>> 0)
  }
  ended() {
    const e = this._wasm()
    return (guardWasmCall(() => e.pe_game_ended(this._handle) >>> 0)) !== 0
  }
  seat() {
    const e = this._wasm()
    return guardWasmCall(() => e.pe_game_seat(this._handle) >>> 0)
  }
  edition() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_edition', 'pe_game_edition', null, this._handle, [], 128, false)
  }
  horizon() {
    const e = this._wasm()
    return guardWasmCall(() => e.pe_game_horizon(this._handle) >>> 0)
  }
  nearest(tick) {
    const e = this._wasm()
    return guardWasmCall(() => e.pe_game_nearest(this._handle, Math.max(0, tick | 0) >>> 0) >>> 0)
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
      const sdk = this._worldGame()?.play?.sdk ?? {}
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
    return callOutString(e, 'pe_game_wasm_info', 'pe_game_read_out', null, this._handle, [], 4096, false)
  }

  advance(ticks = 1) {
    const n = Math.max(0, ticks | 0)
    const e = this._wasm()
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
    const ret = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_controls(this._handle, ptr, len))))
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'controls failed'))
    this._saveHint += str.length + 80
    this._dropAbandonedPrograms()
    return ret >>> 0
  }

  command(text) {
    const str = typeof text === 'string' ? text : JSON.stringify(text ?? {})
    const e = this._wasm()
    const ret = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_command(this._handle, ptr, len))))
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'command failed'))
    this._saveHint += str.length + 80
    this._dropAbandonedPrograms()
    return ret >>> 0
  }

  predictMove(requestJSON) {
    const e = this._wasm()
    if (!e) throw Error('predictMove requires an active world')
    return withU8(e, requestJSON, (ptr, len) => callOutString(
      e, 'pe_game_predict_move', 'pe_game_read_out', 'pe_game_last_error',
      this._handle, [ptr, len], 1024, true))
  }

  digest() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_digest', 'pe_game_read_out', null, this._handle, [], 128, false)
  }

  status() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_status', 'pe_game_read_out', null, this._handle, [], 1024, false)
  }

  _uiModel() {
    const e = this._wasm()
    if (typeof e?.pe_game_ui_model === 'function') {
      return callOutString(e, 'pe_game_ui_model', 'pe_game_read_out', null, this._handle, [], 2048, false)
    }
    return this.hud()
  }

  hud(includeDigest = true) {
    const e = this._wasm()
    const name = !includeDigest && e.pe_game_frame_hud ? 'pe_game_frame_hud' : 'pe_game_hud'
    return callOutString(e, name, 'pe_game_read_out', null, this._handle, [], 8192, false)
  }

  captureCaption(config) {
    const e=this._wasm()
    return withU8(e,config,(p,n)=>callOutString(e,'pe_game_capture_caption','pe_game_read_out','pe_game_last_error',this._handle,[p,n],256,true))
  }

  events(from = 0) {
    const idx = Math.max(0, from | 0)
    const e = this._wasm()
    return callOutString(e, 'pe_game_events', 'pe_game_read_out', null, this._handle, [idx >>> 0], 4096, false)
  }

  receipts() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_receipts', 'pe_game_read_out', null, this._handle, [], 2048, false)
  }
  ledger() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_ledger', 'pe_game_read_out', null, this._handle, [], 16384, false)
  }
  playState() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_play_state', 'pe_game_read_out', null, this._handle, [], 4096, false)
  }
  terrain() {
    const e = this._wasm()
    return callOutF32(e, 'pe_game_terrain', 'pe_game_terrain_read', this._handle, [], 66049)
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
    return callOutString(e, 'pe_game_budget_telemetry', 'pe_game_read_out', null, this._handle, [], 2048, false)
  }

  /** Renders `frames` of 48 kHz interleaved stereo Float32 PCM from the game's live `packages/sound` mixer. */
  renderAudio(frames = 800) {
    const n = Math.max(0, frames | 0)
    const e = this._wasm()
    return callOutF32(e, 'pe_game_audio_render', 'pe_game_audio_read', this._handle, [n >>> 0], Math.max(64, n * 2))
  }


  game_camera(alpha = 1) {
    const e = this._wasm()
    return callOutString(e, 'pe_game_camera', 'pe_game_read_out', null, this._handle, [Number(alpha) || 0], 1024, false)
  }
  game_views(alpha = 1, width = 320, height = 180) {
    const e = this._wasm()
    return callOutString(e, 'pe_game_views', 'pe_game_read_out', null, this._handle,
      [Number(alpha) || 0, width >>> 0, height >>> 0], 1024)
  }
  game_render_targets(alpha = 1) {
    const e = this._wasm()
    return callOutString(e, 'pe_game_render_targets', 'pe_game_read_out', null, this._handle, [Number(alpha) || 0])
  }
  missed_cuts(shownTick = -1) {
    const e = this._wasm()
    return callOutString(e, 'pe_game_missed_cuts', 'pe_game_read_out', null, this._handle, [Math.max(0, shownTick) >>> 0], 128)
  }
  motion_sample(ids = '[]', alpha = 1) {
    const text = typeof ids === 'string' ? ids : JSON.stringify(ids ?? [])
    const e = this._wasm()
    return withU8(e, text, (ptr, len) =>
      callOutString(e, 'pe_game_motion_sample', 'pe_game_read_out', 'pe_game_last_error', this._handle, [ptr, len, Number(alpha) || 0], 4096, true)
    )
  }

  bindings(layoutJson = '{}', overridesJson = '{}') {
    const e = this._wasm()
    return withU8(e, String(layoutJson ?? '{}'), (lPtr, lLen) =>
      withU8(e, String(overridesJson ?? '{}'), (rPtr, rLen) =>
        callOutString(e, 'pe_game_bindings', 'pe_game_read_out', 'pe_game_last_error', this._handle, [lPtr, lLen, rPtr, rLen], 4096, true)
      )
    )
  }

  acousticsSnapshot() {
    return callGameAcousticsSnapshotJson(this._wasm(), this._handle)
  }

  takeProgress() {
    const e = this._wasm()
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

  offerProgress(docJson) {
    const text = typeof docJson === 'string' ? docJson : JSON.stringify(docJson ?? null)
    const e = this._wasm()
    const ok = withU8(e, text, (ptr, len) => Number(guardWasmCall(() => e.pe_game_offer_progress(this._handle, ptr, len))))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid progress document'))
  }

  levelHeader() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_level_header', 'pe_game_read_out', null, this._handle, [], 2048, false)
  }

  levelStatus() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_level_status', 'pe_game_read_out', null, this._handle, [], 512, false)
  }

  levelFlags() {
    const e = this._wasm()
    return guardWasmCall(() => e.pe_game_level_flags(this._handle) >>> 0)
  }
  prepareLevel() {
    const e = this._wasm()
    guardWasmCall(() => e.pe_game_prepare_level(this._handle))
  }

  navigationCopy(opening = null) {
    const e = this._wasm()
    // Only explicit resets may substitute a new private run. The caller
    // still invokes reset to validate its seat and apply its requested seed.
    let cloned = 0n
    if (typeof opening === 'string' && opening && !this._streamKey &&
        !this._gameWasm && !this._navTiles?.byteLength && !this._programs.length &&
        !this._edition && !this._instrumented && typeof e.pe_game_opening_copy === 'function') {
      cloned = withU8(e, opening, (ptr, len) =>
        guardWasmCall(() => e.pe_game_opening_copy(this._handle, ptr, len)))
    }
    if (!cloned) cloned = guardWasmCall(() => e.pe_game_clone(this._handle))
    if (cloned) {
      const copy = new Game(this._worldText, this._code, this._navTiles, cloned)
      copy._worldCache = this._worldCache
      copy._gameMeta = this._gameMeta
      copy._streamKey = this._streamKey
      copy._saveHint = this._saveHint
      if (this._gameWasm && this._gameWasmLive) {
        const liveCopy = this._gameWasm.copy(this._gameWasmLive)
        if (!liveCopy) {
          copy.free()
          throw new Error('Compiled game copy failed')
        }
        copy._gameWasm = this._gameWasm
        copy._gameWasmLive = liveCopy
      }
      copy._programIndex = this._programIndex
      copy._edition = this._edition
      copy._programs = this._programs.map((p, index) => ({
        ...p, live: index === this._programIndex ? copy._gameWasmLive : p.guest ? p.guest.copy(p.live) : 0n,
      }))
      return copy
    }
    throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Game copy failed'))
  }

  // An explicit level reset builds a complete new run before replacing the
  // old one. A guest, navigation payload or edit can still fail after that
  // point, so those callers must retain their ordinary staged copies.
  resetResident(seed, seat, level) {
    if (typeof level !== 'string' || !level || this._gameWasm || this._navTiles?.byteLength ||
        this._programs.length || this._edition || this._instrumented) return false
    if (JSON.parse(this.levelStatus()).id !== level) return false
    this.reset(seed, seat, level)
    this._durations.length = 0
    this._detailTicks.length = 0
    this._lastTiming = null
    return true
  }

  reset(seed, seat, level) {
    const e = this._wasm()
    const hasSeed = Number.isInteger(seed) ? 1 : 0
    const hasSeat = Number.isInteger(seat) ? 1 : 0
    if (level !== undefined && (typeof level !== 'string' || !level)) throw new Error('Expected a level id')
    const ok = level === undefined
      ? Number(guardWasmCall(() => e.pe_game_reset(this._handle, hasSeed, hasSeed ? (seed >>> 0) : 0, hasSeat, hasSeat ? (seat >>> 0) : 0)))
      : withU8(e, level, (ptr, len) => Number(guardWasmCall(() => e.pe_game_reset_level(this._handle, hasSeed, hasSeed ? (seed >>> 0) : 0, hasSeat, hasSeat ? (seat >>> 0) : 0, ptr, len))))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'reset failed'))
    this._saveHint = 8192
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
  }

  seek(tick) {
    const t = Math.max(0, tick | 0)
    const e = this._wasm()
    const at = this._gameWasm?.abiVersion === 2 ? this.nearest(t) : t
    const ret = Number(guardWasmCall(() => e.pe_game_seek(this._handle, at >>> 0)))
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'seek failed'))
    this._setProgramAt(ret)
    if (this._gameWasm?.abiVersion === 2 && t > ret) return this.advance(t - ret)
    return ret >>> 0
  }

  save() {
    const e = this._wasm()
    const slot = this._saveSlot
    growScratch(e, slot, Math.max(8192, this._saveHint))
    const len = guardWasmCall(() => e.pe_game_save(this._handle, slot.ptr, slot.cap)) >>> 0
    if (len === 0) return ''
    if (len > slot.cap) {
      this._saveHint = len + 1024
      growScratch(e, slot, len)
      const got = guardWasmCall(() => e.pe_game_read_out(this._handle, slot.ptr, len)) >>> 0
      return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, Math.min(got, len)))
    }
    this._saveHint = Math.max(8192, len + 1024)
    return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, len))
  }

  restore(text) {
    const str = typeof text === 'string' ? text : JSON.stringify(text ?? null)
    const e = this._wasm()
    if (this._gameWasm?.abiVersion === 2) return this._restoreTyped(str, false)
    const ok = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_restore(this._handle, ptr, len))))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid save record'))
    this._saveHint = Math.max(8192, str.length + 1024)
    if (this._programs.length) this._restoredProgram(this._epochCount(str))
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
    if (this._gameWasm?.abiVersion === 2) return this._restoreTyped(str, true)
    const ok = withU8(e, str, (ptr, len) => Number(guardWasmCall(() => e.pe_game_restore_parts(this._handle, ptr, len))))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid recording parts'))
    if (this._programs.length) this._restoredProgram(this._epochCount(str))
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
    const openReplay = parts ? e.pe_game_replay_open_parts : e.pe_game_replay_open
    const rHandle = withU8(e, str, (ptr, len) => guardWasmCall(() => openReplay(this._handle, ptr, len)))
    const game = this
    if (!rHandle) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Invalid save record'))
    let open = true
    const readProgress = () => {
      if (!open) return [0, 0]
      if (e !== requireWasm().exports) throw new Error('Replay belongs to a previous Wasm instance')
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
      _exports: e,
      _consumed: false,
      advance(maxTicksOrMs = 120) {
        if (!open || this._consumed) throw new Error('Replay is closed')
        if (this._exports !== requireWasm().exports) throw new Error('Replay belongs to a previous Wasm instance')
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
        const consumed = this._consumed
        this._replayHandle = 0n
        this._exports = null
        if (consumed || !e) return
        if (e !== activeWasm?.exports) e.pe_game_replay_close(rHandle)
        else if (!poisoned) guardWasmCall(() => e.pe_game_replay_close(rHandle))
      },
    }
  }

  finishSave(replay) {
    const e = this._wasm()
    if (!replay?._replayHandle || replay._consumed) throw new Error('Replay is closed')
    if (replay._exports !== e) throw new Error('Replay belongs to a previous Wasm instance')
    replay._consumed = true
    const ok = Number(guardWasmCall(() => e.pe_game_replay_finish(this._handle, replay._replayHandle)))
    if (ok < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'Replay verification failed'))
    this._restoredProgram(replay._epochCount)
  }

  params() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_params', 'pe_game_read_out', null, this._handle, [], 1024, false)
  }

  describe_params() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_describe_params', 'pe_game_read_out', null, this._handle, [], 2048, false)
  }

  set_param(name, valueJson) {
    const e = this._wasm()
    const ret = withU8(e, String(name), (nPtr, nLen) =>
      withU8(e, String(valueJson), (vPtr, vLen) =>
        Number(guardWasmCall(() => e.pe_game_set_param(this._handle, nPtr, nLen, vPtr, vLen)))
      )
    )
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'set_param failed'))
    return ret >>> 0
  }

  set_param_preview(name, valueJson) {
    const e = this._wasm()
    const ret = withU8(e, String(name), (nPtr, nLen) =>
      withU8(e, String(valueJson), (vPtr, vLen) =>
        Number(guardWasmCall(() => e.pe_game_set_param_preview(this._handle, nPtr, nLen, vPtr, vLen)))
      )
    )
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'set_param_preview failed'))
  }

  clear_param_preview(name = '') {
    const e = this._wasm()
    withU8(e, String(name ?? ''), (ptr, len) => guardWasmCall(() => e.pe_game_clear_param_preview(this._handle, ptr, len)))
  }

  trigger(name, detailJson = 'null') {
    const e = this._wasm()
    const ret = withU8(e, String(name), (nPtr, nLen) =>
      withU8(e, String(detailJson ?? 'null'), (dPtr, dLen) =>
        Number(guardWasmCall(() => e.pe_game_trigger(this._handle, nPtr, nLen, dPtr, dLen)))
      )
    )
    if (ret < 0) throw new Error(readSessionError(e, 'pe_game_last_error', this._handle, 'trigger failed'))
    return ret >>> 0
  }

  _sequenceCall(op, value = 0, text = '') {
    const e = this._wasm()
    if (!e.pe_game_sequence) throw new Error('This player was built without sequence playback')
    return withU8(e, text, (ptr, len) =>
      callOutString(e, 'pe_game_sequence', 'pe_game_read_out', 'pe_game_last_error',
        this._handle, [op, value, ptr, len], 4096, true))
  }

  load_sequence(text) { return this._sequenceCall(1, 0, text) }
  sequence_play() { return this._sequenceCall(2) }
  sequence_pause() { return this._sequenceCall(3) }
  sequence_clear() { this._sequenceCall(4) }
  sequence_seek(seconds) { return this._sequenceCall(5, seconds) }
  sequence_seek_frame(frame) { return this._sequenceCall(6, frame) }
  sequence_set_speed(rate) { return this._sequenceCall(7, rate) }
  sequence_set_looping(looping) { return this._sequenceCall(8, looping ? 1 : 0) }
  sequence_step(dtSeconds) { return this._sequenceCall(9, dtSeconds) }
  sequence_status() { return this._sequenceCall(0) }

  // An edition is immutable once installed. Keep the previous guest alive for
  // rewind and replay, and release abandoned branches when replacing at an
  // earlier tick. Guest handles cannot be shared by navigation copies.
  _program() {
    return {
      world: this._worldCache, gameMeta: this._gameMeta, text: this._worldText, code: this._code, revision: this._edition,
      guest: this._gameWasm, live: this._gameWasmLive,
    }
  }

  _useProgram(p) {
    this._worldCache = p.world
    this._gameMeta = p.gameMeta !== undefined ? p.gameMeta : p.world?.game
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
    if (!e.pe_game_reload_program) throw new Error('This player cannot reload game scripts')
    const out = withU8(e, text, (wp, wl) =>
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
    )
    this._rememberProgram(next, this.tick())
    return out
  }


  swapScene(projectJson, _fromRev, toRev = '', poseMode = 'preserve') {
    const nextText = String(projectJson ?? this._worldText)
    const e = this._wasm()
    const out = withU8(e, nextText, (pPtr, pLen) =>
      withU8(e, String(toRev ?? ''), (rPtr, rLen) =>
        withU8(e, String(poseMode ?? 'preserve'), (mPtr, mLen) =>
          callOutString(e, 'pe_game_swap_scene', 'pe_game_read_out', 'pe_game_last_error', this._handle, [pPtr, pLen, rPtr, rLen, mPtr, mLen], 4096, true)
        )
      )
    )
    this._worldText = nextText
    this._worldCache = undefined
    this._gameMeta = undefined
    if (toRev !== undefined) this._edition = String(toRev)
    return out
  }

  settledPoseOps() {
    const e = this._wasm()
    return callOutString(e, 'pe_game_settled_pose_ops', 'pe_game_read_out', null, this._handle, [], 4096, false)
  }

  free() {
    this._forgetPrograms()
    if (this._gameWasm && this._gameWasmLive) {
      this._gameWasm.drop(this._gameWasmLive)
      this._gameWasmLive = 0n
    }
    this._gameWasm = null
    const handle = this._handle
    if (!handle) return
    const e = this._exports
    const slot = this._saveSlot
    this._handle = 0n
    this._exports = null
    this._saveSlot = { ptr: 0, cap: 0 }
    if (!e) return
    if (e !== activeWasm?.exports) {
      e.pe_game_close(handle)
      freeBytes(e, slot.ptr, slot.cap)
    } else if (!poisoned) {
      guardWasmCall(() => e.pe_game_close(handle))
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
}

// Numeric ABI for the worker's Venom clock. One buffer is reused across
// phases. Re-read the backing buffer after each call in case memory grew.
export class FrameClock {
  constructor() {
    const { exports: e } = requireWasm()
    this._exports = e
    this._handle = guardWasmCall(() => e.pe_frame_open())
    if (!this._handle) throw Error('Could not allocate the player clock')
    this._slot = { ptr: 0, cap: 0 }
  }
  _read(name, ...args) {
    const e = this._exports, slot = this._slot
    growScratch(e, slot, 10 * 8)
    if (!guardWasmCall(() => e[name](this._handle, ...args, slot.ptr, 10))) throw Error(name + ' failed')
    return new Float64Array(e.memory.buffer, slot.ptr, 10)
  }
  feedback(game, refresh, all) {
    const e = this._exports, slot = this._slot
    growScratch(e, slot, 16384)
    const len = Number(guardWasmCall(() => e.pe_frame_feedback(this._handle, game._handle, refresh, all, slot.ptr, slot.cap)))
    if (len < 0) throw Error('Could not read feedback from the player clock')
    if (!len) return
    const raw = len > slot.cap ? readCachedString(e, 'pe_game_read_out', game._handle, len)
      : decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, len))
    return JSON.parse(raw)
  }
  overlap(game, held) {
    if (held !== undefined && typeof this._exports.pe_frame_level_edge === 'function') {
      const e = this._exports
      return withU8(e, held, (p, n) => e.pe_frame_level_edge(this._handle, game._handle, p, n))
    }
    return this._exports.pe_frame_overlap(this._handle, game._handle)
  }
  displayInterval(game, data) {
    if (game?._handle && data.liveIntervalMs > 0 && data.sequence) {
      this._exports.pe_frame_display_interval?.(this._handle, game._handle, data.sequence, data.liveIntervalMs)
    }
  }
  begin(data, tick, ended, hold, levels, timeline, play, workers, asynchronous) {
    const [rate, steps, seconds, predict, pipeline, deferred, controls, pulse, cancelHold, prepare] =
      this._read('pe_frame_begin', tick, Number(data.elapsed) || 0, Number(data.speed) || 0,
        data.stopAtTick !== undefined, data.stopAtTick, !!hold, !!levels, !!timeline,
        !!data.menu, !!data.stereo, !!ended, !!workers, !!workers?.publish_live, !!asynchronous,
        !!play, data.input !== undefined, !!data.pulse, !!workers?.advance_live)
    return {rate, steps, seconds, predict, pipeline, deferred, controls, pulse, cancelHold, prepare}
  }
  commit(tick, ended, level, spare = 0) {
    return this._read('pe_frame_commit', tick, !!ended, level?.advanced, !!level?.resetCarry, spare)[0]
  }
  inputTick(accepted, recorded) {
    return this._exports.pe_frame_input_tick(this._handle, accepted, recorded) >>> 0
  }
  unpublished(accepted, cold) {
    return this._exports.pe_frame_unpublished?.(this._handle, accepted, cold) ?? 0
  }
  release(first) {
    const [release, count] = this._read('pe_frame_release', first)
    return {release, count}
  }
  present(data, inputTick, held, sample) {
    const [alpha, seconds] = this._read('pe_frame_present', inputTick,
      Number(data.pulse?.lookDX) || 0, Number(data.pulse?.lookDY) || 0, !!held, data.time,
      sample?.alpha ?? NaN, sample?.seconds ?? NaN, Number(data.fovScale ?? 1) || 0, !!data.reducedMotion)
    return {alpha, seconds}
  }
  camera(data, lens, missed, refresh, sample, stereo, views) {
    const lp = data.lookPreview
    const [cut, fov, resetRoll, preview, yaw, pitch, maxPitchDeg, viewmodel] =
      this._read('pe_frame_camera', !!lens?.cut, !!missed?.camera, !!(data.cut || refresh),
        !!sample, !!data.camera, !!stereo, !!views.length, lens?.fov, !!lp,
        lp?.yawRad ?? NaN, lp?.pitchRad ?? NaN, lp?.maxPitchDeg ?? NaN, lp?.viewmodel !== false)
    if (lens && Number.isFinite(fov)) lens.fov = fov
    if (lens && resetRoll) lens.roll = 0
    return {cut: !!cut, ...(preview && {lookPreview: {yaw, pitch, maxPitchDeg, viewmodel: !!viewmodel}})}
  }
  views(group, missed, keys) {
    const e = this._exports, slot = this._slot
    const n = keys ? keys.length : group.length
    if (!n) return group
    growScratch(e, slot, n * 4 * 8)
    const input = new Float64Array(e.memory.buffer, slot.ptr, n * 4)
    for (let i = 0; i < n; i++) {
      const id = keys ? keys[i] : i, camera = group[id]
      input[i * 4] = +!!camera.cut
      input[i * 4 + 1] = +!!missed?.includes(id)
      input[i * 4 + 2] = Number(camera.fov) || 0
    }
    if (!guardWasmCall(() => e.pe_frame_views(this._handle, !!keys, slot.ptr, n * 4))) {
      throw Error('Could not read view histories')
    }
    const output = new Float64Array(e.memory.buffer, slot.ptr, n * 4)
    for (let i = 0; i < n; i++) {
      const camera = group[keys ? keys[i] : i]
      camera.cut = !!output[i * 4]
      if (!keys) {
        camera.fov = output[i * 4 + 2]
        if (output[i * 4 + 3]) camera.roll = 0
      }
    }
    return group
  }
  reset(cutsOnly = false) {
    if (!guardWasmCall(() => this._exports.pe_frame_reset(this._handle, cutsOnly))) {
      throw Error('Could not reset the player clock')
    }
  }
  free() {
    const handle = this._handle
    if (!handle) return
    const e = this._exports
    const slot = this._slot
    this._handle = 0n
    this._exports = null
    this._slot = { ptr: 0, cap: 0 }
    if (!e) return
    if (e !== activeWasm?.exports) {
      e.pe_frame_close(handle)
      freeBytes(e, slot.ptr, slot.cap)
    } else if (!poisoned) {
      guardWasmCall(() => e.pe_frame_close(handle))
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
}

export class CameraController {
  // Verified ART1 geometry is limited by the address space of the guest.
  static foundationLimit() { return 0xffff_ffff }
  constructor(game, renderer, foundationBytes = new Uint8Array()) {
    const e = activeWasm?.exports
    if (!e?.pe_arm_open || !e.pe_arm_solve) throw new Error('CameraController requires the player Wasm module')
    this._exports = e
    this._handle = guardWasmCall(() => e.pe_arm_open())
    if (!this._handle) {
      this._exports = null
      throw new Error('Could not allocate a camera controller')
    }
    try {
      if (game && game._exports && game._exports !== e) {
        throw new Error('Game belongs to a previous Wasm instance')
      }
      this._renderer = renderer?._handle ?? 0n
      if (this._renderer && game?._handle && e.pe_arm_bind) {
        const bound = withU8(e, foundationBytes, (ptr, len) =>
          guardWasmCall(() => e.pe_arm_bind(this._handle, game._handle, this._renderer, ptr, len)))
        if (!bound) throw new Error('Camera controller requires a spatial scene')
      }
    } catch (error) {
      this.free()
      throw error
    }
  }
  _wasm() {
    if (!this._handle) throw new Error('Camera controller was closed')
    if (this._exports !== requireWasm().exports) throw new Error('CameraController belongs to a previous Wasm instance')
    return this._exports
  }
  solve(game, renderer, requestJson, seconds = 0, cut = false) {
    const e = this._wasm()
    if (game && game._exports && game._exports !== e) throw new Error('Game belongs to a previous Wasm instance')
    if ((renderer?._handle ?? 0n) !== this._renderer) throw new Error('camera scenery changed, rebuild the camera controller')
    const text = typeof requestJson === 'string' ? requestJson : JSON.stringify(requestJson ?? {})
    return withU8(e, text, (ptr, len) =>
      callOutString(e, 'pe_arm_solve', 'pe_arm_read_out', 'pe_arm_last_error', this._handle,
        [game?._handle ?? 0n, ptr, len, Number(seconds), cut ? 1 : 0], 1024, true)
    )
  }
  free() {
    const handle = this._handle
    if (!handle) return
    const e = this._exports
    this._handle = 0n
    this._exports = null
    if (!e?.pe_arm_close) return
    if (e !== activeWasm?.exports) e.pe_arm_close(handle)
    else if (!poisoned) guardWasmCall(() => e.pe_arm_close(handle))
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
  const e = requireWasm().exports
  const slot = allocBytes(e, 24, 16)
  try {
    guardWasmCall(() => e.pe_rumble_effect(Number(strong), Number(weak), Number(ticks), slot.ptr, 3))
    return new Float64Array(e.memory.buffer, slot.ptr, 3).slice()
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

// The browser batches a poll of Gamepad objects and marshals device events.
// Queue, seat, look and haptic state all live in the same player as the keyboard.
// The page already has an instance of the worker's player for input. Display
// measurements use that instance and a reusable numeric transfer buffer.
export class DisplayPolicy {
  static grid(...args) {
    const e = requireWasm().exports
    const slot = allocBytes(e, 64, 16)
    try {
      guardWasmCall(() => e.pe_display_grid(...args, slot.ptr, 8))
      return new Float64Array(e.memory.buffer, slot.ptr, 8).slice()
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
  static catalog() {
    return JSON.parse(readStringExport('pe_display_catalog'))
  }
  static settings(request) {
    return JSON.parse(decodePlayerText(runTwoPhase('pe_display_settings', toU8(request), [])))
  }
  static quantize(value, width, height, floor, ceiling) {
    const { exports: e } = requireWasm()
    return guardWasmCall(() => e.pe_quantize_scale(value, width, height, floor, ceiling))
  }
  constructor(kind) {
    const { exports: e } = requireWasm()
    this._e = e
    this._kind = kind
    this._slot = { ptr: 0, cap: 0 }
    this._handle = guardWasmCall(() => e['pe_' + kind + '_open']())
    if (!this._handle) throw Error('Could not allocate the display policy')
  }
  call(name, ...args) {
    const fn = this._e['pe_' + this._kind + '_' + name]
    return guardWasmCall(() => fn(this._handle, ...args))
  }
  read(name, gpu, ...args) {
    const e = this._e, slot = this._slot
    const n = gpu?.length || 0
    const count = 32
    growScratch(e, slot, (n + count) * 8)
    if (n) new Float64Array(e.memory.buffer, slot.ptr, n).set(gpu)
    const result = slot.ptr + n * 8
    // The ABI depends on the export, even when the device reports no samples.
    const input = name === 'update' || name === 'feedback' ? [slot.ptr, n] : []
    if (!this.call(name, ...args, ...input, result, count)) throw Error('Display policy failed: ' + name)
    return new Float64Array(e.memory.buffer, result, count)
  }
  free() {
    if (!this._handle) return
    this.call('close')
    freeBytes(this._e, this._slot.ptr, this._slot.cap)
    this._handle = 0n
    this._slot = { ptr: 0, cap: 0 }
  }
}

// Browser assets stay transferable. Only scheduling metadata crosses the
// boundary, through a reusable buffer owned by this worker.
export class StreamPolicy {
  constructor() {
    this.e = requireWasm().exports
    this.slot = { ptr: 0, cap: 0 }
    this.display = DisplayPolicy.catalog()
  }
  free() {
    freeBytes(this.e, this.slot.ptr, this.slot.cap)
    this.slot = { ptr: 0, cap: 0 }
  }
  streamBook(limit) { return new StreamBook(BigInt(limit)) }
  rows(n, Type = Float64Array) {
    growScratch(this.e, this.slot, n * Type.BYTES_PER_ELEMENT)
    return new Type(this.e.memory.buffer, this.slot.ptr, n)
  }
  catalogue(layers, resident, low) {
    const n = layers.length
    if (!n) return []
    const input = this.rows(n * 10)
    for (let i = 0; i < n; i++) {
      const l = layers[i], at = i * 4
      input[at] = l.slot
      input[at + 1] = l.reliefMap ?? -1
      input[at + 2] = l.detailEdge || 0
      input[at + 3] = resident?.[l.slot] || 0
    }
    const count = guardWasmCall(() => this.e.pe_stream_catalogue(low, this.slot.ptr, n * 10))
    if (count < 0) throw Error('Invalid stream catalogue')
    const out = this.rows(n * 10), queue = []
    for (let i = 0; i < count; i++) {
      const at = n * 4 + i * 3, l = layers[out[at]]
      queue.push({slot:l.slot, edge:out[at+1], extra:!!out[at+2], flags:l.flags, early:l.loadEarly})
    }
    return queue
  }
  material(queue, demand, allow, reading, bases, visibleOnly) {
    if (!queue.length) return -1
    const rows = this.rows(queue.length * 6)
    for (let i = 0; i < queue.length; i++) {
      const l = queue[i], at = i * 6
      rows[at] = l.slot
      rows[at+1] = l.flags || 0
      rows[at+2] = +!!l.early
      rows[at+3] = +!!l.extra
      rows[at+4] = demand?.[l.slot] || 0
      rows[at+5] = +!!bases?.includes(l.slot)
    }
    return guardWasmCall(() => this.e.pe_stream_material(allow, reading, visibleOnly, this.slot.ptr, rows.length))
  }
  goals(queue, layers, goals, jobs, failed) {
    const n = queue.length, total = n + layers.length
    if (!total) return queue
    const input = this.rows(total * 5)
    for (let i = 0; i < total; i++) {
      const l = i < n ? queue[i] : layers[i-n], at = i * 5
      input[at] = l.slot
      input[at+1] = +!!l.extra
      input[at+2] = goals[l.slot] || 0
      input[at+3] = l.detailEdge || 0
      input[at+4] = +(jobs.has(l.slot) || failed.has('mat:'+l.slot+'-'+l.detailEdge))
    }
    const ok = guardWasmCall(() => this.e.pe_stream_goals(n, this.slot.ptr, total * 5))
    if (!ok) throw Error('Invalid material goals')
    const out = this.rows(total * 5), next = []
    for (let i = 0; i < total; i++) {
      if (!out[i*5+4]) continue
      const edge = out[i*5+2]
      if (i < n) {
        const l = queue[i]
        if (l.extra) { l.file ??= l.edge; l.edge = edge }
        next.push(l)
      } else {
        const l = layers[i-n]
        next.push({slot:l.slot,edge,file:l.detailEdge,extra:true,flags:l.flags,early:l.loadEarly})
      }
    }
    return next
  }
  readiness(low, layers, resident, goals, failed) {
    if (!layers.length) return {ready:0,total:0}
    const input = this.rows(layers.length * 6)
    for (let i = 0; i < layers.length; i++) {
      const l = layers[i], at = i * 6
      input[at] = +!!l.loadEarly
      input[at+1] = l.detailEdge || 0
      input[at+2] = resident?.[l.slot] || 0
      input[at+3] = goals?.[l.slot] || 0
      input[at+4] = +failed.has('mat:'+l.slot+'-256')
      input[at+5] = +failed.has('mat:'+l.slot+'-'+(l.detailEdge || 512))
    }
    const ok = guardWasmCall(() => this.e.pe_stream_ready(low, !!goals?.length, this.slot.ptr, input.length))
    if (!ok) throw Error('Invalid opening material state')
    const [ready,total,count] = this.rows(3)
    return {ready,total,...(count && {failed:count})}
  }
  opening(active, queue, reading, complete) {
    const n = reading.length + complete.length
    const input = this.rows(n + queue.length * 3)
    let i = 0
    for (const l of reading) input[i++] = l.edge
    for (const l of complete) input[i++] = l.edge || 0
    for (const l of queue) {
      input[i++] = +!!l.early
      input[i++] = +!!l.extra
      input[i++] = l.edge
    }
    return guardWasmCall(() => this.e.pe_stream_opening(active, n, this.slot.ptr, i))
  }
  pages(requests, capacity, held, failed, file) {
    const n = requests.length
    if (!n) return []
    const input = this.rows(n * 4, Uint32Array)
    for (let i = 0; i < n; i++) {
      const id = requests[i], at = i * 4
      input[at] = id
      input[at+1] = +held.has(id)
      input[at+2] = +failed.has(id)
      input[at+3] = +!!file(id)
    }
    const ok = guardWasmCall(() => this.e.pe_stream_pages(capacity, this.slot.ptr, n * 4))
    if (!ok) throw Error('Invalid page requests')
    const out = this.rows(n * 4, Uint32Array), ids = []
    for (let i = 0; i < n; i++) if (out[i*4+3]) ids.push(out[i*4])
    return ids
  }
  evict(cache, cached, limit) {
    const sizes = this.rows(cache.size)
    let n = 0
    for (const bytes of cache.values()) sizes[n++] = bytes.byteLength
    return guardWasmCall(() => this.e.pe_stream_evict(cached, limit, this.slot.ptr, n))
  }
}

// IO bridge for the compiled storage journals. Every read, write and scan
// originates in the player. The browser returns the value or a platform error.
const pageBooks = typeof FinalizationRegistry === 'function'
  ? new FinalizationRegistry(({ release, handle }) => release(handle))
  : null

class BookHandle {
  constructor(e, handle, release) {
    if (!handle) throw new Error('Cannot allocate player journal')
    this.e = e
    this.handle = handle
    this.release = release
    pageBooks?.register(this, { release, handle }, this)
  }
  free() {
    if (!this.handle) return
    pageBooks?.unregister(this)
    this.release(this.handle)
    this.handle = 0n
  }
}

// Tickets are local to one stream generation. Never transfer the payload to
// WebAssembly just to consult a scheduling decision.
export class StreamBook extends BookHandle {
  constructor(limit) {
    const e = requireWasm().exports
    super(e, guardWasmCall(() => e.pe_stream_book_new(limit)), e.pe_stream_book_free)
  }
  register() { return guardWasmCall(() => this.e.pe_stream_book_register(this.handle)) }
  store(id, cost) { return !!guardWasmCall(() => this.e.pe_stream_book_store(this.handle, id, cost)) }
  reclaim(id, cost) { return !!guardWasmCall(() => this.e.pe_stream_book_reclaim(this.handle, id, cost)) }
  evicted() { return guardWasmCall(() => this.e.pe_stream_book_evicted(this.handle)) }
  cached() { return guardWasmCall(() => this.e.pe_stream_book_cached(this.handle)) }
  loading() { return guardWasmCall(() => this.e.pe_stream_book_loading(this.handle)) }
  decoding() { return guardWasmCall(() => this.e.pe_stream_book_decoding(this.handle)) }
  failed() { return guardWasmCall(() => this.e.pe_stream_book_failed(this.handle)) }
  attempts(id) { return guardWasmCall(() => this.e.pe_stream_book_attempts(this.handle, id)) }
  retry() { return guardWasmCall(() => this.e.pe_stream_book_retry(this.handle)) }
  reject(id) { guardWasmCall(() => this.e.pe_stream_book_reject(this.handle, id)) }
  queue(id) { return !!guardWasmCall(() => this.e.pe_stream_book_queue(this.handle, id)) }
  finish(id) { guardWasmCall(() => this.e.pe_stream_book_finish(this.handle, id)) }
  publish(id) { guardWasmCall(() => this.e.pe_stream_book_publish(this.handle, id)) }
  frame(wanted) { guardWasmCall(() => this.e.pe_stream_book_frame(this.handle, wanted)) }
  busy(idle) { return !!guardWasmCall(() => this.e.pe_stream_book_busy(this.handle, idle)) }
  tile(id, reads, decoders) { return guardWasmCall(() => this.e.pe_stream_book_tile(this.handle, id, reads, decoders)) }
  fetched(id, bytes) { return guardWasmCall(() => this.e.pe_stream_book_fetched(this.handle, id, bytes)) }
  withdraw() { return guardWasmCall(() => this.e.pe_stream_book_withdraw(this.handle)) }
  once(decoders) { return guardWasmCall(() => this.e.pe_stream_book_once(this.handle, decoders)) }
  page(id, limit, present) { return guardWasmCall(() => this.e.pe_stream_book_page(this.handle, id, limit, present)) }
  cell(id, limit, direct, page, paged, manifest, bundle) { return guardWasmCall(() => this.e.pe_stream_book_cell(this.handle, id, limit, direct, page, paged, manifest, bundle)) }
}

export class StreamArchive extends BookHandle {
  constructor() {
    const e = requireWasm().exports
    super(e, guardWasmCall(() => e.pe_stream_archive_new()), e.pe_stream_archive_free)
  }
  region(path) {
    return withU8(this.e, path, (p,n) => readStringExport('pe_stream_archive_region', [p,n]))
  }
  _read(fn,name,data) {
    return withU8(this.e,name,(p,n)=>withU8(this.e,data,(k,m)=>
      !!guardWasmCall(()=>fn(this.handle,p,n,k,m))))
  }
  accept(path,bytes) { return this._read(this.e.pe_stream_archive_accept,path,bytes) }
  bundle(name,bytes) { return this._read(this.e.pe_stream_archive_bundle,name,bytes) }
  valid(name,key) { return this._read(this.e.pe_stream_archive_valid,name,key) }
  discard(name) {
    withU8(this.e,name,(p,n)=>guardWasmCall(()=>this.e.pe_stream_archive_discard(this.handle,p,n)))
  }
}

class JournalBridge extends BookHandle {
  constructor(game, build, simulation, disk) {
    const e = requireWasm().exports
    const handle = withU8(e, game, (g, n) => withU8(e, build, (b, m) =>
      withU8(e, simulation, (s, l) => guardWasmCall(() => e.pe_book_new(g, n, b, m, s, l)))))
    super(e, handle, e.pe_book_free)
    this.disk = disk
  }
  text(field) { return readStringExport('pe_book_text', [this.handle, field]) }
  call(op, slot = '', value = '') {
    const { e, handle, disk } = this
    let action = withU8(e, op, (a, b) => withU8(e, slot, (c, d) =>
      withU8(e, value, (f, g) => guardWasmCall(() => e.pe_book_call(handle, a, b, c, d, f, g)))))
    while (action > 1) {
      const key = this.text(1)
      let response = '', ok = true
      switch (action) {
        case 2: response = disk.list(key); break
        case 3: ok = disk.write(key, this.text(2)); break
        case 4: response = disk.read(key); ok = response !== undefined; break
        default: throw new Error('Unknown journal IO request')
      }
      action = withU8(e, response ?? '', (p, n) =>
        guardWasmCall(() => e.pe_book_reply(handle, ok, p, n)))
    }
    const answer = this.text(0)
    if (action) throw new Error(answer)
    return answer
  }
}

export class SaveBook extends JournalBridge {
  prefix() { return this.call('prefix') }
  open(slot) { return this.call('open', slot) }
  openable(slot) { return this.call('openable', slot) }
  commit(slot, data) { return this.call('commit', slot, data) }
  refuse(slot, item) { this.call('refuse', slot, item) }
  others() { return this.call('others') }
  recording(slot) { return this.call('recording', slot) }
  import_recording(text) { return this.call('import', '', text) }
  state_key(slot, index, other) { return this.call('state', slot, other ? '' : String(index)) || undefined }
  keep_state(bytes) { return !!this.e.pe_book_state(bytes) }
  timeout_ms() { return this.e.pe_book_timeout_ms() }
}

export class ProgressBook extends JournalBridge {
  constructor(game, build, disk) { super(game, build, '', disk) }
  offer(resumed) { return this.call('offer', '', String(resumed)) }
  begin() { return this.call('begin') }
  store(write) { return this.call('store', '', write) }
  status() { return this.call('status') }
  presentation() { return this.call('presentation') }
  offered() { return Number(this.call('offered')) }
}

export function pe_save_status(before, slot, latest) {
  const e = requireWasm().exports
  return withU8(e, before, (a, b) => withU8(e, slot, (c, d) =>
    withU8(e, latest, (f, g) => readStringExport('pe_save_status', [a, b, c, d, f, g]))))
}

export class WriteSchedule extends BookHandle {
  constructor(every) {
    const e = requireWasm().exports
    super(e, e.pe_book_schedule_new(every), e.pe_book_schedule_free)
  }
  start(foreign) { return !!this.e.pe_book_schedule(this.handle, 0, +!!foreign) }
  begun() { return !!this.e.pe_book_schedule(this.handle, 1, 0) }
  failed() { this.e.pe_book_schedule(this.handle, 2, 0) }
  wait(now) { return this.e.pe_book_schedule(this.handle, 3, now) }
  flushed(now) { this.e.pe_book_schedule(this.handle, 4, now) }
}

export class OpeningBook extends BookHandle {
  constructor() {
    const e = requireWasm().exports
    super(e, e.pe_book_opening_new(), e.pe_book_opening_free)
  }
  begin(mode, slot, external) {
    const { e, handle } = this
    return withU8(e, mode, (a, b) => withU8(e, slot, (c, d) =>
      guardWasmCall(() => e.pe_book_opening_begin(handle, a, b, c, d, external) >>> 0)))
  }
  told(request, tick, ticks) { return !!this.e.pe_book_opening_told(this.handle, request, tick, ticks) }
  end(request) { return !!this.e.pe_book_opening_end(this.handle, request) }
  model() { return readStringExport('pe_book_opening_model', [this.handle]) }
}

// Native network handles bridge only byte slices, UTF-8 and the lifetime
// of the Wasm object. No browser codec, physics or guest evaluator.
const networkHandles = typeof FinalizationRegistry === 'function'
  ? new FinalizationRegistry(({ release, handle }) => release(handle))
  : null

class NetworkHandle {
  constructor(e, handle, release) {
    if (!handle) throw new Error('Cannot initialize network state')
    this.e = e
    this.handle = handle
    this.release = release
    networkHandles?.register(this, { release, handle }, this)
  }
  free() {
    if (!this.handle) return
    networkHandles?.unregister(this)
    this.release(this.handle)
    this.handle = 0n
  }
}
class NetworkClient extends NetworkHandle {
  constructor(kind, first, second) {
    const e = requireWasm().exports
    const h = withU8(e, first, (a, b) => withU8(e, second, (c, d) =>
      guardWasmCall(() => e.pe_net_new(kind, a, b, c, d))))
    super(e, h, e.pe_net_free)
  }
  command(op, data) {
    const { e, handle } = this
    return withU8(e, op, (a, b) => withU8(e, data, (c, d) =>
      callOutString(e, 'pe_net_command', 'pe_net_text', 'pe_net_text', handle, [a, b, c, d], 4096, true)))
  }
}
export class NetEvents extends NetworkHandle {
  constructor(settings) {
    const e = requireWasm().exports
    const h = withU8(e, settings, (p, n) => guardWasmCall(() => e.pe_net_events_new(p, n)))
    super(e, h, e.pe_net_events_free)
  }
  command(op, data) {
    const { e, handle } = this
    return withU8(e, op, (a, b) => withU8(e, data, (c, d) =>
      callOutString(e, 'pe_net_events', 'pe_net_events_text', 'pe_net_events_text', handle, [a, b, c, d], 4096, true)))
  }
}
export class NetSession extends NetworkClient {
  constructor() { super(2, '', '') }
}
export class NetPredict extends NetworkClient {
  constructor(settings) { super(0, settings, '') }
}
export class NetReplica extends NetworkClient {
  constructor(names, bodies) { super(1, names, bodies) }
  decode(bytes) { return this.command('decode', bytes) }
}
export class NetFrames extends NetworkHandle {
  constructor() {
    const e = requireWasm().exports
    super(e, guardWasmCall(() => e.pe_net_frames()), e.pe_net_frames_free)
  }
  split(id, frame) {
    const { e, handle } = this
    return withU8(e, frame, (ptr, len) => guardWasmCall(() => e.pe_net_split(handle, id, ptr, len)))
  }
  accept(bytes) {
    const { e, handle } = this
    const n = withU8(e, bytes, (ptr, len) => guardWasmCall(() => e.pe_net_accept(handle, ptr, len)))
    return this.part(-1, n)
  }
  part(index, size) {
    const { e, handle } = this
    const n = size ?? guardWasmCall(() => e.pe_net_part(handle, index, 0, 0))
    if (!n) return new Uint8Array()
    const slot = allocBytes(e, n, 16)
    try {
      const got = guardWasmCall(() => e.pe_net_part(handle, index, slot.ptr, n))
      return new Uint8Array(e.memory.buffer, slot.ptr, got).slice()
    } finally {
      freeBytes(e, slot.ptr, slot.cap)
    }
  }
}
export function pe_net_binary(prefix, length) {
  const { exports: e } = requireWasm()
  return !!guardWasmCall(() => e.pe_net_binary(prefix, length))
}
export function pe_net_sha256(bytes) {
  const { exports: e } = requireWasm()
  return withU8(e, bytes, (p, n) => readStringExport('pe_net_sha256', [p, n]))
}
export function pe_net_query(op, text) {
  const { exports: e } = requireWasm()
  return withU8(e, op, (a, b) => withU8(e, text, (c, d) =>
    readStringExport('pe_net_query', [a, b, c, d])))
}

export class InputRules {
  constructor() {
    this._e = requireWasm().exports
    this._handle = guardWasmCall(() => this._e.pe_input_rules_open())
    this._pads = []
  }
  queueAction(length, motion, samePointer) {
    return this._e.pe_input_queue_action(length, +motion, +samePointer)
  }
  _page(op, fields) { return this.surfaceIntent(JSON.stringify({ op, ...fields })) }
  surfaceIntent(payload) {
    const e = this._e
    return withU8(e, payload, (ptr, len) =>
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
// Guarded W12 Audio Spatial/VOIP & GPU Video WASM Export Wrappers
// ---------------------------------------------------------------------------

function resolveSpeakerHandle(speakerOrHandle) {
  if (typeof speakerOrHandle === 'bigint') return speakerOrHandle
  if (typeof speakerOrHandle === 'number' && speakerOrHandle > 0) return BigInt(Math.trunc(speakerOrHandle))
  if (speakerOrHandle && typeof speakerOrHandle === 'object') {
    const h = speakerOrHandle.h ?? speakerOrHandle._handle ?? 0n
    return typeof h === 'bigint' ? h : BigInt(h || 0)
  }
  return 0n
}

function resolveRendererHandleAndDriver(rendererOrHandle) {
  if (typeof rendererOrHandle === 'bigint') return { handle: rendererOrHandle, driver: null }
  if (typeof rendererOrHandle === 'number' && rendererOrHandle > 0) return { handle: BigInt(Math.trunc(rendererOrHandle)), driver: null }
  if (rendererOrHandle && typeof rendererOrHandle === 'object') {
    const raw = rendererOrHandle._sessionHandle ?? rendererOrHandle._handle ?? 0n
    return {
      handle: typeof raw === 'bigint' ? raw : BigInt(raw || 0),
      driver: rendererOrHandle._driver ?? null,
    }
  }
  return { handle: 0n, driver: null }
}

function normalizeGpuVideoSpec(trackId, width, height, targetOrOpts) {
  if (trackId && typeof trackId === 'object') {
    const o = trackId
    return normalizeGpuVideoSpec(o.trackId ?? o.id ?? '', o.width ?? 0, o.height ?? 0, o)
  }
  const t = typeof targetOrOpts === 'string' ? { mode: targetOrOpts } : (targetOrOpts && typeof targetOrOpts === 'object' ? targetOrOpts : {})
  const rawMode = String(t.mode ?? t.targetMode ?? 'fullscreen').toLowerCase()
  let targetKind = 0
  let targetId = ''
  let materialSlot = 0
  let modeName = 'fullscreen'
  if (rawMode === 'ui' || rawMode === 'uipanel' || rawMode === 'ui_panel') {
    targetKind = 1
    modeName = 'uiPanel'
    targetId = String(t.widgetId ?? t.widget_id ?? t.targetId ?? trackId ?? '')
  } else if (rawMode === 'world' || rawMode === 'worldsurface' || rawMode === 'world_surface') {
    targetKind = 2
    modeName = 'worldSurface'
    targetId = String(t.entityId ?? t.entity_id ?? t.targetId ?? trackId ?? '')
    materialSlot = (t.materialSlot ?? t.material_slot ?? t.slot ?? 0) >>> 0
  } else {
    targetKind = 0
    modeName = 'fullscreen'
    materialSlot = t.letterbox === false ? 0 : 1
  }
  return {
    trackId: String(trackId ?? ''),
    width: Math.max(0, Number(width) || 0) >>> 0,
    height: Math.max(0, Number(height) || 0) >>> 0,
    targetKind,
    targetId,
    materialSlot,
    letterbox: t.letterbox !== false,
    modeName,
  }
}

function callSpeakerSpatialMode(e, speakerOrHandle, mode) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_set_spatial_mode !== 'function') return false
  return Boolean(withU8(e, String(mode ?? ''), (p, n) =>
    guardWasmCall(() => e.pe_speaker_set_spatial_mode(h, p, n))
  ))
}

function callSpeakerSyncGameAcoustics(e, speakerOrHandle, gameOrHandle) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_sync_game_acoustics !== 'function') return false
  const gh = typeof gameOrHandle === 'bigint'
    ? gameOrHandle
    : (gameOrHandle && typeof gameOrHandle === 'object' ? (gameOrHandle._handle ?? 0n) : BigInt(gameOrHandle || 0))
  if (!gh) return false
  return Boolean(guardWasmCall(() => e.pe_speaker_sync_game_acoustics(h, gh)))
}

function callGameAcousticsSnapshotJson(e, gameOrHandle) {
  if (!e || typeof e.pe_game_acoustics_snapshot_json !== 'function') return ''
  const gh = typeof gameOrHandle === 'bigint'
    ? gameOrHandle
    : (gameOrHandle && typeof gameOrHandle === 'object' ? (gameOrHandle._handle ?? 0n) : BigInt(gameOrHandle || 0))
  if (!gh) return ''
  const cap = 2048
  const slot = allocBytes(e, cap, 16)
  let need = 0
  try {
    need = guardWasmCall(() => e.pe_game_acoustics_snapshot_json(gh, slot.ptr, cap)) >>> 0
    if (need === 0) return ''
    if (need <= cap) return decodePlayerText(new Uint8Array(e.memory.buffer, slot.ptr, need))
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
  return readCachedString(e, 'pe_game_read_out', gh, need)
}

function callSpeakerApplyAcousticsJson(e, speakerOrHandle, snapshotJson) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_apply_acoustics_json !== 'function') return false
  const text = typeof snapshotJson === 'string' ? snapshotJson : (snapshotJson ? JSON.stringify(snapshotJson) : '')
  if (!text) return false
  return Boolean(withU8(e, text, (p, n) =>
    guardWasmCall(() => e.pe_speaker_apply_acoustics_json(h, p, n)) >>> 0
  ))
}

function callSpeakerVoipEnable(e, speakerOrHandle, order = 1, maxSeats = 16) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_voip_enable !== 'function') return false
  return Boolean(guardWasmCall(() => e.pe_speaker_voip_enable(h, order >>> 0, maxSeats >>> 0)))
}

function callSpeakerVoipSeat(e, speakerOrHandle, seatId, x, y, z, gain = 1, muted = false) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_voip_seat !== 'function') return false
  let px, py, pz, g, m
  if (Array.isArray(x) || ArrayBuffer.isView(x)) {
    px = Number(x[0]) || 0
    py = Number(x[1]) || 0
    pz = Number(x[2]) || 0
    g = y === undefined ? 1 : (Number(y) || 0)
    m = Boolean(z)
  } else {
    px = Number(x) || 0
    py = Number(y) || 0
    pz = Number(z) || 0
    g = gain === undefined ? 1 : (Number(gain) || 0)
    m = Boolean(muted)
  }
  return Boolean(guardWasmCall(() => e.pe_speaker_voip_seat(h, seatId >>> 0, px, py, pz, g, m ? 1 : 0)))
}

function callSpeakerVoipSubmit(e, speakerOrHandle, seatId, pcm, scratchSlot = null) {
  const h = resolveSpeakerHandle(speakerOrHandle)
  if (!h || !e || typeof e.pe_speaker_voip_submit !== 'function') return false
  const f32 = pcm instanceof Float32Array ? pcm : new Float32Array(pcm ?? 0)
  const byteLen = Math.max(4, f32.byteLength)
  if (scratchSlot) {
    growScratch(e, scratchSlot, byteLen)
    if (f32.length > 0) new Float32Array(e.memory.buffer, scratchSlot.ptr, f32.length).set(f32)
    return Boolean(guardWasmCall(() => e.pe_speaker_voip_submit(h, seatId >>> 0, scratchSlot.ptr, f32.length)))
  }
  const slot = allocBytes(e, byteLen, 16)
  try {
    if (f32.length > 0) new Float32Array(e.memory.buffer, slot.ptr, f32.length).set(f32)
    return Boolean(guardWasmCall(() => e.pe_speaker_voip_submit(h, seatId >>> 0, slot.ptr, f32.length)))
  } finally {
    freeBytes(e, slot.ptr, slot.cap)
  }
}

function callGpuVideoRegister(e, rendererOrHandle, trackId, width, height, targetOrOpts) {
  const { handle, driver } = resolveRendererHandleAndDriver(rendererOrHandle)
  if (!handle || !e || typeof e.pe_gpu_video_register !== 'function') return 0
  const spec = normalizeGpuVideoSpec(trackId, width, height, targetOrOpts)
  const fn = e.pe_gpu_video_register
  const arity = fn.length
  const targetJson = JSON.stringify({
    mode: spec.modeName,
    letterbox: spec.letterbox,
    widgetId: spec.targetKind === 1 ? spec.targetId : undefined,
    entityId: spec.targetKind === 2 ? spec.targetId : undefined,
    materialSlot: spec.targetKind === 2 ? spec.materialSlot : undefined,
  })
  let texId = 0
  if (arity === 3) {
    const fullJson = JSON.stringify({
      trackId: spec.trackId, width: spec.width, height: spec.height,
      mode: spec.modeName, letterbox: spec.letterbox,
      widgetId: spec.targetKind === 1 ? spec.targetId : undefined,
      entityId: spec.targetKind === 2 ? spec.targetId : undefined,
      materialSlot: spec.targetKind === 2 ? spec.materialSlot : undefined,
    })
    texId = withU8(e, fullJson, (p, n) => guardWasmCall(() => fn(handle, p, n)) >>> 0)
  } else if (arity === 5) {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height)) >>> 0
    )
  } else if (arity === 7) {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      withU8(e, targetJson, (jp, jl) =>
        guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height, jp, jl)) >>> 0
      )
    )
  } else if (arity === 9) {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      withU8(e, spec.targetId, (ip, il) =>
        guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height, spec.targetKind, ip, il, spec.materialSlot)) >>> 0
      )
    )
  } else if (arity === 10) {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      withU8(e, spec.targetId, (ip, il) =>
        guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height, spec.targetKind, ip, il, spec.materialSlot, spec.letterbox ? 1 : 0)) >>> 0
      )
    )
  } else if (arity === 11 && driver?.headerPtr) {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      withU8(e, spec.targetId, (ip, il) =>
        guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height, spec.targetKind, ip, il, spec.materialSlot, driver.headerPtr(), HEADER_WORDS)) >>> 0
      )
    )
    if (texId) driver.replaySessionHeader?.(handle)
  } else {
    texId = withU8(e, spec.trackId, (tp, tl) =>
      withU8(e, spec.targetId, (ip, il) =>
        guardWasmCall(() => fn(handle, tp, tl, spec.width, spec.height, spec.targetKind, ip, il, spec.materialSlot)) >>> 0
      )
    )
  }
  return texId >>> 0
}

function callGpuVideoUnregister(e, rendererOrHandle, trackId) {
  const { handle, driver } = resolveRendererHandleAndDriver(rendererOrHandle)
  if (!handle || !e || typeof e.pe_gpu_video_unregister !== 'function') return false
  const fn = e.pe_gpu_video_unregister
  if (fn.length === 5 && driver?.headerPtr) {
    const ok = Boolean(withU8(e, String(trackId ?? ''), (tp, tl) =>
      guardWasmCall(() => fn(handle, tp, tl, driver.headerPtr(), HEADER_WORDS))
    ))
    if (ok) driver.replaySessionHeader?.(handle)
    return ok
  }
  return Boolean(withU8(e, String(trackId ?? ''), (tp, tl) =>
    guardWasmCall(() => fn(handle, tp, tl))
  ))
}

function callGpuVideoNoteFrame(e, rendererOrHandle, trackId, ptsNs) {
  const { handle } = resolveRendererHandleAndDriver(rendererOrHandle)
  if (!handle || !e || typeof e.pe_gpu_video_note_frame !== 'function') return false
  const fn = e.pe_gpu_video_note_frame
  const ptsBig = typeof ptsNs === 'bigint' ? (ptsNs < 0n ? 0n : ptsNs) : BigInt(Math.max(0, Math.trunc(Number(ptsNs) || 0)))
  if (fn.length === 5) {
    const lo = Number(ptsBig & 0xffffffffn) >>> 0
    const hi = Number((ptsBig >> 32n) & 0xffffffffn) >>> 0
    return Boolean(withU8(e, String(trackId ?? ''), (tp, tl) =>
      guardWasmCall(() => fn(handle, tp, tl, lo, hi))
    ))
  }
  return Boolean(withU8(e, String(trackId ?? ''), (tp, tl) =>
    guardWasmCall(() => fn(handle, tp, tl, ptsBig))
  ))
}

export function setSpeakerSpatialMode(speakerOrHandle, mode) {
  return callSpeakerSpatialMode(activeWasm?.exports, speakerOrHandle, mode)
}
export function syncGameAcoustics(speakerOrHandle, gameOrHandle) {
  return callSpeakerSyncGameAcoustics(activeWasm?.exports, speakerOrHandle, gameOrHandle)
}
export function gameAcousticsSnapshotJson(gameOrHandle) {
  return callGameAcousticsSnapshotJson(activeWasm?.exports, gameOrHandle)
}
export function applySpeakerAcousticsJson(speakerOrHandle, snapshotJson) {
  return callSpeakerApplyAcousticsJson(activeWasm?.exports, speakerOrHandle, snapshotJson)
}
export function enableSpeakerVoip(speakerOrHandle, order = 1, maxSeats = 16) {
  return callSpeakerVoipEnable(activeWasm?.exports, speakerOrHandle, order, maxSeats)
}
export function setSpeakerVoipSeat(speakerOrHandle, seatId, x, y, z, gain = 1, muted = false) {
  return callSpeakerVoipSeat(activeWasm?.exports, speakerOrHandle, seatId, x, y, z, gain, muted)
}
export function submitSpeakerVoipPcm(speakerOrHandle, seatId, pcm) {
  return callSpeakerVoipSubmit(activeWasm?.exports, speakerOrHandle, seatId, pcm)
}
export function registerGpuVideo(rendererOrHandle, trackId, width, height, targetOrOpts) {
  return callGpuVideoRegister(activeWasm?.exports, rendererOrHandle, trackId, width, height, targetOrOpts)
}
export function unregisterGpuVideo(rendererOrHandle, trackId) {
  return callGpuVideoUnregister(activeWasm?.exports, rendererOrHandle, trackId)
}
export function noteGpuVideoFrame(rendererOrHandle, trackId, ptsNs) {
  return callGpuVideoNoteFrame(activeWasm?.exports, rendererOrHandle, trackId, ptsNs)
}

// ---------------------------------------------------------------------------
// Real 48 kHz Stereo Audio Bank & Physics-Backed Acoustic Probe (`packages/sound`)
// ---------------------------------------------------------------------------

// Device ABI for the same stereo mixer used by the desktop player.
export class SoundPlayer {
  static words(text,lang) {
    const e=activeWasm.exports
    return withU8(e,text,(p,n)=>withU8(e,lang,(q,m)=>readStringExport('pe_speaker_words',[p,n,q,m])))
  }
  constructor(config) {
    const e = this.e = activeWasm.exports
    this._voipSlot = { ptr: 0, cap: 0 }
    const slot = allocBytes(e, 4096, 16)
    try {
      new Uint8Array(e.memory.buffer,slot.ptr,4096).fill(0)
      this.h = withU8(e, config, (p,n) => guardWasmCall(() => e.pe_speaker_open(p,n,slot.ptr,4096)))
      if (!this.h) {
        const data = new Uint8Array(e.memory.buffer,slot.ptr,4096)
        throw Error(decodePlayerText(data.subarray(0,data.indexOf(0))) || 'Failed to start sound player')
      }
    } finally { freeBytes(e, slot.ptr, slot.cap) }
  }
  _call(op, text = '') {
    return withU8(this.e, text, (p,n) => callOutString(this.e,'pe_speaker_call','pe_speaker_read','pe_speaker_error',this.h,[op,p,n],1024,true))
  }
  requests() { return this._call(0) }
  begin() { return this._call(1) }
  control(command) { return this._call(2,command) }
  inspect() { return this._call(3) }
  audition(text,bytes) {
    const e=this.e
    return withU8(e,text,(p,n)=>withU8(e,bytes,(b,l)=>callOutString(e,'pe_speaker_audition','pe_speaker_read','pe_speaker_error',this.h,[p,n,b,l],1024,true)))
  }
  recordGame(game,lens) {
    const e=this.e, out=allocBytes(e,16384,16)
    try {
      const n=Number(withU8(e,lens,(p,l)=>guardWasmCall(()=>e.pe_speaker_record_game(this.h,game._handle,p,l,out.ptr,16384))))
      if(n<0)throw Error(readSessionError(e,'pe_speaker_error',this.h,'Capture failed'))
      return new Uint8Array(e.memory.buffer,out.ptr,n).slice()
    } finally { freeBytes(e,out.ptr,out.cap) }
  }
  renderTap(frames) {
    return callOutF32(this.e,'pe_speaker_tap',null,this.h,[frames],Math.min(frames>>>0,8192)*12,'pe_speaker_error',true)
  }
  bind(id, data) {
    const e=this.e
    const ok=withU8(e,id,(p,n)=>withU8(e,data,(b,l)=>guardWasmCall(()=>e.pe_speaker_bind(this.h,p,n,b,l))))
    if (!ok) throw Error(readSessionError(e,'pe_speaker_error',this.h,'Recording rejected'))
  }
  packetSize(queued, missed) {
    return guardWasmCall(()=>this.e.pe_speaker_packet_size(this.h,queued,missed))
  }
  render(frames) {
    return callOutF32(this.e,'pe_speaker_render',null,this.h,[frames],Math.min(frames>>>0,8192)*2,'pe_speaker_error',true)
  }
  setSpeakerSpatialMode(mode) {
    return callSpeakerSpatialMode(this.e, this.h, mode)
  }
  syncGameAcoustics(game) {
    return callSpeakerSyncGameAcoustics(this.e, this.h, game)
  }
  applyAcousticsSnapshot(snapshotJson) {
    return callSpeakerApplyAcousticsJson(this.e, this.h, snapshotJson)
  }
  enableSpeakerVoip(order = 1, maxSeats = 16) {
    return callSpeakerVoipEnable(this.e, this.h, order, maxSeats)
  }
  setSpeakerVoipSeat(seatId, x, y, z, gain = 1, muted = false) {
    return callSpeakerVoipSeat(this.e, this.h, seatId, x, y, z, gain, muted)
  }
  submitSpeakerVoipPcm(seatId, pcm) {
    return callSpeakerVoipSubmit(this.e, this.h, seatId, pcm, this._voipSlot)
  }
  free() {
    const slot = this._voipSlot
    this._voipSlot = { ptr: 0, cap: 0 }
    if (this.e && slot?.ptr) freeBytes(this.e, slot.ptr, slot.cap)
    if (this.h) guardWasmCall(()=>this.e.pe_speaker_close(this.h))
    this.h=0n
  }
}


export class SoundBank {
  constructor(configJson = '{}') {
    const text = typeof configJson === 'string' ? configJson : JSON.stringify(configJson ?? {})
    const e = requireWasm().exports
    if (typeof e.pe_sound_stream_buses !== 'function' || typeof e.pe_sound_close !== 'function') {
      throw new Error('This player build does not include the sound graph runtime')
    }
    this._exports = e
    if (typeof e.pe_sound_open_checked === 'function') {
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
    } else if (typeof e.pe_sound_open === 'function') {
      this._handle = withU8(e, text, (ptr, len) => guardWasmCall(() => e.pe_sound_open(ptr, len)))
      if (!this._handle) throw new Error('Invalid sound bank configuration')
    } else {
      throw new Error('This player build does not include the sound graph runtime')
    }
    if (!this._handle) throw new Error('SoundBank requires the compiled engine')
  }

  _wasm() {
    if (!this._handle) throw new Error('SoundBank has been freed')
    if (this._exports !== requireWasm().exports) throw new Error('SoundBank belongs to a previous Wasm instance')
    return this._exports
  }

  limitSamples(budgetsJson) {
    const text = typeof budgetsJson === 'string' ? budgetsJson : JSON.stringify(budgetsJson ?? {})
    const e = this._wasm()
    const rc = withU8(e, text, (ptr, len) => Number(guardWasmCall(() => e.pe_sound_limit_samples(this._handle, ptr, len))))
    if (rc < 0) throw new Error(readSessionError(e, 'pe_sound_last_error', this._handle, 'Invalid audio sample budgets'))
  }

  bindSample(id, bytes) {
    const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes ?? 0)
    const e = this._wasm()
    const rc = withU8(e, String(id), (iPtr, iLen) =>
      withU8(e, u8, (wPtr, wLen) => Number(guardWasmCall(() => e.pe_sound_bind_sample(this._handle, iPtr, iLen, wPtr, wLen))))
    )
    if (rc < 0) throw new Error(readSessionError(e, 'pe_sound_last_error', this._handle, `Failed to bind sample ${id}`))
  }

  bindClip(id, pcm) {
    const f32 = pcm instanceof Float32Array ? pcm : new Float32Array(pcm ?? 0)
    const e = this._wasm()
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

  inspect() {
    const e = this._wasm()
    return callOutString(e, 'pe_sound_inspect', 'pe_sound_read_out', null, this._handle, [], 4096, false)
  }

  clip(id) {
    const e = this._wasm()
    return withU8(e, String(id), (ptr, len) =>
      callOutF32(e, 'pe_sound_clip', 'pe_sound_read_pcm', this._handle, [ptr, len], 9600, 'pe_sound_last_error', true)
    )
  }

  clipInfo(id) {
    const e = this._wasm()
    return withU8(e, String(id), (ptr, len) =>
      callOutString(e, 'pe_sound_clip_info', 'pe_sound_read_out', 'pe_sound_last_error', this._handle, [ptr, len], 512, true)
    )
  }

  impulse() {
    const e = this._wasm()
    return callOutF32(e, 'pe_sound_impulse', 'pe_sound_read_pcm', this._handle, [], 384000)
  }

  resetStream() {
    const e = this._wasm()
    guardWasmCall(() => e.pe_sound_reset_stream(this._handle))
  }

  streamBuses(eventsJson = '[]', frames = 128) {
    const n = Math.max(0, frames | 0)
    const e = this._wasm()
    const text = typeof eventsJson === 'string' ? eventsJson : JSON.stringify(eventsJson ?? [])
    const out = withU8(e, text, (ptr, len) =>
      callOutF32(e, 'pe_sound_stream_buses', 'pe_sound_read_pcm', this._handle, [ptr, len, n >>> 0], Math.min(81920, Math.max(64, n * 20)), 'pe_sound_last_error', true)
    )
    return out
  }

  stream(eventsJson = '[]', frames = 128) {
    const n = Math.max(0, frames | 0)
    const e = this._wasm()
    const text = typeof eventsJson === 'string' ? eventsJson : JSON.stringify(eventsJson ?? [])
    const out = withU8(e, text, (ptr, len) =>
      callOutF32(e, 'pe_sound_stream', 'pe_sound_read_pcm', this._handle, [ptr, len, n >>> 0], Math.min(8192, Math.max(64, n * 2)), 'pe_sound_last_error', true)
    )
    return out
  }

  streamInspect() {
    const e = this._wasm()
    return callOutString(e, 'pe_sound_stream_inspect', 'pe_sound_read_out', null, this._handle, [], 2048, false)
  }

  mix(schedule) {
    const e = this._wasm()
    const text = typeof schedule === 'string' ? schedule : JSON.stringify(schedule ?? {})
    return withU8(e, text, (ptr, len) =>
      callOutF32(e, 'pe_sound_mix', 'pe_sound_read_pcm', this._handle, [ptr, len], 4096, 'pe_sound_last_error', true)
    )
  }

  mixReport() {
    return this.report()
  }

  report() {
    const e = this._wasm()
    return callOutString(e, 'pe_sound_report', 'pe_sound_read_out', 'pe_sound_last_error', this._handle, [], 4096, true)
  }

  free() {
    const handle = this._handle
    if (!handle) return
    const e = this._exports
    this._handle = 0n
    this._exports = null
    if (!e) return
    if (e !== activeWasm?.exports) e.pe_sound_close(handle)
    else if (!poisoned) guardWasmCall(() => e.pe_sound_close(handle))
  }
}

export class SoundProbe {
  constructor(configJson = '{}') {
    const text = typeof configJson === 'string' ? configJson : JSON.stringify(configJson ?? {})
    this._handle = 0n
    this._exports = null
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
    if (this._handle) this._exports = e
  }
  static open(configJson = '{}') {
    const probe = new SoundProbe(configJson)
    return probe._handle ? probe : undefined
  }
  _wasm() {
    if (!this._handle) throw new Error('SoundProbe has been freed')
    if (this._exports !== requireWasm().exports) throw new Error('SoundProbe belongs to a previous Wasm instance')
    return this._exports
  }
  measureEvents(game, text) {
    const e = this._wasm()
    if (game && game._exports && game._exports !== e) throw new Error('Game belongs to a previous Wasm instance')
    return withU8(e, text, (ptr, len) =>
      callOutString(e, 'pe_sound_probe_events', 'pe_sound_probe_read_out', 'pe_sound_probe_last_error',
        this._handle, [game._handle, ptr, len], 2048, true))
  }
  measure(game, x, y, z, soundsJson = '[]', clock) {
    if (!this._handle) return '[]'
    const e = this._wasm()
    if (game && game._exports && game._exports !== e) throw new Error('Game belongs to a previous Wasm instance')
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
    if (!this._handle) return
    const e = this._wasm()
    if (e.pe_sound_probe_jump) guardWasmCall(() => e.pe_sound_probe_jump(this._handle))
  }
  free() {
    const handle = this._handle
    if (!handle) return
    const e = this._exports
    this._handle = 0n
    this._exports = null
    if (!e || typeof e.pe_sound_probe_close !== 'function') return
    if (e !== activeWasm?.exports) e.pe_sound_probe_close(handle)
    else if (!poisoned) guardWasmCall(() => e.pe_sound_probe_close(handle))
  }
}
