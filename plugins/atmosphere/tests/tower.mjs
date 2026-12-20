// Isolated project controls and paired primary lights, using the public
// distribution's real WebGPU readbacks. Do not edit cloud buffers here.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const root=resolve(process.argv[2]), sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const record=JSON.parse(await readFile(resolve(root,'route.json')))
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const client='app-'+record.build
const pose=(eye,target,fov=60)=>({eye,target,fov})
const path={
  below:pose([5,18,142],[-.5,56,45]),
  climb:pose([1,44,90],[-2,58,-30]),
  inside:pose([-5,60,4.72],[-1,58,-45]),
  high:pose([-7,93,-36],[-1,35,-49]),
  above:pose([-19,146,-78],[2,38,0],64),
  exit:pose([12,95,-101],[0,91,-160]),
  shadow:pose([123,68,42],[123,0,-14],72),
  edit:pose([39,53,114],[6,47,-27],60)
}
const day=[-.87,.43,.05],night=[.33,-.74,-.52]
async function setup(compact){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  g.reset(world.game.seed,0)
  const read=(name,x,y,w,h=1)=>r.extensionData('atmosphere',name,x,y,w,h)
  const buffer=async (name,x,n)=>Array.from(new Float32Array((await read(name,x,0,n)).buffer))
  async function scan(name){
    const w=compact?192:384,h=compact?108:216
    const totals=Array.from({length:4},()=>({min:Infinity,max:-Infinity,sum:0,squares:0}))
    let n=0,far=0,veiled=0,clear=0,full=0
    for(let j=0;j<8;j++){
       const block=await read(name,0,Math.floor((j+.5)*h/8)-1,w,2)
       const a=new Float16Array(block.buffer,block.byteOffset,block.byteLength/2)
       for(let i=0;i<a.length;i+=4){
          for(let c=0;c<4;c++){
             const x=a[i+c],t=totals[c]
             if(!Number.isFinite(x))throw Error(name+' non-finite')
             t.sum+=x;t.squares+=x*x;t.min=Math.min(t.min,x);t.max=Math.max(t.max,x)
          }
          if(name==='stormMetrics'){
            if(a[i+3]>43&&a[i+3]<59000){
              far++
              if(a[i+1]<.45)veiled++
            }
            if(a[i+1]>.98)clear++
            if(a[i+1]<.1)full++
          }
          n++
       }
    }
    const vals=totals.map(t=>({min:t.min,max:t.max,mean:t.sum/n,
      sd:Math.sqrt(Math.max(0,t.squares/n-(t.sum/n)**2))}))
    if(name==='stormRadiance')return {r:vals[0],g:vals[1],b:vals[2]}
    return {n,far,veiled,clear,full,depth:vals[0],through:vals[1],shadow:vals[2],distance:vals[3]}
  }
  window.study=async({tick,camera,sun})=>{
     if(g.tick()<tick)g.advance(tick-g.tick())
     const digest=g.digest(), cam={...camera,sun,strength:3.76,jitter:false,alpha:1,seconds:2/60}
     await draw({...cam,cut:true,clearGi:true})
     const first=await buffer('stormCache',0,80)
     await draw(cam,2)
     const stable=await buffer('stormCache',0,80)
     const report=JSON.parse(r.report())
     const metrics=await scan('stormMetrics'),color=await scan('stormRadiance')
     const bank=await buffer('storm',132*16,6*16)
     const graph=JSON.parse(r.frame_graph())
     if(g.digest()!==digest||graph.tick!==tick||report.frame!==graph.frame)throw Error('stale state or frame')
     return {tick,frame:graph.frame,digest,camera,sun,optics:report.atmosphere.optics,
       bank,color,metrics,cache:first,stable:stable.slice(16,20)}
  }
  return {device:JSON.parse(r.report()).device,browser:navigator.userAgent}
}
// Keep the first 2/60 s sky time for every comparison. Weather configuration
// advances only for each requested discrete shape edit in project data.
const labels=['deck','bank','cumulus','tower','restore','spire','anvil','feather','restoreTower','restoreAnvil']
const recipe=JSON.parse(await readFile(resolve(root,'recipe.json')))
const restore={restore:'deck',restoreTower:'tower',restoreAnvil:'anvil'}
const poses=['below','climb','inside','high','above','exit']
const small=Boolean(process.env.COMPACT)
const dest=resolve(root,small?'compact':'standard')
await mkdir(dest,{recursive:true})
const width=small?640:896, height=width*9/16
const samples={}
await fixture(async page=>{
  const machine=await page.evaluate(setup,small)
  for(let idx=0;idx<labels.length;idx++){
    const tick=2+idx*2,name=labels[idx],shape=recipe.frames[idx].shape
    const native=record.observations.find(x=>x.tick===tick)
    for(const [light,sun] of [['day',day],['moon',night]]){
      for(const id of restore[name]?['below','inside']:poses){
         const key=[name,light,id].join('-')
         const r=await page.evaluate(x=>study(x),{tick,camera:path[id],sun})
         assert.equal(r.digest,native.digest)
         assert.equal(r.optics.primary,light==='day'?'sun':'moon')
         assert.equal(r.bank[1],shape)
         const c=recipe.frames[idx]
         const expected=[...c.center,c.coverage,...c.extent,c.density,c.anvil,c.erosion,c.softness,c.deformation]
         for(let j=0;j<expected.length;j++)assert(Math.abs(r.bank[4+j]-expected[j])<1e-4)
         assert.deepEqual(r.stable.slice(-2),[0,0])
         assert.equal(r.cache[18],Number(id==='below'&&light==='day'))
         if(light==='moon')for(const f of ['depth','through']){
           for(const k of ['min','max','mean','sd'])assert(Math.abs(samples[name+'-day-'+id].metrics[f][k]-r.metrics[f][k])<.0001)
         }
         const m=r.metrics
         assert(m.through.min>=0&&m.through.max<=1&&m.shadow.min>=0&&m.shadow.max<=1)
         if(id==='exit')assert.equal(m.clear,m.n)
         if(id==='inside')assert(m.depth.sd>.1&&m.far>100)
         if(id==='below'||id==='above')assert(m.depth.max>.25)
         const jpeg=await page.screenshot({type:'jpeg',quality:90})
         r.jpeg=sha(jpeg)
         samples[key]=r
         if(restore[name]){
            const original=samples[restore[name]+'-'+light+'-'+id]
            assert.deepEqual(r.metrics,original.metrics)
            assert.deepEqual(r.color,original.color);assert.equal(r.jpeg,original.jpeg)
            console.log(key,r.jpeg===original.jpeg?'same color frame':'static density and lighting, animated world')
         }else await writeFile(resolve(dest,key+'.jpg'),jpeg)
         if(light==='day'&&id==='inside')console.log(name,shape,'depth sd',m.depth.sd,'veiled',m.veiled,'/',m.far)
      }
    }
  }
  const depths=labels.slice(0,4).map(n=>samples[n+'-day-above'].metrics.depth.mean)
  assert.equal(new Set(depths.map(x=>x.toFixed(3))).size,4)
  console.log('top view',depths)
  await writeFile(resolve(dest,'check.json'),JSON.stringify({machine,width,height,poses,build:record.build,samples},null,2))
},{root:resolve(root,record.build),client,content:client,width,height,compact:small})
