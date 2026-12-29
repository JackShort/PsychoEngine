// Subsystem 14: Multithreading — Wasm threaded player (target/client-threaded)
// serial vs PendingTick detached simulation + draw helper worker threads.
// Adapted from tests/e2e/threaded-player.mjs with high-resolution timing.
// Usage: node threading_wasm.mjs <threaded_client_dir> <orders_name> [--quick]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'
import { Worker, isMainThread, workerData } from 'node:worker_threads'
import { setTimeout as delay } from 'node:timers/promises'

const root = workerData?.root ?? resolve(process.argv[2] || 'target/client-threaded')
const ordersName = workerData?.ordersName ?? (process.argv[3] || 'orders.venom')
const quick = workerData?.quick ?? process.argv.slice(2).includes('--quick')

const player = await import(pathToFileURL(resolve(root, 'player.js')).href)
const wasmBytes = workerData?.wasmBytes ?? readFileSync(resolve(root, 'player_bg.wasm'))
const module = workerData?.module ?? new WebAssembly.Module(wasmBytes)
const initRes = player.initSync({ module, memory: workerData?.memory, thread: workerData?.thread })
const memory = initRes?.memory ?? workerData?.memory
const e = initRes?.exports ?? initRes
const hasThreadControl = typeof e.pe_thread_control === 'function'
const cpu = hasThreadControl ? new Int32Array(memory.buffer, e.pe_thread_control(), 192) : null

if (!isMainThread) {
  if (workerData.role === 4) player.pe_discard_run()
  else if (workerData.role === 2) player.pe_prepare_run()
  else player.pe_cpu_run()
  process.exit(0)
}

const sha = data => createHash('sha256').update(data).digest('hex')
const pct = (arr, q) => {
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * q) - 1))]
}
const ordersPath = resolve(ordersName)
const orders = existsSync(ordersPath) ? readFileSync(ordersPath) : new Uint8Array()

function makeProject(actors, emitters) {
  const entities = [{
    id: 'eye',
    name: 'Eye',
    components: {
      Transform: { translation: [0, 2, 6] },
      Camera: { target: [0, 2, 0], fov: 45 },
    },
  }]
  for (let i = 0; i < actors; i++) {
    const id = 'actor' + i.toString().padStart(5, '0')
    const components = { Transform: { translation: [i % 11, 0, i % 19] }, Driver: {} }
    if (i < emitters) {
      components.Emitter = {
        kind: 'smoke',
        color: '#8099dd',
        rate: 60 + (i % 30),
        simulation: { space: 'world', lifetime: 1, capacity: 64 },
      }
    }
    entities.push({ id, name: id, components })
  }
  return JSON.stringify({
    game: {
      schema: 1,
      id: 'bench_thread',
      name: 'Threaded Bench',
      scene: 'main',
      seed: 1,
      tickLimit: 20000,
      terrain: { form: 'flat', water: 'dry' },
      environment: {},
      rules: 'game',
      play: { state: {}, sdk: { version: 1 }, controls: { move: false, actions: [] } },
    },
    scene: { schema: 1, scene: 'main', entities },
    scripts: { game: '' },
    assets: {},
  })
}

async function until(done, label, ms = 30000) {
  const end = performance.now() + ms
  while (!done()) {
    if (performance.now() > end) throw new Error('timed out waiting for ' + label)
    await delay(1)
  }
}

