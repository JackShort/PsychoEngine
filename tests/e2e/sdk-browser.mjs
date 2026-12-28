// Run the same inputs through the shipping Wasm module inside Chromium.
// Compare native and browser event detail too, including targeted delivery.
import {serve,openGPU,observe} from '../runtime/harness.mjs'
import fs from 'node:fs/promises'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
const folder=process.env.REPORT
const project=JSON.parse(await fs.readFile(path.join(folder,'author.json')))
const ref=JSON.parse(await fs.readFile(path.join(folder,'evidence.json')))
const server=await serve(path.join(project.export,'app-'+project.build),{fixture:true}),browser=await openGPU()
try{
  const page=await browser.newPage()
  const errors=observe(page)
  await page.goto(server.url)
  const result=await page.evaluate(async({recording,moving})=>{
    const {Game,default:initialize}=await import('./player.js')
    const [module,world,code]=await Promise.all([
       WebAssembly.compileStreaming(fetch('./player_bg.wasm')),fetch('./world.json').then(r=>r.text()),
       fetch('./orders.venom').then(r=>{if(!r.ok)throw Error('Missing orders.venom');return r.arrayBuffer()})])
    await initialize({module_or_path:module})
    const make=()=>new Game(world,new Uint8Array(code))
    const primary=make()
    primary.reset(recording.seed,recording.seat)
    for(const action of recording.inputs)primary.command(JSON.stringify(action))
    primary.advance(moving.ticks)
    const checkpoint=JSON.parse(primary.save())
    primary.advance(recording.ticks-moving.ticks)
    const final=JSON.parse(primary.save())
    const events=JSON.parse(primary.events(0))
    primary.seek(moving.ticks)
    const seek=primary.digest()
    const resumed=make()
    resumed.restore(JSON.stringify(moving))
    resumed.advance(recording.ticks-moving.ticks)
    const replayed=JSON.parse(resumed.save())
    const log=JSON.parse(resumed.events(0))
    primary.free()
    resumed.free()
    return {checkpoint,final,events,seek,replayed,log}
  },{recording:ref.recording,moving:ref.moving})
  assert.deepEqual(result.checkpoint,ref.moving)
  assert.deepEqual(result.final,ref.recording)
  assert.deepEqual(result.replayed,ref.recording)
  assert.equal(result.seek,ref.moving.digest)
  assert.deepEqual(result.events,ref.events)
  assert.deepEqual(result.log,ref.events)
  assert.deepEqual(errors,[])
  const eventDigest=createHash('sha256').update(JSON.stringify(result.events)).digest('hex')
  await fs.writeFile(path.join(folder,'wasm.json'),JSON.stringify({build:project.build,player:browser.version(),
    moving:result.seek,final:result.final.digest,events:result.events.length,eventDigest},null,2))
  console.log('Matched native and browser state, save, seek and event log',eventDigest)
}finally{
  await browser.close()
  await server.close()
}
