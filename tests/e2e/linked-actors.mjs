// The linked game must work from the published module with no compiler.
import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [app, work] = process.argv.slice(2)
const file = name => readFileSync(join(app, name))
const { initSync, Game } = await import(pathToFileURL(join(app, 'player.js')))
const module = new WebAssembly.Module(file('player_bg.wasm'))
assert.deepEqual(WebAssembly.Module.imports(module), [])
const { exports: worker } = initSync({module})
const world = file('world.json').toString(), source = file('orders.venom')
const scene = JSON.parse(world).scene
assert.equal(scene.entities.length, 24265)
assert.equal(scene.entities.find(x => x.id === 'mothership').components.Driver.receive, false)
const open = () => new Game(world, source)
const game = open()
const inspect = (player, tick) => {
  const s = JSON.parse(player.playState())
  assert.equal(s.tick, tick)
  if (tick) {
    assert.equal(s.receivers, 3)
    assert.equal(s.audience, '/alpha/camera/zulu')
    assert.ok(s.components && s.valid)
    assert.deepEqual(s.origin, tick === 1 ? [1,2,3] : tick <= 4 ? [4,5,6] : [8,9,10])
    assert.equal(s.stale, tick >= 3)
    assert.equal(s.revived, tick >= 4)
  }
  return s
}
inspect(game, 0)
// A discarded row must leave every actor, binding and private field alone.
const job=worker.pe_tick_begin(game._handle)
const packet=worker.pe_tick_record(game._handle,1)
assert.ok(job && packet && worker.pe_tick_calculate(job,packet))
worker.pe_tick_drop(packet)
worker.pe_tick_close(job)
inspect(game, 0)
const steps = [], checkpoints = [game.digest()]
for (let tick = 1; tick <= 6; tick++) {
  // Alternate accepted checkpoints and ordinary owner ticks so that the
  // following script can observe each change in either direction.
  if(tick%2){
    const job=worker.pe_tick_begin(game._handle)
    const row=worker.pe_tick_record(game._handle,tick)
    assert.ok(job && row && worker.pe_tick_calculate(job,row))
    assert.equal(worker.pe_tick_publish(game._handle,row),1)
    worker.pe_tick_close(job)
  }else game.advance(1)
  steps.push(inspect(game, tick))
  checkpoints.push(game.digest())
}
const recording = JSON.parse(game.save()), digest = game.digest()
for (const tick of [0, 1, 3, 6]) {
  game.seek(tick)
  assert.equal(game.digest(), checkpoints[tick])
  const state = inspect(game, tick)
  if (tick) assert.deepEqual(state, steps[tick-1])
}
assert.equal(game.digest(), digest)
const reloaded = open()
reloaded.restore(recording)
assert.equal(reloaded.digest(), digest)
assert.deepEqual(inspect(reloaded, 6), steps.at(-1))
writeFileSync(join(work, 'route.json'), JSON.stringify({
  id:'silent', seed:recording.seed, seat:recording.seat, ticks:recording.ticks, recording
}))
writeFileSync(join(work, 'browser.json'), JSON.stringify({digest, recording, steps, checkpoints}))
console.log('Linked actor lookup, components, audience, movement, lifetime, seek and reload passed', digest)
