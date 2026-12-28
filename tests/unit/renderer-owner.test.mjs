// Test the real player handle table. The device only supplies capabilities,
// since these sessions do not submit commands to a graphics queue.
import '../runtime/display-player.mjs'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import {
  ABI_VERSION,
  CameraController,
  Game,
  HEADER_WORDS,
  OP,
  Renderer,
  SoundBank,
  SoundProbe,
  createGpuDriver,
  initSync,
} from '../../web/player.mjs'

const module = new WebAssembly.Module(readFileSync(new URL('../../target/client/player_bg.wasm', import.meta.url)))
const device = () => ({ limits: { maxTextureArrayLayers: 72, maxStorageBufferBindingSize: 33554432 }, features: new Set() })
const open = () => Renderer.connect(null, 12, 4, { device: device(), preferredFormat: 'rgba8unorm' })
const minimalWorld = JSON.stringify({
  game: {
    schema: 1, id: 'owner', name: 'Owner', rules: 'game', scene: 'main', seed: 1,
    terrain: { form: 'flat', water: 'dry' }, environment: {},
    play: { state: {}, controls: { move: false, actions: [] } },
  },
  scene: {
    schema: 1, scene: 'main', entities: [
      { id: 'eye', name: 'Eye', components: { Transform: { translation: [0, 2, 6] }, Camera: { target: [0, 1, 0], fov: 50 } } },
    ],
  },
  scripts: { game: '' }, assets: {},
})
const probeConfig = JSON.stringify({
  graphs: { hum: { continuous: true, nodes: [{ id: 'n', type: 'oscillator', hz: 330 }] } },
  graphMix: { zones: [], spatial: { occlusion: {} } },
})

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

test('CameraController routes solve and free through its owning Wasm instance', () => {
  const prior = initSync({module}).exports
  const stale = new CameraController(null, null)
  const first = stale._handle
  const active = initSync({module}).exports
  const current = new CameraController(null, null)
  const second = current._handle
  try {
    assert.equal(first, second)
    assert.throws(() => stale.solve(null, null, '{}'), /previous Wasm instance/)
    // Disposing the stale controller must close handle in `prior`, never `active`.
    stale.free()
    stale.free()
    assert.equal(prior.pe_arm_close(first), 0)
    // Current controller in `active` remains intact and usable until closed explicitly.
    const solved = current.solve(null, null, JSON.stringify({
      eye: [0, 2, 6], target: [0, 1, 0], fov: 50, arm: { radius: 0.25, padding: 0.12, minimum: 0.5 },
    }))
    assert.equal(typeof solved, 'string')
  } finally {
    stale.free()
    current.free()
  }
  assert.equal(active.pe_arm_close(second), 0)
})

test('SoundProbe routes measure, measureEvents, jump, and free through its owning Wasm instance', () => {
  const prior = initSync({module}).exports
  const stale = SoundProbe.open(probeConfig)
  assert.ok(stale, 'expected SoundProbe to open')
  const first = stale._handle
  const active = initSync({module}).exports
  const current = SoundProbe.open(probeConfig)
  assert.ok(current, 'expected second SoundProbe to open')
  const second = current._handle
  const game = new Game(minimalWorld, new Uint8Array())
  try {
    assert.equal(first, second)
    assert.throws(() => stale.measure(game, 0, 0, 0, '[]'), /previous Wasm instance/)
    assert.throws(() => stale.measureEvents(game, '[]'), /previous Wasm instance/)
    assert.throws(() => stale.jump(), /previous Wasm instance/)
    // Freeing stale probe releases its handle in `prior` without touching `active`.
    stale.free()
    stale.free()
    assert.equal(prior.pe_sound_probe_close(first), 0)
    // Current probe in `active` stays live and usable.
    current.jump()
    assert.deepEqual(JSON.parse(current.measure(game, 0, 0, 0, '[]')), [])
  } finally {
    stale.free()
    current.free()
    game.free()
  }
  assert.equal(active.pe_sound_probe_close(second), 0)
})

