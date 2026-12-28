// The atomics-enabled player's real game, detached simulation and draw workers.
// Usage: PE_WEB_THREADS=1 scripts/wasm.sh web && node tests/e2e/threaded-player.mjs
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {Worker, isMainThread, workerData} from 'node:worker_threads'
import {setTimeout as delay} from 'node:timers/promises'

const root = workerData?.root ?? resolve(process.argv[2] || 'target/client-threaded')
const player = await import(pathToFileURL(resolve(root, 'player.js')))
const module = workerData?.module ?? new WebAssembly.Module(readFileSync(resolve(root, 'player_bg.wasm')))
assert.deepEqual(WebAssembly.Module.imports(module), [{module:'env', name:'memory', kind:'memory'}])
const {memory, exports:e} = player.initSync({module, memory:workerData?.memory, thread:workerData?.thread})
const cpu = new Int32Array(memory.buffer, e.pe_thread_control(), 192)

function project(actors, emitters) {
  const entities = [{id:'eye', name:'Eye', components:{Transform:{translation:[0,2,6]}, Camera:{target:[0,2,0], fov:45}}}]
  for (let i = 0; i < actors; i++) {
    const id = 'actor' + i.toString().padStart(5, '0')
    const components = {Transform:{translation:[i % 11, 0, i % 19]}, Driver:{}}
    if (i < emitters) {
      components.Emitter = {kind:'smoke', color:'#8099dd', rate:60 + i % 30,
        simulation:{space:'world', lifetime:1, capacity:64}}
    }
    entities.push({id, name:id, components})
  }
  return JSON.stringify({game:{schema:1, id:'detach', name:'Detached game', scene:'main', seed:1,
    tickLimit:2000, terrain:{form:'flat', water:'dry'}, environment:{}, rules:'game',
    play:{state:{}, controls:{move:false, actions:[]}}},
    scene:{schema:1, scene:'main', entities}, scripts:{game:''}, assets:{}})
}

async function until(done, label) {
  const end = performance.now() + 30000
  while (!done()) {
    if (performance.now() > end) throw new Error('timed out waiting for ' + label + ' ' + [...cpu])
    await delay(2)
  }
}

async function exercise(actors, emitters) {
  const world = project(actors, emitters)
  const game = new player.Game(world, new Uint8Array())
  const serial = new player.Game(world, new Uint8Array())
  const pending = new player.PendingTick()
  const first = Atomics.load(cpu, 5)
  const base = Atomics.load(cpu, 10)
  try {
    assert.equal(game.digest(), serial.digest())
    for (let batch = 0; batch < 4; batch++) {
      assert.equal(pending.start(game, 4), true)
      await until(() => Atomics.load(cpu, 10) >= base + (batch + 1) * 4, 'four detached calculations')
      assert.equal(game.tick(), batch * 4)
      assert.equal(game.digest(), serial.digest())
      for (let tick = 1; tick <= 4; tick++) {
        assert.equal(pending.advance_live(game, 1), batch * 4 + tick)
        serial.advance(1)
        assert.equal(game.digest(), serial.digest())
      }
    }
    const helped = Atomics.load(cpu, 5) - first
    assert.ok(helped > 0, 'idle draw workers participated in ' + (emitters ? 'particle births' : 'pose clocks'))

    // A new run may reach the same tick without publishing through this queue.
    // Its next prediction must not be made from the retired run.
    for (const g of [game, serial]) { g.reset(9); g.advance(16) }
    assert.equal(game.tick(), 16)
    assert.equal(pending.start(game, 1), true)
    await until(() => Atomics.load(cpu, 10) >= base + 17, 'first step after reset')
    assert.equal(pending.advance_live(game, 1), 17)
    serial.advance(1)
    assert.equal(game.digest(), serial.digest())

    // A new command must invalidate a completed, stale step.
    assert.equal(pending.start(game, 3), true)
    await until(() => Atomics.load(cpu, 10) >= base + 20, 'three additional calculations')
    game.controls('{"moveX":1}')
    serial.controls('{"moveX":1}')
    pending.advance(game, 1)
    serial.advance(1)
    assert.equal(game.digest(), serial.digest())

    // Cancel repeatedly during calculation. Worker-owned snapshots may not
    // be retired from the renderer while a scoped callback still owns them.
    for (let i = 0; i < 5; i++) {
      pending.start(game, 4)
      await delay(1)
      pending.stop()
      await until(() => Atomics.load(cpu, 8) === Atomics.load(cpu, 9), 'cancelled work to drain')
    }
    assert.equal(game.digest(), serial.digest())
    assert.equal(pending.start(game, 2), true)
    const scheduled = pending.queue_live(game, '{"moveX":0}', 0)
    assert.equal(scheduled, game.tick() + 3)
    await until(() => Atomics.load(cpu, 8) === Atomics.load(cpu, 9), 'two valid prefetched steps')
    const before = game.tick()
    assert.equal(pending.publish_live(game, 4), before + 2)
    assert.equal(pending.advance(game, 1), scheduled)
    serial.advance(2)
    serial.controls('{"moveX":0}')
    serial.advance(1)
    assert.equal(game.digest(), serial.digest())
    const recorded = game.save()
    const last = game.digest()
    game.seek(0)
    game.restore(recorded)
    assert.equal(game.digest(), last)
    console.log(JSON.stringify({actors, emitters, helped, computed:Atomics.load(cpu,10)-base, digest:last}))
  } finally {
    pending.free()
    serial.free()
    game.free()
  }
}

if (!isMainThread) {
  if (workerData.thread.role === 4) player.pe_discard_run()
  else if (workerData.thread.role === 2) player.pe_prepare_run()
  else player.pe_cpu_run()
} else {
  const workers = [1, 2, 2, 4].map(role => new Worker(new URL(import.meta.url), {
    workerData:{root, module, memory, thread:player.pe_thread_stack(role)},
  }))
  const exited = workers.map(worker => new Promise((accept, reject) => {
    worker.on('error', reject)
    worker.on('exit', code => code ? reject(new Error('worker exited ' + code)) : accept())
  }))
  try {
    await until(() => player.pe_cpu_async() && Atomics.load(cpu, 1) === 2 && Atomics.load(cpu, 71), 'worker registration')
    await exercise(1024, 1024)
    await exercise(3072, 0)
    await until(() => Atomics.load(cpu,74) >= 16, 'snapshot retirement')
  } finally {
    Atomics.store(cpu, 2, 1)
    for (const at of [0, 6, 70]) { Atomics.add(cpu, at, 1); Atomics.notify(cpu, at) }
    await Promise.all(exited)
  }
  assert.equal(Atomics.load(cpu, 1), 0)
  assert.equal(player.pe_cpu_async(), false)
}