async function measureWorkload(actors, emitters, batches) {
  const world = makeProject(actors, emitters)
  const serial = new player.Game(world, orders)
  const game = new player.Game(world, orders)
  const pending = new player.PendingTick()
  const helpedBefore = cpu ? Atomics.load(cpu, 5) : 0
  const computedBefore = cpu ? Atomics.load(cpu, 10) : 0
  const retiredBefore = cpu ? Atomics.load(cpu, 74) : 0
  const serialBatchMs = []
  const threadedBatchMs = []
  const publishMs = []
  try {
    assert.equal(game.digest(), serial.digest())
    // Measure serial baseline over batches * 4 ticks
    for (let b = 0; b < batches; b++) {
      const t0 = performance.now()
      for (let k = 0; k < 4; k++) serial.advance(1)
      serialBatchMs.push(performance.now() - t0)
    }
    const expectedDigest = serial.digest()

    // Measure threaded lookahead + publish over identical batches * 4 ticks
    for (let b = 0; b < batches; b++) {
      const targetTick = (b + 1) * 4
      const targetDone = computedBefore + targetTick
      const t0 = performance.now()
      assert.equal(pending.start(game, 4), true)
      if (cpu) {
        const deadline = performance.now() + 30000
        while (Atomics.load(cpu, 10) < targetDone) {
          if (performance.now() > deadline) throw new Error('timed out waiting for threaded batch ' + b)
          await new Promise(r => setImmediate(r))
        }
        const tPub = performance.now()
        for (let k = 0; k < 4; k++) {
          pending.advance_live(game, 1)
        }
        const now = performance.now()
        publishMs.push((now - tPub) / 4)
        threadedBatchMs.push(now - t0)
      } else {
        const deadline = performance.now() + 30000
        let pubAcc = 0
        while (game.tick() < targetTick) {
          if (performance.now() > deadline) throw new Error('timed out waiting for threaded batch ' + b)
          const tp0 = performance.now()
          const paid = pending.advance_live(game, targetTick - game.tick())
          if (paid > 0) pubAcc += performance.now() - tp0
          else await new Promise(r => setImmediate(r))
        }
        const now = performance.now()
        publishMs.push(pubAcc / 4)
        threadedBatchMs.push(now - t0)
      }
    }
    assert.equal(game.tick(), batches * 4)
    assert.equal(game.digest(), expectedDigest, 'threaded simulation diverged from serial')

    const helped = cpu ? Atomics.load(cpu, 5) - helpedBefore : 0
    const computed = cpu ? Atomics.load(cpu, 10) - computedBefore : batches * 4
    const retired = cpu ? Atomics.load(cpu, 74) - retiredBefore : 0
    const serialTickP50 = pct(serialBatchMs, 0.5) / 4
    const threadedTickP50 = pct(threadedBatchMs, 0.5) / 4
    return {
      actors,
      emitters,
      ticks: batches * 4,
      serialTickP50Ms: serialTickP50,
      serialTickP95Ms: pct(serialBatchMs, 0.95) / 4,
      threadedTickP50Ms: threadedTickP50,
      threadedTickP95Ms: pct(threadedBatchMs, 0.95) / 4,
      publishTickP50Ms: pct(publishMs, 0.5),
      speedup: threadedTickP50 > 0 ? serialTickP50 / threadedTickP50 : 1.0,
      helped,
      computed,
      retired,
      worldBytes: Buffer.byteLength(world),
      digest: expectedDigest,
    }
  } finally {
    pending.stop()
    pending.free()
    serial.free()
    game.free()
  }
}

const roles = [1, 2, 2, 4]
const workers = roles.map(role => new Worker(new URL(import.meta.url), {
  workerData: {
    root,
    ordersName,
    quick,
    module,
    memory,
    role,
    thread: typeof player.pe_thread_stack === 'function' ? player.pe_thread_stack(role) : undefined,
  },
}))
const exited = workers.map(w => new Promise((ok, bad) => {
  w.on('error', bad)
  w.on('exit', code => code ? bad(new Error('worker exited ' + code)) : ok())
}))

try {
  await until(
    () => player.pe_cpu_async() && (!cpu || (Atomics.load(cpu, 1) === 2 && Atomics.load(cpu, 71))),
    'worker startup',
  )
  const memStart = memory.buffer.byteLength
  const batches = quick ? 8 : 24
  const emittersRes = await measureWorkload(1024, 1024, batches)
  const actorsRes = await measureWorkload(3072, 0, batches)
  const memEnd = memory.buffer.byteLength
  console.log(JSON.stringify({
    wasmSha256: sha(wasmBytes),
    workerCount: roles.length,
    emitters: emittersRes,
    actors: actorsRes,
    primaryThreadedTickP50Ms: emittersRes.threadedTickP50Ms,
    primarySerialTickP50Ms: emittersRes.serialTickP50Ms,
    primarySpeedup: emittersRes.speedup,
    bytesCopied: emittersRes.worldBytes + actorsRes.worldBytes,
    memoryBytes: { initial: memStart, final: memEnd },
    digests: {
      emitters_1024_digest: emittersRes.digest,
      actors_3072_digest: actorsRes.digest,
    },
  }))
} finally {
  if (cpu) {
    Atomics.store(cpu, 2, 1)
    for (const at of [0, 6, 70]) {
      Atomics.add(cpu, at, 1)
      Atomics.notify(cpu, at)
    }
  } else {
    for (const w of workers) w.terminate()
  }
  await Promise.allSettled(exited)
}
