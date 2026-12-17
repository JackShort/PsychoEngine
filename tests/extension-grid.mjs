// Exercise the exported guest using a real GPU. The fixture never changes
// the project or loads a second renderer to obtain values for the assertions.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const folder=process.argv[2]
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const output=path.join(folder,profile)
  await mkdir(output,{recursive:true})
  const width=compact?640:960,height=compact?360:540
  await fixture(async(page)=>{
    const first=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      globalThis.cam={eye:[0,2.7,5],target:[0,.25,0],fov:47,jitter:false,alpha:1,effects:false}
      globalThis.sample=async(options={})=>{
        await draw({...cam,seconds:g.tick()/60,...options})
        const report=JSON.parse(r.report())
        const graph=JSON.parse(r.frame_graph())
        const bytes=await r.extensionData('resonance','levels',0,0,64,1)
        const particles=await r.extensionData('resonance','particles',0,0,64,1)
        const texels=await r.extensionData('resonance','field',3,4,2,3)
        return {digest:g.digest(),tick:g.tick(),frame:r.frame_number(),size:report.internal,
          extensions:report.extensions,levels:[...new Uint32Array(bytes.buffer)],p:[...new Float32Array(particles.buffer)],
          texels:[...texels],graph}
      }
      g.reset(32,0)
      return sample({cut:true})
    })
const active=row=>row.graph.stages.filter(s=>s.name.startsWith("plugin.")&&!s.name.includes(".copy.")).map(s=>s.name.split(".").pop())
    const full=['seed','age','scatter','raster','panel','glaze']
    check.deepEqual(active(first),full)
    check.equal(first.extensions.reset,true)
    check.equal(first.extensions.packages.length,1)
    check.equal(first.extensions.packages[0].passes.length,6)
    check.deepEqual(first.levels,Array.from({length:16},(_,i)=>100+i))
    check.equal(first.p[3],100)
    check.equal(first.texels.length,2*3*8)
    check(first.texels.some(v=>v>0))
    const animated=await page.evaluate(async()=>{
       for(let i=0;i<10;i++){g.advance(4);await draw({...cam,seconds:g.tick()/60})}
       g.advance(5)
       globalThis.snapshot=g.save()
       return sample()
    })
    await page.screenshot({path:path.join(output,'panel.png')})
    check.equal(animated.tick,45)
    check.deepEqual(active(animated),full.slice(1))
    check.equal(animated.extensions.deltaTicks,5)
    check.equal(animated.extensions.frame,animated.frame)
    check.equal(animated.extensions.tick,animated.tick)
    check.equal(animated.levels[0],145)
    check.equal(animated.p[3],145)
    check.notDeepEqual(animated.texels,first.texels)
    const repeated=await page.evaluate(async()=>{
       // Submit a draw while staging data is still in flight.
       const pending=r.extensionData('resonance','levels',0,0,64,1)
       r.draw(g,JSON.stringify({...cam,seconds:.75}))
       await pending
       return sample({cut:true})
    })
    check.deepEqual(active(repeated),full.slice(3))
    check.deepEqual(repeated.levels,animated.levels)
    check.deepEqual(repeated.p,animated.p)
    check.equal(repeated.digest,animated.digest)
    const resized=await page.evaluate(()=>sample({scale:.65}))
    check.notDeepEqual(resized.size,animated.size)
    check.deepEqual(resized.p,animated.p)
    check.equal(resized.extensions.resets,1)
const restored=await page.evaluate(async()=>{g.restore(snapshot);return sample()})
    check.equal(restored.digest,animated.digest)
    check.equal(restored.tick,45)
    check.equal(restored.extensions.resets,2)
    check.deepEqual(restored.levels,first.levels)
    check.deepEqual(active(restored),full)
    const sought=await page.evaluate(async()=>{g.seek(0);return sample()})
    check.equal(sought.tick,0)
    check.equal(sought.extensions.resets,3)
    check.deepEqual(sought.texels,first.texels)
    check.deepEqual(sought.p,first.p)
    const errors=await page.evaluate(async()=>{
      const messages=[]
      for(const args of [['bad','levels',0,0,4,1],['resonance','levels',0,0,4,8],['resonance','field',12,14,4,5]]){
        try{await r.extensionData(...args)}catch(e){messages.push(String(e))}
      }
      return messages
    })
    check.equal(errors.length,3)
    const timers=animated.extensions.packages[0].passes.map(p=>p.timing)
    console.log(profile,receipt.build,{stages:active(first),timers,resets:sought.extensions.resets})
    await writeFile(path.join(output,'proof.json'),JSON.stringify({build:receipt.build,profile,first,animated,repeated,resized,restored,sought,errors},null,2))
  },{root,client,content:client,width,height,compact})
}
