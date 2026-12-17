// Inspect actual exported poses and local cloth geometry at every tick.
import {readFileSync,writeFileSync} from "node:fs"
import {pathToFileURL} from "node:url"
import path from "node:path"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"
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
const transform=(v,q,inverse=false)=>{
 const sign=inverse?-1:1
 const [x,y,z,w]=q
 const [a,b,c]=v
 const u=2*(y*c-z*b),d=2*(z*a-x*c),e=2*(x*b-y*a)
 return [a+sign*w*u+y*e-z*d,b+sign*w*d+z*u-x*e,c+sign*w*e+x*d-y*u]
}
const abs=([x,y,z])=>Math.hypot(x,y,z)
const normalized=v=>v.map(q=>q/Math.max(1e-16,abs(v)))
const radius=(r,v)=>abs(r.map((a,k)=>a*v[k]))
const body=[.715,.688,1.495].map(x=>x/2)
const thigh=[.21,.927,.241].map(x=>x/2)
function gap(arm,bodyQ,legQ){
 // Find a separating direction by maximizing distance between support planes.
 const axis=transform(arm,bodyQ,true)
 const normal=normalized(axis.map((x,i)=>x/(body[i]*body[i])))
 let best=-1e6
 for(const n of [normalized(axis),normal,[0,0,Math.sign(axis[2])]]){
  const l=transform(transform(n,bodyQ),legQ,true)
  best=Math.max(best,dot(axis,n)-radius(body,n)-radius(thigh,l))
 }
 return best
}
const lerp=(a,b,u)=>{
 const q=a.rotation.map((v,k)=>v*(1-u)+u*b.rotation[k])
 const t=Math.hypot(...q)
 return {translation:add(a.translation,delta(b.translation,a.translation),u),rotation:q.map(x=>x/t)}
}
const offset=(pose,v)=>add(pose.translation,transform(v,pose.rotation),1)
async function travel(root) {
 const app=JSON.parse(readFileSync(path.join(root,"rider.json")))
 const base=path.join(app.dist,"app-"+app.build)
 const bytes=name=>readFileSync(path.join(base,name))
 const {initSync,Game}=await import(pathToFileURL(path.join(base,"player.js")))
 initSync({module:bytes("player_bg.wasm")})
 const game=new Game(bytes("world.json").toString(),bytes("orders.psbc"))
 game.reset(app.take.seed,app.take.seat)
 const hash=createHash("sha256"),s=app.asset.records.Surface
 const frames=[]
 let previous
 while(game.tick()<app.take.ticks){
  game.advance(1)
  const tick=game.tick(),world=JSON.parse(game.ledger()).play
  const data=Buffer.from(world.extensions.cloth.channels.deformation.data,"base64")
  hash.update(data)
  const f=(slot,k)=>data.readFloatLE(16*slot+4*k)
  const points=Array.from({length:s.vertices},(_,i)=>[0,1,2].map(k=>f(6,k)+f(8+i,k)))
  const row={tick,barrelRadius:0,thighRadius:0,minRadius:Infinity,maxGapM:-Infinity,groundM:Infinity}
  for(let i=0;i<4;i++){
   const name="leg"+i
   for(const t of previous&&tick!==151&&tick!==215?[.25,.5,.75,1]:[1]){
    const pose=key=>t===1?world.poses[key]:lerp(previous[key],world.poses[key],t)
    const saddle=pose("saddle"),leg=pose(name),barrel=offset(saddle,[0,-.112,-.06])
    const centre=offset(leg,[0,.197,0]),foot=offset(leg,[0,-.634,-.043])
    const hip=offset(leg,[0,.482,0])
    const torso=transform(delta(hip,barrel),saddle.rotation,true)
    const limb=transform(delta(hip,centre),leg.rotation,true)
    row.barrelRadius=Math.max(row.barrelRadius,abs(torso.map((x,k)=>x/body[k])))
    row.thighRadius=Math.max(row.thighRadius,abs(limb.map((x,k)=>x/thigh[k])))
    row.maxGapM=Math.max(row.maxGapM,gap(delta(centre,barrel),saddle.rotation,leg.rotation))
    row.groundM=Math.min(row.groundM,foot[1]-radius([.0885,.086,.11],transform([0,1,0],leg.rotation,true)))
    if(t!==1)continue
    const local=points.map(p=>transform(delta(p,centre),leg.rotation,true).map((x,k)=>x/thigh[k]))
    for(let f=0;f<3*s.triangles;f+=3){
      const a=local[s.faces[f]],b=local[s.faces[f+1]],c=local[s.faces[f+2]]
      row.minRadius=Math.min(row.minRadius,Math.sqrt(triangle(a,b,c)))
    }
   }
  }
  previous=world.poses
  frames.push(row)
 }
 assert.equal(game.digest(),app.rows.at(-1).digest)
 const max=k=>Math.max(...frames.map(row=>row[k])),min=k=>Math.min(...frames.map(row=>row[k]))
 const summary={build:app.build,digest:game.digest(),ticks:frames.length,
   maxBarrelRadius:max("barrelRadius"),maxThighRadius:max("thighRadius"),
   minClothRadius:min("minRadius"),gapM:max("maxGapM"),groundM:min("groundM"),
   separationIntervals:frames.filter(r=>r.maxGapM>0).length,
   surface:hash.digest("hex")}
 console.log(summary)
 writeFileSync(path.join(root,"pivots.json"),JSON.stringify({summary,frames},null,2)+"\n")
 return summary
}
const b=await travel(path.resolve(process.argv[2]))
assert(b.maxBarrelRadius<1&&b.maxThighRadius<1&&b.separationIntervals===0)
assert(b.minClothRadius>1&&b.groundM>0)
