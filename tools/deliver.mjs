// Replay a public, exported web build against native committed simulation hashes.
// Input is a route receipt produced by the author. Run through SDK tests/runtime/harness.mjs.
import assert from "node:assert/strict"
import {mkdir,readFile,writeFile} from "node:fs/promises"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
const sdk=process.env.ENGINE_HOME
if(!sdk)throw Error("Set ENGINE_HOME to the pinned public SDK folder.")
const {fixture}=await import(pathToFileURL(join(sdk,"tests/runtime/harness.mjs")))

export async function replay(folder,{
  compact=false,width=1152,height=648,stride=3,select=()=>true,
  samples=2,label=compact?"compact":"standard",readback,check
}={}){
  const root=resolve(folder)
  const out=join(root,label)
  const route=JSON.parse(await readFile(join(root,"route.json"),"utf8"))
  const client="app-"+route.build
  const rows=[]
  await mkdir(out,{recursive:true})
  await fixture(async page=>{
    await page.evaluate(async commands=>{
      await Promise.all(meta.pages.slice(1).map(chunk=>load(chunk.id)))
      for(const command of commands)g.command(JSON.stringify(command))
    },route.commands)
    for(const expected of route.checkpoints){
      const capture=select(expected)
      const observed=await page.evaluate(async({tick,stride,capture,samples})=>{
        let elapsed=0,draws=0
        const pose=()=>({...JSON.parse(g.hud()).play.camera,alpha:1,seconds:g.tick()/60})
        while(g.tick()<tick){
          const orig=g.tick(),step=Math.min(tick-orig,stride)
          g.advance(step)
          if(g.tick()!==orig+step)throw Error("Simulation stopped at "+g.tick())
          const at=performance.now()
          if(!r.draw(g,JSON.stringify(pose())))throw Error("Frame rejected")
          elapsed+=performance.now()-at
          draws++
        }
        const camera=pose()
        if(capture)await draw(camera,samples)
        const {extensions}=JSON.parse(r.report())
        const {state}=JSON.parse(g.ledger()).play
        return {tick:g.tick(),digest:g.digest(),camera,state,
          frame:r.frame_number(),gpuFrame:extensions?.frame,gpuTick:extensions?.tick,
          draws,drawSubmitMs:elapsed}
      },{tick:expected.tick,stride,capture,samples})
      assert.equal(observed.tick,expected.tick)
      assert.equal(observed.digest,expected.digest,"Native/standalone divergence at tick "+expected.tick)
      if(observed.gpuTick!==undefined&&observed.gpuTick!==0){
        assert.equal(observed.tick,observed.gpuTick)
        assert.equal(observed.frame,observed.gpuFrame)
      }
      if(readback)observed.resources=await page.evaluate(readback,route.options||{})
      if(check)await check(observed,expected,route.options||{})
      if(capture){
        observed.image="frame-"+observed.tick+".png"
        await page.screenshot({path:join(out,observed.image)})
      }
      rows.push(observed)
      const receipt={width,height,compact,build:route.build,revision:route.revision,
                     matched:rows.length,rows}
      await writeFile(join(out,"frames.json"),JSON.stringify(receipt,null,2)+"\n")
    }
  },{root:join(root,"web"),client,content:client,width,height,compact})
  return rows
}
