// Exact static triangle / oriented ellipsoid check in the local unit sphere.
// Each limb uses the display model's dimensions at that tick.
import {readFileSync,writeFileSync} from "node:fs"
import path from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const root=path.resolve(process.argv[2])
const app=JSON.parse(readFileSync(path.join(root,"rider.json")))
const base=path.join(app.dist,"app-"+app.build)
const data=file=>readFileSync(path.join(base,file))
const {initSync,Game}=await import(pathToFileURL(path.join(base,"player.js")))
initSync({module:data("player_bg.wasm")})
const game=new Game(data("world.json").toString(),data("orders.psbc"))
game.reset(app.take.seed,app.take.seat)
const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
const delta=(a,b)=>[a[0]-b[0],a[1]-b[1],a[2]-b[2]]
const add=(a,b,t)=>[a[0]+b[0]*t,a[1]+b[1]*t,a[2]+b[2]*t]
const squared=v=>dot(v,v)
function segment(a,b){
 const d=delta(b,a)
 return squared(add(a,d,Math.max(0,Math.min(1,-dot(a,d)/Math.max(1e-20,squared(d))))))
}
function triangle(a,b,c){
 const e=delta(b,a),f=delta(c,a)
 const aa=squared(e),ab=dot(e,f),bb=squared(f)
 const det=aa*bb-ab*ab
 if(det>1e-13){
   const x=-dot(a,e),y=-dot(a,f)
   const s=(bb*x-ab*y)/det,t=(aa*y-ab*x)/det
   if(s>=0&&t>=0&&s+t<=1)return squared(add(add(a,e,s),f,t))
 }
 return Math.min(segment(a,b),segment(b,c),segment(c,a))
}
assert.ok(Math.abs(triangle([0,-1,2],[1,0,2],[-1,0,2])-4)<1e-9)
assert.ok(Math.abs(triangle([0,-1,0],[1,1,0],[-1,1,0]))<1e-9)
const {Surface:s}=app.asset.records
const pieces=[
 ["tail","saddle",[0,-.294,.69],[.254,1.12,.213]],
 ["barrel","saddle",[0,-.112,-.06],[.715,.688,1.495]],
 ["seat","saddle",[0,.224,.03],[.764,.187,.984]],
 ["left","leg2",[0,.197,0],[.21,.927,.241]],
 ["right","leg3",[0,.197,0],[.21,.927,.241]]]
const frames=[]
while(game.tick()<app.take.ticks){
 game.advance(1)
 const world=JSON.parse(game.ledger()).play
 const bytes=Buffer.from(world.extensions.cloth.channels.deformation.data,"base64")
 const f=(slot,k)=>bytes.readFloatLE(16*slot+4*k)
 const points=Array.from({length:s.vertices},(_,i)=>[0,1,2].map(k=>f(6,k)+f(8+i,k)))
 const record={tick:game.tick(),distances:{}}
 for(const [name,entity,origin,size] of pieces){
  const pose=world.poses[entity]
  const [x,y,z,w]=pose.rotation
  const local=points.map(v=>{
   const [a,b,c]=delta(v,pose.translation)
   // Apply the inverse unit quaternion, including hip pitch and body yaw.
   const u=2*(y*c-z*b),v0=2*(z*a-x*c),k=2*(x*b-y*a)
   const local=[a-w*u+y*k-z*v0,b-w*v0+z*u-x*k,c-w*k+x*v0-y*u]
   return delta(local,origin).map((n,i)=>2*n/size[i])
  })
  let min=Infinity
  for(let i=0;i<3*s.triangles;i+=3){
    min=Math.min(min,triangle(local[s.faces[i]],local[s.faces[i+1]],local[s.faces[i+2]]))
  }
  record.distances[name]=Math.sqrt(min)
 }
 frames.push(record)
}
const summary=pieces.map(([name])=>({name,
 closest:Math.min(...frames.map(v=>v.distances[name])),crossings:frames.filter(v=>v.distances[name]<1).length}))
console.log(app.build,summary)
writeFileSync(path.join(root,"silhouette.json"),JSON.stringify({build:app.build,summary,frames},null,2))
assert.ok(summary.every(v=>!v.crossings))
