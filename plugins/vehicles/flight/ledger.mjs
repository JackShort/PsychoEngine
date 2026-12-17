import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {pathToFileURL} from 'node:url'
const folder=process.argv[2]
const load=name=>JSON.parse(fs.readFileSync(path.join(folder,name+'.json')))
const save=(name,v)=>fs.writeFileSync(path.join(folder,name+'.json'),JSON.stringify(v,null,2))
const release=load('author'),recording=load('recording')
const base=path.join(release.export,'app-'+release.build)
const {initSync,Game}=await import(pathToFileURL(path.join(base,'player.js')).href)
const read=name=>fs.readFileSync(path.join(base,name))
const wasm=initSync({module:read('player_bg.wasm')})
const g=new Game(read('world.json').toString(),read('orders.psbc'))
g.reset(recording.seed,recording.seat)
for(const input of recording.inputs)g.command(JSON.stringify(input))
const angle=(axis,a)=>[...axis.map(x=>x*Math.sin(a/2)),Math.cos(a/2)]
const x=a=>angle([1,0,0],a),y=a=>angle([0,1,0],a),z=a=>angle([0,0,1],a)
function mul([x,y,z,w],[u,v,h,k]){
 return [w*u+x*k+y*h-z*v,w*v-x*h+y*k+z*u,w*h+x*v-y*u+z*k,w*k-x*u-y*v-z*h]
}
function rotate(q,v){return mul(mul(q,[...v,0]),[-q[0],-q[1],-q[2],q[3]]).slice(0,3)}
const add=(a,b)=>a.map((v,i)=>v+b[i])
const diff=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))

const tickTimes=[]
let peakMemory=0
function advance(){
 const start=performance.now()
 g.advance(1)
 tickTimes.push(performance.now()-start)
 peakMemory=Math.max(peakMemory,wasm.memory?.buffer?.byteLength||0)
 return JSON.parse(g.ledger()).play
}
function measurement(){
 const ordered=[...tickTimes].sort((a,b)=>a-b)
 const at=f=>ordered[Math.ceil(f*ordered.length)-1]
 const summary={count:ordered.length,p50:at(.5),p95:at(.95),p99:at(.99),max:at(1),peakWasmBytes:peakMemory||null}
 save('timings',{environment:'Node sealed player, Game.advance(1), milliseconds, ledger read excluded',summary,raw:tickTimes})
 return summary
}
export {fs,path,assert,folder,load,save,release,recording,g,advance,measurement,x,y,z,mul,rotate,add,diff}
