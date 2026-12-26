// HDR output against SDR on the same frames of the grading fixture.
//   python3 scripts/author.py tests/fixtures/grading.venom --out target/grade-study --browser
//   node tests/e2e/hdr-output.mjs target/grade-study
//   python3 tests/e2e/hdr_output.py target/grade-study
// Three connections draw the same frames: no output option (SDR, as every
// existing fixture connects), `auto` (SDR here: headless Chromium reports a
// standard range) and `hdr` with a headroom of 4 on an extended-range
// canvas. The plain and auto images must match exactly. Against SDR, HDR
// keeps scene values, exposure, eye adaptation and every midtone, lets
// highlights rise above white and never passes the headroom.
import {fixture,serve,openGPU,delay} from '../runtime/harness.mjs'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {strict as check} from 'node:assert'
import {createRequire} from 'node:module'
import path from 'node:path'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
const width=960,height=540,headroom=4
// The headroom's code value on an extended sRGB surface.
const peakCode=1.055*headroom**(1/2.4)-.055
const dir=path.join(folder,'hdr')
await mkdir(dir,{recursive:true})
const points=[]
for(const y of [1.75,.93])for(let i=0;i<8;i++){
  const k=.5*height/Math.tan(16*Math.PI/180)/3.98
  points.push([Math.floor(.5*width+(i-3.5)*.43*k),Math.floor(.5*height+(1.5-y)*k)])
}
// The grade tests/e2e/grading.mjs measures, so tests/e2e/hdr_output.py can predict it.
const graded=curve=>({curve,saturation:.66,contrast:1.13,gamma:1.19,lift:[.03,.02,.01],gain:[.87,.92,.98],
  stops:.52,whiteBalance:[1,.83,.74],bloom:0,sharpen:0,grain:0,vignette:1.82})
