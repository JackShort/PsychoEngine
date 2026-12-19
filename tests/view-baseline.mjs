// Single-view image and cost baseline for renderer changes.
//
//   node tests/view-baseline.mjs --clients=client-baseline --save=target/view-baseline/base
//   node tests/view-baseline.mjs --clients=client-baseline,client --against=target/view-baseline/base
//
// Every client folder under --root (default target) holds player.js and
// player_bg.wasm. Scenes are staged content folders under the same root.
// Each shot replays one fixed sequence of ticks, clocks and cameras, then
// hashes the final canvas, the resolved HDR image and the opaque HDR image.
// Timing rounds interleave the clients A B B A so load from other work on the
// machine falls on both alike.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {serve,openGPU,observe,initFixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target')
const clients=(opts.clients??'client').split(',')
const scenes=(opts.scenes??'demo,bench-courtyard,bench-canopy').split(',')
const width=+(opts.width??1280),height=+(opts.height??720)
const rounds=+(opts.rounds??2),frames=+(opts.frames??96)
const save=opts.save&&path.resolve(opts.save),against=opts.against&&path.resolve(opts.against)
const sha=data=>createHash('sha256').update(data).digest('hex')

const post={grade:{bloom:.32,bloomThreshold:.7,autoExposure:{},motionBlur:{}},optics:{focusMeters:7,aperture:2.8}}
function shots(world){
  const cameras=world.scene.entities.filter(e=>e.components.Camera).slice(0,3).map(e=>({id:e.id,
    eye:e.components.Transform.translation,target:e.components.Camera.target,fov:e.components.Camera.fov??48}))
  if(!world.game.rules||world.game.armies?.length)cameras.push({id:'field',eye:[14,9,26],target:[0,1.5,0],fov:49})
  const list=[]
  for(const c of cameras){
    list.push({name:c.id+'-plain',camera:c,options:{}})
    list.push({name:c.id+'-post',camera:c,options:post})
  }
  list.push({name:cameras[0].id+'-scaled',camera:cameras[0],options:{scale:.75}})
  return list
}

