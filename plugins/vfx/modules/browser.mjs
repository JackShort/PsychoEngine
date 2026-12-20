// Drive actual, sealed update stages through the supplied public SDK.
// Repeated views at a committed tick must not produce another update.
import {strict as assert} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const [sdk,folder]=process.argv.slice(2)
const {fixture}=await import(pathToFileURL(path.resolve(sdk,'tests/runtime/harness.mjs')))
const read=async name=>JSON.parse(await readFile(path.join(folder,name+'.json')))
const receipt=await read('author'), reference=await read('reference')
const root=receipt.export,client='app-'+receipt.build
const proof={...reference,profiles:{}}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const width=compact?480:640,height=compact?270:360
  await fixture(async page=>{
    const rows=await page.evaluate(async ticks=>{
      g.reset(41,0)
      for(const pg of meta.pages.slice(1))await load(pg.id)
      const result=[]
      const drawClock=async x=>draw({eye:[x,2,5],target:[0,.2,0],jitter:false,fov:47,seconds:g.tick()/60,effects:false})
      const read=async()=>{
        const bytes=await r.extensionData('resonance','state',0,0,32,1)
        const [heat,step,tick,frame,...tint]=new Float32Array(bytes.buffer,bytes.byteOffset,8)
        return {heat,step,tick,frame,tint}
      }
      await drawClock(0)
      for(const tick of ticks){
        while(g.tick()<tick){
          g.advance(Math.min(4,tick-g.tick()))
          await drawClock(0)
        }
        const current=await read()
        const frame=r.frame_number()
        const state=g.digest()
        await drawClock(1)
        const repeat=await read()
        result.push({current,repeat,frame,after:r.frame_number(),state,unchanged:g.digest()===state})
      }

      const info=await navigator.gpu.requestAdapter()
      return {result,adapter:{vendor:info?.info?.vendor,architecture:info?.info?.architecture},userAgent:navigator.userAgent}
    },reference.cpu.map(v=>v.tick))
    let maxError=0
    for(const [i,row] of rows.result.entries()){
      const cpu=reference.cpu[i]
      const gpu=row.current
      assert.equal(gpu.tick,cpu.tick)
      assert.equal(gpu.step,cpu.tick)
      assert.equal(gpu.frame,row.frame)
      assert.deepEqual(row.repeat,gpu)
      assert(row.unchanged&&row.after>row.frame)
      const delta=[Math.abs(gpu.heat-cpu.heat),...cpu.tint.map((v,j)=>Math.abs(v-gpu.tint[j]))]
      assert(delta.every(d=>d<=reference.absoluteTolerance),JSON.stringify({cpu,gpu,delta}))
      maxError=Math.max(maxError,...delta)
    }
    proof.profiles[profile]={width,height,maxError,...rows}
    console.log(profile,rows.result.length,'matched ticks, max Δ',maxError)
  },{root,client,content:client,width,height,compact})
}
await writeFile(path.join(folder,'cooling-proof.json'),JSON.stringify(proof,null,2)+'\n')