const curves=['environment','film','linear','neutral']
// Eye adaptation, settled: it measures scene light before the display transform.
const adapting={curve:'film',bloom:0,sharpen:0,grain:0,vignette:0,autoExposure:{speed:30}}
const runs={}
for(const [name,options] of [['plain',undefined],['auto',{output:'auto'}],['hdr',{output:'hdr',headroom}]]){
 const hdr=name==='hdr'
 await fixture(async(page,errors)=>{
   await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      globalThis.base={eye:[0,1.5,4],target:[0,1.5,0],fov:32,seconds:0,scale:1,alpha:1,effects:false,jitter:false,cut:true}
      await draw(base,18)
   })
   const output=JSON.parse(await page.evaluate(()=>r.report())).output
   const frame=async(grade,count,hdr)=>{
     const row=await page.evaluate(async({grade,count,points,width,height,hdr})=>{
       await draw({...base,grade},count-1)
       if(hdr)r.capturePresented()
       await draw({...base,grade},1)
       const frame=r.frame_number()
       const rgb=await r.resolvedPixels(0,0,width,height)
       const shown=hdr?await r.presentedPixels():null
       if(frame!==r.frame_number())throw Error('a readback advanced the renderer')
       const report=JSON.parse(r.report())
       const at=(data,[x,y])=>{const i=3*(x+y*width);return [...data.subarray(i,i+3)]}
       let peak=0,above=0
       if(shown)for(let i=0;i<shown.length;i+=3){
         const m=Math.max(shown[i],shown[i+1],shown[i+2])
         peak=Math.max(peak,m);above+=m>1.004
       }
       return {frame,grade:report.grade,exposure:report.exposure,output:report.output,
         samples:points.map(p=>({uv:[(p[0]+.5)/width,(p[1]+.5)/height],rgb:at(rgb,p)})),
         shown:shown&&points.map(p=>at(shown,p)),
         presented:shown&&{peakCode:peak,aboveWhite:above/(shown.length/3)}}
     },{grade,count,points,width,height,hdr})
     if(!hdr){
       const shot=PNG.sync.read(await page.screenshot())
       check.equal(shot.width,width)
       row.shown=points.map(([x,y])=>[...shot.data.subarray(4*(x+width*y),4*(x+width*y)+3)].map(v=>v/255))
       row.image=shot.data
     }
     return row
   }
   const sets=[]
   for(const curve of curves)sets.push(await frame(curve==='environment'?undefined:graded(curve),4,hdr))
   const adapted=await frame(adapting,90,hdr)
   // The same frame at a fixed exposure shows the adaptation took effect.
   // Every run draws it, so the runs reach the menu on the same frame.
   const fixed=await frame({...adapting,autoExposure:undefined},4,hdr)
   // The game's menu over the graded film frame, and the same frame bare.
   const shot=async(hdr,ui)=>{
     const data=await page.evaluate(async({grade,hdr,ui,client,width,height})=>{
       if(ui){
         r.interface_load(new Uint8Array(await (await fetch('./'+client+'/interface.pui')).arrayBuffer()))
         r.interface_frame(JSON.stringify({model:{phase:'menu',title:'Repeatable color',description:'',settings:{}},
           viewport:{size:[width,height]},events:[],timeMs:0}))
       }
       await draw({...base,grade},3)
       if(hdr)r.capturePresented()
       await draw({...base,grade},1)
       const packet=ui?JSON.parse(r.interface_feedback()):{}
       if(packet.errors?.length)throw Error(packet.errors.join('/'))
       return {codes:hdr?Array.from(await r.presentedPixels(),v=>Math.round(v*2550)/10):null,
         stack:packet.stack??[]}
     },{grade:graded('film'),hdr,ui,client,width,height})
     if(!hdr){
       const png=PNG.sync.read(await page.screenshot())
       data.codes=[];for(let i=0;i<png.data.length;i+=4)data.codes.push(png.data[i],png.data[i+1],png.data[i+2])
     }
     return data
   }
   const bare=await shot(hdr,false),menu=await shot(hdr,true)
   // GPU time of the present pass and of the whole frame, the menu drawn.
   const timing=await page.evaluate(async({grade})=>{
     await draw({...base,grade},20)
     r.timings()
     await draw({...base,grade},240)
     await draw({...base,grade},40)
     // The report reads the latest row without taking it, so read it first.
     const report=JSON.parse(r.report())
     const t=Array.from(r.timings()),rows=[]
     for(let k=0;k+12<=t.length;k+=12)if(Number.isFinite(t[k+1])&&t[k+1]>0)rows.push(t.slice(k,k+12))
     return {rows,output:report.output,memoryEstimate:report.memoryEstimate}
   },{grade:graded('film')})
   runs[name]={output,sets,adapted,fixed,ui:{bare:bare.codes,menu:menu.codes,stack:menu.stack},timing}
   check.deepEqual(errors,[])
 },{root,client,content:client,width,height,options})
}
const {plain,auto,hdr}=runs
// The modes each connection settled on.
check.equal(plain.output.mode,'sdr');check.equal(plain.output.requested,'sdr')
check.equal(auto.output.mode,'sdr');check.equal(auto.output.requested,'auto')
check.match(auto.output.reason,/standard range|unknown/)
check.equal(hdr.output.mode,'hdr');check.equal(hdr.output.format,'Rgba16Float')
check.equal(hdr.output.colorSpace,'extended-srgb');check.equal(hdr.output.headroom,headroom);check.equal(hdr.output.headroomSource,'setting')
// Auto on a standard display is the SDR image, pixel for pixel.
let autoDiff=0
for(const [a,b] of plain.sets.map((s,i)=>[s,auto.sets[i]]).concat([[plain.adapted,auto.adapted]]))
  for(let i=0;i<a.image.length;i++)autoDiff=Math.max(autoDiff,Math.abs(a.image[i]-b.image[i]))
