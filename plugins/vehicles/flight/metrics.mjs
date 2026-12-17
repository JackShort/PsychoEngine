// Frames observed by the exported player's public inspect function. The
// rAF cadence includes inspection overhead. It is not a GPU timestamp.
import {writeFile} from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
export async function measure(page){
 await page.evaluate(async()=>{
   const api=await import(document.querySelector('script[type=module]').src)
   const samples=[]
   window.flightSample={active:true,samples}
   const observe=async now=>{
     if(!window.flightSample.active||samples.length>=12000)return
     const {phase,metrics:m}=await api.inspect()
     const r=m.presented,g=m.graphics
     if(phase==='playing'&&r&&g&&samples.at(-1)?.frame!==r.frame){
       samples.push({now,frame:r.frame,tick:r.tick,alpha:r.alpha,workerMs:r.worker,
                    elapsedMs:r.elapsed,graphicsTick:g.tick,graphicsBytes:g.memory,profile:g.profile})
     }
     requestAnimationFrame(observe)
   }
   requestAnimationFrame(observe)
 })
 return async()=>{
    const samples=await page.evaluate(()=>{
      window.flightSample.active=false
      return window.flightSample.samples
    })
    const stats=values=>{
      const arr=values.filter(Number.isFinite).sort((a,b)=>a-b),n=arr.length
      const at=f=>arr[Math.ceil(f*n)-1]??null
      return {count:n,p50:at(.5),p95:at(.95),p99:at(.99),max:at(1)}
    }
    const contiguous=samples.slice(1).filter((s,i)=>s.frame===samples[i].frame+1)
    const dt=samples.slice(1).map((s,i)=>s.now-samples[i].now)
    const summary={frames:samples.length,contiguous:contiguous.length,profile:samples[0]?.profile,
      observedIntervalMs:stats(dt),workerMs:stats(samples.map(v=>v.workerMs)),
      elapsedMs:stats(samples.map(v=>v.elapsedMs)),graphicsBytes:stats(samples.map(v=>v.graphicsBytes)),
      host:{os:os.platform(),osVersion:os.release(),cpu:os.cpus()[0].model,arch:os.arch(),
            browser:page.context().browser().version()}}
    await writeFile(path.join(process.env.FRAMES,'performance.json'),JSON.stringify({summary,samples}))
    return summary
 }
}
