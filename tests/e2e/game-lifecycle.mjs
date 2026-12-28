// Check the actual compiled player, including data-only games with no script.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const client=resolve(process.argv[2]||'target/client')
const {Game,initSync}=await import(pathToFileURL(resolve(client,'player.js')))
const project={
  game:{schema:1,id:'owner',rules:'game',name:'One owner',scene:'main',seed:8,tickLimit:120,
    terrain:{form:'flat',water:'dry'},environment:{},play:{state:{},physics:{}}},
  scene:{schema:1,scene:'main',entities:[
    {id:'eye',name:'Eye',components:{Transform:{translation:[1,2,6]},Camera:{target:[0,2,0],fov:45}}}
  ]},scripts:{game:''},assets:{}
}
const open=()=>new Game(project)
assert.throws(open,/not initialized/)
const module=new WebAssembly.Module(readFileSync(resolve(client,'player_bg.wasm')))
initSync({module})
const game=open()
assert.equal(game.tick(),0)
assert.equal(game.advance(3),3)
const record=game.save()
const digest=game.digest()
assert.equal(JSON.parse(record).digest,digest)
assert.equal(JSON.parse(game.hud()).tick,3)
assert.equal(JSON.parse(game.status()).tick,3)
const copy=game.navigationCopy()
assert.equal(copy.digest(),digest)
assert.equal(game.advance(1),4)
assert.equal(copy.tick(),3)
copy.reset(17,0)
const replay=game.beginSave(record)
while(!replay.advance(1)){}
copy.finishSave(replay)
assert.equal(copy.digest(),digest)
assert.throws(()=>copy.finishSave(replay),/closed/)
replay.free()
copy.free()
copy.free()
for(const afterFree of [
  ()=>copy.tick(),()=>copy.hud(),()=>copy.ledger(),()=>copy.status(),()=>copy.digest(),
  ()=>copy.navigationCopy(),()=>copy.advance(1),()=>copy.seek(4),()=>copy.controls({}),
  ()=>copy.save(),()=>copy.restore(record),()=>copy.beginSave(record),()=>copy.renderAudio(128),
  ()=>copy.terrain(),()=>copy.game_camera(),()=>copy.motion_sample(),()=>copy.budgetTelemetry()
])assert.throws(afterFree,/freed/)

// The handle of a previous instance can have the same numeric value.
const oldReplay=game.beginSave(record)
initSync({module})
const current=open()
try{
  assert.throws(()=>game.advance(1),/previous Wasm instance/)
  assert.throws(()=>current.finishSave(oldReplay),/previous Wasm instance/)
  oldReplay.free()
  game.free()
  current.advance(3)
  assert.equal(current.digest(),digest)
  current.reset(29,0)
  current.restore(record)
  assert.equal(current.digest(),digest)
}finally{current.free()}
console.log('Data-only game, clone, replay, release and instance lifetime passed')
