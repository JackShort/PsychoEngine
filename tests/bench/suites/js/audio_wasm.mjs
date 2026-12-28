// Subsystem 09: Audio — Wasm SoundBank spatial HRTF, Doppler, convolution reverb,
// FLAC streaming, and live worklet streamBuses benchmark with pinned digest parity.
// Usage: node audio_wasm.mjs <client_dir> <spatial_fixture_json> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'

const [clientDir, fixturePath, ...flags] = process.argv.slice(2)
const quick = flags.includes('--quick')
const mixIters = quick ? 4 : 12
const streamIters = quick ? 6 : 20
const area6Iters = quick ? 3 : 8

const fixture = JSON.parse(readFileSync(resolve(fixturePath), 'utf8'))
const { config, mix, digest, stream, area6 } = fixture

const playerMod = await import(pathToFileURL(resolve(clientDir, 'player.js')).href)
const wasmBytes = readFileSync(resolve(clientDir, 'player_bg.wasm'))
const wasmModule = new WebAssembly.Module(wasmBytes)
const initRes = playerMod.initSync({ module: wasmModule })
const e = initRes?.exports ?? initRes
const memBytes = () => e.memory.buffer.byteLength

const fnv1a = chunks => {
  let h = 0xcbf29ce484222325n
  for (const pcm of chunks) {
    for (const b of new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength)) {
      h = ((h ^ BigInt(b)) * 0x100000001b3n) & 0xffffffffffffffffn
    }
  }
  return h.toString(16).padStart(16, '0')
}

const buildWav = (frames, taps) => {
  const dataBytes = frames * 4
  const buf = new ArrayBuffer(44 + dataBytes)
  const dv = new DataView(buf)
  const u8 = new Uint8Array(buf)
  u8.set(Buffer.from('RIFF'), 0)
  dv.setUint32(4, 36 + dataBytes, true)
  u8.set(Buffer.from('WAVEfmt '), 8)
  dv.setUint32(16, 16, true)
  dv.setUint16(20, 1, true)
  dv.setUint16(22, 2, true)
  dv.setUint32(24, 48000, true)
  dv.setUint32(28, 48000 * 4, true)
  dv.setUint16(32, 4, true)
  dv.setUint16(34, 16, true)
  u8.set(Buffer.from('data'), 36)
  dv.setUint32(40, dataBytes, true)
  for (const [idx, l, r] of taps) {
    dv.setInt16(44 + idx * 4, l, true)
    dv.setInt16(44 + idx * 4 + 2, r, true)
  }
  return u8
}

const pct = (arr, q) => {
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1))]
}

const memInitial = memBytes()
let totalBytesCopied = 0
const mixSamplesMs = []
const streamSamplesMs = []
const area6MixMs = []
const area6StreamMs = []
let mixDigest = ''
let effectsDigest = ''
let streamFnv = ''
let area6MixDigest = ''
let area6StreamFnv = ''

const configJson = JSON.stringify(config)
const mixFullJson = JSON.stringify({ ...mix, stem: null })
const mixFxJson = JSON.stringify({ ...mix, stem: 'effects' })
const streamEventsJson = JSON.stringify(stream.events)

