// Diagnostic pass only, separate from the shipping profile.measure harness.
// Measure serialized network waits, real bytes by first interaction, worker
// turnaround and browser main-thread tasks across the menu-to-world handoff.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {serve,openGPU} from './harness.mjs'
import {profileRelease} from './profile.mjs'

const [receipt,out,...profiles]=process.argv.slice(2)
if(!out)throw Error('Use node tests/startup-trace.mjs <receipt folder or export> <output> [standard] [compact]')
const author=path.join(receipt,'author.json')
const pin=fs.existsSync(author)?JSON.parse(fs.readFileSync(author)):null
const root=pin?.export??receipt
const manifest=JSON.parse(fs.readFileSync(path.join(root,'manifest.json')))
if(pin)assert.equal(pin.build,manifest.build)
fs.mkdirSync(out,{recursive:true})
for(const profile of profiles.length?profiles:['standard','compact']){
  assert.ok(['standard','compact'].includes(profile))
  const compact=profile==='compact'
  const viewport=compact?{width:1280,height:720}:{width:1920,height:1080}
  const args={profile,seconds:3,warm:false}
  const server=await serve(root,{cache:true,link:compact?{mbps:10,rtt:80}:{mbps:20,rtt:50}})
  let browser
  try{
    browser=await openGPU()
    const context=await browser.newContext({viewport,deviceScaleFactor:1,serviceWorkers:'block'})
    const page=await context.newPage()
    const report={build:manifest.build,wire:manifest.wire,viewport,browser:browser.version(),profile,errors:[],external:[]}
    page.on('console',m=>{if(m.type()==='error')report.errors.push(m.text().slice(0,500))})
    page.on('pageerror',e=>report.errors.push(e.message.slice(0,500)))
    page.on('request',r=>{
      if(!r.url().startsWith(server.url)&&!r.url().startsWith('data:')&&!r.url().startsWith('blob:'))report.external.push(new URL(r.url()).origin)
    })
    await page.addInitScript(()=>{
      const events=window.startupTrace=[]
      const ticks=window.startupTicks=[]
      requestAnimationFrame(function scan(t){
        ticks.push([t,performance.now(),document.body?.dataset.phase])
        if(ticks.length>180)ticks.shift()
        if(events.length<100)requestAnimationFrame(scan)
      })
      const record=(tag,fields={})=>{
        if(events.length<100)events.push({tag,at:performance.now(),...fields})
      }
      if(PerformanceObserver.supportedEntryTypes.includes('longtask')){
        new PerformanceObserver(list=>{
          for(const task of list.getEntries())record('longtask',{at:task.startTime,duration:task.duration})
        }).observe({type:'longtask',buffered:true})
      }
      new MutationObserver(changes=>{
        for(const {target} of changes)record('phase',{phase:target.dataset.phase})
      }).observe(document,{subtree:true,attributes:true,attributeFilter:['data-phase']})
      for(const event of ['pointerdown','pointerup','keydown'])addEventListener(event,e=>record(event,{stamp:e.timeStamp}),true)
      if(window.AudioContext){
        window.AudioContext=new Proxy(window.AudioContext,{
          construct(target,args,newTarget){
            record('audio create')
            const context=Reflect.construct(target,args,newTarget)
            record('audio created',{state:context.state,sink:context.sinkId?.type??context.sinkId})
            for(const name of ['resume','suspend','createBuffer','createConvolver','setSinkId']){
              const operation=context[name]
              if(!operation)continue
              context[name]=function(...args){
                record('audio '+name)
                return operation.apply(this,args)
              }
            }
            context.addEventListener('statechange',()=>record('audio state',{state:context.state,sink:context.sinkId?.type??context.sinkId}))
            return context
          }
        })
      }
      const original=Worker.prototype.postMessage
      const sources=new WeakSet()
      Worker.prototype.postMessage=function(data,...other){
        if(!sources.has(this)){
          sources.add(this)
          this.addEventListener('message',({data})=>{
            if(events.length>=100||data.type==='statistics')return
            record('received '+data.type,{caption:data.caption,sequence:data.sequence,tick:data.tick,commands:data.interface?.commands?.map(c=>c.name),worker:data.worker,encode:data.encode,sim:data.simulation,stream:data.stream})
          })
        }
        if(events.length<100)record('sent '+data.op,{sequence:data.sequence,events:data.interface?.events?.map(e=>e.type),phase:data.interface?.model?.phase})
        return original.call(this,data,...other)
      }
    })
    await profileRelease({page,report,url:server.url,manifest,args,transfer:server.transfer})
    const resources=()=>{
      const entries=performance.getEntriesByType('resource').map(r=>({
        name:new URL(r.name).pathname,start:r.startTime,end:r.responseEnd,first:r.responseStart,bytes:r.encodedBodySize
      }))
      return {origin:performance.timeOrigin,entries}
    }
    const loads=await page.evaluate(resources)
    report.resources=loads.entries
    for(const worker of page.workers()){
      const other=await worker.evaluate(resources).catch(()=>null)
      if(!other)continue
      const offset=other.origin-loads.origin
      for(const row of other.entries)report.resources.push({...row,start:row.start+offset,end:row.end+offset,first:row.first+offset})
    }
    report.resources.sort((a,b)=>a.start-b.start)
    report.events=await page.evaluate(()=>window.startupTrace)
    report.callbacks=await page.evaluate(()=>window.startupTicks)
    const init=report.events.find(e=>e.tag==='sent init')?.at
    const loadsEnd=report.events.find(e=>e.tag==='received ready')?.at
    const pointer=report.events.find(e=>e.tag==='pointerdown')?.at
    const command=report.events.find(e=>e.tag==='sent reset')?.at
    const applied=report.events.find(e=>e.tag==='received reset')?.at
    const world=report.events.find(e=>e.tag==='received frame'&&e.at>applied)?.at
    const lens=(start,end)=>Number.isFinite(end-start)?+(end-start).toFixed(2):null
    report.handoff={init,load:lens(init,loadsEnd),paint:lens(loadsEnd,report.metrics.firstPlayableMs),
      pointerToCommand:lens(pointer,command),reset:lens(command,applied),firstActiveFrame:lens(applied,world)}
    const wasmPath='/'+manifest.files['player_bg.wasm'].path
    const wasmLoads=report.transfers.filter(f=>f.name===wasmPath)
    const deferred=new Set(Object.values(manifest.files).filter(f=>!f.startup).map(f=>'/'+f.path))
    const firstDetail=report.resources.find(r=>deferred.has(r.name))
    report.delivery={loads:wasmLoads.length,encoding:wasmLoads[0]?.encoding,firstDetail:firstDetail?.start,
      detailAfterMenu:lens(report.metrics.firstPlayableMs,firstDetail?.start)}
    fs.writeFileSync(path.join(out,profile+'.json'),JSON.stringify(report,null,2)+'\n')
    console.log(profile,report.delivery,report.handoff,report.metrics)
    assert.deepEqual(report.errors,[])
    assert.deepEqual(report.external,[])
    assert.equal(wasmLoads.length,1,'expected a single successful player download')
    if(process.env.CHECK_STARTUP==='1'){
      const beforeClick=report.events.filter(e=>e.at<pointer)
      for(const event of beforeClick.filter(e=>e.tag==='audio created'))assert.equal(event.sink,'none')
      assert.ok(!beforeClick.some(e=>['audio resume','audio setSinkId','audio createBuffer'].includes(e.tag)))
      assert.ok(report.metrics.observedBytes<=(compact?6:8)*1000000)
      assert.ok(report.metrics.firstMs<=(compact?7000:5000))
      assert.ok(report.metrics.ticks>165)
      if(firstDetail)assert.ok(firstDetail.start+1>=report.metrics.firstPlayableMs,'detail fetched behind loading screen')
      const background=Object.keys(manifest.files).filter(name=>/^(?:audio\/|materials\/\d+-)/.test(name))
      if(background.length)assert.ok(report.transfers.some(f=>deferred.has(f.name)),'expected background resources after startup')
    }
  }finally{await browser?.close();await server.close()}
}
