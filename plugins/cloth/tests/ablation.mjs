// Diagnostic only. No GPU draws or rendering budget claims.
import assert from "node:assert/strict"
import path from "node:path"
import {readFile,writeFile} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import {cpus,platform,release} from "node:os"
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const folder=path.resolve(process.argv[2]), dest=path.join(folder,"cost-controls")
const cases=["bare","idle","garments","flags","sparse","muster","independent","demo","baked"]
const observed=JSON.parse(await readFile(path.join(folder,"measurements.json")))
const report={scope:"Unrendered 60 Hz CPU diagnostic, no user input, 45 warm-up ticks. API call included. Independent of the full-frame checklist.",
              sdk:observed.sdk,lock:observed.package.package,cpu:cpus()[0].model,platform:platform(),
              kernel:release(),trials:{},summary:{}}
const summary=values=>{
 const sorted=[...values].sort((a,b)=>a-b)
 const pick=p=>sorted[Math.ceil(p*sorted.length)-1]
 return {p50:pick(.5),p95:pick(.95),p99:pick(.99),max:pick(1),n:values.length}
}
for(const labels of [cases,[...cases].reverse()]){
 for(const k of labels){
  const name=path.join(["muster","independent","demo","baked"].includes(k)?folder:dest,k+".json")
  const {dist,build}=JSON.parse(await readFile(name)), client="app-"+build
  await fixture(async page=>{
    const row=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
      g.reset(world.game.seed,0)
      g.advance(45)
      const ms=[]
      for(let tick=45;tick<225;tick++){
        const t=performance.now()
        g.advance(1)
        ms.push(performance.now()-t)
        if(g.tick()!==tick+1)throw Error("unexpected tick "+g.tick())
      }
      return {browser:navigator.userAgent,digest:g.digest(),ticks:g.tick(),ms}
    })
    const list=report.trials[k]??=[]
    if(list.length)assert.equal(row.digest,list[0].digest)
    list.push({build,...row})
    report.summary[k]=summary(list.flatMap(x=>x.ms))
    console.log(k,JSON.stringify(report.summary[k]))
    await writeFile(path.join(dest,"measurements.json"),JSON.stringify(report,null,2)+"\n")
  },{root:dist,client,content:client,width:1280,height:720})
 }
}
