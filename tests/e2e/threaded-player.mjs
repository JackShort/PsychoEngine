// The atomics-enabled player's real game, detached simulation and draw workers.
// Usage: PE_WEB_THREADS=1 scripts/wasm.sh web && node tests/e2e/threaded-player.mjs
import assert from 'node:assert/strict'
import {resolve} from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'
import {startThreaded} from '../runtime/threaded.mjs'
import {jointedCrowd} from '../fixtures/jointed-crowd.mjs'

const {player, cpu, word, until, close} = await startThreaded(resolve(process.argv[2] || 'target/client-threaded'), {crew:7})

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

async function exercise(actors, emitters) {
  const world = project(actors, emitters)
  const game = new player.Game(world, new Uint8Array())
  const serial = new player.Game(world, new Uint8Array())
  const pending = new player.PendingTick()
  const first = word('lent')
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
    const helped = word('lent') - first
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

// Groups of bodies that touch nothing else are solved side by side. However many threads do it, every
// tick ends in the same bits, also when the number changes while the game runs.
async function crowd(people, ticks) {
  const world = JSON.stringify(jointedCrowd(people))
  const games = [1, 2, 4, 8, 0].map(threads => ({threads, game:new player.Game(world, new Uint8Array()), pending:new player.PendingTick(), crewed:0}))
  try {
    for (let tick = 0; tick < ticks; tick += 4) {
      for (const g of games) {
        player.pe_crew_limit(g.threads || [1, 8, 3, 2][tick / 4 % 4])
        const before = word('crewed')
        assert.equal(g.pending.start(g.game, 4), true)
        await until(() => word('read') === word('write'), 'four ticks of the crowd')
        assert.equal(g.pending.advance_live(g.game, 4), tick + 4)
        g.crewed += word('crewed') - before
      }
      for (const g of games) assert.equal(g.game.digest(), games[0].game.digest(), `${g.threads} threads, tick ${tick + 4}`)
    }
    assert.equal(games[0].crewed, 0)
    for (const g of games.slice(1)) assert.ok(g.crewed > ticks, `the crew took part with ${g.threads} threads: ${g.crewed}`)
    console.log(JSON.stringify({people, ticks, crewed:games.map(g => g.crewed), digest:games[0].game.digest()}))
  } finally {
    player.pe_crew_limit(0)
    for (const g of games) { g.pending.free(); g.game.free() }
  }
}

try {
  // Without a crew, as on a computer with few cores, idle draw workers help the simulation
  player.pe_crew_limit(1)
  await exercise(1024, 1024)
  await exercise(3072, 0)
  await crowd(40, 48)
  await until(() => word('retired') >= 16, 'snapshot retirement')
} finally {
  await close()
}
