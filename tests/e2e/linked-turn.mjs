// Drive an unmodified sealed worker over HTTP with a deliberately irregular
// frame schedule. Persist the actual recording for the native player.
import {openGPU,serve} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import path from 'node:path'
import {readFile,writeFile} from 'node:fs/promises'

const roster=Number(process.argv[4]||0)
const profile=process.argv[5]==='profile'
const samples=Number(process.argv[6]||96)
assert.ok(Number.isSafeInteger(samples)&&samples>0)
const base=path.resolve(process.argv[2]), app=path.basename(base)
const threaded=(await readFile(path.join(base,'player.js'),'utf8')).includes('export class PendingTick')
const server=await serve(path.dirname(base),{fixture:true})
let browser
try {
  browser=await openGPU()
  const page=await browser.newPage()
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  await page.goto(server.url)
  const result=await page.evaluate(async({app,profile,samples})=>{
    const width=profile?960:480,height=profile?540:270,build=app.slice(4)
    const canvas=document.querySelector('canvas')
    canvas.width=width;canvas.height=height
    const surface=canvas.transferControlToOffscreen()
    const {afterRules,ActionQueue}=await import('./'+app+'/input.mjs')
    const worker=new Worker('./'+app+'/runtime.mjs',{type:'module'})
    let route,abort,sequence=0,latest,queue,held=false
    const notices=[],states=[],statistics=[]
    const exchange=(type,data,transfer=[])=>new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>reject(Error('timeout '+data.op)),45000)
      abort=e=>{clearTimeout(timer);reject(e)}
      route=msg=>{if(msg.type===type){clearTimeout(timer);resolve(msg)}}
      worker.postMessage(data,transfer)
    })
    worker.onerror=e=>abort(Error(e.message))
    worker.onmessage=afterRules(({data:m})=>{
      if(m.type==='world'){
        queue=new ActionQueue()
        queue.rules.bind(JSON.stringify(m.mapping))
      }
      if(m.type==='error'||m.type==='invalid'||m.type==='skip')abort(Error(m.reason||JSON.stringify(m)))
      if(m.type==='notice')notices.push(m)
      if(m.type==='statistics')statistics.push({frame:m.frame,renderer:m.renderer,opaqueTriangles:m.opaqueTriangles,bytes:m.bytes,gpu:Array.from(m.gpu),cpu:Array.from(m.cpu),timing:m.timing})
      if(m.type==='state'){latest=m.hud;states.push(latest)}
      route(m)
    },e=>abort(e))
    try{
      const ready=await exchange('ready',{op:'init',width,height,quality:profile?'compact':'standard',scale:1,build,canvas:surface},[surface])
      const rows=[]
      const trace=[
        [0,false],[1,true],[4,true],[.5,true],[.5,true],[2,false],[1,false],
        [2,true],[60,true],[1,false],[1,false],[30,false],
      ]
      for(const [interval,turn] of trace){
        await new Promise(requestAnimationFrame)
        if(held!==turn){
          if(turn){
            const response=JSON.parse(queue.rules.surfaceIntent(JSON.stringify({
              op:'surface',kind:'key',playing:true,code:'KeyD',character:'d'
            })))
            if(!response.report)throw Error('authored turn binding did not receive D')
            queue.report()
          }else queue.keyUp({code:'KeyD'})
          held=turn
        }
        const sample=queue.rules.sample(true,false,true,false,false)
        const {values={},pulse}=sample?JSON.parse(sample):{}
        if((values.turn??0)!==Number(turn))throw Error('missed held input')
        const packet={op:'frame',sequence:++sequence,width,height,scale:1,speed:1,elapsed:interval/60,
          input:values,pulse,reportDisplay:true}
        const start=performance.now()
        const frame=await exchange('frame',packet)
        const roundtrip=performance.now()-start
        // Match the platform. A threaded picture can precede the receipt,
        // even though a subsequent save must see the completed batch.
        if(frame.inputTick)queue.commit()
        const picture=latest
        const checkpoint=await exchange('snapshot',{op:'save',id:'checkpoint-'+sequence})
        rows.push({sequence,interval,turn,hud:checkpoint.hud,tick:checkpoint.hud.tick,picture,shown:frame.tick,alpha:frame.alpha,frame:frame.frame,
                   timings:{simulation:frame.simulation,encode:frame.encode,stream:frame.stream,worker:frame.worker,
                     roundtrip,breakdown:Array.from(frame.breakdown)},input:frame.inputTick,matrix:Array.from(frame.matrix),detail:frame.detailComplete})
      }
      const end=await exchange('snapshot',{op:'save',id:'probe'})
      const seek=await exchange('seeked',{op:'seek',tick:5,id:'seek'})
      const after=await exchange('snapshot',{op:'save',id:'after'})
      // Keep performance sampling beyond the replay checkpoint. Sampling
      // every frame with a full readback or save would change the workload.
      const profiles=[]
      if(profile){
        let tick=after.hud.tick
        for(const turning of [false,true]){
          const frames=[],from=tick,statsAt=statistics.length
          let now=performance.now()
          for(let i=0;i<12+samples;i++){
            const stamp=await new Promise(requestAnimationFrame)
            const input=turning?{turn:1}:{}
            const elapsed=Math.max(0,stamp-now)/1000
            now=stamp
            const start=performance.now()
            const m=await exchange('frame',{op:'frame',sequence:++sequence,width,height,scale:1,speed:1,
              elapsed,input,reportDisplay:i===11+samples,...(turning?{pulse:{lookDX:.01}}:{})})
            if(i>=12)frames.push({requestMs:elapsed*1000,roundtrip:performance.now()-start,
              simulation:m.simulation,encode:m.encode,stream:m.stream,worker:m.worker,
              ticks:m.tick-tick,tick:m.tick,breakdown:Array.from(m.breakdown),frame:m.frame})
            tick=m.tick
          }
          profiles.push({turning,frames,from,statsAt,statsEnd:statistics.length})
        }
      }
      return {profiles,device:ready.device,rows,notices,seek,after:after.hud,statistics,end:{record:end.record,hud:end.hud},states}
    }finally{worker.terminate()}
  },{app,profile,samples})
  await writeFile(process.argv[3],JSON.stringify(result,null,2))
  assert.deepEqual(errors,[])
  const ticks = [0,1,5,5,6,8,9,11,25,26,27,41]
  // At normal speed the worker overlaps the previous state with ticks
  // already due. A long stall must publish the whole catch-up immediately.
  const shown = threaded?[0,0,1,5,5,6,8,9,25,25,26,41]:ticks
  const alpha = [0,0,0,.5,threaded ? .5 : 0,0,0,0,.4,.4,.4,.8]
  const receipts = [0,1,2,0,6,7,9,10,12,26,27,28]
  const held = [0,1,5,5,6,6,6,8,22,22,22,22]
  const record = JSON.parse(result.end.record)
  assert.equal(result.device.backend,'BrowserWebGpu')
  assert.deepEqual(result.notices,[])
  assert.deepEqual(result.rows.map(row=>row.tick),ticks)
  assert.deepEqual(record.inputs,[1,7,10,26].map((tick,i)=>({
    seat:0,tick,action:'input',id:'axes-'+tick,input:i%2?{}:{turn:1}
  })))
  assert.equal(record.ticks,41)
  assert.equal(record.digest,result.end.hud.digest)
  for(const [i,row] of result.rows.entries()){
    assert.equal(row.detail,true)
    assert.equal(row.frame,i+1)
    assert.equal(row.input??0,receipts[i])
    assert.equal(row.shown,shown[i])
    assert.equal(row.picture.tick,shown[i])
    const presented=result.rows[ticks.indexOf(shown[i])].hud
    assert.deepEqual(row.picture.play,presented.play)
    assert.ok(Math.abs(row.alpha-alpha[i])<1e-9)
    const play=row.hud.play, yaw=held[i]/32
    if(!ticks[i])continue
    assert.equal(play.steps,ticks[i])
    assert.equal(play.held,held[i])
    assert.equal(play.presses,ticks[i]<10?1:2)
    assert.equal(play.releases,+(ticks[i]>=7)+ +(ticks[i]>=26))
    assert.equal(play.yaw,yaw)
    assert.ok(Math.abs(play.camera.eye[0]-Math.sin(yaw)*6)<1e-5)
    assert.ok(Math.abs(play.camera.eye[2]-Math.cos(yaw)*6)<1e-5)
  }
  assert.ok(Math.abs(result.rows[2].matrix[0]-result.rows[8].matrix[0])>.2)
  assert.ok(result.statistics.some(s=>s.bytes>0&&s.renderer==='spatial'))
  if(roster)assert.ok(result.statistics.some(s=>s.opaqueTriangles>=roster*128),
    'Expected real skinned geometry. Got '+JSON.stringify(result.statistics))
  assert.equal(result.seek.tick,5)
  assert.equal(result.after.digest,result.rows[2].hud.digest)
  // GPU timestamp batches arrive independently of frame replies. Use their
  // frame numbers to align costs and tolerate devices without timestamp queries.
  const gpu=new Map()
  for(const stats of result.statistics){
    assert.equal(stats.gpu.length%12,0)
    for(let i=0;i<stats.gpu.length;i+=12){
      assert.equal(stats.gpu[i]%5,1,'normal playback should time every fifth frame')
      const ms=stats.gpu[i+1]
      if(Number.isFinite(ms))gpu.set(stats.gpu[i],ms)
    }
  }
  for(const {turning,frames,from,statsAt,statsEnd} of result.profiles){
    // Statistics include the warmup. The last full report flushes the
    // partial batch, even when the profile ends between reporting frames.
    const cpu=result.statistics.slice(statsAt,statsEnd).flatMap(row=>row.cpu)
    assert.equal(cpu.length%7,0)
    const last=frames.at(-1).tick
    assert.equal(cpu.length/7,last-from,'one CPU sample per committed simulation tick')
    const totals=[]
    for(let i=0;i<cpu.length;i+=7){
      assert.equal(cpu[i],from+1+i/7)
      assert.ok(cpu.slice(i+1,i+7).every(v=>Number.isFinite(v)&&v>=0))
      if(cpu[i]>frames[0].tick-frames[0].ticks)totals.push(cpu[i+1])
    }
    totals.sort((a,b)=>a-b)
    assert.equal(frames.length,samples)
    const elapsed=frames.reduce((n,f)=>n+f.requestMs,0)/1000
    const advanced=frames.reduce((n,f)=>n+f.ticks,0)
    assert.equal(totals.length,advanced)
    const summary={elapsed,advanced,fps:samples/elapsed,ticksPerSecond:advanced/elapsed,
      cpu:{count:totals.length,median:totals[Math.floor(totals.length*.5)],p95:totals[Math.floor(totals.length*.95)]}}
    for(const f of frames)[f.pose,f.instances,f.lighting]=f.breakdown
    for(const key of ['requestMs','roundtrip','worker','simulation','encode','pose','instances','lighting','stream','ticks']){
      const sorted=frames.map(f=>f[key]).sort((a,b)=>a-b)
      assert.ok(sorted.every(x=>Number.isFinite(x)&&x>=0),key)
      summary[key]={median:sorted[Math.floor(sorted.length*.5)],p95:sorted[Math.floor(sorted.length*.95)]}
    }
    const gpuSamples=frames.map(f=>gpu.get(f.frame)).filter(Number.isFinite).sort((a,b)=>a-b)
    if(gpuSamples.length)summary.gpu={count:gpuSamples.length,median:gpuSamples[Math.floor(gpuSamples.length*.5)],p95:gpuSamples[Math.floor(gpuSamples.length*.95)]}
    console.log(JSON.stringify({turning,summary}))
  }
  console.log(JSON.stringify({ticks,profile:result.statistics.at(-1)?.opaqueTriangles,hud:result.end.hud.play,digest:record.digest}))
}finally{
  await browser?.close()
  await server.close()
}