async function run(browser,server,client,scene,measure){
  const page=await browser.newPage({viewport:{width,height},deviceScaleFactor:1})
  const errors=observe(page)
  try{
    await page.goto(server.url)
    const info=await initFixture(page,{compact:false,width,height,scale:1,client,content:scene})
    const world=await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      r.instrument?.(false)
      return world
    })
    const result={adapter:info.adapter,timestamps:info.info.timestampsAvailable,shots:{}}
    for(const shot of shots(world)){
      // A slow orbit and a running clock exercise reprojection, motion
      // vectors, eye adaptation and the particle and probe schedules.
      const data=await page.evaluate(async({shot})=>{
        const base={scale:1,jitter:true,alpha:1,debug:0,...shot.options,fov:shot.camera.fov}
        const [ex,ey,ez]=shot.camera.eye,[tx,ty,tz]=shot.camera.target
        g.reset(41,0)
        const camera=k=>{
          const a=k*.004,x=ex-tx,z=ez-tz
          return {...base,eye:[tx+Math.cos(a)*x-Math.sin(a)*z,ey,tz+Math.sin(a)*x+Math.cos(a)*z],target:[tx,ty,tz],seconds:g.tick()/60}
        }
        globalThis.submit=options=>{if(!r.draw(g,JSON.stringify(options)))throw Error('frame not presented')}
        await new Promise(requestAnimationFrame)
        submit({...camera(0),cut:true,clearGi:true})
        for(let k=1;k<=40;k++){
          await new Promise(requestAnimationFrame)
          if(k<=24)g.advance(1)
          submit(camera(Math.min(k,24)))
        }
        // Hold the last camera and clock so every measured frame does the same work.
        globalThis.still=camera(24)
        const dim=JSON.parse(r.report()).internal
        const hash=async data=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',data.buffer)),b=>b.toString(16).padStart(2,'0')).join('')
        const resolved=await r.resolvedPixels(0,0,dim[0],dim[1])
        const linear=await r.linearPixels(0,0,dim[0],dim[1])
        return {internal:dim,tick:g.tick(),digest:g.digest(),resolved:await hash(resolved),linear:await hash(linear),
          mean:resolved.reduce((a,b)=>a+b,0)/resolved.length,exposure:JSON.parse(r.report()).exposureMultiplier}
      },{shot})
      const png=await page.screenshot({timeout:20000})
      if(measure)Object.assign(data,await page.evaluate(async({frames})=>{
        r.timings()
        const rows=[],cpu=[],wall=[]
        let last=performance.now()
        for(let k=0;k<frames+40&&rows.length<frames;k++){
          await new Promise(requestAnimationFrame)
          submit(still)
          const now=performance.now();wall.push(now-last);last=now
          cpu.push(Array.from(r.cpu()))
          const t=r.timings()
          for(let j=0;j<t.length;j+=12)rows.push(Array.from(t.subarray(j,j+12)))
        }
        return {rows,cpu,wall}
      },{frames}))
      result.shots[shot.name]={...data,png}
    }
    assert.deepEqual(errors,[])
    return result
  }finally{await page.close()}
}
const quantile=(values,q)=>{
  const s=values.filter(Number.isFinite).sort((a,b)=>a-b)
  return s.length?s[Math.min(s.length-1,Math.floor(s.length*q))]:null
}
const server=await serve(root,{fixture:true})
const browser=await openGPU()
const report={width,height,clients:Object.fromEntries(clients.map(c=>[c,{wasm:sha(fs.readFileSync(path.join(root,c,'player_bg.wasm'))),scenes:{}}]))}
let failed=false
try{
  for(const scene of scenes){
    const samples=Object.fromEntries(clients.map(c=>[c,[]]))
    const order=[]
    for(let k=0;k<rounds;k++)order.push(...(k%2?[...clients].reverse():clients))
    for(const client of order){
      const result=await run(browser,server,client,scene,true)
      samples[client].push(result)
      console.log(scene,client,'round',samples[client].length)
    }
    for(const client of clients){
      const runs=samples[client],entry={adapter:runs[0].adapter,timestamps:runs[0].timestamps,shots:{}}
      for(const [name,first] of Object.entries(runs[0].shots)){
        const images=runs.map(r=>{const s=r.shots[name];return {png:sha(s.png),resolved:s.resolved,linear:s.linear}})
        const gpu=runs.flatMap(r=>r.shots[name].rows.map(row=>row[1]))
        const cpu=runs.flatMap(r=>r.shots[name].cpu.map(v=>v[0]+v[1]+v[2]))
        const wall=runs.flatMap(r=>r.shots[name].wall)
        const passes=Array.from({length:10},(_,i)=>quantile(runs.flatMap(r=>r.shots[name].rows.map(row=>row[2+i])),.5))
        entry.shots[name]={internal:first.internal,tick:first.tick,digest:first.digest,mean:first.mean,exposure:first.exposure,
          images:images[0],repeatable:images.every(v=>JSON.stringify(v)===JSON.stringify(images[0])),
          gpuMs:{n:gpu.length,p50:quantile(gpu,.5),p90:quantile(gpu,.9)},passesP50:passes,
          cpuMs:{p50:quantile(cpu,.5),p90:quantile(cpu,.9)},wallMs:{p50:quantile(wall,.5)}}
        if(save&&client===clients[0]){
          fs.mkdirSync(save,{recursive:true})
          fs.writeFileSync(path.join(save,scene+'-'+name+'.png'),first.png)
        }
        if(opts.frames_out){
          fs.mkdirSync(path.resolve(opts.frames_out,client),{recursive:true})
          fs.writeFileSync(path.resolve(opts.frames_out,client,scene+'-'+name+'.png'),first.png)
        }
      }
      report.clients[client].scenes[scene]=entry
    }
  }
}finally{
  await browser.close()
  await server.close()
}
if(save)fs.writeFileSync(path.join(save,'baseline.json'),JSON.stringify(report.clients[clients[0]],null,2)+'\n')
const base=against?JSON.parse(fs.readFileSync(path.join(against,'baseline.json'))):null
for(const [client,data] of Object.entries(report.clients)){
  for(const [scene,entry] of Object.entries(data.scenes)){
    for(const [name,shot] of Object.entries(entry.shots)){
      const reference=base?.scenes[scene]?.shots[name]
      const same=reference?['png','resolved','linear'].filter(k=>reference.images[k]!==shot.images[k]):null
      if(same?.length||!shot.repeatable)failed=true
      console.log([scene,name,client].join(' ').padEnd(52),
        'gpu p50',shot.gpuMs.p50?.toFixed(3)??'n/a','p90',shot.gpuMs.p90?.toFixed(3)??'n/a',
        'cpu p50',shot.cpuMs.p50.toFixed(3),'wall',shot.wallMs.p50.toFixed(2),
        shot.repeatable?'repeatable':'NOT REPEATABLE',
        reference?(same.length?'DIFFERS FROM BASELINE in '+same.join(','):'matches baseline'):'')
    }
  }
}
if(opts.report)fs.writeFileSync(path.resolve(opts.report),JSON.stringify(report,null,2)+'\n')
if(failed){console.error('Image mismatch');process.exit(1)}
console.log('Images',against?'match the saved baseline':'are repeatable','across',rounds,'rounds')
