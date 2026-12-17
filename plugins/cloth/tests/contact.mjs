import {readFileSync,writeFileSync} from "node:fs"
import {pathToFileURL} from "node:url"
import path from "node:path"
import assert from "node:assert/strict"
const root=process.argv[2]
const app=JSON.parse(readFileSync(path.join(root,"rider.json")))
const base=path.join(app.dist,"app-"+app.build)
const bytes=name=>readFileSync(path.join(base,name))
const {initSync,Game}=await import(pathToFileURL(path.join(base,"player.js")))
initSync({module:bytes("player_bg.wasm")})
const g=new Game(bytes("world.json").toString(),bytes("orders.psbc"))
g.reset(app.take.seed,app.take.seat)
function local(world,pose){
  const [x,y,z]=world.map((v,k)=>v-pose.translation[k])
  const r=pose.rotation[1],c=pose.rotation[3]
  const cos=1-2*r*r, sin=2*r*c
  return [x*cos-z*sin,y,z*cos+x*sin]
}
function torso([x,y,z]){
  return Math.hypot(x,Math.max(0,Math.abs(y)-.365),z)-.282
}
function saddle(point){
  const q=point.map((v,k)=>Math.abs(v)-app.saddleHalfExtents[k])
  return Math.min(0,Math.max(...q))+Math.hypot(...q.map(v=>Math.max(v,0)))
}
const rows=[]
const posePoint=(m,x)=>[0,1,2].map(i=>m[i]*x[0]+m[i+4]*x[1]+m[i+8]*x[2]+m[i+12])
const distance3=(a,b)=>Math.hypot(...a.map((x,i)=>x-b[i]))
let last,priorPoints,priorShift=0,trajectoryErrorM=0
function decodePose(bytes,offset,tick){
  const key=i=>bytes.readUInt32LE(offset+4*i)
  const matrix=i=>Array.from({length:16},(_,k)=>bytes.readFloatLE(offset+4*(i+k)))
  assert.equal(key(4),1)
  assert.deepEqual(Array.from({length:8},(_,k)=>key(8+k)),app.pin.meshWords)
  assert.equal(key(48),tick)
  assert.equal(key(49),tick-1)
  assert.equal(key(7),key(51))
  return {attachment:key(1),space:key(3),node:key(7),current:matrix(16),previous:matrix(32)}
}
const {Surface,Anchors,Textile}=app.asset.records
while(g.tick()<app.take.ticks){
  g.advance(1)
  const tick=g.tick()
  const play=JSON.parse(g.ledger()).play
  const channel=play.extensions.cloth.channels.deformation
  assert.equal(channel.tick,tick)
  const bytes=Buffer.from(channel.data,"base64")
  const f=(idx,k)=>bytes.readFloatLE(16*idx+4*k)
  const points=Array.from({length:Surface.vertices},(_,i)=>[0,1,2].map(k=>f(6,k)+f(8+i,k)))
  if(priorPoints&&tick!==151){
    // Compare both sides of each interpolation interval in the same origin.
    // A world rebase is not a physical teleport or zero-velocity reset.
    for(let i=0;i<points.length;i++){
      const previous=[0,1,2].map(k=>f(7,k)+f(104+i,k))
      previous[0]+=play.state.shift-priorShift
      trajectoryErrorM=Math.max(trajectoryErrorM,distance3(previous,priorPoints[i]))
    }
  }
  priorPoints=points
  priorShift=play.state.shift
  const onRider=points.map(v=>local(v,play.poses.rider))
  const onSaddle=points.map(v=>local(v,play.poses.saddle))
  const samples=Buffer.from(play.extensions.cloth.channels.poses.data,"base64")
  assert.equal(samples.length,tick<180?416:208)
  const neck=decodePose(samples,0,tick)
  assert.equal(neck.node,app.pin.nodes.neck)
  if(last&&tick!==151&&tick!==215)assert.deepEqual(neck.previous,last)
  last=neck.current
  const errors=points.slice(0,7).map((v,i)=>distance3(v,posePoint(neck.current,
      i?Anchors.local[i]:[-.39,.138,.31])))
  if(tick<180){
    const socket=decodePose(samples,208,tick)
    assert.equal(socket.node,app.pin.nodes["socket.clasp"])
    assert.ok(distance3(points[0],posePoint(socket.current,[0,0,0]))<.001)
  }
  const pin=Math.max(...errors.slice(1))
  const distance=(points,field)=>Math.min(...points.map(v=>field(v)))
  function interior(points,field){
    let minimum=Infinity
    for(let t=0;t<Surface.triangles;t++){
      const [a,b,c]=Surface.faces.slice(3*t,3*t+3).map(i=>points[i])
      for(const weights of [[.5,.5,0],[0,.5,.5],[.5,0,.5],[1/3,1/3,1/3]]){
        const [u,v,w]=weights
        minimum=Math.min(minimum,field(a.map((x,k)=>x*u+b[k]*v+c[k]*w)))
      }
    }
    return minimum
  }
  const row={tick,pin,clasp:errors[0],released:f(8,3)===0,
    torso:distance(onRider,torso),saddle:distance(onSaddle,saddle),
    torsoInterior:interior(onRider,torso),saddleInterior:interior(onSaddle,saddle),
    discontinuity:f(7,3)<0, motion:Math.max(...points.map((p,i)=>Math.hypot(...p.map((x,k)=>
                  x-f(7,k)-f(104+i,k)))))}
  if(tick<180)assert.ok(!row.released&&errors[0]<.001)
  else assert.ok(row.released)
  assert.ok(pin<.001)
  const native=app.rows.find(r=>r.tick===tick)
  if(native)assert.equal(g.digest(),native.digest)
  rows.push(row)
}
const max=k=>Math.max(...rows.map(row=>row[k]))
const min=k=>Math.min(...rows.map(row=>row[k]))
const summary={ticks:rows.length,digest:g.digest(),pinErrorM:max("pin"),
  maxFreeMotionM:max("clasp"),jumps:rows.filter(x=>x.discontinuity).map(x=>x.tick),
  trajectoryErrorM,rebaseMotionM:rows[214].motion,clearanceM:{torso:min("torso"),saddle:min("saddle"),
  torsoInterior:min("torsoInterior"),saddleInterior:min("saddleInterior")},
  penetrationTicks:rows.filter(r=>Math.min(r.torsoInterior,r.saddleInterior)<0).length,
  thicknessM:Textile.fabric[0][1]}
console.log(summary)
writeFileSync(path.join(root,"contact.json"),JSON.stringify({summary,rows},null,2)+"\n")
assert.ok(summary.maxFreeMotionM>.015)
assert.deepEqual(summary.jumps,[151])
assert.equal(summary.penetrationTicks,0)
assert.ok(trajectoryErrorM<.00001)
assert.ok(summary.rebaseMotionM<1.5*Math.max(rows[213].motion,rows[215].motion))
assert.ok(Math.min(...Object.values(summary.clearanceM))>=summary.thicknessM-.001)
