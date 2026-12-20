import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2]),record=JSON.parse(await readFile(resolve(folder,'author.json')))
const client='app-'+record.build
await fixture(async page=>{
 const result=await page.evaluate(async()=>{
   g.reset(world.game.seed,0)
   await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
   g.advance(162)
   const camera=JSON.parse(g.game_camera(1))
   await draw({...camera,alpha:1,seconds:162/60,cut:true,jitter:false},20)
   const report=JSON.parse(r.report()),graph=JSON.parse(r.frame_graph())
   const matched=Object.keys(graph).filter(k=>JSON.stringify(graph[k]).includes('fluids'))
   return {digest:g.digest(),frame:report.frame,plugins:report.extensions??null,
      fx:report.effects?.simulation,water:JSON.parse(g.ledger()).play.state.water,
      weather:report.weather,matched}
 })
 assert.deepEqual(result.matched,[])
 assert.equal(result.digest,record.digest)
 assert.equal(result.plugins,null)
 assert.equal(result.fx.capacity,256)
 assert.equal(result.fx.modeled.submitted,256)
 assert(result.water.height>-.05)
 await page.screenshot({path:resolve(folder,'after.png')})
 await writeFile(resolve(folder,'after.json'),JSON.stringify(result,null,2))
 console.log('PASS no Fluid resources, baseline emitters',result.fx.capacity,result.water.height)
},{root:record.export,content:client,client,compact:false,width:1152,height:648})
