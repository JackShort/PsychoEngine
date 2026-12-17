// Seekable fabric recording through public channels and gameplay poses.
import {readFileSync,writeFileSync} from "node:fs"
import {createHash} from "node:crypto"
import {pathToFileURL} from "node:url"
import path from "node:path"
import assert from "node:assert/strict"

const sha=x=>createHash("sha256").update(x).digest("hex")
const save=(file,data)=>writeFileSync(file,JSON.stringify(data)+"\n")
const mix=(a,b,t)=>a.map((value,i)=>value+(b[i]-value)*t)
const compatible=(a,b)=>a.topology===b.topology&&a.binding===b.binding&&a.eventCount===b.eventCount&&
   a.id===b.id&&!b.cut

export function sample(cache,label,timeTicks){
  if(!Number.isFinite(timeTicks)||timeTicks<cache.first||timeTicks>cache.last)throw RangeError("outside fabric cache")
  const i=Math.floor(timeTicks)-cache.first
  const a=cache.frames[i].panels[label]
  const b=cache.frames[Math.min(i+1,cache.frames.length-1)].panels[label]
  const t=timeTicks-Math.floor(timeTicks)
  if(t===0||!compatible(a,b))return a
  return {...a,origin:mix(a.origin,b.origin,t),points:a.points.map((p,k)=>mix(p,b.points[k],t)),
          wind:mix(a.wind,b.wind,t)}
}
// Event order need not match asset order. Masks always index the cooked
// Stitches array, including the high word for panels with 33–64 stitches.
export function damageMask(stitches,events){
  const out=[0,0]
  for(const {seam,segment} of events){
    const i=stitches?.seam?.findIndex((v,k)=>k<stitches.count&&v===seam&&stitches.segment[k]===segment)
    if(!Number.isInteger(i)||i<0||i>=64||out[i>>>5]&(1<<(i&31)))throw Error("unknown or duplicate seam event")
    out[i>>>5]=(out[i>>>5]|(1<<(i&31)))>>>0
  }
  return out
}
export function playback(cache,label,current,previous=current){
  const a=sample(cache,label,current)
  const b=sample(cache,label,previous)
  const pad=(array,empty)=>Array.from({length:96},(_,i)=>array[i]??empty)
  return {enabled:true,solver:cache.solver,topology:a.topology,binding:a.binding,
    sampleTick:Math.floor(current),origin:a.origin,previousOrigin:b.origin,
    current:pad(a.points,[0,0,0]),previous:pad(b.points,[0,0,0]),pinned:pad(a.pinned,false),
    wind:a.wind,pressure:a.pressure,opened:a.opened??[0,0],events:a.eventCount,discontinuity:!compatible(b,a)||Math.abs(current-previous)>1}
}

export function shutters(cache,label,center,exposure,count){
  assert(Number.isInteger(count)&&count>0&&count<=256)
  return Array.from({length:count},(_,i)=>sample(cache,label,center+((i+.5)/count-.5)*exposure))
}

