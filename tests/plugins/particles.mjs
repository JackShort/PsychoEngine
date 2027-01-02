// Validate actual WebGPU counters associated with a specific dispatch in the scene tests/fixtures/particles.venom.
// No timestamp query is required to run the test.
//   python3 scripts/author.py tests/fixtures/particles.venom --out target/particles --browser
//   REPORT=target/particles FRAMES=target/particles-frames node tests/plugins/particles.mjs
import {exercise} from './device.mjs'
import {readFile} from 'node:fs/promises'
import path from 'node:path'
await exercise(async({page,tick,phase,key,capture,check,wait})=>{
   await key('Enter')
   await phase('playing')
   await tick(162)
   await wait(s=>s.metrics.graphics?.effects?.simulation?.observation?.seconds>2.15,'GPU particle observation')
   const state=await capture('cascade')
   const sim=state.metrics.graphics.effects.simulation
   const src=sim.modeled.sources.find(row=>row.id==='cascade')
   check.equal(sim.capacity,256)
   check.equal(sim.modeled.submitted,256)
   check.equal(src.liveDeficit,136)
   check.equal(src.active,64)
   check(sim.modeled.drops>=136)
   const obs=sim.observation
   console.log(obs,sim.timing)
   check.equal(obs.evaluated,obs.modeled.submitted)
   check.equal(obs.evaluated,256)
   check(obs.modeled.drops>=136)
   check(obs.floorContact>10&&obs.floorContact<64)
   check(obs.submerged>=32&&obs.submerged<=192)
   check(obs.inFrustum>54&&obs.inFrustum<=256-obs.submerged)
   check(obs.frame>0&&obs.frame<=state.metrics.frames)
   check(sim.timing.gpuMs>0||sim.timing.reason)
   const bytes=await readFile(path.join(process.env.FRAMES,'cascade.png'))
   const coverage=await page.evaluate(async src=>{
      const img=await createImageBitmap(new Blob([Uint8Array.from(atob(src),x=>x.charCodeAt(0))],{type:'image/png'}))
      const c=new OffscreenCanvas(img.width,img.height).getContext('2d')
      c.drawImage(img,0,0)
      const data=c.getImageData(0,0,img.width,img.height).data
      let hot=0,cool=0,magenta=0
      for(let i=0;i<data.length;i+=4){
        const x=i/4%img.width/img.width
        if(x<.54&&data[i]>184&&data[i]-data[i+2]>85)hot++
        if(x>.54&&data[i+2]>176&&data[i+2]-data[i]>60)cool++
        if(x>.54&&data[i]>180&&data[i+2]>160&&data[i+1]<110)magenta++
      }
      return {hot,cool,magenta}
   },bytes.toString('base64'))
   console.log(coverage)
   check(coverage.hot>90&&coverage.cool>90&&coverage.magenta===0)
   return {sim,coverage}
})
