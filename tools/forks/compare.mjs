// This comparison harness comes from the operator's CLI installation. It
// launches only the two sealed games passed by the local fork command.
import {serve,openGPU,observe,initFixture} from '../../tests/runtime/harness.mjs'
import {createHash} from 'node:crypto'
import {writeFile,readFile} from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
console.log=console.error
const out=process.argv[2]
const spec=JSON.parse(await readFile(path.join(out,'input.json'),'utf8'))
const {routes,route,profile,frames,camera}=spec
const compact=profile==='compact'
const [width,height]=compact?[800,450]:[1280,720]
const hash=b=>createHash('sha256').update(b).digest('hex')
const browser=await openGPU()
const trials=[]
async function trial(source,number){
  const revision=spec[source]
  const server=await serve(revision.export,{fixture:true})
  const page=await browser.newPage({viewport:{width,height},deviceScaleFactor:1})
  const errors=observe(page)
  const external=[]
  page.on("request",r=>{ if(!r.url().startsWith(server.url))external.push(r.url()) })
  try{
    await page.goto(server.url)
    const name='app-'+revision.build
    const init=await initFixture(page,{width,height,compact,scale:1,content:name,client:name})
    const sample=await page.evaluate(async({routes,route,frames,camera,name,compact})=>{
      const checks=[]
      for(const [id,{recording:r}] of Object.entries(routes)){
        const start=performance.now()
        g.restore(JSON.stringify(r))
        const ms=performance.now()-start
        const final=g.digest()
        if(r.digest!==final||r.ticks!==g.tick())throw Error('Wasm replay mismatch '+id)
        const mid=Math.floor(r.ticks/2)
        g.seek(mid)
        const checkpoint=g.digest()
        g.seek(r.ticks)
        if(g.digest()!==final)throw Error('Wasm seek mismatch '+id)
        checks.push({id,ms,mid,checkpoint,final})
      }
      const rec=routes[route].recording
      g.restore(JSON.stringify(rec))
      g.seek(0)
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      const entity=world.scene.entities.find(e=>e.components.Camera)?.components
      const view={eye:entity?.Transform?.translation??[0,21,40],target:entity?.Camera?.target??[0,0,0],
        fov:entity?.Camera?.fov??48,...camera,jitter:true,alpha:1,scale:1}
      let scene=JSON.parse(g.levelStatus())?.id
      const directory=scene?(await (await fetch(name+'/levels.json')).json()).scenes:null
      const levelChanges=[]
      let prefix=''
      async function transition(id){
        prefix=directory[id]
        const read=async k=>{
          const file=await fetch(name+'/'+prefix+k)
          if(!file.ok)throw Error('Missing level resource '+k)
          return new Uint8Array(await file.arrayBuffer())
        }
        const raw=await (await fetch(name+'/'+prefix+'scenery.json')).text()
        const m=JSON.parse(raw)
        const base=await Promise.all(['foundation',...(m.pages[0]?.parts??[]).map(part=>part.name)]
          .map(name=>read('scenery/'+name+'.mesh'))).then(async files=>new Uint8Array(await new Blob(files).arrayBuffer()))
        const data=await r.prepareLevel(g,id,raw,base,
          m.materials.length?await read('materials/coarse.mat'):new Uint8Array(),JSON.parse(g.levelHeader()).environment.sky?.asset?await read('world.sky'):new Uint8Array())
        r.commitLevel(g,data)
        for(const p of m.pages.slice(1))r.page(p.id,await read('scenery/'+p.name+'.mesh'))
        for(const l of m.materials)r.materials(await read('materials/'+l.slot+'-'+(compact?256:l.detailEdge??512)+'.mat'))
        levelChanges.push({id,tick:g.tick()})
        scene=id
      }
      // Load the view's virtual tiles first, so the timed frames draw them.
      const stream=seconds=>settleTiles(first=>draw({...view,seconds,cut:first}),{prefix})
      const tiles=await stream(0)
      await draw({...view,seconds:0,cut:true,clearGi:!!tiles},32)
      const warm=JSON.parse(r.report()).frame
      const times=[],gpu=[],cpu=[],states=[]
      let last=performance.now()
      for(let i=1;i<=frames;i++){
        await new Promise(requestAnimationFrame)
        const time=performance.now()
        const tick=g.seek(Math.min(i,rec.ticks))
        if(scene){
          const id=JSON.parse(g.levelStatus()).id
          if(id!==scene)await transition(id)
        }
        const ok=r.draw(g,JSON.stringify({...view,seconds:tick/60}))
        if(!ok)throw Error('Could not present GPU frame')
        const now=performance.now()
        times.push(now-last)
        cpu.push(now-time)
        last=now
        if(i===1||i===frames||i%16===0)states.push([tick,g.digest()])
      }
      // Let completed batches resolve outside the measured frame range.
      await draw({...view,seconds:g.tick()/60},2)
      const rows=r.timings()
      for(let offset=0;offset<rows.length;offset+=12){
        if(rows[offset]>warm&&rows[offset]<=warm+frames&&rows[offset+1]>0)gpu.push(rows[offset+1])
      }
      const report=JSON.parse(r.report())
      // The route may have moved to a level or a tick that needs other tiles.
      const virtualTiles=tiles&&await stream(g.tick()/60)
      if(virtualTiles)await draw({...view,seconds:g.tick()/60,cut:true,clearGi:true},32)
      return {checks,view,...(virtualTiles&&{virtualTiles}),levelChanges,times,cpu,gpu,states,bytes:report.memoryEstimate,
        wasm:wasm.memory.buffer.byteLength,physical:report.internal,device:report.device,
        passes:JSON.parse(r.frame_graph()).stages.map(x=>x.name)}
    },{routes,route,frames,camera,name,compact})
    if(errors.length||external.length)throw Error(JSON.stringify({errors,external}).slice(0,1600))
    const png=await page.screenshot({path:path.join(out,'frame-'+number+'.png')})
    trials.push({source,number,init,png:hash(png),...sample})
  }finally{await page.close();await server.close()}
}
function pct(list,p){
  const sorted=list.filter(Number.isFinite).sort((a,b)=>a-b)
  return sorted.length?sorted[Math.min(sorted.length-1,Math.max(0,Math.ceil(sorted.length*p)-1))]:null
}
function combine(code){
  const rows=trials.filter(t=>t.source===code)
  const vals=k=>rows.flatMap(t=>t[k])
  const p=(k,q)=>pct(vals(k),q)
  return {intervalMedian:p('times',.5),intervalP95:p('times',.95),
    gpuMedian:p('gpu',.5),gpuP95:p('gpu',.95),gpuSamples:vals('gpu').length,
    cpuMedian:p('cpu',.5),cpuP95:p('cpu',.95),maxGpuBytes:Math.max(...vals('bytes')),
    maxWasmBytes:Math.max(...vals('wasm')),restoreMedian:pct(vals('checks').map(v=>v.ms),.5)}
}
try{
  for(const source of ['a','b','b','a'])await trial(source,trials.length)
  const stamp=t=>hash(JSON.stringify([t.init.adapter,t.device,t.physical,t.states,t.view,t.levelChanges,
    t.checks.map(c=>[c.id,c.final,c.checkpoint])]))
  const matched=trials.every(t=>stamp(t)===stamp(trials[0]))
  const a=combine('a'),b=combine('b')
  const deltaPct=Object.fromEntries(Object.keys(a).map(k=>[k,a[k]>0&&b[k]!==null?(b[k]/a[k]-1)*100:null]))
  const details=JSON.stringify(trials)
  await writeFile(path.join(out,'trials.json'),details)
  const report={order:'ABBA',matched,width,height,frames,profile,browser:browser.version(),platform:[os.platform(),os.arch(),os.release()],
    units:'ms and bytes',a,b,deltaPct,details:hash(details),images:trials.map(t=>t.png)}
  process.stdout.write(JSON.stringify(report))
}finally{await browser.close()}
