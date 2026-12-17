// Revalidate the portable plugin contract inside the actual player Wasm
// even for a caller constructing a Game directly from in-memory descriptors.
import assert from 'node:assert/strict'
import {readFileSync as read} from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const base=path.resolve(process.argv[2])
const {Game,initSync}=await import(pathToFileURL(path.join(base,'player.js')).href)
initSync({module:read(path.join(base,'player_bg.wasm'))})
const world=JSON.parse(read(path.join(base,'world.json')))
const bytecode=read(path.join(base,'orders.psbc'))
const altered=change=>{
  const p=structuredClone(world)
  change(p.game.play.plugins.score)
  return new Game(JSON.stringify(p),bytecode)
}
const expectFailure=(fn,message)=>{
  let error
  try{fn()}catch(e){error=String(e)}
  assert.ok(error?.includes(message),String(error)+' should include '+message)
}
for(const [change,message] of [
  [p=>p.manifest.capabilities.splice(p.manifest.capabilities.indexOf('time.tick'),1),'undeclared capability time.tick'],
  [p=>p.grants=[],'capability denied'],
  [p=>p.manifest.targets=['headless'],'target mismatch'],
  [p=>p.manifest.limits.fuel=500000,'limits exceed'],
  [p=>p.digest='0'.repeat(64),'digest mismatch']
]){
  expectFailure(()=>altered(change),message)
}
const trapped=altered(p=>p.manifest.limits.hostCalls=2)
const old=trapped.digest()
expectFailure(()=>trapped.advance(1),'host call budget exceeded')
assert.equal(trapped.tick(),0)
assert.equal(trapped.digest(),old)
trapped.free()

const active=altered(()=>{})
active.reset(world.game.seed,0)
active.controls('{"collect":1}')
active.advance(1)
active.controls('{"travel":1}')
active.advance(1)
active.prepareLevel()
const status=()=>JSON.parse(active.levelStatus())
assert.equal(status().pending.at,5)
const future=active.navigationCopy()
future.advance(4)
assert.equal(JSON.parse(future.levelStatus()).id,'vault')
assert.equal(status().id,'shore')
assert.equal(active.tick(),2)
active.controls('{}')
active.advance(2)
active.controls('{"back":1}')
assert.equal(status().cancelling,true)
active.advance(1)
assert.equal(status().last.status,'cancelled')
const cancelled=active.save()
future.restore(cancelled)
assert.equal(future.digest(),active.digest())
assert.equal(JSON.parse(future.levelHeader()).scene,'shore')
future.free()
active.free()
console.log(JSON.stringify({wasmRefusals:5,trapRollback:true,privateCursor:true,cancelReplay:true}))
