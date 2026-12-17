// Verify state and channel bytes in the actual exported player. No native bridges.
import assert from "node:assert/strict"
import {readFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {createHash} from "node:crypto"

const [base,digest]=process.argv.slice(2)
const read=n=>readFileSync(resolve(base,n))
const {Game,initSync}=await import(pathToFileURL(resolve(base,"player.js")).href)
const module=read("player_bg.wasm")
initSync({module})
const project=read("world.json").toString(), code=read("orders.psbc")
const game=new Game(project,code)
const state=()=>JSON.parse(game.ledger()).play.extensions.springs
const report={}
try{
  game.reset(JSON.parse(project).game.seed,0)
  assert.equal(game.advance(34),34)
  assert.equal(state().channels.signals.tick,34)
  const checkpoint=game.save()
  game.advance(146)
  const ledger=game.ledger()
  const s=state()
  assert.equal(game.digest(),digest)
  const points=Buffer.from(s.channels.signals.data,"base64")
  assert.equal(points.length,64)
  assert.equal(points.readFloatLE(12),180)
  assert.equal(points.readFloatLE(28),1.25)
  assert.equal(points.readFloatLE(44),180)
  assert.equal(Buffer.from(s.state,"base64").readUInt32LE(0),180)
  assert.ok(Math.abs(s.components.west.Link.error)<.005)
  game.restore(checkpoint)
  assert.equal(game.tick(),34)
  game.advance(146)
  assert.ok(ledger===game.ledger())
  game.seek(121)
  assert.equal(state().channels.signals.tick,121)
  game.advance(59)
  assert.ok(ledger===game.ledger())
  Object.assign(report,{restore:34,seek:121,tick:180,digest:game.digest(),
    channels:{signals:{used:points.length,tick:s.channels.signals.tick}},
    playerSha256:createHash("sha256").update(module).digest("hex")})
}finally{game.free()}
report.refused=[]
for(const [name,expected,change] of [
  ["grant",/capability denied/,p=>{p.grants=p.grants.filter(k=>k!=="body.actuate")}],
  ["digest",/digest/,p=>{p.digest="0".repeat(64)}],
  ["limits",/fuel/,p=>{p.manifest.limits.fuel=0}],
]){
  const data=JSON.parse(project)
  change(data.game.play.plugins.springs)
  assert.throws(()=>{new Game(JSON.stringify(data),code).free()},expected)
  report.refused.push(name)
}
console.log(JSON.stringify(report))
