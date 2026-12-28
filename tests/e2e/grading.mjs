// Compare the actual HDR history to the displayed pixels of that same frame.
// The follow-up host test runs grade.inspect over these samples.
import {fixture} from '../runtime/harness.mjs'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {strict as check} from 'node:assert'
import {createRequire} from 'node:module'
import path from 'node:path'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
for(const compact of [false,true]){
 const profile=compact?'compact':'standard',dir=path.join(folder,profile)
 await mkdir(dir,{recursive:true})
 const width=compact?640:960,height=compact?360:540
 const sets=[]
 await fixture(async(page,errors)=>{
   await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      globalThis.base={eye:[0,1.5,4],target:[0,1.5,0],fov:32,seconds:0,scale:1,
         alpha:1,effects:false,jitter:false,cut:true}
      await draw(base,18)
   })
   const points=[]
   for(const y of [1.75,.93])for(let i=0;i<8;i++){
     const k=.5*height/Math.tan(16*Math.PI/180)/3.98
     points.push([Math.floor(.5*width+(i-3.5)*.43*k),Math.floor(.5*height+(1.5-y)*k)])
   }
   const state=await page.evaluate(()=>g.digest())
   for(const curve of ['environment','film','linear','neutral']){
     const grade=curve==='environment'?undefined:{curve,saturation:.66,contrast:1.13,
      gamma:1.19,lift:[.03,.02,.01],gain:[.87,.92,.98],stops:.52,whiteBalance:[1,.83,.74],
      bloom:0,sharpen:0,grain:0,vignette:1.82}
const row=await page.evaluate(async({grade,points,width,height})=>{
       await draw({...base,grade},4)
       const frame=r.frame_number()
       const rgb=await r.resolvedPixels(0,0,width,height)
       // Sparse sampling must address the same post-reconstruction history.
       const uv=points.map(([x,y])=>[(x+.5)/width,(y+.5)/height])
       const sparse=JSON.parse(await r.resolvedSamples(JSON.stringify(uv)))
       if(sparse.gpuFrame!==frame||sparse.readBytes!==8*points.length||sparse.samples.length!==points.length)
         throw Error('wrong resolved sample frame or byte count')
       points.forEach(([x,y],k)=>{
         const start=3*(x+y*width)
         if(!sparse.samples[k].rgb.every((channel,j)=>channel===rgb[start+j]))
           throw Error('sparse and dense resolved colors disagree')
       })
       if(frame!==r.frame_number())throw Error("HDR readback advanced the renderer")
       const report=JSON.parse(r.report())
       return {frame,grade:report.grade,exposure:report.exposure,state:g.digest(),
         samples:points.map(([x,y])=>{
           const i=3*(x+y*width)
           return {uv:[(x+.5)/width,(y+.5)/height],rgb:[...rgb.subarray(i,i+3)]}
         })}
     },{points,width,height,grade})
     check.equal(state,row.state)
     check.equal(row.grade.curve,curve==='environment'?'neutral':curve)
     const shot=PNG.sync.read(await page.screenshot({path:path.join(dir,curve+'.png')}))
     check.equal(shot.width,width)
     row.displayed=points.map(([x,y])=>[...shot.data.subarray(4*(x+width*y),4*(x+width*y)+3)])
     check(Math.max(...row.samples.flatMap(v=>v.rgb))>1)
     check(new Set(row.displayed.map(v=>v.join())).size>10)
     sets.push(row)
   }
   const focus=[]
   for(const distance of [4,.25]){
     const report=await page.evaluate(async(distance)=>{
        await draw({...base,optics:{focusMeters:distance,aperture:1.4,maxRadiusPx:14}},3)
        const stats=JSON.parse(r.report())
        return {optics:stats.optics,frame:stats.frame,state:g.digest()}
     },distance)
     check.equal(report.state,state)
     const shot=PNG.sync.read(await page.screenshot({path:path.join(dir,distance===4?'sharp.png':'soft.png')}))
     let energy=0
     for(let y=Math.floor(height*.25);y<height*.75;y++)for(let x=1;x<width;x++){
       const p=(x+width*y)*4
       for(let k=p;k<p+3;k++)energy+=(shot.data[k]-shot.data[k-4])**2
     }
     focus.push({...report,energy})
   }
const scripted=await page.evaluate(async()=>{
     g.advance(48)
     const mid=JSON.parse(g.game_camera(.5))
     await draw({...base,...mid},4)
     const report=JSON.parse(r.report())
     return {mid,grade:report.grade,optics:report.optics}
   })
   await writeFile(path.join(dir,'display.json'),JSON.stringify({build:receipt.build,width,height,sets,focus,scripted},null,2))
   check.deepEqual(errors,[])
   check(Math.abs(scripted.grade.stops-47.5/120)<1e-5)
   check(Math.abs(scripted.optics.focusMeters-(4-3.75*47.5/90))<1e-5)
   check(focus[1].energy<focus[0].energy*.55,JSON.stringify(focus))
   console.log('Display samples',profile,receipt.build,sets.map(v=>v.frame),'defocus energy ratio',focus[1].energy/focus[0].energy)
 },{root,client,content:client,width,height,compact})
}
