// Compare an exported guest on one committed tick with only its light list
// overridden. The command sequence, volumes, camera and renderer stay fixed.
import {strict as assert} from 'node:assert'
import {readFile, writeFile, mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import os from 'node:os'
const root=resolve(process.argv[2])
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const get=async f=>JSON.parse(await readFile(resolve(root,f+'.json'),'utf8'))
const a=await get('author'),samples=await get('lights')
const client='app-'+a.build
const trace={sdk:a.sdk,release:a.lock.sha256,guest:a.guest,build:a.build,
  host:{cpus:os.cpus().length,load:os.loadavg(),os:os.platform(),release:os.release()},profiles:{}}
const save=()=>writeFile(resolve(root,'illumination.json'),JSON.stringify(trace,null,2)+'\n')
for(const profile of (process.argv[3]?[process.argv[3]]:['standard','compact','film'])){
 const compact=profile==='compact',film=profile==='film'
 const width=compact?768:film?640:1152,height=width*9/16
 const dst=resolve(root,profile)
 await mkdir(dst,{recursive:true})
 const records=trace.profiles[profile]={}
 await fixture(async(page,errors)=>{
  await page.evaluate(async()=>{
   await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
   g.reset(world.game.seed,0)
   window.shot=async({tick,camera,off,alpha,film})=>{
    if(tick<g.tick()||film)g.seek(tick)
    else if(tick>g.tick())g.advance(tick-g.tick())
    const digest=g.digest()
    if(tick!==g.tick())throw Error('Tick mismatch')
    const opts={...camera,alpha,scale:1,jitter:false,seconds:tick/60,cut:true,clearGi:true,
                ...(off?{lights:[]}:{})}
    await draw(opts,6)
    const info=JSON.parse(r.report()),graph=JSON.parse(r.frame_graph())
    const [w,h]=info.internal
    const bins={},gi=[0,0,0],sum=(values,area)=>{
      const stride=values.length/area,rgb=[0,0,0]
      if(![3,4].includes(stride)||!values.every(Number.isFinite))throw Error('Invalid linear RGB')
      for(let i=0;i<values.length;i+=stride)for(let j=0;j<3;j++)rgb[j]+=values[i+j]/area
      return rgb
    }
    if(film){
        r.filmSample(1,true,false)
        const b=await r.filmPixels(Math.floor(.62*h),8)
        bins.hearth=sum(new Float32Array(b.buffer,b.byteOffset,b.byteLength/4),w*8)
    }else{
        for(const [name,x,y] of [['brick',.27,.59],['stone',.81,.69],['floor',.49,.88],
           ['plume',.47,.59],['hood',.50,.23]]){
           const k=32
           bins[name]=sum(await r.linearPixels(Math.floor(w*x)-16,Math.floor(h*y)-16,k,k),k*k)
        }
    }
    const field=await r.probeField()
    if(!field.every(Number.isFinite))throw Error('Invalid probe')
    for(let i=0;i<field.length;i+=36)if(field[i+19])
       for(let j=0;j<3;j++)gi[j]+=field[i+j]
    if(digest!==g.digest()||tick!==g.tick())throw Error('Rendering mutated gameplay')
    return {tick,frame:graph.frame,digest,alpha,off,internal:[w,h],gi,bins,
            lights:info.localLights,published:info.pluginLights}
   }
  })
  if(film)await page.evaluate(end=>{
    // Construct a complete take before the first random access into it.
    r.filmStart(2048)
    for(let t=0;t<=end;t++){
      if(t&&g.advance(1)!==t)throw Error('Early end during film key generation')
      r.filmKey(g)
    }
  },Math.max(...samples.map(s=>s.tick)))
  const render=async(name,tag,{off=false,alpha=1,camera=a.views[0],image=false}={})=>{
    const data=samples.find(s=>s.name===name)
    const row=records[tag]=await page.evaluate(x=>shot(x),{tick:data.tick,camera,alpha,off,film})
    assert.equal(row.digest,data.digest)
    if(image&&!film){
        const bytes=await page.screenshot({path:resolve(dst,tag+'.png')})
        row.image=tag+'.png'
        row.sha256=createHash('sha256').update(bytes).digest('hex')
    }
    await save()
    const q=data.light
    assert.equal(row.published.published,q.published?1:0)
    if(off||!q.published){
      assert.equal(row.lights.length,0)
      if(off&&q.published)assert.equal(row.published.rows[0].status,'override')
    }else{
      assert.equal(row.published.tiled,1)
      assert.equal(row.lights.length,1)
      const s=row.lights[0],pred=q.previousLumens*(1-alpha)+q.lumens*alpha
      assert.equal(s.plugin,'fluids')
      assert.equal(s.lightId,q.lightId)
      assert.equal(s.publishedTick,data.tick)
      assert(Math.abs(s.lumens-pred)<.002)
      assert(s.position.every((x,j)=>Math.abs(x-(q.previous[j]*(1-alpha)+q.position[j]*alpha))<.00002))
    }
    return row
  }
  const coal=await render('coal','coldStart')
  const flare=await render('flare','ignition',{image:true})
  const on=await render('plume','hot',{image:true})
  const blocked=await render('plume','noLight',{off:true,image:true})
  const repeat=await render('plume','restored')
  const veil=await render('veil','baffle',{image:true})
  const t0=await render('shut','start',{alpha:0})
  const mid=await render('shut','mid',{alpha:.5})
  const t1=await render('shut','end',{image:true})
  const cool=await render('embers','cooling')
  const empty=await render('cooled','cleared',{image:true})
  const seek=await render('plume','seek')
  for(const test of [repeat,seek]){
    assert.deepEqual(test.lights,on.lights)
    assert.equal(test.digest,on.digest)
  }
  assert(on.lights[0].lumens>t1.lights[0].lumens && t1.lights[0].lumens>cool.lights[0].lumens)
  assert(t0.lights[0].lumens>mid.lights[0].lumens && mid.lights[0].lumens>t1.lights[0].lumens)
  assert.deepEqual(errors,[])
  console.log(profile,'RGB',on.bins,blocked.bins,'indirect',on.gi,blocked.gi)
 },{root:a.export,client,content:client,width,height,compact})
}
trace.host.endLoad=os.loadavg()
await save()
