// Read the same committed CPU and GPU state from the SDK's public browser fixture.
import fs from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const [sdk,folder]=process.argv.slice(2)
const {fixture}=await import(pathToFileURL(path.join(sdk,'tests/runtime/harness.mjs')))
const receipt=JSON.parse(await fs.readFile(path.join(folder,'author.json')))
const client='app-'+receipt.build
await fixture(async page=>{
  const samples=await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(32,0)
    const read=(resource,x,width,y=0,height=1)=>r.extensionData('spectrum',resource,x,y,width,height)
    const bytes=async (resource,count)=>{
      const chunks=[]
      for(let x=0;x<count;x+=8192) {
        const block=await read(resource,x,Math.min(8192,count-x))
        chunks.push(btoa(String.fromCharCode(...block)))
      }
      return chunks
    }
    const tile=async resource=>{
      const chunks=[]
      for(let z=0;z<128;z+=16){
        const block=await read(resource,0,128,z,16)
        chunks.push(btoa(String.fromCharCode(...block)))
      }
      return chunks
    }
    const records=[]
    const timings=[]
    const camera={eye:[0,2.7,5],target:[0,.25,0],fov:47,jitter:false,alpha:1,effects:false}
    for(let step=1;step<=65;step++) {
      g.advance(1)
      await draw({...camera,seconds:g.tick()/60})
      const report=JSON.parse(r.report())
      const ext=report.extensions
      if (g.tick()!==step || ext.tick!==step) throw Error('Tick mismatch')
      if (step<=14) {
        const result={tick:g.tick(),frame:r.frame_number(),
          cpu:[...new Float32Array((await read('probe',0,480)).buffer)],
          gpu:[...new Float32Array((await read('atPoints',0,192)).buffer)],
          channel:ext.packages[0].channels}
        if (step===1 || step===7 || step===8) {
          result.spectrum=await bytes('coefficients',3*128*128*16)
          result.tiles=await Promise.all(['fftLong','fftMid','fftShort'].map(tile))
        }
        records.push(result)
      }
      for(const pass of ext.packages[0].passes.slice(0,2)){
        if(pass.timing) timings.push({name:pass.name,...pass.timing})
      }
    }
    return {device:JSON.parse(r.report()).device,records,timings}
  })
  await fs.writeFile(path.join(folder,'samples.json'),JSON.stringify(samples))
},{root:receipt.export,client,content:client,width:640,height:360})
