// Run precisely the installed game's sealed Game and Renderer. Capture each
// view only after joining GPU frame, committed tick and native digest.
import assert from 'node:assert/strict'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import os from 'node:os'
import {measure} from './measure.mjs'
const root=resolve(process.argv[2])
const read=async name=>JSON.parse(await readFile(resolve(root,name+'.json')))
const sdk=process.env.ENGINE_HOME
const quick=process.env.QUICK==='1'
const {fixture}=await import(pathToFileURL(resolve(sdk,'tests/runtime/harness.mjs')))
const author=await read('author'),samples=await read('samples')
const client='app-'+author.build
async function start(){
 await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
 g.reset(world.game.seed,0)
 const read=(name,x,y,width,height)=>r.extensionData('fluids',name,x,y,width,height)
 const floats=async(name,x,width)=>{
    const p=await read(name,x,0,width,1)
    return Array.from(new Float32Array(p.buffer,p.byteOffset,p.byteLength/4))
 }
 async function sample({compact,tick,camera,count=6}){
    if(g.tick()>tick)g.seek(tick)
    if(g.tick()<tick)g.advance(tick-g.tick())
    if(g.tick()!==tick)throw Error(JSON.stringify(g.status()))
    const digest=g.digest(),state=JSON.parse(g.ledger()).play.state
    const view=camera??JSON.parse(g.game_camera(1))
    await draw({...view,alpha:1,seconds:tick/60,cut:true,clearGi:true,jitter:false},count)
    const graph=JSON.parse(r.frame_graph())
    const hdr=JSON.parse(await r.resolvedSamples(JSON.stringify([[.5,.5],[.61,.54],[.38,.48]])))
    const info=JSON.parse(r.report())
    const diagnostics=await floats('diagnostics',0,512)
    const ledger=JSON.parse(g.ledger()).play.extensions.fluids.channels.field
    const committed=Uint8Array.from(atob(ledger.data),c=>c.charCodeAt(0))
    if(ledger.tick!==tick||committed.length!==27136)throw Error('Invalid committed frame')
    for(let i=0;i<committed.length;i+=8192){
       const bytes=await read('flow',i,0,Math.min(8192,committed.length-i),1)
       if(!bytes.every((v,j)=>v===committed[i+j]))throw Error('GPU input differs from committed packet')
    }
    const n=compact?256:512,h=compact?144:288
    const regions=[]
    for(let layer=0;layer<state.plan.regions.length;layer++){
      const header=await floats('flow',13568*layer,256)
      const checks=diagnostics.slice(layer*64,(layer+1)*64)
      const probes=[0,1,2,3].map(j=>checks.slice(16*j,16*j+16))
      const m={covered:0,segments:0,samples:0,peak:0,min:60000,opaque:0}
      for(let y=0;y<h;y+=Math.floor(h/12)){
        const bytes=await read('ranges',0,layer*288+y+1,n,3)
        const floats=new Float16Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/2)
        for(let j=0;j<floats.length;j+=4){
          const d=floats[j],stop=floats[j+1],steps=floats[j+2],value=floats[j+3]
          if(!Number.isFinite(d+stop+steps+value)||value<0)throw Error('Invalid range')
          m.samples++
          if(!steps)continue
          m.segments+=steps
          if(value>.00001){
            if(d>stop+.01)throw Error('Drawn beyond opaque surface')
            m.covered++;m.peak=Math.max(value,m.peak);m.min=Math.min(m.min,d)
            if(stop<59990)m.opaque++
          }
        }
      }
      const delta=probes.filter(v=>v[7]===header[0]).map(probe=>({
        solverTick:probe[3],visual:probe[8],coarse:probe[12],
        residual:header[1]<3?probe[8]-probe[12]:probe[8]
      }))
      regions.push({header,probes,metrics:m,delta})
    }
    if(digest!==g.digest())throw Error('Drawing changed committed digest')
    return {tick,frame:info.frame,graphTick:graph.tick,graphFrame:graph.frame,profile:info.profile,
       bytes:info.memoryEstimate,internal:info.internal,extensions:info.extensions,view,hdr,regions,digest,state,matchedBytes:committed.length}
 }
 window.readFluid=sample
 return {device:JSON.parse(r.report()).device,browser:navigator.userAgent}
}
for(const compact of quick?[false]:[false,true]){
 const profile=compact?'compact':'standard'
 const dir=resolve(root,profile)
 await mkdir(dir,{recursive:true})
 const report={name:author.name,profile,guest:author.guest,build:author.build,
         host:{os:os.platform(),release:os.release(),cpu:os.cpus()[0].model},frames:[]}
 const width=compact?768:1280,height=compact?432:720
 await fixture(async page=>{
   report.adapter=await page.evaluate(start)
   for(const [tick,label,lens] of author.route){
     const row=samples.find(s=>s.tick===tick)
     const sample=await page.evaluate(args=>readFluid(args),{tick,compact,camera:author.views[lens]})
     assert.equal(sample.graphTick,tick)
     assert.equal(sample.frame,sample.graphFrame)
     assert.equal(sample.frame,sample.hdr.gpuFrame)
     assert.equal(sample.digest,row.digest)
     assert.deepEqual(sample.state,row.state)
     for(const region of sample.regions)assert.equal(region.header[3],tick)
     const bytes=await page.screenshot({path:resolve(dir,label+'.png')})
     const image=createHash('sha256').update(bytes).digest('hex')
     console.log(profile,tick,label,sample.regions.map(x=>x.metrics.covered))
     report.frames.push({...sample,label,image})
   }
   if(!quick){
      const count=Number(process.env.MEASURE||36)
      report.cost=await measure(page,samples.at(-1).tick,count)
      console.log(profile,JSON.stringify(report.cost.summaryMs))
      report.restore=await page.evaluate(({tick,cut})=>{
        g.seek(tick)
        const snapshot=g.save(),digest=g.digest()
        g.seek(cut)
        const checkpoint=g.digest()
        g.restore(snapshot)
        if(g.digest()!==digest||g.tick()!==tick)throw Error('Export restore failed')
        return {tick,digest,cut,checkpoint}
      },{tick:samples.at(-1).tick,cut:samples[0].tick})
      assert.equal(report.restore.digest,samples.at(-1).digest)
      assert.equal(report.restore.checkpoint,samples[0].digest)
   }
   await writeFile(resolve(dir,'frames.json'),JSON.stringify(report,null,2))
 },{root:author.export,content:client,client,compact,width,height})
}
