// Compare sealed WebGPU views with the same game, seed and controls.
// Execute after presentation.py prepare and before presentation.py verify.
import assert from "node:assert/strict"
import {createHash} from "node:crypto"
import {readFile,writeFile} from "node:fs/promises"
import {createRequire} from "node:module"
import {resolve,join} from "node:path"
import {pathToFileURL} from "node:url"
const {fixture}=await import(process.env.VFX_SDK
  ?pathToFileURL(resolve(process.env.VFX_SDK,"tests/runtime/harness.mjs")).href
  :"../../../tests/runtime/harness.mjs")
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const [root,requested]=process.argv.slice(2)
const out=resolve(root),width=640,height=360
const hash=b=>createHash("sha256").update(b).digest("hex")
const store=(file,value)=>writeFile(file,JSON.stringify(value,null,2)+"\n")

async function run(folder,profile,enabled){
  const read=async k=>JSON.parse(await readFile(join(folder,k+".json")))
  const [auth,native,scene]=await Promise.all([read("author"),read("native"),read("scene")])
  const grid=scene.grid===true
  assert.equal(hash(await readFile(join(auth.export,auth.client,"player_bg.wasm"))),auth.playerSha256)
  const frames=[],images={}
  const proof={profile,width,height,enabled,release:auth.release,build:auth.build,player:auth.playerSha256,
    seed:native.seed,frames}
  await fixture(async page=>{
    proof.browser=page.context().browser().version()
    proof.device=await page.evaluate(async ({seed,query,grid})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,0)
      let save
      globalThis.snap=async ({tick,digest,restore,otherView})=>{
        if(restore)g.restore(save)
        while(g.tick()<tick){
          const before=g.tick()
          g.advance(Math.min(6,tick-before))
          if(g.tick()===before)throw Error("stalled")
        }
        if(g.tick()!==tick||g.digest()!==digest)throw Error("native mismatch "+tick)
        if(tick===14)save=g.save()
        const camera={eye:[0,1,4.4],target:[0,1,0],fov:34,alpha:.45,jitter:false,
          seconds:tick/60,exposure:1,effects:false,cut:true,clearGi:true}
        if(otherView)camera.eye=[.5,2.3,4.8]
        await draw(camera,2)
        const frame=r.frame_number()
        const extensionQueries=JSON.parse(g.extension_queries(JSON.stringify(query)))
        async function words(name,n){
          const b=await r.extensionData("vfx",name,0,0,4*n,1)
          return [...new Uint32Array(b.buffer,b.byteOffset,n)]
        }
        const counters=await words("counters",96)
        if(counters[0]!==tick||counters[1]!==frame||extensionQueries.tick!==tick)
          throw Error("stale guest or GPU observation")
        const buffers={}
        for(const [k,n] of Object.entries({source:1152,extra:288,particles:1152,endpoints:288,
            pose:288,controls:136,looks:grid?3408:600}))buffers[k]=await words(k,n)
        if(grid)buffers.fields=await words("fields",66*4*64)
        const pkg=JSON.parse(r.report()).extensions.packages.find(x=>x.id==="vfx")
        if(g.digest()!==digest||frame!==r.frame_number())throw Error("report changed timeline")
        return {camera,digest,buffers,pkg,counters,frame,queries:extensionQueries.rows}
      }
      return JSON.parse(r.report()).device
    },{seed:native.seed,query:native.query,grid})
    const steps=[["early",6],["raised",12],["paused",14],["hold",16],["jump",24]]
    if(enabled)steps.push(["repeat",24])
    if(grid&&enabled)steps.push(["otherView",24])
    steps.push(["clear",31])
    if(enabled)steps.push(["restored",24,true])
    for(const [label,tick,restore] of steps){
      const nativeStep=native.samples.find(row=>row.tick===tick)
      const row=await page.evaluate(args=>snap(args),{tick,digest:nativeStep.digest,restore,otherView:label==="otherView"})
      const {buffers,counters,pkg,queries}=row
      // Preserve exact little-endian words for offline diagnosis and independent replay.
      await store(join(folder,profile+"-"+label+"-rows.json"),{tick,frame:row.frame,buffers,counters,pkg})
      assert.deepEqual(queries,nativeStep.rows)
      const filename=profile+"-"+label+".png"
      const image=PNG.sync.read(await page.screenshot({path:join(folder,filename)}))
      assert.equal(image.width,width)
      assert.equal(image.height,height)
      images[label]=image.data
      const rgbaSha256=hash(image.data)
      const live=tick<30?72:0
      assert.deepEqual([counters[2],counters[15]],[live,0])
      const used=Object.fromEntries(pkg.channels.map(c=>[c.id,c.used]))
      assert.deepEqual(used,{particles:live*64,extras:live*16,veils:0,sight:0,display:enabled&&live?544:0})
      assert(pkg.channels.every(c=>c.publishedTick===tick))
      const sha=Object.fromEntries(Object.entries(buffers).map(([k,v])=>[k,hash(Buffer.from(Uint32Array.from(v).buffer))]))
      if(enabled)assert.equal(sha.looks,scene.graphics.looks.sha256)
      else assert(!buffers.looks.some(Boolean))
      const floats=k=>new Float32Array(Uint32Array.from(buffers[k]).buffer)
      const source=floats("source"),extra=floats("extra"),particles=floats("particles")
      const endpoints=floats("endpoints"),pose=floats("pose"),controls=floats("controls")
      if(!live){
        for(const [name,data] of Object.entries(buffers))if(!["looks","fields"].includes(name))
          assert(!data.some(Boolean),"stale "+name)
      }
      let maxAbs=0,changed=0,bypassed=0
      const samples=[]
      const check=(a,b)=>{
        const err=Math.abs(a-b)
        assert(err<2e-5,label+": "+a+" vs "+b)
        maxAbs=Math.max(maxAbs,err)
      }
      let field
      if(grid){
        const tiles=floats("fields")
        const markers=Array.from({length:64},(_,i)=>tiles[i*264+7])
        const steps=enabled&&live?64*buffers.looks[3200]:0
        assert.deepEqual(markers,[steps,...Array(63).fill(0)])
        field={markers}
        if(enabled&&live){
          assert(steps>0)
          const instanceTick=tick-Math.min(4,Math.max(0,tick-12))
          const meta=[-1.8,.5,0,0,3.6,1,instanceTick/60]
          meta.forEach((v,i)=>check(v,tiles[i]))
          field.cells=Array.from({length:64},(_,i)=>[...tiles.slice(8+4*i,12+4*i)])
        }
        if(!enabled)assert(!buffers.fields.some(Boolean))
      }
      for(let i=0;i<live;i++){
        const start=i*16,prev=4*i
        const flags=buffers.source[start+14],emitter=(flags>>>16)&255,instance=(flags>>>24)&15
        assert(emitter<3&&instance<2)
        const reducedFlash=instance===1
        const height=instance===0&&tick>=10?.34:.08
        if(enabled){
          check(controls[68*instance],+reducedFlash)
          check(controls[68*instance+1],1)
          check(controls[68*instance+4],height)
          if(grid){
            const paused=instance===0?Math.min(4,Math.max(0,tick-12)):0
            check(controls[68*instance+2],(tick-paused)/60)
            check(controls[68*instance+3],1)
          }
        }
        const decode=(data,prior)=>({
          position:[...data.slice(start,start+3)],previous:[...prior.slice(prev,prev+3)],
          velocity:[...data.slice(start+4,start+7)],tint:[...data.slice(start+8,start+12)],
          size:data[start+12],rotation:prior[prev+3],id:buffers.source[start+15]})
        const particle={...decode(source,extra),age:source[start+3],life:source[start+7],reducedFlash}
        const display=decode(particles,endpoints)
        const expected=[...source.slice(start,start+14)]
        const endpoint=[...extra.slice(prev,prev+4)]
        if(enabled&&!reducedFlash&&grid){
          changed++
          const [x,y]=particle.position
          const coord=v=>Math.min(1,Math.max(0,v))*7
          const u=coord((x+1.8)/3.6),v=coord(y-.5),ix=Math.floor(u),iy=Math.floor(v)
          const get=(x,y,j)=>field.cells[Math.min(7,y)*8+Math.min(7,x)][j]
          const mix=(a,b,t)=>a+(b-a)*t
          const h=(j,y)=>mix(get(ix,y,j),get(ix+1,y,j),u-ix)
          const sample=j=>mix(h(j,iy),h(j,iy+1),v-iy)
          expected[1]+=sample(0)
          endpoint[1]+=sample(0)
          expected.splice(8,3,1+sample(1),.5,1-sample(1))
        }else if(enabled&&!reducedFlash&&emitter!==0){
          changed++
          if(emitter===1){
            const delta=Math.sin(particle.age*8+(particle.id&15)*.375)*height
            expected[1]+=delta
            endpoint[1]+=delta
            expected[12]*=1+height
          }else{
            const [x,y]=particle.velocity,n=Math.hypot(x,y)
            expected.splice(4,3,y/n,-x/n,0)
            if(particle.age>.15)expected.splice(8,3,3,.18,.01)
            endpoint[3]+=particle.age/particle.life
          }
        }else{
          bypassed++
          assert.deepEqual(buffers.source.slice(start,start+16),buffers.particles.slice(start,start+16))
          assert.deepEqual(buffers.extra.slice(prev,prev+4),buffers.endpoints.slice(prev,prev+4))
        }
        if(enabled&&(grid||emitter)&&!samples.some(s=>s.instance===instance&&s.emitter===emitter))
          samples.push({emitter,instance,params:{height:controls[68*instance+4]},particle,display,
            ...(grid?{instanceTick:Math.round(controls[68*instance+2]*60)}:{})})
        assert.deepEqual(buffers.source.slice(start+14,start+16),buffers.particles.slice(start+14,start+16))
        expected.forEach((v,j)=>check(v,particles[start+j]))
        endpoint.forEach((v,j)=>check(v,endpoints[prev+j]))
        const alpha=(flags&(1<<28))?1:row.camera.alpha
        for(let j=0;j<3;j++)check(pose[prev+j],expected[j]*alpha+endpoint[j]*(1-alpha))
        check(pose[prev+3],endpoint[3])
      }
      assert.equal(changed,enabled&&live?(grid?36:33):0)
      frames.push({label,tick,filename,rgbaSha256,sha,changed,bypassed,samples,maxAbs,field,
        frame:row.frame,digest:row.digest,used,counters,camera:row.camera,passes:pkg.passes})
    }
  },{root:auth.export,client:auth.client,content:auth.client,width,height,compact:profile==="compact"})
  assert.equal(proof.device.backend,"BrowserWebGpu")
  await store(join(folder,profile+"-frames.json"),proof)
  return {proof,images}
}

