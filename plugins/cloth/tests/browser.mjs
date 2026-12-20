// Exported player equivalence, renderer readback, keyboard and HUD checks.
import assert from "node:assert/strict"
import path from "node:path"
import {createHash} from "node:crypto"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {pathToFileURL} from "node:url"

const {fixture,serve,openGPU,observe}=await import(
    pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=path.resolve(process.argv[2])
const input=async name=>JSON.parse(await readFile(path.join(dir,name+".json")))
const write=async (name,data)=>writeFile(path.join(dir,name+".json"),JSON.stringify(data,null,2)+"\n")
const hash=data=>createHash("sha256").update(data).digest("hex")
const demo=await input("demo"),baked=await input("baked")
const route=await input("recording"),native=await input("checkpoints")
const assets=await input("patterns")
const width=1120,height=700
const wide={eye:[2.12,2.47,7.75],target:[0,1.85,0],fov:36}
const close={eye:[3.86,2.02,4.45],target:[1.99,1.49,.62],fov:37}
const seam={eye:[.45,2.47,3.18],target:[-.46,2.09,.27],fov:34}
const settings=(receipt,compact=false)=>({
  root:receipt.dist,client:"app-"+receipt.build,content:"app-"+receipt.build,width,height,compact
})
const pictures=path.join(dir,"frames")
await mkdir(pictures,{recursive:true})
const capture=(page,name)=>page.screenshot({path:path.join(pictures,name+".png")})
const report={build:demo.build,baseline:baked.build,width,height,profiles:{}}

function packetSummary(data,tick){
  const result={}
  for(let offset=0;offset<44032;offset+=22016){
    const u=(word,component=0)=>data.readUInt32LE(offset+16*word+4*component)
    const f=(word,component=0)=>data.readFloatLE(offset+16*word+4*component)
    assert.equal(f(0),tick)
    assert.equal(u(4,3),1)
    const label=f(0,1)===2?"sail":"mantle"
    const asset=assets[label].records, sim=asset.Surface
    assert.equal(u(4,1),sim.topology)
    assert.equal(u(4,2),sim.binding)
    assert.deepEqual([u(5),u(5,1),u(5,2),u(5,3)],
      [sim.vertices,sim.triangles,asset.Render.vertices,asset.Render.triangles])
    const xyz=(word)=>[f(word),f(word,1),f(word,2)]
    const now=Array.from({length:u(5)},(_,i)=>xyz(8+i))
    const prior=now.map((_,i)=>xyz(104+i))
    const distance=(a,b)=>Math.hypot(...a.map((x,j)=>x-b[j]))
    const pins=now.map((_,i)=>i).filter(i=>f(8+i,3)>0)
    const motion=Math.max(...now.map((x,i)=>distance(x,prior[i])))
    const edge=asset.Stitches?.pairs??[]
    const gap=Array.from({length:asset.Stitches?.count??0},(_,i)=>distance(now[edge[2*i]],now[edge[2*i+1]]))
    const touched=now.filter((_,i)=>f(104+i,3)>0).length
    assert.ok(now.flat().every(Number.isFinite))
    result[label]={id:u(4),topology:u(4,1),binding:u(4,2),pins:pins.length,
      contacts:touched,events:f(0,2),overlay:f(6,3),motion,gap}
  }
  return result
}

function validateScatter(pts,remap,packet){
  const xyz=(view,byte)=>[0,4,8].map(i=>view.readFloatLE(byte+i))
  const length=arr=>Math.hypot(...arr)
  const diff=(a,b)=>a.map((x,i)=>x-b[i])
  const count=remap.readUInt32LE(0)
  if(count===0){
    assert.ok(pts.every(x=>x===0))
    return 0
  }
  remap=remap.subarray(4)
  const head=remap.readUInt32LE(0)*22016
  const f=(i,j=0)=>packet.readFloatLE(head+16*i+4*j)
  assert.equal(remap.readUInt32LE(4),packet.readUInt32LE(head+64))
  assert.equal(remap.readUInt32LE(8),f(0))
  let maximum=0
  for(let i=0;i<pts.length/64;i++){
    const index=remap.readUInt32LE(12+4*i)
    const slice=pts.subarray(i*64,i*64+64)
    if(index===0xffffffff||i>=count){
      assert.ok(slice.every(x=>x===0))
      continue
    }
    const m=672+index
    const weights=[1-f(m,1)-f(m,2),f(m,1),f(m,2)]
    const nodes=weights.map((_,j)=>packet.readUInt32LE(head+296*16+4*(3*f(m)+j)))
    for(const temporal of [0,1]){
      const prior=temporal===1&&f(7,3)>=0
      const p=nodes.map(n=>xyz(packet,head+16*((prior?104:8)+n)))
      const a=diff(p[1],p[0]),b=diff(p[2],p[0])
      const n=[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
      const target=[0,1,2].map(k=>p.reduce((v,q,j)=>v+weights[j]*q[k],
          f(prior?7:6,k)+n[k]*f(m,3)/Math.max(1e-6,length(n))))
      const error=length(diff(xyz(slice,temporal*32),target))
      maximum=Math.max(maximum,error)
      assert.ok(error<.00001)
      assert.equal(slice.readFloatLE(temporal*32+12),1)
      assert.equal(slice.readFloatLE(temporal*32+28),1)
      assert.ok(Math.abs(length(xyz(slice,temporal*32+16))-1)<.00001)
    }
  }
  return maximum
}

async function setup(page,recording){
  return page.evaluate(async rec=>{
    await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
    g.reset(rec.seed,rec.seat)
    for(const command of rec.inputs)g.command(JSON.stringify(command))
    window.sample=async (cam,count=3)=>{
      const digest=g.digest()
      const spans=await draw({...cam,jitter:false,cut:true,alpha:1,seconds:g.tick()/60},count)
      const data=JSON.parse(r.report())
      if(g.digest()!==digest)throw Error("A draw changed the simulation")
      return {tick:g.tick(),digest,frame:data.frame,passes:data.extensions?.packages??[],
              stream:data.geometry.visuals.deformation,
              stages:JSON.parse(r.frame_graph()).stages.map(s=>s.name),
              device:data.device,intervals:spans,profile:data.performance??null}
    }
    window.readcloth=async ()=>{
      const data=JSON.parse(g.ledger()).play.extensions.cloth.channels.deformation
      const gpu=[]
      for(let x=0;x<44032;x+=8192){
        const bytes=await r.extensionData("cloth","mapped",x,0,Math.min(8192,44032-x),1)
        gpu.push(...bytes)
      }
      const streams=[]
      for(const slot of [0,1]){
        const shape=await r.extensionData("cloth","shape",slot*512*64,0,64*64,1)
        const remap=await r.extensionData("cloth","remap",slot*129*16,0,16+64*4,1)
        streams.push({shape:[...shape],remap:[...remap]})
      }
      return {streams,gpu:btoa(String.fromCharCode(...gpu)),cpu:data.data,tick:data.tick}
    }
    return {browser:navigator.userAgent,memory:wasm.memory.buffer.byteLength}
  },recording)
}

for(const compact of [false,true]){
  const name=compact?"compact":"standard"
  const rows=[]
  await fixture(async page=>{
    const platform=await setup(page,route)
    let saved
    const measure=async (tick,cam=wide)=>{
      const size=await page.evaluate(async tick=>{
        const count=tick-g.tick()
        const start=performance.now()
        if(count>0)g.advance(count)
        return {count,cpuMs:performance.now()-start}
      },tick)
      const result=await page.evaluate(async cam=>sample(cam),cam)
      const exports=await page.evaluate(async()=>readcloth())
      assert.equal(result.tick,tick)
      assert.equal(result.digest,native[tick].digest)
      assert.equal(exports.tick,tick)
      assert.ok(exports.cpu===exports.gpu,"GPU and simulation channel disagree")
      const bytes=Buffer.from(exports.cpu,"base64")
      const panels=packetSummary(bytes,tick)
      const scatterErrorM=Math.max(...exports.streams.map(({shape,remap})=>
        validateScatter(Buffer.from(shape),Buffer.from(remap),bytes)))
      const extension=result.passes[0]
      assert.ok(extension)
      if(demo.stream){
        assert.equal(result.stream.historyBytes,4*512*128)
        assert.equal(result.stream.activeDraws,2)
        let previous=-1
        for(const stage of ["plugin.cloth.projectMesh","cloth.deform.shape","shadowNear","forward"]){
          const index=result.stages.indexOf(stage)
          assert.ok(index>previous,stage+" in "+result.stages.join(", "))
          previous=index
        }
        const spans=result.stream.placements.map(placement=>{
          assert.equal(placement.status,"active")
          assert.equal(placement.stride,64)
          return placement.span
        }).sort((a,b)=>a.first-b.first)
        assert.deepEqual(spans,[assets.mantle.visual.deformation.coarse,
                                assets.sail.visual.deformation.coarse])
      }
      const mapped=extension.channels.find(x=>x.used===44032)
      assert.equal(mapped.revision,native[tick].revision)
      return {...size,tick,digest:result.digest,frame:result.frame,intervals:result.intervals,
        hash:hash(bytes),panels,extension,scatterErrorM,stream:result.stream,stages:result.stages}
    }
    for(const tick of [42,70,109,144,179,180,181,207,220]){
      const row=await measure(tick,tick===144||tick===181?close:wide)
      rows.push(row)
      const {sail,mantle}=row.panels
      if(tick===42){
        assert.equal(sail.events,0)
        assert.ok(sail.motion>1e-5)
        await capture(page,name+"-intact")
      }else if(tick===70){
        saved=await page.evaluate(()=>g.save())
        assert.equal(sail.events,3)
        assert.ok(sail.gap[4]>.005 && sail.gap[2]<1e-5 && sail.gap[6]<1e-5)
        const held=await measure(tick,seam)
        assert.equal(held.hash,row.hash)
        await capture(page,name+"-stitches")
      }else if(tick===109){
        assert.equal(sail.events,8)
        assert.ok(Math.max(...sail.gap)>.5)
        await capture(page,name+"-torn")
      }else if(tick===144){
        assert.ok(mantle.contacts>0)
        await capture(page,name+"-fit")
      }else if(tick===179)assert.equal(mantle.pins,7)
      else if(tick===180)assert.equal(mantle.pins,6)
      else if(tick===181)await capture(page,name+"-release")
      else if(tick===220)assert.equal(sail.events,0)
    }
    await page.evaluate(saved=>g.restore(saved),saved)
    const restored=await measure(70)
    assert.equal(restored.hash,rows[1].hash)
    const resumed=await measure(220)
    assert.equal(resumed.hash,rows.at(-1).hash)
    await page.evaluate(()=>g.seek(109))
    const rewind=await measure(109)
    assert.equal(rewind.hash,rows[2].hash)
    const summary=await page.evaluate(()=>{
      const info=JSON.parse(r.report())
      return {device:info.device,graph:info.extensions,metrics:info.timings??null}
    })
    report.profiles[name]={...platform,...summary,rows,restored:true,seek:true}
    await write(name,report.profiles[name])
  },settings(demo,compact))
}

await fixture(async page=>{
  await setup(page,{seed:route.seed,seat:route.seat,inputs:[]})
  const rows=[]
  for(const tick of [42,109,144]){
    const camera=tick===144?close:wide
    const stats=await page.evaluate(async ({tick,camera})=>{
      const count=tick-g.tick()
      const start=performance.now()
      g.advance(count)
      const cpuMs=performance.now()-start
      const sampleInfo=await sample(camera)
      return {count,cpuMs,...sampleInfo}
    },{tick,camera})
    assert.deepEqual(stats.passes,[])
    await capture(page,"baked-"+tick)
    rows.push(stats)
  }
  report.baked=rows
},settings(baked))

await write("browser",report)

// Exercise the actual distributed keyboard path and the public HUD. The
// fixture above never supplies input to this independent player instance.
const server=await serve(demo.dist)
const browser=await openGPU()
try {
  const page=await browser.newPage({viewport:{width:1160,height:720}})
  const errors=observe(page)
  await page.goto(server.url)
  await page.waitForFunction(()=>document.body.dataset.phase==="menu")
  await page.evaluate(async()=>{
    window.current=(await import(document.querySelector("script[type=module]").src)).inspect
  })
  const sequence=[]
  async function act(key,steps,name){
    const start=await page.evaluate(()=>{
      const x=current()
      return {tick:x.tick,state:x.hud?.play||null}
    })
    if(key.startsWith("click.")){
      const rect=await page.evaluate(id=>current().ui.semantics.find(v=>v.id===id).bounds,key.slice(6))
      await page.mouse.click(rect.x+rect.width*.5,rect.y+rect.height*.5)
    }else await page.keyboard.press(key)
    // Events may arrive several simulation ticks after the pre-input sample.
    // Observe a committed HUD change without resending the player's action.
    const delivered=await page.evaluate(()=>current().tick)
    const fields={KeyD:"direction",KeyC:"view",KeyL:"released",KeyG:"overlay",KeyW:"wind"}
    await page.waitForFunction(({key,until,field,prior})=>{
      const x=current(), state=x.hud?.play
      if(x.failure||state?.failed)return true
      if(x.phase!=="playing"||x.tick<until||!state)return false
      if(field&&state[field]===prior?.[field])return false
      if(key==="click.stitch"&&!state.torn)return false
      if(key==="KeyT"&&!(state.torn&&state.open>25))return false
      if(key==="KeyR"&&state.torn)return false
      return true
    },{key,until:Math.max(start.tick+steps,delivered+2),field:fields[key]||null,
        prior:start.state},{timeout:16000})
    const observation=await page.evaluate(()=>{
      const x=current()
      return {tick:x.tick,state:x.hud.play,phase:x.phase,failure:x.failure,focus:x.ui.focus}
    })
    assert.equal(observation.phase,"playing")
    assert.ok(!observation.failure&&!observation.state.failed)
    sequence.push({key,start:start.tick,delivered,...observation})
    if(name)await capture(page,"player-"+name)
    return observation.state
  }
  await capture(page,"player-menu")
  assert.ok((await act("click.enter",40,"initial")).load>30)
  assert.ok((await act("click.stitch",24,"middle")).torn)
  const torn=await act("KeyT",39,"open")
  assert.ok(torn.torn&&torn.open>25)
  assert.equal((await act("KeyD",5)).direction,-1)
  const closeview=await act("KeyC",60,"close")
  assert.equal(closeview.view,1)
  assert.ok(closeview.contacts>0)
  assert.equal((await act("KeyL",5,"unfastened")).released,true)
  assert.equal((await act("KeyL",5)).released,false)
  for(const [i,title] of ["pins","constraints","contact","strain","density","cloth"].entries()){
    assert.equal((await act("KeyG",6,title)).overlay,i<5?i+1:0)
  }
  assert.equal((await act("KeyR",28,"mended")).torn,false)
  assert.equal((await act("KeyW",5)).wind,2)
  assert.equal((await act("KeyW",5,"calm")).wind,0)
  assert.ok((await act("Space",15,"gust")).gust>0)
  assert.deepEqual(errors,[])
  report.player=sequence
  await write("browser",report)
} finally {
  await browser.close()
  await server.close()
}