test('Game, Replay, and SoundBank free stale handles on their owning Wasm instance without leaking or closing active handles', () => {
  const prior = initSync({module}).exports
  const staleGame = new Game(minimalWorld, new Uint8Array())
  const firstGame = staleGame._handle
  staleGame.advance(2)
  const record = staleGame.save()
  const staleReplay = staleGame.beginSave(record)
  const firstReplay = staleReplay._replayHandle
  const staleSound = new SoundBank('{}')
  const firstSound = staleSound._handle

  const active = initSync({module}).exports
  const curGame = new Game(minimalWorld, new Uint8Array())
  const secondGame = curGame._handle
  curGame.advance(2)
  const curReplay = curGame.beginSave(curGame.save())
  const secondReplay = curReplay._replayHandle
  const curSound = new SoundBank('{}')
  const secondSound = curSound._handle

  try {
    assert.equal(firstGame, secondGame)
    assert.equal(firstReplay, secondReplay)
    assert.equal(firstSound, secondSound)

    assert.throws(() => staleGame.tick(), /previous Wasm instance/)
    assert.throws(() => staleReplay.advance(1), /previous Wasm instance/)
    assert.throws(() => staleReplay.tick(), /previous Wasm instance/)
    assert.throws(() => staleSound.inspect(), /previous Wasm instance/)

    // Stale free() must release the handle inside `prior` (preventing leaks)
    // while leaving `active`'s same-numbered handles completely intact.
    staleReplay.free()
    staleReplay.free()
    staleGame.free()
    staleGame.free()
    staleSound.free()
    staleSound.free()

    assert.equal(prior.pe_game_replay_close(firstReplay), 0)
    assert.equal(prior.pe_game_close(firstGame), 0)
    assert.equal(prior.pe_sound_close(firstSound), 0)

    assert.equal(curGame.tick(), 2)
    assert.equal(typeof curReplay.advance(1), 'boolean')
    assert.equal(typeof curSound.inspect(), 'string')
  } finally {
    staleReplay.free()
    staleGame.free()
    staleSound.free()
    curReplay.free()
    curGame.free()
    curSound.free()
  }

  assert.equal(active.pe_game_replay_close(secondReplay), 0)
  assert.equal(active.pe_game_close(secondGame), 0)
  assert.equal(active.pe_sound_close(secondSound), 0)
})

test('createGpuDriver uses zero-copy ArrayBuffer views for buffer/texture uploads when memory is non-shared', () => {
  const instance = initSync({module})
  const e = instance.exports
  const writes = []
  const fakeDevice = {
    features: new Set(),
    createBuffer(desc) { return { ...desc, destroy() {} } },
    createTexture(desc) { return { ...desc, destroy() {} } },
    queue: {
      writeBuffer(_buf, dstOff, data, payOff, len) {
        writes.push({ kind: 'buffer', dstOff, data, payOff, len })
      },
      writeTexture(_dst, data) {
        writes.push({ kind: 'texture', data })
      },
    },
  }
  const cmds = new Uint32Array([
    (6 << 16) | OP.CREATE_BUFFER, 1, 16, 0x80, 0, 0,
    (5 << 16) | OP.WRITE_BUFFER, 1, 0, 0, 8,
    (9 << 16) | OP.CREATE_TEXTURE, 2, 1, 1, 1, 1, 1, 4, 0x10,
    (10 << 16) | OP.WRITE_TEXTURE, 2, 0, 0, 0, 1, 1, 256, 8, 4,
  ])
  const payload = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
  const origCmds = e.pe_gpu_read_cmds
  const origPay = e.pe_gpu_read_payload
  const patched = {
    ...e,
    pe_gpu_read_cmds(_h, ptr, cap) {
      assert.ok(cap >= cmds.length)
      new Uint32Array(e.memory.buffer, ptr, cmds.length).set(cmds)
      return cmds.length
    },
    pe_gpu_read_payload(_h, ptr, cap) {
      assert.ok(cap >= payload.length)
      new Uint8Array(e.memory.buffer, ptr, payload.length).set(payload)
      return payload.length
    },
  }
  instance.exports = patched
  const driver = createGpuDriver(fakeDevice)
  try {
    new Uint32Array(e.memory.buffer, driver.headerPtr(), HEADER_WORDS).set([
      ABI_VERSION, cmds.length, payload.length, 4,
    ])
    const res = driver.replaySessionHeader(1n)
    assert.equal(res.ok, true)
    assert.equal(writes.length, 2)
    assert.equal(writes[0].kind, 'buffer')
    assert.equal(writes[0].data.buffer, e.memory.buffer)
    assert.equal(writes[1].kind, 'texture')
    assert.equal(writes[1].data.buffer, e.memory.buffer)
    assert.deepEqual([...writes[1].data], [9, 10, 11, 12])
  } finally {
    driver.close()
    instance.exports = { ...e, pe_gpu_read_cmds: origCmds, pe_gpu_read_payload: origPay }
  }
})