// Resume only from complete tick-aligned solver samples. The guest verifies
// the solver, material point history and recorded velocity before use.
export function distantSample(cache,label,tick){
  if(!Number.isInteger(tick)||tick<=cache.first||tick>cache.last) throw RangeError("need adjacent ticks")
  const now=sample(cache,label,tick), prior=sample(cache,label,tick-1)
  if(!now.motion || !compatible(prior,now) || cache.solver!==102)
    throw RangeError("incompatible solver, tear boundary, topology change or missing velocity")
  return {Playback:playback(cache,label,tick,tick-1),ClipMotion:now.motion}
}
// Use a single integer record when streaming consecutive recorded samples
// through Psychoscript. The game can e.write(owner,"ClipFrame",frame) once.
export function clipFrame(cache,label,tick){
  const {Playback:b, ClipMotion:m}=distantSample(cache,label,tick)
  const count=sample(cache,label,tick).points.length
  if(count<3 || count>96)throw RangeError("invalid point count")
  const words=Array(896).fill(0)
  const bits=new DataView(new ArrayBuffer(4))
  function scalar(x){
    if(!Number.isFinite(x) || !Number.isFinite(Math.fround(x))) throw RangeError("nonfinite pose")
    bits.setFloat32(0,x,true)
    return bits.getUint32(0,true)
  }
  function vec(start,point){
    if(!Array.isArray(point)||point.length!==3)throw RangeError("invalid vector")
    for(let i=0;i<3;i++)words[start+i]=scalar(point[i])
  }
  const prefix=[1,b.solver,b.topology,b.binding,b.sampleTick,count,m.before,m.after]
  for(const [i,value] of prefix.entries())words[i]=value
  vec(8,b.origin)
  vec(11,b.previousOrigin)
  vec(14,b.wind)
  words[17]=scalar(b.pressure)
  words[18]=b.events
  words[19]=Number(b.discontinuity)
  words[20]=b.opened[0]
  words[21]=b.opened[1]
  for(let i=0;i<count;i++){
    if(b.pinned[i])words[22+(i>>>5)]=(words[22+(i>>>5)]|(1<<(i&31)))>>>0
    const start=32+9*i
    vec(start,b.current[i])
    vec(start+3,b.previous[i])
    vec(start+6,m.velocity[i])
  }
  if(!words.every(x=>Number.isSafeInteger(x)&&x>=0&&x<=0xffffffff))throw RangeError("invalid sample header")
  return {enabled:true,words}
}

function fnv(name){
  let hash=2166136261
  for(const byte of new TextEncoder().encode(name))hash=Math.imul(hash^byte,16777619)>>>0
  return hash
}
function block(bytes,offset=0){
  return {
    u:(row,slot=0)=>bytes.readUInt32LE(offset+16*row+4*slot),
    f:(row,slot=0)=>bytes.readFloatLE(offset+16*row+4*slot),
    xyz:row=>[0,1,2].map(j=>bytes.readFloatLE(offset+16*row+4*j))
  }
}
export function decode(g,patterns){
  const tick=g.tick()
  const play=JSON.parse(g.ledger()).play
  const cloth=play.extensions.cloth.channels
  assert.equal(cloth.timeline.tick,tick)
  assert.equal(cloth.deformation.tick,tick)
  const surface=Buffer.from(cloth.deformation.data,"base64")
  const timeline=Buffer.from(cloth.timeline.data,"base64")
  const motion=Buffer.from(cloth.qualityMotion?.data??"","base64")
  const samples=new Map()
  assert.equal(motion.length%1568,0)
  for(let j=0;j<motion.length/1568;j++){
    const row=block(motion,1568*j)
    assert.equal(row.u(0),tick)
    assert(!samples.has(row.u(0,1)))
    samples.set(row.u(0,1),row)
  }
  const panels={}
  for(let i=0;i<surface.length/22016;i++){
    const a=block(surface,22016*i),b=block(timeline,1120*i)
    assert.equal(a.u(4,0),b.u(0,1))
    const variant=a.u(4,3)&255
    assert(variant===1 || variant===2)
    assert.equal(a.f(0),tick)
    assert.equal(b.u(0,2),tick)
    assert.equal(b.u(5),102)
    const topology=a.u(4,1),binding=a.u(4,2)
    const label=Object.keys(patterns).find(k=>["Surface","LowerSurface"].some(name=>{
      const s=patterns[k].records[name]
      return s?.binding===binding && s?.topology===topology && a.u(4,0)===fnv(k)
    }))
    assert.ok(label,"No matching owner, binding and topology")
    const records=patterns[label].records
    const lower=records.LowerSurface?.topology===topology
    const selected=lower?"Lower":""
    assert.equal(variant,lower&&records.QualityRange?.reconstruct?2:1)
    const n=a.u(5),eventCount=b.u(0,3)
    panels[label]={id:b.u(0,1),topology,binding,pose:play.poses[label],
      wind:a.xyz(3),pressure:a.f(3,3),origin:a.xyz(6),cut:a.f(7,3)<0,
      flow:{external:b.f(2,3)>0,mean:b.xyz(3),gust:b.xyz(4),sourceTick:b.u(1,2),receivedTick:b.u(1,3)},
      points:Array.from({length:n},(_,j)=>a.xyz(8+j)),
      pinned:Array.from({length:n},(_,j)=>a.f(8+j,3)>0),
      eventCount,events:Array.from({length:eventCount},(_,j)=>({
        seam:b.u(6+j),segment:b.u(6+j,1),cause:b.u(6+j,2),tick:b.u(6+j,3)}))}
    panels[label].opened=damageMask(records[selected+"Stitches"],panels[label].events)
    const m=samples.get(a.u(4,0))
    if(m){
      assert.equal(m.u(0,2),topology)
      assert.equal(m.u(0,3),binding)
      assert.equal(m.u(1,2),n)
      assert.equal(m.u(1,3),102)
      panels[label].motion={before:m.u(1),after:m.u(1,1),
        velocity:Array.from({length:96},(_,j)=>m.xyz(2+j))}
    }
  }
  return {tick,seconds:tick/60,digest:g.digest(),panels}
}