const bank = new playerMod.SoundBank(configJson)
const memOpened = memBytes()
try {
  // Warmup once
  const warmPcm = bank.mix(mixFullJson)
  assert.equal(warmPcm.length, mix.samples * 2)
  const warmReport = JSON.parse(bank.report())
  assert.equal(warmReport.digest, digest.mix, 'spatial mix digest mismatch vs pinned golden')
  mixDigest = warmReport.digest

  const fxPcm = bank.mix(mixFxJson)
  assert.equal(fxPcm.length, mix.samples * 2)
  const fxReport = JSON.parse(bank.report())
  assert.equal(fxReport.digest, digest.effects, 'effects stem digest mismatch')
  effectsDigest = fxReport.digest

  const memWarmed = memBytes()

  for (let i = 0; i < mixIters; i++) {
    const t0 = performance.now()
    const pcm = bank.mix(mixFullJson)
    const dt = performance.now() - t0
    mixSamplesMs.push(dt)
    totalBytesCopied += pcm.byteLength
    const rep = JSON.parse(bank.report())
    assert.equal(rep.digest, mixDigest)
  }

  for (let i = 0; i < streamIters; i++) {
    bank.resetStream()
    let first = streamEventsJson
    const chunks = []
    const t0 = performance.now()
    for (const n of stream.packets) {
      const pcm = bank.streamBuses(first, n)
      first = ''
      totalBytesCopied += pcm.byteLength
      chunks.push(pcm)
    }
    streamSamplesMs.push(performance.now() - t0)
    const h = fnv1a(chunks)
    assert.equal(h, stream.fnv, 'streamBuses FNV-1a mismatch')
    streamFnv = h
  }

  // Area 6: FLAC streaming decode + partitioned convolution reverb + zone crossfade
  const flacBytes = new Uint8Array(Buffer.from(area6.flacHex, 'hex'))
  const irBytes = buildWav(area6.ir.frames, area6.ir.taps)
  const a6 = new playerMod.SoundBank(JSON.stringify(area6.config))
  try {
    a6.bindSample('clip_flac', flacBytes)
    a6.bindSample('ir_wav', irBytes)
    totalBytesCopied += flacBytes.byteLength + irBytes.byteLength
    const a6MixJson = JSON.stringify(area6.mix)
    const a6EventsJson = JSON.stringify(area6.stream.events)

    // Warmup
    a6.mix(a6MixJson)
    const a6Warm = JSON.parse(a6.report())
    assert.equal(a6Warm.digest, area6.digest.mix, 'area6 mix digest mismatch')
    area6MixDigest = a6Warm.digest

    for (let i = 0; i < area6Iters; i++) {
      const t0 = performance.now()
      const pcm = a6.mix(a6MixJson)
      area6MixMs.push(performance.now() - t0)
      totalBytesCopied += pcm.byteLength
      assert.equal(JSON.parse(a6.report()).digest, area6MixDigest)
    }

    for (let i = 0; i < area6Iters; i++) {
      a6.resetStream()
      let first = a6EventsJson
      const chunks = []
      const t0 = performance.now()
      for (const n of area6.stream.packets) {
        const block = a6.streamBuses(first, n)
        first = ''
        totalBytesCopied += block.byteLength
        chunks.push(block)
      }
      area6StreamMs.push(performance.now() - t0)
      const h = fnv1a(chunks)
      assert.equal(h, area6.stream.fnv, 'area6 stream FNV-1a mismatch')
      area6StreamFnv = h
    }
  } finally {
    a6.free()
  }

  const memFinal = memBytes()
  const mixAudioMs = (mix.samples / 48000) * 1000
  const mixP50 = pct(mixSamplesMs, 0.5)
  console.log(JSON.stringify({
    wasmSha256: createHash('sha256').update(wasmBytes).digest('hex'),
    mixP50Ms: mixP50,
    mixP95Ms: pct(mixSamplesMs, 0.95),
    mixRealtimeFactor: mixAudioMs / mixP50,
    streamP50Ms: pct(streamSamplesMs, 0.5),
    streamP95Ms: pct(streamSamplesMs, 0.95),
    area6MixP50Ms: pct(area6MixMs, 0.5),
    area6StreamP50Ms: pct(area6StreamMs, 0.5),
    bytesCopied: totalBytesCopied,
    memoryBytes: {
      initial: memInitial,
      opened: memOpened,
      warmed: memWarmed,
      final: memFinal,
    },
    digests: {
      spatial_mix: mixDigest,
      effects_stem: effectsDigest,
      stream_fnv1a: streamFnv,
      area6_mix: area6MixDigest,
      area6_stream_fnv1a: area6StreamFnv,
    },
  }))
} finally {
  bank.free()
}