test('createGpuDriver copies upload payload to a non-shared ArrayBuffer when linear memory is a SharedArrayBuffer', () => {
  const instance = initSync({module})
  const e = instance.exports
  const sharedBuf = new SharedArrayBuffer(256 * 1024)
  let bump = 1024
  const writes = []
  const fakeDevice = {
    features: new Set(),
    createBuffer(desc) { return { ...desc, destroy() {} } },
    createTexture(desc) { return { ...desc, destroy() {} } },
    queue: {
      writeBuffer(_buf, dstOff, data, payOff, len) {
        assert.equal(data.buffer instanceof SharedArrayBuffer, false)
        writes.push({ kind: 'buffer', bytes: [...data.subarray(payOff, payOff + len)] })
      },
      writeTexture(_dst, data) {
        assert.equal(data.buffer instanceof SharedArrayBuffer, false)
        writes.push({ kind: 'texture', bytes: [...data] })
      },
    },
  }
  const cmds = new Uint32Array([
    (6 << 16) | OP.CREATE_BUFFER, 1, 16, 0x80, 0, 0,
    (5 << 16) | OP.WRITE_BUFFER, 1, 0, 0, 4,
    (9 << 16) | OP.CREATE_TEXTURE, 2, 1, 1, 1, 1, 1, 4, 0x10,
    (10 << 16) | OP.WRITE_TEXTURE, 2, 0, 0, 0, 1, 1, 256, 4, 4,
  ])
  const payload = new Uint8Array([21, 22, 23, 24, 31, 32, 33, 34])
  const origExports = instance.exports
  instance.exports = {
    ...e,
    memory: { buffer: sharedBuf },
    blood_alloc(n, align = 16) {
      const a = Math.max(16, align | 0)
      bump = (bump + a - 1) & ~(a - 1)
      const ptr = bump
      bump += Math.max(16, n | 0)
      return ptr
    },
    blood_free() {},
    pe_gpu_query_layout(_avail, ptr) {
      new Uint32Array(sharedBuf, ptr, 6).set([0, 0, 0, 0, 0, 8])
      return 1
    },
    pe_gpu_read_cmds(_h, ptr, cap) {
      assert.ok(cap >= cmds.length)
      new Uint32Array(sharedBuf, ptr, cmds.length).set(cmds)
      return cmds.length
    },
    pe_gpu_prepare_packets(_ptr, words) { return words },
    pe_gpu_read_payload(_h, ptr, cap) {
      assert.ok(cap >= payload.length)
      new Uint8Array(sharedBuf, ptr, payload.length).set(payload)
      return payload.length
    },
  }
  const driver = createGpuDriver(fakeDevice)
  try {
    new Uint32Array(sharedBuf, driver.headerPtr(), HEADER_WORDS).set([
      ABI_VERSION, cmds.length, payload.length, 4,
    ])
    assert.equal(driver.replaySessionHeader(1n).ok, true)
    assert.deepEqual(writes, [
      { kind: 'buffer', bytes: [21, 22, 23, 24] },
      { kind: 'texture', bytes: [31, 32, 33, 34] },
    ])
  } finally {
    driver.close()
    instance.exports = origExports
  }
})
