// Compare both stream projections at the same tick, before and after detail arrives.
import {strict as assert} from "node:assert"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
const {fixture}=await import(pathToFileURL(join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=resolve(process.argv[2])
const {spec,samples,build}=JSON.parse(await readFile(join(folder,"lod.json")))
const client="app-"+build
for(const compact of [false,true]){
 const dest=join(folder,compact?"compact":"standard")
 const frames=[]
 await mkdir(dest,{recursive:true})
 await fixture(async page=>{
   for(const [i,expected] of [samples[0],...samples,samples[0]].entries()){
     const state=await page.evaluate(async({i,tick,offset,count})=>{
       if(i===1)await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
       if(tick<g.tick())g.seek(tick)
       if(tick>g.tick())g.advance(tick-g.tick())
       const camera={...JSON.parse(g.hud()).play.camera,cut:true,jitter:false,alpha:1,seconds:tick/60}
       await draw({...camera,debug:4},1)
       const report=JSON.parse(r.report())
       const [part]=report.geometry.visuals.deformation.placements
       const ids=await r.objectIds()
       await draw(camera,2)
       const tag=Number(Object.keys(meta.labels).find(k=>meta.labels[k]==="hanging"))
       const payload=await r.extensionData("cloth","shape",offset*64,0,count*64,1)
       const data=new Float32Array(payload.buffer)
       let speed=0,valid=0,zmin=Infinity,zmax=-Infinity
       for(let k=0;k<count;k++){
         const p=k*16
         if([3,7,11,15].every(j=>data[p+j]===1)&&data.subarray(p,p+16).every(Number.isFinite)
             &&Math.abs(Math.hypot(...data.slice(p+4,p+7))-1)<.001)valid++
         speed=Math.max(speed,60*Math.hypot(...[0,1,2].map(j=>data[p+j]-data[p+j+8])))
         zmin=Math.min(zmin,data[p+2])
         zmax=Math.max(zmax,data[p+2])
       }
       let coverage=0,x=0,y=0
       for(let j=0;j<ids.length;j++){
          if(ids[j]!==tag)continue
          coverage++;x+=j%report.internal[0];y+=Math.floor(j/report.internal[0])
       }
       const sum=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",payload)),
                               n=>n.toString(16).padStart(2,"0")).join("")
       return {digest:g.digest(),tick:g.tick(),part,tag,coverage,centroid:[x/coverage,y/coverage],
               speed,valid,zmin,zmax,sum,frame:report.extensions.frame}
     },{i,tick:expected.tick,offset:spec.coarse.first,count:spec.coarse.count+spec.fine.count})
     frames.push(state)
     await writeFile(join(dest,"frames.json"),JSON.stringify({compact,build,frames},null,2)+"\n")
     await page.screenshot({path:join(dest,"frame-"+i+".png")})
     const lod=i===0?"coarse":"fine"
     assert.equal(state.tick,expected.tick)
     assert.equal(state.digest,expected.digest)
     assert.equal(state.part.lod,lod)
     assert.equal(state.part.status,"active")
     assert.equal(state.part.stride,64)
     assert.deepEqual(state.part.span,spec[lod])
     assert.ok(state.coverage>1200)
     assert.equal(state.valid,spec.coarse.count+spec.fine.count)
     assert.ok(state.speed>0 && state.speed<50)
   }
 },{root:join(folder,"web"),client,content:client,width:762,height:472,compact})
 const [low,high]=frames
 assert.equal(low.sum,high.sum)
 assert.equal(high.sum,frames.at(-1).sum)
 assert.notEqual(high.sum,frames.at(-2).sum)
 assert.ok(Math.abs(low.coverage/high.coverage-1)<.08)
 assert.ok(Math.hypot(...low.centroid.map((v,k)=>v-high.centroid[k]))<3)
 console.log(compact?"Compact":"Standard","coarse→fine",low.coverage,high.coverage,
             "replayed",high.tick,"projected vertices",high.valid,high.sum)
}
