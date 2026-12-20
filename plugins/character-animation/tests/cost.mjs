// Fixed-step only. Use profile.measure separately for the live player.
import {readFile,writeFile} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const output=[]
for(const arg of process.argv.slice(2)) {
  const dir=path.resolve(arg)
  const data=JSON.parse(await readFile(path.join(dir,'fleet.json')))
  const client='app-'+data.build
  await fixture(async page=>{
    const row=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      const initial=g.save()
      const samples=[]
      const digests=[]
      for(let pass=0;pass<6;pass++) {
        if(pass)g.restore(initial)
        for(let n=0;n<12;n++) {
          const now=performance.now()
          g.advance(4)
          const interval=(performance.now()-now)/4
          if(pass>0)samples.push(interval)
        }
        digests.push(g.digest())
      }
      return {samples,digests,bytes:wasm.memory.buffer.byteLength}
    })
    if(new Set(row.digests).size!==1||data.checks&&row.digests[0]!==data.checks[48].digest)
      throw Error("Diverged replay")
    const sorted=row.samples.slice().sort((a,b)=>a-b)
    const stats={build:data.build,count:sorted.length,p50:sorted[30],p95:sorted[56],
      average:sorted.reduce((s,x)=>s+x,0)/sorted.length}
    await writeFile(path.join(dir,'advance.json'),JSON.stringify({...stats,...row},null,2))
    console.log(dir,stats)
    output.push(stats)
  },{root:data.export,client,content:client,width:1280,height:720,compact:true})
}
