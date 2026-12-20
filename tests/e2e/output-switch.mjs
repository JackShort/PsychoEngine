// Run through tests/e2e/output_switch.py. The shipped page switches its display
// output while the game runs: the game's buttons send the platform's
// `output` command, the page stores the choice and the worker reconnects
// with a new surface. The game keeps its phase and its tick, and an SDR
// frame after a round trip through HDR matches the first SDR frame.
//
// Headless Chromium reports a standard range, so `auto` is SDR there. A
// display-range change is driven two ways, and neither moves a window:
// a scripted `(dynamic-range: high)` media query, flipped mid-game, runs
// the page's own change handler; a second browser launched with
// --force-color-profile=hdr10 reports a high range from the start.
import assert from 'node:assert/strict'
import {writeFile} from 'node:fs/promises'
import {createRequire} from 'node:module'
import path from 'node:path'
import {serve,openGPU,delay} from '../runtime/harness.mjs'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')

const [,,root,out]=process.argv
const width=960,height=540
const server=await serve(root)
// Replaces the one media query the page asks about the display's range.
const scriptedRange=()=>{
  const real=window.matchMedia.bind(window),query='(dynamic-range: high)'
  const list=Object.assign(new EventTarget(),{media:query,matches:real(query).matches})
  window.matchMedia=q=>q===query?list:real(q)
  window.setRange=high=>{if(list.matches!==high){list.matches=high;list.dispatchEvent(new Event('change'))}}
}
const result={},browsers=[]
async function open(args=[],scripted=false){
  const browser=await openGPU({args})
  browsers.push(browser)
  const context=await browser.newContext({viewport:{width,height}})
  const page=await context.newPage()
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  if(scripted)await page.addInitScript(scriptedRange)
  const states=[]
  const load=async()=>{
    await page.goto(server.url)
    await page.evaluate(async()=>{
      const {inspect}=await import(document.querySelector('script[type=module]').src)
      window.inspectSwitch=inspect
    })
  }
  const report=async()=>{
    const s=await page.evaluate(()=>window.inspectSwitch())
    if(s.failure||errors.length)throw Error(s.failure||errors[0])
    states.push({at:performance.now(),phase:s.phase,tick:s.tick,frame:s.metrics.graphics?.frame,
      mode:s.metrics.graphics?.output?.mode,requested:s.metrics.graphics?.output?.requested})
    return s
  }
  const wait=async(check,message,ms=30000)=>{
    const end=performance.now()+ms
    let s
    while(performance.now()<end){
      s=await report()
      if(check(s))return s
      await delay(30)
    }
    throw Error('Timeout waiting for '+message+': '+JSON.stringify(s?.metrics?.graphics?.output??null))
  }
  const start=async()=>{
    await wait(s=>s.phase==='menu','menu')
    await page.keyboard.press('Enter')
    return wait(s=>s.phase==='playing'&&s.tick>=20&&s.metrics.graphics?.frame>0,'play')
  }
  const press=async id=>{
    const s=await wait(s=>s.ui?.semantics?.some(n=>n.id===id&&n.interactive&&!n.disabled),id)
    const b=s.ui.semantics.find(n=>n.id===id&&n.interactive&&!n.disabled).bounds
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
    return s
  }
  // Switches and waits for the report to show the new mode, then for the
  // game to move on: the time and ticks the switch took.
  const output=async(id,requested,mode,trigger)=>{
    const before=await report()
    const t0=performance.now()
    await trigger()
    const after=await wait(s=>{
      const o=s.metrics.graphics?.output
      // A reconnect starts a new renderer, whose frame count starts again.
      return o?.requested===requested&&o?.mode===mode&&s.metrics.graphics.frame!==before.metrics.graphics.frame
    },id+' to '+mode)
    const ms=performance.now()-t0
    const moved=await wait(s=>s.tick>=after.tick+30,'ticks after '+id)
    assert.equal(moved.phase,'playing')
    const o=after.metrics.graphics.output
    return {id,switchMs:Math.round(ms),tickBefore:before.tick,tickAfter:after.tick,
      frames:{before:before.metrics.graphics.frame,after:after.metrics.graphics.frame},
      output:Object.fromEntries(['requested','mode','reason','displayRange','format','colorSpace','headroom','headroomSource','surfaceBytes'].map(k=>[k,o[k]])),
      stored:await page.evaluate(()=>localStorage.getItem('game.renderer.output')),
      shown:moved.ui.semantics.find(n=>n.id==='output-state')?.name??null}
  }
  // The mean colour inside each of the 16 boxes: the light on them is
  // sampled anew each frame, and the mean holds still where pixels do not.
  const shot=async name=>{
    const bytes=await page.screenshot({type:'png'})
    await writeFile(path.join(path.dirname(out),name+'.png'),bytes)
    const png=PNG.sync.read(bytes)
    assert.equal(png.width,width)
    const k=.5*height/Math.tan(16*Math.PI/180)/3.98,boxes=[]
    for(const y of [1.75,.93])for(let i=0;i<8;i++){
      const cx=.5*width+(i-3.5)*.43*k,cy=.5*height+(1.5-y)*k,sum=[0,0,0]
      let n=0
      for(let py=Math.round(cy-.25*k);py<Math.round(cy+.25*k);py++)
        for(let px=Math.round(cx-.14*k);px<Math.round(cx+.14*k);px++){
          const j=4*(px+py*width);for(let c=0;c<3;c++)sum[c]+=png.data[j+c];n++
        }
      boxes.push(sum.map(v=>+(v/n).toFixed(2)))
    }
    return boxes
  }
  // Four frames, 45 ticks apart: the mean of each box and its spread.
  const sample=async name=>{
    const shots=[]
    for(let r=0;r<4;r++){
      const t=(await report()).tick
      shots.push(await shot(name+'-'+r))
      await wait(s=>s.tick>=t+45,'the next sample')
    }
    const boxes=shots[0].map((box,i)=>box.map((_,c)=>+(shots.reduce((m,f)=>m+f[i][c],0)/shots.length).toFixed(2)))
    const spread=+Math.max(...shots[0].flatMap((box,i)=>box.map((_,c)=>{
      const v=shots.map(f=>f[i][c]);return Math.max(...v)-Math.min(...v)}))).toFixed(2)
    return {boxes,spread}
  }
  const close=async()=>{await browser.close()}
  return {page,errors,states,load,report,wait,start,press,output,shot,sample,close}
}
// In 8-bit codes, b against a: the largest difference of any box's mean
// and the signed mean over every box and channel, in which noise cancels.
const compare=(a,b)=>{
  const d=a.flatMap((box,i)=>box.map((v,c)=>b[i][c]-v))
  return {max:+Math.max(...d.map(Math.abs)).toFixed(2),mean:+(d.reduce((s,v)=>s+v,0)/d.length).toFixed(3)}
}
// Every state seen while playing: the phase stays and the tick never goes back.
const continuous=(states,from)=>{
  const play=states.filter(s=>s.at>=from)
  assert.ok(play.every(s=>s.phase==='playing'),'left play: '+JSON.stringify(play.find(s=>s.phase!=='playing')))
  for(let i=1;i<play.length;i++)assert.ok(play[i].tick>=play[i-1].tick,'tick went back at '+i)
  return {samples:play.length,firstTick:play[0].tick,lastTick:play.at(-1).tick}
}
try{
  // 1. A standard-range display: the game's buttons and a scripted range change.
  {
    const b=await open([],true)
    await b.load()
    const first=await b.start()
    const from=performance.now()
    const initial=first.metrics.graphics.output
    assert.equal(initial.requested,'auto')
    assert.equal(initial.mode,'sdr')
    assert.equal(await b.page.evaluate(()=>localStorage.getItem('game.renderer.output')),null)
    // The light on the boxes is sampled anew each frame: a single box mean
    // wanders by up to about 4.5 codes with no switch at all. Compare
    // means of four frames; the report is the exact check.
    await b.wait(s=>s.tick>=first.tick+150,'settled light')
    const sdr=await b.sample('sdr')
    const steps=[]
    steps.push(await b.output('out-hdr','hdr','hdr',()=>b.press('out-hdr')))
    const hdrShot=await b.sample('hdr')
    steps.push(await b.output('out-sdr','sdr','sdr',()=>b.press('out-sdr')))
    await b.wait(s=>s.tick>=steps.at(-1).tickAfter+150,'settled light after the switch')
    const again=await b.sample('sdr-again')
    // The SDR surface and transform come back exactly.
    const exact=['format','colorSpace','headroom','targetHeadroom','headroomSource','surfaceBytes']
    const pick=o=>Object.fromEntries(exact.map(k=>[k,o[k]]))
    assert.deepEqual(pick((await b.report()).metrics.graphics.output),pick(initial))
    steps.push(await b.output('out-auto','auto','sdr',()=>b.press('out-auto')))
    // The window "moves" to a high-range display and back.
    steps.push(await b.output('range-high','auto','hdr',()=>b.page.evaluate(()=>setRange(true))))
    steps.push(await b.output('range-standard','auto','sdr',()=>b.page.evaluate(()=>setRange(false))))
    // With an explicit choice the range no longer matters.
    steps.push(await b.output('out-sdr','sdr','sdr',()=>b.press('out-sdr')))
    await b.page.evaluate(()=>setRange(true))
    const held=await b.wait(s=>s.tick>=steps.at(-1).tickAfter+60,'ticks with sdr held')
    assert.equal(held.metrics.graphics.output.mode,'sdr')
    await b.page.evaluate(()=>setRange(false))
    steps.push(await b.output('out-hdr','hdr','hdr',()=>b.press('out-hdr')))
    const play=continuous(b.states,from)
    const last=await b.report()
    assert.deepEqual(last.metrics.recoveries,[],'a switch is not a lost device')
    // The stored choice opens the next visit.
    await b.load()
    const reopened=await b.wait(s=>s.metrics.graphics?.output?.mode,'output after reload')
    const reopenedOutput=reopened.metrics.graphics.output
    assert.equal(reopenedOutput.requested,'hdr')
    assert.equal(reopenedOutput.mode,'hdr')
    assert.deepEqual(b.errors,[])
    for(const s of steps){
      assert.equal(s.stored,s.id.startsWith('range')?'auto':s.output.requested)
      if(s.shown)assert.equal(s.shown,s.output.requested+' → '+s.output.mode)
      assert.equal(s.output.format,s.output.mode==='hdr'?'Rgba16Float':s.output.format)
    }
    result.standard={initial:{requested:initial.requested,mode:initial.mode,reason:initial.reason,format:initial.format},
      steps,play,spread:{sdr:sdr.spread,hdr:hdrShot.spread,sdrAgain:again.spread},roundTrip:compare(sdr.boxes,again.boxes),boxes:{sdr:sdr.boxes,hdr:hdrShot.boxes,sdrAgain:again.boxes},
      reopened:{phase:reopened.phase,requested:reopenedOutput.requested,mode:reopenedOutput.mode}}
    const trip=result.standard.roundTrip
    assert.ok(Math.abs(trip.mean)<=1&&trip.max<=6,'SDR after HDR differs beyond frame noise: '+JSON.stringify(trip))
    // The screenshot is clamped to SDR, yet the HDR transform shows: the
    // brightest row reaches white sooner and no box is darker.
    const lift=hdrShot.boxes.map((box,i)=>Math.max(...box)-Math.max(...sdr.boxes[i]))
    const meanLift=lift.reduce((s,v)=>s+v,0)/lift.length
    assert.ok(lift.every(d=>d>=-4)&&Math.max(...lift)>6&&meanLift>=1,'HDR frame: '+JSON.stringify(lift))
    result.standard.hdrLift=lift.map(d=>+d.toFixed(2))
    await b.close()
  }
  // 2. A display that reports a high range from the start.
  {
    const b=await open(['--force-color-profile=hdr10'])
    await b.load()
    const first=await b.start()
    const from=performance.now()
    const initial=first.metrics.graphics.output
    assert.equal(initial.requested,'auto')
    assert.equal(initial.mode,'hdr',JSON.stringify(initial))
    const steps=[await b.output('out-sdr','sdr','sdr',()=>b.press('out-sdr')),
      await b.output('out-auto','auto','hdr',()=>b.press('out-auto'))]
    result.high={initial:Object.fromEntries(['requested','mode','reason','displayRange','format','colorSpace','headroom','headroomSource'].map(k=>[k,initial[k]])),
      steps,play:continuous(b.states,from)}
    assert.deepEqual(b.errors,[])
    await b.close()
  }
  await writeFile(out,JSON.stringify(result,null,2))
  console.log('output switch',JSON.stringify({roundTrip:result.standard.roundTrip,hdrLift:result.standard.hdrLift,
    switchMs:result.standard.steps.map(s=>s.id+':'+s.switchMs),high:result.high.initial.mode}))
}finally{
  for(const b of browsers)await b.close().catch(()=>{})
  await server.close()
}
