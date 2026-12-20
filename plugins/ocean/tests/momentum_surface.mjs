// Compare the pressure component of a displayed frame to the matching
// authoritative query with and without its source. No rendering timings.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import os from 'node:os'
import {createHash} from 'node:crypto'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=resolve(process.argv[2]),advance=Number(process.argv[3]||3)
const target=resolve(root,'gpu-'+advance+'.json')
const src=JSON.parse(await readFile(resolve(root,'native.json')))
assert.ok([1,2,3,6].includes(advance),'Use a positive divisor of the query interval')
const sdk=await readFile(resolve(process.env.ENGINE_HOME,'sdk.json'))
assert.equal(createHash('sha256').update(sdk).digest('hex'),src.sdk)
const runs=[];const metadata={cpuModel:os.cpus()[0].model,logical:os.cpus().length,load:[os.loadavg()]}
async function observe({wanted,advance}){
  let camera
  while(g.tick()<wanted.tick){
    g.advance(advance)
    camera={...JSON.parse(g.hud()).play.camera,alpha:1,seconds:g.tick()/60}
    if(!r.draw(g,JSON.stringify(camera)))throw Error('Dropped presentation')
  }
  await draw(camera,1)
  const report=JSON.parse(r.report()).extensions
  const frame=r.frame_number(),tick=g.tick(),digest=g.digest()
  if(report.frame!==frame||report.tick!==tick||digest!==wanted.digest)throw Error('Unaligned state '+tick)
  const read=(name,x,y,w,h)=>r.extensionData('ocean',name,x,y,w,h)
  const sea=new Float32Array((await read('sea',0,0,160,1)).buffer)
  if(sea[20]!==1||sea[17]!==511||Math.abs(sea[1]-tick/60)>.0001)throw Error('No coupled hull')
  const start=x=>Math.max(0,Math.min(128,Math.round(x*2)+64))
  const ox=start(sea[24]),oz=start(sea[26])
  async function tex(id){
    const map=new Float32Array(128*128*4)
    for(let j=0;j<128;j+=16){
      const b=await read(id,ox,oz+j,128,16)
      map.set(new Float16Array(b.buffer,b.byteOffset,b.byteLength/2),128*4*j)
    }
    return (x,z,k=0)=>{
      x-=ox;z-=oz
      const i=Math.floor(x),j=Math.floor(z),u=x-i,v=z-j
      if(i<0||i>126||j<0||j>126)throw Error('Outside local window '+[id,i,j])
      const f=(s,t)=>map[k+4*(i+s+128*(j+t))]
      return (1-v)*((1-u)*f(0,0)+u*f(1,0))+v*((1-u)*f(0,1)+u*f(1,1))
    }
  }
  const [wake,surf,layer,depth,coat]=await Promise.all([
    tex('wake'),tex('coastSurfA'),tex('coastWaveA'),tex('coastDrive'),tex('coast')])
  const field=wanted.points.map(([x,_,z])=>{
    const u=128+2*x,v=128+2*z
    if(Math.max(Math.abs(x+.25),Math.abs(z+.25))>57||depth(u,v,2)<5||surf(u,v,3)>-.999)
      throw Error('Not in open water '+[tick,x,z,depth(u,v,2),surf(u,v,3)])
    const xSlope=(wake(u+.56,v)-wake(u-.56,v))/.56
    const zSlope=(wake(u,v+.56)-wake(u,v-.56))/.56
    const f=Math.max(0,Math.min(1,layer(u,v,2)))
    // The solver stores signed clearance. Apply the same smoothstep
    // as surfaceDraw after sampling, exactly once at each station.
    const exposed=f*f*(3-2*f)
    const rawU=surf(u,v,1),rawV=surf(u,v,2)
    const current=[wake(u,v),exposed*rawU,wake(u,v,1),exposed*rawV,xSlope,zSlope,rawU,rawV,exposed,coat(u,v,2),wake(u,v,2)]
    if (!current.every(Number.isFinite)||Math.hypot(rawU,rawV)>2.663) throw Error('Invalid current')
    return current
  })
  if(g.tick()!==tick||g.digest()!==digest||r.frame_number()!==frame)throw Error('Readback crossed a frame')
  return {tick,frame,digest,packet:[...sea.slice(24,40)],seed:sea[16],field}
}
for(const trial of src.runs){
 const frames=[],seed=trial.weather.seed
 await fixture(async page=>{
   metadata.adapter=await page.evaluate(async cmds=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     for(const c of cmds)g.command(JSON.stringify(c))
     return JSON.parse(r.report()).device
   },trial.commands)
   for(const wanted of trial.frames){
     const row=await page.evaluate(observe,{wanted,advance})
     assert.equal(row.seed,seed)
     assert.equal(row.digest,wanted.digest)
     for(let i=0;i<3;i++)assert(Math.abs(row.packet[i]-wanted.translation[i])<.0001)
     if(advance===3 && [108,186,276].includes(wanted.tick)){
        row.capture='current-'+seed+'-'+wanted.tick+'.png'
        await page.screenshot({path:resolve(root,row.capture)})
     }
     frames.push(row)
     if(advance===1)await new Promise(r=>setTimeout(r,45))
   }
 },{root:resolve(root,'web'),client:'app-'+src.build,content:'app-'+src.build,width:896,height:504,compact:true})
 metadata.load.push(os.loadavg())
 runs.push({seed,frames})
 console.log('poll',advance,'seed',seed,frames.length,'matched frames')
 await writeFile(target,JSON.stringify({build:src.build,release:src.release,sdk:src.sdk,metadata,advance,runs})+'\n')
}
