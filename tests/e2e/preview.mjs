import {fixture,delay} from '../runtime/harness.mjs'
import fs from 'node:fs'
const dir=process.env.FRAMES||'target/shots'
fs.mkdirSync(dir,{recursive:true})
import {shots} from '../runtime/shots.mjs'
const names=process.argv.slice(2)
const config={width:Number(process.env.W||1200),height:Number(process.env.H||750),compact:!!process.env.COMPACT,scale:Number(process.env.SCALE||1)}
await fixture(async(page)=>{
  await page.evaluate(async()=>{await draw({cut:true},4)})
  await delay(120)
  const init=await page.evaluate(()=>JSON.parse(r.report()))
  console.log("first",init.memoryEstimate,init.lighting,init.geometry)
  await page.screenshot({path:dir+'/coarse.png'})
  if(!process.env.NO_DETAIL)await page.evaluate(()=>Promise.all(meta.pages.slice(1).map(p=>load(p.id))))
  const results={}
  for(const name of names.length?names:['overview','arch','ranks','rider','field','clash']){
    const {tick=0,...view}=shots[name]||JSON.parse(process.env.CAMERA)
    const result=await page.evaluate(async({view,tick,count,debug})=>{
      if(g.tick()>tick)g.seek(tick)
      if(g.tick()<tick)g.advance(tick-g.tick())
      const samples=await draw({...view,seconds:tick/60+1.2,debug,cut:true},count)
      const report=JSON.parse(r.report())
      return {samples,report,wasm:wasm.memory.buffer.byteLength}
    },{view,tick,count:Number(process.env.N||18),debug:Number(process.env.DEBUG||0)})
    results[name]=result
    const {report,samples}=result
    console.log(name,report.cast.tiers,report.geometry.resident,Math.round(samples.slice(4).reduce((a,b)=>a+b,0)/(samples.length-4)),'ms',result.wasm)
    await delay(75)
    await page.screenshot({path:dir+'/'+name+'.png'})
  }
  fs.writeFileSync(dir+'/reports.json',JSON.stringify(results,null,2))
},config)
