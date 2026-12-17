// Two sealed web players from the same runtime, in balanced order.
// Capture a matched camera with the same actions and report all timestamp IDs.
import {fixture} from './harness.mjs'
import {strict as check} from 'node:assert'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
const [,,left,right,output]=process.argv
const compact=process.env.PROFILE==='compact'
const width=+(process.env.WIDTH||(compact?832:1152)),height=+(process.env.HEIGHT||(compact?468:648))
const tick=+(process.env.TICK||16),frames=+(process.env.SAMPLES||64)
const override=JSON.parse(process.env.CAMERA||'{}')
const read=async name=>JSON.parse(await readFile(name))
const results={profile:compact?'compact':'standard',tick,width,height,frames,rows:[]}
const a=await read(path.join(left,'author.json')),b=await read(path.join(right,'author.json'))
const manifests=await Promise.all([a,b].map(async r=>read(path.join(r.export,'manifest.json'))))
for(const k of ['orders.psbc','player.js','player_bg.wasm']){
 const [one,two]=manifests.map(r=>r.files[k].sha256)
 check.equal(one,two,k)
}
await mkdir(output,{recursive:true})
for(const side of ['control','candidate','candidate','control']){
 const show=results.rows.length<2
 const {build,export:root}=side==='control'?a:b
 const client='app-'+build
 await fixture(async(page,errors)=>{
   const row=await page.evaluate(async({width,height,tick,frames,override})=>{
     for(const group of meta.pages.slice(1))await load(group.id)
     g.advance(tick)
     const state=g.digest()
     const camera={...JSON.parse(g.hud()).play?.camera,...override,debug:0,cut:true,clearGi:true,
        alpha:1,scale:1,jitter:false,gi:0,seconds:tick/60}
     if(!camera.eye||!camera.target)throw Error("Supply a CAMERA JSON object containing eye, target and fov")
     await draw(camera,18)
     globalThis.steady={...camera,cut:false,clearGi:false}
     const graphics=JSON.parse(r.report())
     r.timings()
     const first=r.frame_number()+1
     await draw(steady,frames)
     const last=r.frame_number()
     const samples=[]
     for(let k=0;k<10;k++){
       const a=r.timings()
       for(let i=0;i<a.length;i+=12)
         if(a[i]>=first&&a[i]<=last)samples.push(Array.from(a.slice(i,i+12)))
       if(samples.length>=frames)break
       await draw(steady,4)
     }
     if(g.digest()!==state)throw Error("state changed during capture")
     return {state,camera,first,last,samples,adapter:graphics.device,bytes:graphics.memoryEstimate,
       lighting:graphics.lighting,lights:graphics.localLights,shadows:graphics.localShadows}
   },{width,height,tick,frames,override})
   if(results.rows.length)check.deepEqual(row.camera,results.rows[0].camera)
   if(show){
     // Standardize the history at the instant of capture, independent of
     // how many frames were needed to drain the last timestamp query.
     await page.evaluate(()=>draw({...steady,cut:true,clearGi:true},24))
     await page.screenshot({path:path.join(output,side+'.png')})
     row.local=await page.evaluate(async({width,height})=>{
       await draw({...steady,debug:17},1)
       const rgb=await r.linearPixels(0,0,width,height)
       let mean=0,max=0,affected=0
       for(let i=0;i<rgb.length;i+=3){
          const y=rgb[i]*.2126+rgb[i+1]*.7152+rgb[i+2]*.0722
          if(!Number.isFinite(y))throw Error("invalid local radiance")
          if(y>.001)affected++
          mean+=y;max=Math.max(max,y)
       }
       return {affected,mean:mean/(width*height),max}
     },{width,height})
     await page.screenshot({path:path.join(output,side+'-local.png')})
   }
   check.deepEqual(errors,[])
   results.rows.push({side,build,...row})
 },{root,client,content:client,width,height,compact})
}
for(const side of ['control','candidate']){
 const group=results.rows.filter(r=>r.side===side)
 check.equal(group[0].state,group[1].state)
 const times=group.flatMap(r=>r.samples)
 const stats=i=>{
    const xs=times.map(t=>t[i]).filter(Number.isFinite).sort((x,y)=>x-y)
    return {n:xs.length,p50:xs[Math.ceil(xs.length*.5)-1]??null,p95:xs[Math.ceil(xs.length*.95)-1]??null}
 }
 results[side]={build:group[0].build,bytes:group[0].bytes,local:group[0].local,
    gpu:stats(1),indirect:stats(5),forward:stats(6)}
 console.log(side,JSON.stringify(results[side]))
}
results.sameDigest=results.rows[0].state===results.rows[1].state
await writeFile(path.join(output,'paired.json'),JSON.stringify(results,null,2))
