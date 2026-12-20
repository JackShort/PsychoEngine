// Run after showcases.py. Render each cue with the exported player on both profiles.
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {resolve} from "node:path"
import {fixture} from "../../../tests/runtime/harness.mjs"

for(const name of ["industrial-blast","trace-mark"]){
  const out=resolve(process.argv[2],name)
  const proof=JSON.parse(await readFile(resolve(out,"showcase.json")))
  const trace=name==="trace-mark"
  for(const profile of ["standard","compact"]){
    await fixture(async page=>{
      await page.evaluate(async ({seed,inputs,edit})=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        for(const input of inputs)g.command(JSON.stringify(input))
        const start=g.save()
        globalThis.sample=async ({tick,restore})=>{
          if(restore)g.restore(start)
          while(g.tick()<tick){
            const before=g.tick()
            g.advance(Math.min(6,tick-before))
            if(before===g.tick())throw Error("Simulation stalled")
          }
          await draw({eye:edit.eye,target:edit.target,fov:44,alpha:1,jitter:false,
            seconds:tick/60,exposure:1,effects:false,cut:true,clearGi:true},2)
          const data=await r.extensionData("vfx","counters",0,0,384,1)
          const words=new Uint32Array(data.buffer,data.byteOffset,96)
          if(words[0]!==tick||words[1]!==r.frame_number())throw Error("Stale particle counters")
          return {tick,digest:g.digest(),live:words[2],estimatedQuadPixels:words[12]}
        }
      },proof)
      const frames=[]
      let active
      const key=trace?100:42
      for(const row of [...proof.samples,proof.samples.find(s=>s.tick===key)]){
        const restore=frames.length===proof.samples.length
        const sample=await page.evaluate(args=>globalThis.sample(args),{tick:row.tick,restore})
        assert.equal(sample.digest,row.digest)
        assert.equal(sample.live,row.live.reduce((a,b)=>a+b))
        const image=await page.screenshot({path:resolve(out,profile+"-"+row.tick+(restore?"-replay":"")+".png")})
        if(restore)assert.ok(image.equals(active),"Restored pixels changed")
        if(row.tick===key){
          assert.ok(sample.estimatedQuadPixels>0)
          active=image
        }
        frames.push(sample)
      }
      if(trace){
        // Exercise real pointer transitions in addition to the fixed recording.
        await page.evaluate(seed=>{
          g.reset(seed,0)
          document.querySelector("canvas").style.width="90vw"
        },proof.seed)
        for(const [x,hover,tick] of [[300,true,64],[630,false,66],[300,true,68]]){
          await page.mouse.move(x,180)
          const observed=await page.evaluate(async tick=>{
            const held=document.querySelector("canvas").matches(":hover, :focus-visible")
            g.controls(JSON.stringify({hover:Number(held)}))
            return {held,...await globalThis.sample({tick})}
          },tick)
          assert.equal(observed.held,hover)
          assert.equal(observed.live>0,hover)
        }
      }
      await writeFile(resolve(out,profile+".json"),JSON.stringify(frames,null,2)+"\n")
      console.log(name,profile,"peak observed particles",Math.max(...frames.map(f=>f.live)))
    },{root:proof.export,client:proof.client,content:proof.client,width:640,height:360,compact:profile==="compact"})
  }
}
