// Re-run the linked scenario from timed_actors.py without a browser, host imports,
// synthetic poses, per-frame writes or a second implementation of the commands.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const [app, evidence] = process.argv.slice(2)
const read = key => readFileSync(path.join(app,key))
const {frames,faults,recording} = JSON.parse(readFileSync(evidence))
const {initSync,Game,instantiateGameWasm} = await import(pathToFileURL(path.resolve(app,'player.js')))
const player = new WebAssembly.Module(read('player_bg.wasm'))
assert.deepEqual(WebAssembly.Module.imports(player),[])
initSync({module:player})
const manifest = JSON.parse(read('manifest.json'))
assert(manifest.gameWasm,'Expected a linked game')
const wasm = read(manifest.gameWasm)
assert.deepEqual(WebAssembly.Module.imports(new WebAssembly.Module(wasm)),[])
const world = read('world.json').toString()
const make = async () => {
  const game = new Game(world, read('orders.venom'))
  game.attachGameWasm(await instantiateGameWasm(wasm))
  game.reset(recording.seed, recording.seat)
  return game
}
function inspect(game, frame) {
  assert.equal(game.tick(),frame.tick)
  const pose=JSON.parse(game.motion_sample(['shell'],1)).actors.shell
  for(const key of ['translation','rotation','visible'])
    assert.deepEqual(pose[key],frame.actor[key],key+' mismatch at '+frame.tick)
  assert.deepEqual(JSON.parse(game.playState()),frame.state)
  // The simulation digest also covers the full actor and its outstanding flight.
  assert.equal(game.digest(),frame.digest,'digest mismatch at '+frame.tick)
}
const game=await make()
try{
  let held
  for(const frame of frames){
    game.advance(frame.tick-game.tick())
    inspect(game,frame)
    if(frame.tick===31)held=game.save()
  }
  assert.equal(game.digest(),recording.digest)
  for(const restore of [()=>game.seek(31),()=>game.restore(held)]){
    restore()
    for(const frame of frames.filter(f=>f.tick>=31)){
      game.advance(frame.tick-game.tick())
      inspect(game,frame)
    }
  }
}finally{game.free()}

for(const {command,description} of faults){
  const test=await make()
  try{
    test.command(JSON.stringify(command))
    assert.throws(()=>test.advance(1), e=>String(e.message).toLowerCase().includes(description.toLowerCase()), description)
    assert.equal(test.tick(),0)
  }finally{test.free()}
}
console.log('Freestanding Wasm matched native',frames.length,'samples, seek, restore and',faults.length,'invalid commands')
