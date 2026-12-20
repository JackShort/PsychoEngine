import {readFile,writeFile} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
import path from "node:path"
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=path.resolve(process.argv[2])
const app=JSON.parse(await readFile(path.join(dir,"baked.json")))
const client="app-"+app.build
const observations=[]
for(const compact of [false,true]){
  await fixture(async page=>{
    const samples=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
      g.reset(world.game.seed,0)
      const rows=[]
      for(const tick of [42,68,109,143]){
        g.advance(tick-g.tick())
        await draw({eye:[2.12,2.47,7.75],target:[0,1.85,0],fov:36,alpha:1,seconds:g.tick()/60,
                    cut:true,jitter:false,debug:4,audit:true})
        const data=JSON.parse(r.report()), worldState=JSON.parse(g.ledger())
        const ids=await r.objectIds()
        const coverage={sail:0,mantle:0}
        for(const tag of ids){
          const id=meta.labels[tag]
          if(id in coverage)coverage[id]++
        }
        const graph=JSON.parse(r.frame_graph())
        rows.push({tick:g.tick(),phase:worldState.play.state.baked,coverage,
          passes:graph.stages.map(s=>s.name).filter(s=>s.includes("plugin")),
          bodies:Object.keys(worldState.play.extensions??{}),
          packages:data.extensions?.packages??[],stream:data.geometry.visuals.deformation??null,
          memory:data.allocations.filter(x=>x.id.startsWith("plugin."))})
      }
      return rows
    })
    console.log(compact?"compact":"standard","Zero-plugin coverage",samples.map(s=>s.coverage))
    observations.push({compact,samples})
    for(const record of samples){
      assert.ok(record.phase)
      assert.deepEqual(record.passes,[])
      assert.deepEqual(record.bodies,[])
      assert.deepEqual(record.packages,[])
      assert.equal(record.stream,null)
      assert.deepEqual(record.memory,[])
    }
    for(const id of ["sail","mantle"]){
      const counts=samples.map(x=>x.coverage[id])
      assert.ok(Math.min(...counts)>500&&new Set(counts).size>=3)
    }
  },{root:app.dist,client,content:client,width:1120,height:700,compact})
}
await writeFile(path.join(dir,"zero-proof.json"),JSON.stringify({build:app.build,observations},null,2))
