// Inspect the same data used by the portable player to draw each wheel.
import {strict as assert} from "node:assert"
import {readFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
const [base,file,expected]=process.argv.slice(2)
const {Game,initSync}=await import(pathToFileURL(resolve(base,"player.js")).href)
const read=n=>readFileSync(resolve(base,n))
initSync({module:read("player_bg.wasm")})
const g=new Game(read("world.json").toString(),read("orders.psbc"))
const rec=JSON.parse(readFileSync(file))
function product([x,y,z,w],[i,j,k,s]){
 return [w*i+x*s+y*k-z*j,w*j-x*k+y*s+z*i,w*k+x*j-y*i+z*s,w*s-x*i-y*j-z*k]
}
function rotated([x,y,z,w],v){
 return product(product([x,y,z,w],[...v,0]),[-x,-y,-z,w]).slice(0,3)
}
const report={tested:0,highestUse:0,travelM:0,angleRad:0,positionErrorM:0,rotationErrorRad:0}
const norm=a=>Math.hypot(...a)
const diff=(a,b)=>norm(a.map((v,i)=>v-b[i]))
function compare(before,after){
 if(before.state.resets!==after.state.resets)return
 const v=before.extensions.vehicles.components.chassis.Vehicle
 const shell=after.poses.shell
 for(let i=0;i<v.count;i++){
   const pose=after.poses["wheel"+i]
   const [x,y,z]=v.mounts[i]
   const [physical,steer,spin,phase]=v.wheels[i]
   const length=after.state.presentation?.extensions[i]??physical
   const [rest,travel]=v.struts[i]
   assert(length>=rest-travel-.00001&&length<=rest+.00001)
   if(after.state.presentation){
     report.corrected=(report.corrected||0)+1
     report.differenceM=Math.max(report.differenceM||0,Math.abs(physical-length))
   }
   const t=rotated(shell.rotation,[x,y-length,z]).map((x,k)=>x+shell.translation[k])
   const q=product(shell.rotation,product([0,-Math.sin(steer/2),0,Math.cos(steer/2)],
                                        [-Math.sin(phase/2),0,0,Math.cos(phase/2)]))
   const dot=q.reduce((s,v,i)=>s+v*pose.rotation[i],0)
   const error=2*Math.acos(Math.min(1,Math.abs(dot)/(norm(q)*norm(pose.rotation))))
   report.positionErrorM=Math.max(report.positionErrorM,diff(t,pose.translation))
   report.rotationErrorRad=Math.max(report.rotationErrorRad,error)
   report.highestUse=Math.max(report.highestUse,v.torques[i][3])
   report.travelM=Math.max(report.travelM,v.struts[i][0]-physical)
   report.angleRad=Math.max(report.angleRad,Math.abs(steer))
   report.tested++
 }
}
try{
 g.reset(rec.seed,rec.seat)
 for(const command of rec.inputs)g.command(JSON.stringify(command))
 let checkpoint,previous,final
 for(let i=1;i<=rec.ticks;i++){
   g.advance(1)
   const world=JSON.parse(g.ledger()).play
   if(previous)compare(previous,world)
   previous=world
   if(i===140)checkpoint=g.save()
 }
 final=g.ledger()
 assert.equal(g.digest(),expected)
 g.restore(checkpoint)
 assert.equal(g.tick(),140)
 g.advance(rec.ticks-140)
 assert.equal(g.ledger(),final)
 g.seek(95)
 g.advance(rec.ticks-95)
 assert.equal(g.ledger(),final)
 console.log(JSON.stringify({...report,restore:140,seek:95,final:g.digest()}))
 assert(report.tested>1000&&report.rotationErrorRad<.0001&&report.positionErrorM<.0001)
 assert(report.highestUse>.9&&report.travelM>.1&&report.angleRad>.1)
}finally{g.free()}
