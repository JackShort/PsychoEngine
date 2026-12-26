// Delivery proof & integrity verification helpers for freestanding 0-import
// Venom `player_bg.wasm` + `player.js` web bundles. No globals or work on import.

export const REQUIRED_PLAYER_EXPORTS = Object.freeze([
  'default',
  'initSync',
  'init_plugins',
  'Renderer',
  'PlanarRenderer',
  'Game',
  'CameraController',
  'InputRules',
  'SoundBank',
  'SoundProbe',
  'PreparedLevel',
  'prepare_tile',
  'prepare_virtual_page',
  'prepare_background',
  'encode_blocks',
  'bindingCode',
  'bindingSlots',
  'buttonNames',
  'radial',
  'rumbleEffect',
])

export const REQUIRED_WASM_EXPORTS = Object.freeze([
  'memory',
  'blood_alloc',
  'blood_free',
  'pe_gpu_open',
  'pe_gpu_close',
  'pe_gpu_frame',
  'pe_gpu_frame_all36',
  'pe_gpu_read_cmds',
  'pe_gpu_read_payload',
  'pe_prepare_tile',
  'pe_prepare_virtual_page',
  'pe_prepare_background',
  'pe_encode_blocks',
])

export const FORBIDDEN_BINDGEN_MARKERS = Object.freeze([
  '__wbindgen',
  '__wbg_',
  'wasm-bindgen',
  'wasm_bindgen',
])

function toModule(input) {
  if (input instanceof WebAssembly.Module) return { module: input, byteLength: null }
  if (input instanceof ArrayBuffer) return { module: new WebAssembly.Module(input), byteLength: input.byteLength }
  if (ArrayBuffer.isView(input)) return { module: new WebAssembly.Module(input), byteLength: input.byteLength }
  throw new TypeError('Expected a WebAssembly.Module, ArrayBuffer, or TypedArray for player_bg.wasm')
}

/**
 * Verify that `player_bg.wasm` is a freestanding 0-import Venom WebAssembly binary
 * free of any `wasm-bindgen` imports/exports and exposing all required runtime entrypoints.
 */
export function verifyWasmBinary(input, { requireStripped = false, requiredExports = REQUIRED_WASM_EXPORTS, strict = false } = {}) {
  const { module: mod, byteLength } = toModule(input)
  const imports = WebAssembly.Module.imports(mod)
  const exportsList = WebAssembly.Module.exports(mod)
  const exportNames = exportsList.map((e) => e.name)
  const exportSet = new Set(exportNames)
  const nameSections = WebAssembly.Module.customSections(mod, 'name').length
  const errors = []

  if (imports.length !== 0) {
    errors.push(`Expected 0 host imports in player_bg.wasm, found ${imports.length}: ${imports.map((i) => `${i.module}.${i.name}`).join(', ')}`)
  }
  const bindgenExports = exportNames.filter((n) => n.includes('__wbindgen') || n.includes('__wbg_'))
  if (bindgenExports.length > 0) {
    errors.push(`Found legacy wasm-bindgen exports in player_bg.wasm: ${bindgenExports.join(', ')}`)
  }
  if (!exportsList.some((e) => e.name === 'memory' && e.kind === 'memory')) {
    errors.push('Missing exported WebAssembly.Memory "memory"')
  }
  const missingExports = requiredExports.filter((name) => !exportSet.has(name))
  if (missingExports.length > 0) {
    errors.push(`Missing required Venom Wasm exports: ${missingExports.join(', ')}`)
  }
  if (requireStripped && nameSections !== 0) {
    errors.push(`Expected stripped release Wasm with 0 name sections, found ${nameSections}`)
  }

  const result = {
    ok: errors.length === 0,
    errors,
    byteLength,
    importCount: imports.length,
    imports,
    exportCount: exportNames.length,
    missingExports,
    bindgenExports,
    nameSections,
  }
  if (strict && !result.ok) {
    throw new Error('Venom Wasm delivery verification failed: ' + errors.join('; '))
  }
  return result
}

/**
 * Verify that `player.js` exposes every required host export and carries no
 * legacy `wasm-bindgen` runtime glue.
 */
export function verifyPlayerGlue({ module: modNamespace = null, source = null, requiredExports = REQUIRED_PLAYER_EXPORTS, strict = false } = {}) {
  const errors = []
  let missingExports = []
  let forbiddenHits = []

  if (modNamespace) {
    missingExports = requiredExports.filter((name) => !(name in modNamespace) || modNamespace[name] === undefined)
    if (missingExports.length > 0) {
      errors.push(`player.js is missing required exports: ${missingExports.join(', ')}`)
    }
  }
  if (typeof source === 'string') {
    const codeOnly = source.replace(/\/\/[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '')
    forbiddenHits = FORBIDDEN_BINDGEN_MARKERS.filter((m) => codeOnly.includes(m))
    if (forbiddenHits.length > 0) {
      errors.push(`player.js contains forbidden legacy bindgen markers: ${forbiddenHits.join(', ')}`)
    }
  }

  const result = {
    ok: errors.length === 0,
    errors,
    missingExports,
    forbiddenHits,
  }
  if (strict && !result.ok) {
    throw new Error('Venom player.js verification failed: ' + errors.join('; '))
  }
  return result
}

/**
 * Verify a sealed export `manifest.json` references valid `player.js` and `player_bg.wasm` records.
 */
export function verifyDeliveryManifest(manifest, { strict = false } = {}) {
  const errors = []
  if (!manifest || typeof manifest !== 'object') {
    errors.push('Missing manifest object')
  } else {
    if (manifest.schema !== 1) errors.push(`Unsupported manifest schema: ${manifest.schema}`)
    for (const key of ['player.js', 'player_bg.wasm']) {
      const entry = manifest.files?.[key]
      if (!entry) {
        errors.push(`Manifest missing file entry '${key}'`)
      } else {
        if (!Number.isSafeInteger(entry.bytes) || entry.bytes <= 0) errors.push(`Invalid byte size for '${key}'`)
        if (typeof entry.sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(entry.sha256)) errors.push(`Invalid sha256 digest for '${key}'`)
      }
    }
  }
  const result = { ok: errors.length === 0, errors }
  if (strict && !result.ok) {
    throw new Error('Delivery manifest verification failed: ' + errors.join('; '))
  }
  return result
}

/**
 * Run the full delivery proof over `player_bg.wasm`, `player.js`, and optional `manifest.json`.
 */
export function verifyDelivery({ wasm, playerModule = null, playerSource = null, manifest = null, requireStripped = false, strict = false } = {}) {
  const wasmProof = wasm ? verifyWasmBinary(wasm, { requireStripped }) : { ok: true, errors: [] }
  const glueProof = (playerModule || playerSource !== null)
    ? verifyPlayerGlue({ module: playerModule, source: playerSource })
    : { ok: true, errors: [] }
  const manifestProof = manifest ? verifyDeliveryManifest(manifest) : { ok: true, errors: [] }
  const errors = [...wasmProof.errors, ...glueProof.errors, ...manifestProof.errors]
  const result = {
    ok: errors.length === 0,
    errors,
    wasm: wasmProof,
    glue: glueProof,
    manifest: manifestProof,
  }
  if (strict && !result.ok) {
    throw new Error('Venom web delivery proof failed: ' + errors.join('; '))
  }
  return result
}
