// The linked game must work from the published module with no compiler.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { brotliCompressSync, constants } from 'node:zlib'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [app, work, native, packed] = process.argv.slice(2)
const file = name => readFileSync(join(app, name))
const { files } = JSON.parse(file('manifest.json'))
const verify = (name, data, pin) => {
  assert.equal(data.byteLength, pin.bytes, name)
  assert.equal(createHash('sha256').update(data).digest('hex'), pin.sha256, name)
  return data
}
// Build a separate compressed-only copy with an independent encoder. Leave
// the ordinary desktop export intact for the same route and checkpoints.
if (native && packed) {
  const manifest = JSON.parse(readFileSync(join(native, 'manifest.json')))
  for (const [name, pin] of Object.entries(manifest.files)) {
    assert.ok(/^[\w./-]+$/.test(name) && !name.startsWith('/') && !name.includes('..'))
    assert.equal(name, pin.path)
    const raw = verify(name, readFileSync(join(native, name)), pin)
    const dest = join(packed, name)
    mkdirSync(dirname(dest), { recursive: true })
    if (name.endsWith('.txt')) {
      writeFileSync(dest, raw)
    } else {
      const data = brotliCompressSync(raw, {params:{[constants.BROTLI_PARAM_QUALITY]:5}})
      pin.brotli = {bytes:data.length, sha256:createHash('sha256').update(data).digest('hex'), direct:1, only:1}
      writeFileSync(dest + '.br', data)
    }
  }
  writeFileSync(join(packed, 'manifest.json'), JSON.stringify(manifest))
}
verify('transfer.mjs', file('transfer.mjs'), files['transfer.mjs'])
const {bindTransfer} = await import(pathToFileURL(join(app, 'transfer.mjs')))
const decoder = verify('transfer.wasm', file('transfer.wasm'), files['transfer.wasm'])
assert.ok(!files['transfer.wasm'].brotli?.only && !files['transfer.wasm'].brotli?.direct)
const unpack = bindTransfer(new WebAssembly.Module(decoder))
const payload = name => {
  const pin = files[name]
  if (!pin.brotli) return verify(name, file(name), pin)
  const encoded = verify(name + '.br', file(name + '.br'), pin.brotli)
  return verify(name, unpack(encoded, pin.bytes), pin)
}
// Start from the actual encoded player. Re-reading its plain copy would
// mask the very failure users see on a static host with no negotiation.
assert.ok(files['player_bg.wasm'].brotli && files['interface.pui'].brotli)
payload('interface.pui')
payload('scenery.json')
const { initSync, Game } = await import(pathToFileURL(join(app, 'player.js')))
const module = new WebAssembly.Module(payload('player_bg.wasm'))
assert.deepEqual(WebAssembly.Module.imports(module), [])
const { exports: worker } = initSync({module})
const world = Buffer.from(payload('world.json')).toString(), source = payload('orders.venom')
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
