// Measure the top of a straight emitter reflected in the panel.
// Compare the same pinned scene and tick, with distinct player builds.
import {strict as check} from 'node:assert'
import {fixture} from './harness.mjs'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const report={build:receipt.build,revision:receipt.revision}
for(const compact of [false,true]){
 const width=compact?704:960,height=compact?396:540
 const client='app-'+receipt.build
 const profile=compact?'compact':'standard'
 await fixture(async(page)=>{
  const result=await page.evaluate(async({width,height})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.advance(8)
    const camera={eye:[0,1.65,4],target:[0,1.65,0],fov:48,alpha:1,jitter:false,
        scale:1,effects:false,gi:0,seconds:8/60,cut:true,clearGi:true,debug:17}
    await draw(camera,12)
    const pixels=await r.linearPixels(0,0,width,height)
    const edge=[]
    for(let x=width/2-Math.floor(width*.06);x<width/2+Math.floor(width*.06);x++){
       let y=0
       while(y<height/2&&pixels[(x+y*width)*3]<1.25)y++
       edge.push(y)
    }
    const mean=edge.reduce((a,b)=>a+b,0)/edge.length
    const deviation=Math.sqrt(edge.reduce((a,b)=>a+(b-mean)**2,0)/edge.length)
    camera.debug=0;camera.cut=false;camera.clearGi=false
    await draw(camera,12)
    r.timings()
    const first=r.frame_number()+1
    await draw(camera,96)
    const last=r.frame_number()
    const timing=[]
    for(let k=0;k<8;k++){
       const a=r.timings()
       for(let i=0;i<a.length;i+=12)
         if(a[i]>=first&&a[i]<=last)timing.push(Array.from(a.slice(i,i+12)))
       if(timing.length>=96)break
       await draw(camera,4)
    }
    const med=i=>timing.length?timing.map(r=>r[i]).sort((a,b)=>a-b)[Math.floor(timing.length/2)]:null
    return {digest:g.digest(),tick:g.tick(),width,height,edge,mean,deviation,span:Math.max(...edge)-Math.min(...edge),
      gpuMs:med(1),indirectMs:med(5),forwardMs:med(6),timing,probe:JSON.parse(r.report()).lighting.reflections}
  },{width,height})
  check.equal(result.tick,8)
  check(result.mean>height*.2&&result.mean<height*.45)
  report[profile]=result
  console.log(profile,'edge',result.deviation,result.span,'GPU',result.gpuMs,result.indirectMs,result.forwardMs)
 },{root:receipt.export,content:client,client,width,height,compact})
}
await writeFile(path.join(folder,'edges.json'),JSON.stringify(report,null,2))
