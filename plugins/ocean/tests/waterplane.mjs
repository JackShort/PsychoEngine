// Native water.query and projected hull stations at the same committed tick
// as the real packaged WebGPU simulation and its persistent near-field history.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=resolve(process.argv[2])
const src=JSON.parse(await readFile(resolve(root,'native.json')))
const runs=[]
async function observe(wanted){
  let camera
  while(g.tick()<wanted.tick){
    g.advance(3)
    camera={...JSON.parse(g.hud()).play.camera,alpha:1,seconds:g.tick()/60}
    if(!r.draw(g,JSON.stringify(camera)))throw Error('Dropped a presentation step')
  }
  await draw(camera,1)
  const report=JSON.parse(r.report()).extensions
  const frame=r.frame_number(),tick=g.tick(),digest=g.digest()
  if(report.frame!==frame||report.tick!==tick||digest!==wanted.digest)throw Error('Tick or state mismatch at '+tick)
  const read=(name,x,y,w,h)=>r.extensionData('ocean',name,x,y,w,h)
  const sea=new Float32Array((await read('sea',0,0,160,1)).buffer)
  if(sea[20]!==1||sea[17]!==511||Math.abs(sea[1]-tick/60)>.0001)throw Error('No coupled hull')
  const stats=new Uint32Array((await read('sprayStats',0,0,256,1)).buffer)
  const sources=[0,1,2,3].map(i=>({born:stats[16*i+13],living:stats[16*i+1],returned:stats[16*i+15]}))
  async function texture(id,x0=0,z0=0,periodic=false){
    const map=new Float32Array(128*128*4)
    // Use the same bilinear kernel as the GPU and preserve all four lanes.
    for(let j=0;j<128;j+=16){
      const bytes=await read(id,x0,z0+j,128,16)
      map.set(new Float16Array(bytes.buffer),128*4*j)
    }
    return (x,z,k=0)=>{
      x-=x0;z-=z0
      const i=Math.floor(x),j=Math.floor(z),u=x-i,v=z-j
      if(!periodic&&(i<0||i>126||j<0||j>126))throw Error('Outside local window '+[id,i,j])
      const f=(s,t)=>map[k+4*(((i+s)&127)+128*((j+t)&127))]
      return (1-v)*((1-u)*f(0,0)+u*f(1,0))+v*((1-u)*f(0,1)+u*f(1,1))
    }
  }
  const start=x=>Math.max(0,Math.min(128,Math.round(x*2)+64))
  const ox=start(sea[24]),oz=start(sea[26])
  const [long,mid,short,coast,wake]=await Promise.all([
    texture('fftLong',0,0,true),texture('fftMid',0,0,true),texture('fftShort',0,0,true),
    texture('coast',ox,oz),texture('wake',ox,oz)])
  // Match the unfiltered physical field from the production vertex, particle
  // and surface passes before view-dependent specular filtering.
  const field=wanted.points.map(([x,_,z])=>{
    const u=128+2*x,v=128+2*z
    if(Math.max(Math.abs(x+.25),Math.abs(z+.25))>57||wake(u,v,3)<.34)
      throw Error('Fixture left open-water band at '+[tick,x,z])
    const value=c=>long(x*128/192,z*128/192,c)+mid(x*128/48,z*128/48,c)+short(x*16,z*16,c)
    const slopeX=(coast(u+.56,v)-coast(u-.56,v))/.56
    const slopeZ=(coast(u,v+.56)-coast(u,v-.56))/.56
    const correction=coast(u,v)
    const dhdt=wake(u,v,1)
    return [sea[0]+value(0),value(1),value(2),value(3),correction,dhdt,slopeX,slopeZ,coast(u,v,2),wake(u,v,2)]
  })
  if(g.tick()!==tick||g.digest()!==digest||r.frame_number()!==frame)throw Error('Readback crossed a frame')
  return {tick,frame,digest,camera,packet:[...sea.slice(24,40)],seed:sea[16],sources,field}
}
for(const trial of src.runs){
 const frames=[],seed=trial.weather.seed
 await fixture(async page=>{
   await page.evaluate(async cmds=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     for(const c of cmds)g.command(JSON.stringify(c))
   },trial.commands)
   for(const wanted of trial.frames){
     const sample=await page.evaluate(observe,wanted)
     assert.equal(sample.seed,seed)
     assert.equal(sample.tick,wanted.tick)
     sample.packet.slice(0,3).forEach((x,i)=>assert(Math.abs(x-wanted.translation[i])<1e-4))
     if([36,96,186,270].includes(sample.tick)){
       sample.image='wave-'+seed+'-'+sample.tick+'.png'
       await page.screenshot({path:resolve(root,sample.image)})
     }
     frames.push(sample)
   }
 },{root:resolve(root,'web'),client:'app-'+src.build,content:'app-'+src.build,
    width:1152,height:648,compact:false})
 console.log('seed',seed,frames.length,'matched frames, final source births',frames.at(-1).sources.map(s=>s.born))
 runs.push({seed,frames})
 await writeFile(resolve(root,'gpu.json'),JSON.stringify({build:src.build,release:src.release,runs})+'\n')
}
