// Test the real player handle table. The device only supplies capabilities,
// since these sessions do not submit commands to a graphics queue.
import '../runtime/display-player.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { initSync, Renderer } from '../../target/client/player.js'

const module = new WebAssembly.Module(readFileSync(new URL('../../target/client/player_bg.wasm', import.meta.url)))
const device = () => ({ limits: { maxTextureArrayLayers: 72, maxStorageBufferBindingSize: 33554432 }, features: new Set() })
const open = () => Renderer.connect(null, 12, 4, { device: device(), preferredFormat: 'rgba8unorm' })

test('a stale renderer cannot report on or release a reused session in a new module', async () => {
  const prior = initSync({module}).exports
  const stale = await open()
  const first = stale._handle
  const active = initSync({module}).exports
  const current = await open()
  const second = current._handle
  try {
    assert.equal(first, second)
    assert.throws(() => stale.report(), /previous Wasm instance/)
    assert.throws(() => stale._handle, /previous Wasm instance/)
    stale.free()
    stale.free()
    assert.equal(prior.pe_gpu_cmd_stream_blake3(first, 0, 0), 0)
    assert.equal(active.pe_gpu_cmd_stream_blake3(second, 0, 0), 64)
    assert.deepEqual(JSON.parse(current.report()).display, [12, 4])
  } finally {
    stale.free()
    current.free()
  }
  assert.equal(active.pe_gpu_cmd_stream_blake3(second, 0, 0), 0)
})

test('a module switch during device admission releases the newly acquired device', async () => {
  initSync({module})
  const original = Object.getOwnPropertyDescriptor(globalThis, 'navigator')
  let releases = 0
  const adapter = {
    ...device(),
    async requestDevice() {
      initSync({module})
      return { ...device(), destroy() { releases++ } }
    },
  }
  try {
    const gpu = { async requestAdapter() { return adapter } }
    Object.defineProperty(globalThis, 'navigator', { value: { gpu }, configurable: true })
    await assert.rejects(Renderer.connect(null, 12, 4, { preferredFormat: 'rgba8unorm' }), /previous Wasm instance/)
    assert.equal(releases, 1)
  } finally {
    if (original) Object.defineProperty(globalThis, 'navigator', original)
    else delete globalThis.navigator
  }
})

test('planar drawing forwards the supplied alpha to the compiled UI on every draw', () => {
  initSync({module})
  const renderer = new Renderer(0n, null, null, { mode: 'planar' })
  // Stop at the UI bridge. The planar browser fixture covers actual submission.
  const sampled = new Error('sampled')
  renderer._flushInterfaceFrame = () => { throw sampled }
  const game = { _handle: 1n }
  for (const [options, expected] of [
    [{ alpha: 0 }, 0],
    ['{"alpha":0.375}', 0.375],
    [{}, undefined],
    ['{"alpha":1}', 1],
    [undefined, undefined],
  ]) {
    assert.throws(() => renderer.draw(game, options), error => error === sampled)
    assert.equal(renderer._uiAlpha, expected)
  }
})