export async function capture(dir,warmup=20){
  const read=n=>JSON.parse(readFileSync(path.join(dir,n+".json")))
  const app=read("demo"),take=read("recording"),patterns=read("patterns")
  const base=path.join(app.dist,"app-"+app.build)
  const bytes=name=>readFileSync(path.join(base,name))
  const {initSync,Game}=await import(pathToFileURL(path.join(base,"player.js")))
  initSync({module:bytes("player_bg.wasm")})
  const g=new Game(bytes("world.json").toString(),bytes("orders.psbc"))
  g.reset(take.seed,take.seat)
  for(const row of take.inputs)g.command(JSON.stringify(row))
  assert(warmup>=0&&warmup<take.ticks)
  if(warmup)g.advance(warmup)
  const cache={format:1,solver:102,hz:60,warmup,first:warmup+1,last:take.ticks,
    hashes:app.assets,build:app.build,take:take.digest,frames:[]}
  while(g.tick()<take.ticks){
    const tick=g.tick()
    g.advance(1)
    assert.equal(g.tick(),tick+1)
    cache.frames.push(decode(g,patterns))
  }
  assert.equal(g.digest(),take.digest)
  for(const tick of [70,181,42,109]){
    g.seek(tick)
    assert.deepEqual(decode(g,patterns),cache.frames[tick-cache.first])
  }
  const intact=sample(cache,"sail",47),torn=sample(cache,"sail",48)
  assert.equal(intact.eventCount,0)
  assert.equal(torn.eventCount,3)
  assert.deepEqual(sample(cache,"sail",47.75),intact)
  assert.deepEqual(torn.events.map(e=>e.segment),[3,4,5])
  assert.deepEqual(shutters(cache,"sail",48,1,4).map(x=>x.eventCount),[0,0,3,3])
  const frames=[42,69.5,109,181,210].map(t=>playback(cache,"sail",t,t-.5))
  save(path.join(dir,"cache.json"),cache)
  save(path.join(dir,"samples.json"),frames)
  save(path.join(dir,"cache-proof.json"),{frames:cache.frames.length,solver:cache.solver,
    selected:frames.map(x=>({sample:x.sampleTick,events:x.events})),digest:take.digest,
    cacheSha256:sha(readFileSync(path.join(dir,"cache.json")))})
  return cache
}
if(process.argv[1]&&import.meta.url===pathToFileURL(path.resolve(process.argv[1])).href){
  await capture(path.resolve(process.argv[2]))
}
