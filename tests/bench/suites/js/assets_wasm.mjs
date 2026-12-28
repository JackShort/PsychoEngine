// Subsystem 10: Asset Processing — Wasm GPU block compression (BC7 / ETC2 / ASTC)
// + virtual tile / background preparation throughput, bytes copied & SHA-256 parity.
// Usage: node assets_wasm.mjs <client_dir> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [clientDir, ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const edge = quick ? 128 : 256
const repeats = quick ? 3 : 8

const playerMod = await import(pathToFileURL(resolve(clientDir, 'player.js')).href)
const wasmBytes = readFileSync(resolve(clientDir, 'player_bg.wasm'))
const initRes = playerMod.initSync({ module: new WebAssembly.Module(wasmBytes) })
const e = initRes?.exports ?? initRes
const memBytes = () => e.memory.buffer.byteLength
const sha = buf => createHash('sha256').update(buf).digest('hex')
const pct = (arr, q) => {
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1))]
}

// Deterministic synthetic RGBA8 PBR-like tile (rich gradients, high-frequency edges, alpha)
const rgba = new Uint8Array(edge * edge * 4)
for (let y = 0; y < edge; y++) {
  for (let x = 0; x < edge; x++) {
    const idx = (y * edge + x) * 4
    const checker = ((x >> 4) ^ (y >> 4)) & 1
    const gridLine = (x % 16 === 0 || y % 16 === 0) ? 1 : 0
    const r = gridLine ? 24 : ((x * 251 + y * 13 + checker * 90) & 255)
    const g = gridLine ? 24 : ((y * 239 + x * 29 + (1 - checker) * 70) & 255)
    const b = gridLine ? 24 : (((x * 3 ^ y * 5) + 80) & 255)
    const a = ((x + y) & 7) === 0 ? 180 : 255
    rgba[idx] = r
    rgba[idx + 1] = g
    rgba[idx + 2] = b
    rgba[idx + 3] = a
  }
}

const memInitial = memBytes()
const formats = ['bc7', 'etc2', 'astc']
const perFormat = {}
const digests = { input_rgba: sha(rgba) }
let totalBytesCopied = 0

for (const fmt of formats) {
  // Warmup
  const first = playerMod.encode_blocks(fmt, rgba, edge, edge)
  assert.ok(first.byteLength > 0, `${fmt} produced empty output`)
  const refHash = sha(first)
  digests[`encode_${fmt}`] = refHash

  const samplesMs = []
  for (let i = 0; i < repeats; i++) {
    const t0 = performance.now()
    const out = playerMod.encode_blocks(fmt, rgba, edge, edge)
    samplesMs.push(performance.now() - t0)
    assert.equal(sha(out), refHash, `${fmt} non-deterministic block output`)
    totalBytesCopied += rgba.byteLength + out.byteLength
  }
  const p50 = pct(samplesMs, 0.5)
  const mpix = (edge * edge) / 1e6
  perFormat[fmt] = {
    p50Ms: p50,
    p95Ms: pct(samplesMs, 0.95),
    outputBytes: first.byteLength,
    compressionRatio: rgba.byteLength / first.byteLength,
    mpixPerSec: mpix / (p50 / 1000),
  }
}

const memFinal = memBytes()
const totalEncodeP50Ms = formats.reduce((acc, f) => acc + perFormat[f].p50Ms, 0)

console.log(JSON.stringify({
  wasmSha256: sha(wasmBytes),
  edge,
  inputBytes: rgba.byteLength,
  totalEncodeP50Ms,
  perFormat,
  bytesCopied: totalBytesCopied,
  memoryBytes: {
    initial: memInitial,
    final: memFinal,
  },
  digests,
}))
