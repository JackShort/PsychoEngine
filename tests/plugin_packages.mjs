// Load the sealed portable player in Node without a service, browser or registry.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const [base, nativeDigest, names='phase,rhythm', count='4'] = process.argv.slice(2)
const packages = names.split(',').sort()
const ticks = Number(count)
const read = name => readFileSync(resolve(base,name))
const {initSync, Game} = await import(pathToFileURL(resolve(base,'player.js')).href)
const wasm = read('player_bg.wasm')
initSync({module: wasm})
const world = read('world.json').toString(), code = read('orders.psbc')
const project = JSON.parse(world)
assert.deepEqual(Object.keys(project.game.packageLock).sort(), packages)
assert.deepEqual(Object.keys(project.game.play.plugins).sort(), packages)
assert.ok(!world.includes('ENGINE_STATE') && !world.includes('plugin.json'))
const game = new Game(world,code)
try {
  game.advance(ticks)
  assert.equal(game.digest(), nativeDigest)
  const saved = game.save()
  game.seek(0)
  game.advance(ticks)
  assert.equal(game.digest(), nativeDigest)
  game.restore(saved)
  assert.equal(game.digest(), nativeDigest)
  const refused = []
  for (const key of ['runtime','permissions','dependencies','source.abi','source.identity','source.targets']) {
    const changed = structuredClone(project)
    const pin = changed.game.packageLock[packages[0]]
    if (key.startsWith("source.")) {
      pin.source[key.slice(7)] = ({abi:999,identity:'invalid',targets:['web']})[key.slice(7)]
    } else {
      pin[key] = ({runtime:'f'.repeat(64),permissions:[],dependencies:{missing:'*'}})[key]
    }
    let message = ''
    try { new Game(JSON.stringify(changed),code).free() } catch (error) { message = String(error) }
    assert.ok(message.includes('package.lock'), key + ' lock mutation accepted or wrong error ' + message)
    refused.push(key)
  }
  console.log(JSON.stringify({playerSha256:createHash('sha256').update(wasm).digest('hex'),tick:ticks,
    parity:game.digest()===nativeDigest,restore:true,seek:true,refused}))
} finally { game.free() }