function difference(a,b){
  let changed=0,visible=0,peak=0
  for(let i=0;i<a.length;i+=4){
    const d=Math.max(...[0,1,2].map(j=>Math.abs(a[i+j]-b[i+j])))
    if(d)changed++
    if(d>=8)visible++
    peak=Math.max(peak,d)
  }
  return {changed,visible,peak}
}
for(const profile of requested?[requested]:["standard","compact"]){
  assert(["standard","compact"].includes(profile))
  const off=await run(join(out,"off"),profile,false)
  const on=await run(out,profile,true)
  for(const k of ["browser","release","player","seed"])assert.equal(on.proof[k],off.proof[k])
  const frame=k=>on.proof.frames.find(row=>row.label===k)
  const effects={}
  for(const control of off.proof.frames){
    const row=frame(control.label)
    assert.deepEqual(row.camera,control.camera)
    assert.equal(row.sha.source,control.sha.source)
    assert.equal(row.sha.extra,control.sha.extra)
    const d=difference(on.images[row.label],off.images[row.label])
    if(row.tick<30)assert(d.visible>100,row.label)
    else assert.equal(d.changed,0)
    effects[row.label]=d
  }
  const replay={}
  for(const label of ["repeat","restored"]){
    assert.deepEqual(frame(label).sha,frame("jump").sha)
    replay[label]=difference(on.images[label],on.images.jump)
    assert.equal(replay[label].changed,0)
  }
  assert.deepEqual(frame("hold").samples.filter(x=>x.instance===0),frame("paused").samples.filter(x=>x.instance===0))
  if(frame("jump").field){
    assert.deepEqual(frame("otherView").field,frame("jump").field)
    assert.deepEqual(frame("paused").field,frame("hold").field)
    assert.notDeepEqual(frame("raised").field,frame("early").field)
    assert.notEqual(frame("otherView").rgbaSha256,frame("jump").rgbaSha256)
  }
  const result={profile,release:on.proof.release,player:on.proof.player,builds:[on.proof.build,off.proof.build],
    threshold:"8/255 any channel",effects,replay,maxAbs:Math.max(...on.proof.frames.map(f=>f.maxAbs))}
  await store(join(out,profile+"-comparison.json"),result)
  console.log(JSON.stringify(result))
}