check.equal(autoDiff,0,'auto on a standard display changed the SDR image')
const summary={build:receipt.build,width,height,headroom,peakCode,modes:{plain:plain.output,auto:auto.output,hdr:hdr.output},autoMaxCodeDifference:autoDiff,sets:[]}
const all=[...curves.map((c,i)=>[c,plain.sets[i],hdr.sets[i]]),['adapted',plain.adapted,hdr.adapted]]
for(const [curve,sdr,ext] of all){
  check.equal(sdr.exposure,ext.exposure,curve+': exposure differs between modes')
  // The scene before display is the same in both modes.
  let scene=0
  sdr.samples.forEach((s,i)=>s.rgb.forEach((v,k)=>{scene=Math.max(scene,Math.abs(v-ext.samples[i].rgb[k])/Math.max(.05,v))}))
  check(scene<.02,curve+': scene values differ by '+scene)
  // Midtones match within two codes; highlights SDR clips rise above white.
  let midtone=0,risen=0,clipped=0
  sdr.shown.forEach((s,i)=>{
    const e=ext.shown[i]
    if(Math.max(...s)<.6)midtone=Math.max(midtone,...s.map((v,k)=>Math.abs(v-e[k])*255))
    if(Math.max(...s)>=254.5/255){clipped++;if(Math.max(...e)>1.004)risen++}
  })
  summary.sets.push({curve,exposure:ext.exposure,midtoneMaxCodeDifference:midtone,sceneMaxRelativeDifference:scene,
    sdrClippedPoints:clipped,hdrAboveWhitePoints:risen,peakCode:ext.presented.peakCode,peakMultiple:((ext.presented.peakCode+.055)/1.055)**2.4,
    shareAboveWhite:ext.presented.aboveWhite})
}
for(const s of summary.sets)console.log(s.curve,'midtone',s.midtoneMaxCodeDifference.toFixed(2),'risen',s.hdrAboveWhitePoints+'/'+s.sdrClippedPoints,'peak',s.peakMultiple.toFixed(2)+'x','above white',(100*s.shareAboveWhite).toFixed(1)+'%')
for(const s of summary.sets){
  check(s.midtoneMaxCodeDifference<=2.01,s.curve+': midtones differ by '+s.midtoneMaxCodeDifference.toFixed(2)+' codes')
  check(s.peakCode<=peakCode+.002,s.curve+': passes the headroom at '+s.peakCode)
  // Every highlight SDR clips has room above white in HDR.
  if(s.sdrClippedPoints)check.equal(s.hdrAboveWhitePoints,s.sdrClippedPoints,s.curve+': a clipped highlight stayed at white')
}
check(summary.sets.filter(s=>s.curve!=='adapted').every(s=>s.shareAboveWhite>0),'a frame without highlights above white')
// Eye adaptation moved the picture, by the same amount in both modes.
{
  const moved=Math.max(...plain.adapted.shown.flatMap((s,i)=>s.map((v,k)=>Math.abs(v-plain.fixed.shown[i][k])*255)))
  summary.adaptation={maxCodeChangeFromFixedExposure:moved}
  check(moved>8,'eye adaptation changed the frame by only '+moved.toFixed(1)+' codes')
}
// UI: wherever the menu changes the SDR frame, HDR shows the same codes over
// midtones, and the menu itself never goes brighter than SDR white.
{
  const sdr=plain.ui,ext=hdr.ui
  check.deepEqual(sdr.stack,['menu']);check.deepEqual(ext.stack,['menu'])
  let covered=0,overMidtones=0,worst=0,boosted=0,brightest=0
  for(let p=0;p<sdr.menu.length;p+=3){
    const changed=[0,1,2].some(k=>Math.abs(sdr.menu[p+k]-sdr.bare[p+k])>3)
    if(!changed)continue
    covered++
    const e=[0,1,2].map(k=>ext.menu[p+k]),under=[0,1,2].map(k=>ext.bare[p+k])
    brightest=Math.max(brightest,...e)
    if(Math.max(...e)>Math.max(255,...under)+1.5)boosted++
    if(Math.max(sdr.bare[p],sdr.bare[p+1],sdr.bare[p+2])<.6*255){
      overMidtones++
      worst=Math.max(worst,...[0,1,2].map(k=>Math.abs(e[k]-sdr.menu[p+k])))
    }
  }
  summary.ui={coveredPixels:covered,overMidtones,maxCodeDifference:worst,boostedPixels:boosted,brightestCode:brightest}
  console.log('UI',JSON.stringify(summary.ui))
  check(covered>500&&overMidtones>200,'too little UI to compare: '+JSON.stringify(summary.ui))
  check(worst<=2.01,'UI differs by '+worst+' codes over midtones')
  check.equal(boosted,0,'UI brighter than both SDR white and the scene beneath it')
}
// Cost: the surface's bytes and the present pass's GPU time in each mode.
{
  const median=v=>{const s=[...v].sort((a,b)=>a-b);return s.length?s[s.length>>1]:null}
  summary.cost={}
  for(const [name,run] of Object.entries(runs)){
    const {rows,output}=run.timing
    summary.cost[name]={measured:rows.length,frameMs:median(rows.map(t=>t[1])),presentMs:median(rows.map(t=>t[11])),
      surfaceBytes:output.surfaceBytes,memoryEstimate:run.timing.memoryEstimate,reported:output.timing}
  }
  console.log('cost',JSON.stringify(summary.cost))
  check.equal(summary.cost.plain.surfaceBytes,width*height*4)
  check.equal(summary.cost.hdr.surfaceBytes,width*height*8)
  // The surface is the platform's; the estimate covers the renderer's own memory.
  check.equal(summary.cost.hdr.memoryEstimate,summary.cost.plain.memoryEstimate)
  for(const c of Object.values(summary.cost))if(c.measured)check(c.reported.presentMs>0,'the report has no present timing: '+JSON.stringify(c.reported))
}
// The shipped page: the stored choice travels from the page to the render
// worker. Without one the page asks for auto, which a standard display
// keeps SDR. A stored hdr presents to an extended canvas.
{
  const server=await serve(root)
  const browser=await openGPU()
  summary.page={}
  try{
    for(const stored of [null,'hdr']){
      const context=await browser.newContext({viewport:{width,height},deviceScaleFactor:1,serviceWorkers:'block'})
      if(stored)await context.addInitScript(mode=>localStorage.setItem('game.renderer.output',mode),stored)
      const page=await context.newPage(),errors=[]
      page.on('pageerror',e=>errors.push(e.message))
      page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
      await page.goto(server.url)
      await page.evaluate(async()=>{window.inspectPage=(await import(document.querySelector('script[type=module]').src)).inspect})
      const until=async(test,what)=>{
        const end=performance.now()+60000
        while(performance.now()<end){
          const s=await page.evaluate(()=>window.inspectPage())
          if(s.failure||errors.length)throw Error(s.failure||errors[0])
          if(test(s))return s
          await delay(50)
        }
        throw Error('Timeout waiting for '+what)
      }
      await until(s=>s.phase==='menu','the menu')
      await page.keyboard.press('Enter')
      const state=await until(s=>s.phase==='playing'&&s.metrics.graphics?.output?.timing?.presentMs>0,'play with an output report')
      summary.page[stored??'none']=state.metrics.graphics.output
      check.deepEqual(errors,[])
      await context.close()
    }
  }finally{
    await browser.close()
    await server.close()
  }
  const {none,hdr:stored}=summary.page
  console.log('page',JSON.stringify(summary.page))
  check.equal(none.requested,'auto');check.equal(none.mode,'sdr');check.equal(none.displayRange,'standard')
  check.equal(none.reason,'the display reports a standard range')
  check.equal(stored.requested,'hdr');check.equal(stored.mode,'hdr');check.equal(stored.format,'Rgba16Float')
  check.equal(stored.headroomSource,'assumed');check.equal(stored.headroom,3)
}
// What the host test predicts: the HDR frames' samples and presented values.
await writeFile(path.join(dir,'display.json'),JSON.stringify({build:receipt.build,width,height,headroom,
  sets:[...hdr.sets,hdr.adapted].map(s=>({frame:s.frame,grade:s.grade,exposure:s.exposure,samples:s.samples,presented:s.shown}))},null,2))
await writeFile(path.join(dir,'summary.json'),JSON.stringify(summary,null,2))
console.log('HDR output',JSON.stringify(summary.modes.hdr))
