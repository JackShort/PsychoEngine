// Thin drop-in adapter bridging PsychoEngine's existing `web/runtime.mjs` and
// `web/materials.mjs` to `web/player.mjs` + the 100% Pure-Venom FULL 15-plugin
// Wave 3A/3B `player-web` Wasm32 cdylib.

import initDefault, {
  ABI_VERSION,
  HEADER_WORDS,
  OPCODE_COUNT,
  OP,
  FORMATS,
  initSync as baseInitSync,
  readLastTrap,
  verifyGoldenMath,
  blake3Hex,
  createGpuDriver,
  Renderer as BaseRenderer,
  PlanarRenderer,
  Game,
  CameraController,
  SoundBank,
  SoundProbe,
  InputRules,
  PreparedLevel,
  prepare_tile,
  prepare_virtual_page,
  prepare_background,
  encode_blocks,
  bindingCode,
  bindingSlots,
  radial,
  rumbleEffect,
} from '../../web/player.mjs'

export {
  ABI_VERSION,
  HEADER_WORDS,
  OPCODE_COUNT,
  OP,
  FORMATS,
  readLastTrap,
  verifyGoldenMath,
  blake3Hex,
  createGpuDriver,
  PlanarRenderer,
  Game,
  CameraController,
  SoundBank,
  SoundProbe,
  InputRules,
  PreparedLevel,
  prepare_tile,
  prepare_virtual_page,
  prepare_background,
  encode_blocks,
  bindingCode,
  bindingSlots,
  radial,
  rumbleEffect,
}

const textDecoder = new TextDecoder('utf-8')
const textEncoder = new TextEncoder()

let cachedWasm = null

export function initSync(input) {
  cachedWasm = baseInitSync(input)
  return cachedWasm
}

export default async function init(input) {
  cachedWasm = await initDefault(input)
  return cachedWasm
}

function getExports() {
  if (!cachedWasm) throw new Error('Call initSync({ module }) before invoking player-web exports.')
  return cachedWasm.exports
}

function readStringExport(fnName, extraArgs = []) {
  const e = getExports()
  if (typeof e[fnName] !== 'function') throw new Error(`Missing Wasm export '${fnName}'`)
  const needed = e[fnName](...extraArgs, 0, 0) >>> 0
  if (needed === 0) return ''
  const ptr = e.blood_alloc(needed, 16) >>> 0
  try {
    const wrote = e[fnName](...extraArgs, ptr, needed) >>> 0
    return textDecoder.decode(new Uint8Array(e.memory.buffer, ptr, wrote))
  } finally {
    e.blood_free(ptr, needed)
  }
}

/**
 * Extended `Renderer` exposing the 100% pure-Venom FULL 15-plugin Wave 3A/3B `player-web`
 * Wasm32 `FrameGraph` + input queue + command-stream BLAKE3 digest while remaining 100%
 * API-compatible with `web/runtime.mjs`.
 */
export class Renderer extends BaseRenderer {
  static async connect(canvas, width, height, options = {}) {
    const base = await BaseRenderer.connect(canvas, width, height, options)
    return Object.setPrototypeOf(base, Renderer.prototype)
  }

  resize(width, height) {
    super.resize(width, height)
    const e = getExports()
    if (typeof e.pe_gpu_resize === 'function' && this._handle) {
      e.pe_gpu_resize(this._handle, width >>> 0, height >>> 0)
    }
  }

  describeFrameGraph() {
    return readStringExport('pe_gpu_read_graph_json', [this._handle]) || '{}'
  }

  cmdStreamBlake3() {
    return readStringExport('pe_gpu_cmd_stream_blake3', [this._handle])
  }

  pushKeyEvent(code, down, mods = 0) {
    const e = getExports()
    if (typeof e.pe_input_key !== 'function') return false
    const bytes = textEncoder.encode(String(code))
    const ptr = e.blood_alloc(Math.max(1, bytes.length), 16) >>> 0
    try {
      new Uint8Array(e.memory.buffer, ptr, bytes.length).set(bytes)
      return (e.pe_input_key(this._handle, ptr, bytes.length, down ? 1 : 0, mods >>> 0) >>> 0) === 1
    } finally {
      e.blood_free(ptr, Math.max(1, bytes.length))
    }
  }

  pushPointerDelta(dx, dy) {
    const e = getExports()
    if (typeof e.pe_input_pointer !== 'function') return false
    return (e.pe_input_pointer(this._handle, dx, dy) >>> 0) === 1
  }
}

/**
 * Drop-in message handler adapter matching `web/materials.mjs` `self.onmessage` protocol.
 */
export function handleMaterialsWorkerMessage(data) {
  const { module, id, bytes, background, virtual: virt, format, edge } = data
  if (module) {
    const w = initSync({ module })
    return { initialized: true, bytes: w.memory.buffer.byteLength }
  }
  const tile = virt
    ? prepare_virtual_page(bytes, virt.mask, virt.format)
    : background
      ? prepare_background(bytes)
      : prepare_tile(bytes, format ?? 0, edge ?? 0)
  return { id, tile, bytes: getExports().memory.buffer.byteLength }
}

// ---------------------------------------------------------------------------
// Wave 3A/3B & Phase 2 Integrated Vertical-Slice Proof Helpers (Native == Wasm32)
// ---------------------------------------------------------------------------

export function runArtSlice() {
  return JSON.parse(readStringExport('pe_integ_art_slice'))
}

export function runInterfaceSlice() {
  return JSON.parse(readStringExport('pe_integ_interface_slice'))
}

export function runPhysicsBoxes16x60() {
  return readStringExport('pe_integ_physics_boxes')
}

export function runOceanBuoyancySlice() {
  return JSON.parse(readStringExport('pe_integ_ocean_buoyancy'))
}

export function runEchoSwitchesRoute() {
  return JSON.parse(readStringExport('pe_integ_echo_switches'))
}

export function runSim15PluginsSlice() {
  return JSON.parse(readStringExport('pe_integ_sim_15_plugins'))
}

export function runFullPipelineSlice(width = 320, height = 180) {
  return JSON.parse(readStringExport('pe_integ_full_pipeline', [width >>> 0, height >>> 0]))
}

export function runReadbackDigest(width, height, tick) {
  return readStringExport('pe_integ_readback_digest', [width >>> 0, height >>> 0, tick >>> 0])
}
