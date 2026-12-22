// Isolated real WebGPU loss test. Destroy the device allocated by the public
// player, wait for the browser's lost signal, then explicitly restart graphics
// from a simulation save. This does not assert unattended player recovery.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const {serve,openGPU,initFixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2]),record=JSON.parse(await readFile(resolve(folder,'author.json')))
const tick=Number(process.env.TICK||108),detailed=process.env.DETAIL==='1'
const server=await serve(record.export,{fixture:true}),browser=await openGPU()
try{
 const width=960,height=540,client='app-'+record.build
 const page=await browser.newPage({viewport:{width,height}})
 const errors=[]
 page.on('pageerror',error=>errors.push(error.message))
 // Retain only the standard WebGPU device handle for the loss injection.
 await page.addInitScript(()=>{
   const request=GPUAdapter.prototype.requestDevice
   GPUAdapter.prototype.requestDevice=async function(...args){
      const device=await request.apply(this,args)
      globalThis.testDevice=device
      return device
   }
 })
 const run=async snapshot=>{
   await page.goto(server.url)
   await initFixture(page,{compact:false,width,height,client,content:client})
   return page.evaluate(async({snapshot,tick,detailed})=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     if(snapshot)g.restore(snapshot)
     else {g.reset(world.game.seed,0);g.advance(tick)}
     const camera=JSON.parse(g.game_camera(1))
     await draw({...camera,alpha:1,seconds:g.tick()/60,cut:true,clearGi:true,jitter:false},5)
     const r0=JSON.parse(r.report())
     const data=async (id,len)=>Array.from(await r.extensionData('fluids',id,0,0,len,1))
     return {digest:g.digest(),tick:g.tick(),snapshot:g.save(),resets:r0.extensions.resets,
       package:r0.extensions.packages[0].digest,packet:await data('flow',256),
       probes:await data('diagnostics',512),layer:await data('lit',64),
       ...(detailed?{control:await data('ctl',3072),particles:await data('bodies',65536),gas:await data('sa',512)}:{})}
   },{snapshot,tick,detailed})
 }
 const first=await run(null)
 const loss=await page.evaluate(async()=>{
   const d=globalThis.testDevice
   const before=g.digest()
   await d.queue.onSubmittedWorkDone()
   d.destroy()
   const event=await d.lost
   return {reason:event.reason,message:event.message,digest:g.digest(),same:g.digest()===before}
 })
 assert.equal(loss.reason,'destroyed')
 assert(loss.same)
 const next=await run(first.snapshot)
 assert.deepEqual(next,first)
 assert.equal(first.digest,JSON.parse(await readFile(resolve(folder,'samples.json'))).find(x=>x.tick===tick).digest)
 assert.deepEqual(errors,[])
 const out={build:record.build,loss,tick:first.tick,resets:next.resets,package:first.package,
   matched:Object.keys(first),restart:'explicit renderer recreation from game save'}
 await writeFile(resolve(folder,'recovery.json'),JSON.stringify(out,null,2))
 console.log(out)
}finally{
 await browser.close()
 await server.close()
}
