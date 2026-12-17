// Bound the swept torso and saddle clearance between committed samples.
// A fixed axis certifies a lower bound for a triangle over a whole interval.
// Include the rotation and translation of the body in the Lipschitz bound.
import {readFileSync,writeFileSync} from "node:fs"
import path from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const folder=path.resolve(process.argv[2])
const app=JSON.parse(readFileSync(path.join(folder,"rider.json")))
const base=path.join(app.dist,"app-"+app.build)
const data=file=>readFileSync(path.join(base,file))
const {initSync,Game}=await import(pathToFileURL(path.join(base,"player.js")))
initSync({module:data("player_bg.wasm")})
const game=new Game(data("world.json").toString(),data("orders.psbc"))
game.reset(app.take.seed,app.take.seat)
const {Surface,Render,Textile}=app.asset.records
const body=app.saddleHalfExtents,skin=Textile.fabric[0][1]
const sub=(a,b)=>a.map((x,k)=>x-b[k])
const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
const len=a=>Math.hypot(...a)
const norm=a=>{const n=len(a);return n<1e-10?[0,0,0]:a.map(x=>x/n)}
const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
const basis=[[1,0,0],[0,1,0],[0,0,1]]
const yaw=([x,y,z],a)=>[x*Math.cos(a)-z*Math.sin(a),y,x*Math.sin(a)+z*Math.cos(a)]
const triangles=Array.from({length:Surface.triangles},(_,i)=>Surface.faces.slice(3*i,3*i+3))
const remap=Render.mapA.slice(0,Render.vertices).map(([f,u,v,d])=>{
  assert.ok(Math.abs(u-Math.round(u))+Math.abs(v-Math.round(v))+Math.abs(d)<1e-12&&u+v<=1+1e-12)
  return triangles[f][Math.round(u)+2*Math.round(v)]
})
const faceIds=a=>a.map(t=>[...t].sort((a,b)=>a-b).join(".")).sort()
assert.deepEqual(faceIds(triangles),faceIds(Render.faces.slice(0,Render.triangles)
  .map(code=>[0,10,20].map(s=>remap[(code>>>s)&1023]))))
function support(x,torso){
  const [a,b,c]=x,edges=[sub(b,a),sub(c,b),sub(a,c)]
  let best=-Infinity
  function check(axis) {
    const n=norm(axis)
    const h=torso?.282+.365*Math.abs(n[1]):dot(n.map(Math.abs),body)
    const u=dot(a,n),v=dot(b,n),w=dot(c,n)
    best=Math.max(best,Math.min(u,v,w)-h,-Math.max(u,v,w)-h)
  }
  check(cross(edges[0],edges[1]))
  for(const axis of basis){
    check(axis)
    for(const e of edges)check(cross(axis,e))
  }
  if(torso)for(const [i,v] of x.entries()){
    check([v[0],0,v[2]])
    const e=edges[i]
    for(const y of [-.365,.365]){
      const r=sub(v,[0,y,0])
      check(r)
      check(cross(e,cross(e,r)))
    }
  }
  return best
}
const rows=[]
let prior
while(game.tick()<app.take.ticks){
  game.advance(1)
  const tick=game.tick(),play=JSON.parse(game.ledger()).play
  const buffer=Buffer.from(play.extensions.cloth.channels.deformation.data,"base64")
  const f=(k,j)=>buffer.readFloatLE(16*k+4*j)
  const points=Array.from({length:Surface.vertices},(_,i)=>[0,1,2].map(k=>f(6,k)+f(i+8,k)))
  const state={tick,cut:f(7,3)<0}
  const row={tick,cut:state.cut}
  for(const name of ["rider","saddle"]){
    const torso=name==="rider",pose=play.poses[name]
    assert.ok(Math.abs(pose.rotation[0])+Math.abs(pose.rotation[2])<1e-6)
    const angle=torso?0:2*Math.atan2(pose.rotation[1],pose.rotation[3])
    const relative=points.map(v=>sub(v,pose.translation))
    const local=relative.map(v=>yaw(v,angle))
    const bounds=triangles.map(ids=>support(ids.map(j=>local[j]),torso))
    const closest=Math.min(...bounds),result={closest}
    if(prior&&!row.cut){
      const prev=prior[name]
      // In each frame the endpoints of the relative positions are
      // affine. 4*tan(dYaw/4) bounds both slerp and normalized lerp.
      const delta=Math.abs(angle-prev.angle)
      assert.ok(delta<Math.PI)
      const rate=4*Math.tan(delta/4)
      const shift=relative.map((v,i)=>len(sub(v,prev.relative[i]))+rate*Math.max(
          Math.hypot(v[0],v[2]),Math.hypot(prev.relative[i][0],prev.relative[i][2])))
      result.lower=Math.min(...triangles.map((ids,i)=>Math.min(bounds[i],prev.bounds[i])-
                          .5*Math.max(...ids.map(j=>shift[j]))))
    }
    state[name]={angle,relative,bounds}
    row[name]=result
  }
  rows.push(row)
  prior=state
}
const metrics={}
for(const name of ["rider","saddle"]){
  const frames=rows.map(row=>row[name].closest),between=rows.flatMap(row=>row[name].lower??[])
  metrics[name]={frameBoundM:Math.min(...frames),sweptBoundM:Math.min(...between),
    intervalCount:between.length,unresolved:between.filter(x=>!(x>0)).length,
    frameUnresolved:frames.filter(x=>!(x>0)).length}
}
const summary={build:app.build,ticks:game.tick(),triangles:triangles.length,thickness:skin,
  digest:game.digest(),cuts:rows.filter(r=>r.cut).map(r=>r.tick),metrics}
console.log(summary)
writeFileSync(path.join(folder,"intervals.json"),JSON.stringify({summary,rows},null,2)+"\n")
assert.equal(summary.digest,app.rows.at(-1).digest)
assert.deepEqual(summary.cuts,[151])
for(const k of Object.values(metrics)){
  assert.equal(k.intervalCount,230)
  assert.equal(k.unresolved+k.frameUnresolved,0)
}
