// Restore a recorded route or sample an exported spatial player. Read the
// same foundation and simulation, then inspect real object IDs on each arm.
// Run with node tests/camera_collision.mjs GAME_ROOT PLAN OUTPUT [standard|compact]
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'

const [site,planFile,out,profile='standard']=process.argv.slice(2)
const read=file=>JSON.parse(fs.readFileSync(file))
const hash=file=>createHash('sha256').update(fs.readFileSync(file)).digest('hex')
const manifest=read(path.join(site,'manifest.json')),plan=read(planFile)
assert.equal(manifest.build,plan.build,'Route belongs to a different build')
assert.ok(['compact','standard'].includes(profile))
const root=path.resolve(site,'app-'+manifest.build)
for(const name of ['player.js','player_bg.wasm','world.json','orders.psbc','scenery.json','scenery/foundation.mesh']){
  assert.equal(hash(path.join(root,name)),manifest.files[name].sha256,name)
}
const {width=768,height=450,samples,shots=[]}=plan
assert.ok(samples?.length>0&&samples.length<=512)
fs.mkdirSync(out)
const rows=[]
await fixture(async(page,errors)=>{
  const startup=await page.evaluate(async({record,blockers=[],subjects=[]})=>{
    const {CameraController}=await import('./player.js')
    if(!CameraController)throw Error('Player has no spatial camera arm')
    const bytes=new Uint8Array(await (await fetch('./scenery/foundation.mesh')).arrayBuffer())
    if(record)g.restore(record)
    const memory=wasm.memory.buffer.byteLength,begin=performance.now()
    const controller=new CameraController(g,r,bytes)
    const startup={millis:performance.now()-begin,heapGrowth:wasm.memory.buffer.byteLength-memory}
    const [width,height]=JSON.parse(r.report()).internal
    function coverage(ids,selected,margin){
      const count=()=>({pixels:0,center:0,edge:0,outer:0})
      const tags=new Map(selected.map(tag=>[tag,count()]))
      const item={...count(),tags:Object.fromEntries(tags)}
      if(!tags.size)return item
      for(let i=0;i<ids.length;i++){
        const tag=tags.get(ids[i])
        if(!tag)continue
        item.pixels++
        tag.pixels++
        const x=i%width,y=Math.floor(i/width)
        if(x>=width/4&&x<width*.75&&y>=Math.floor(height/4)&&y<Math.floor(height*.75)){item.center++;tag.center++}
        if(x===0||y===0||x===width-1||y===height-1){item.edge++;tag.edge++}
        if(Math.min((x+.5)/width,(y+.5)/height,1-(x+.5)/width,1-(y+.5)/height)<margin){item.outer++;tag.outer++}
      }
      return item
    }
    window.runSample=async({tick=0,seconds=tick/60,camera,cut=false})=>{
      if(g.tick()>tick)g.seek(tick)
      else if(g.tick()<tick)g.advance(tick-g.tick())
      if(g.tick()!==tick)throw Error('Tick mismatch')
      const digest=g.digest(),save=g.save(),gameLens=g.game_camera(1)
      const request=JSON.stringify(camera)
      const start=performance.now()
      const report=JSON.parse(controller.solve(g,r,request,seconds,cut))
      const cpuMs=performance.now()-start
      if(report.geometryError||report.geometry?.boundsFallback)throw Error(JSON.stringify(report))
      const {arm,...raw}=camera
      const solved={...raw,eye:report.resolved.eye,fov:report.resolved.fov}
      const lenses={before:raw,fixed:{...raw,eye:solved.eye},after:solved}
      const masks={}
      for(const [side,lens] of Object.entries(lenses)){
        await draw({...lens,seconds,jitter:false,cut:true,alpha:1,debug:4})
        const ids=await r.objectIds()
        if(ids.length!==width*height)throw Error('Mask size mismatch')
        masks[side]={blocker:coverage(ids,blockers,report.framing.margin),subject:coverage(ids,subjects,report.framing.margin)}
      }
      if(digest!==g.digest()||save!==g.save()||gameLens!==g.game_camera(1)||g.tick()!==tick)throw Error('Simulation changed')
      return {tick,seconds,digest,cpuMs,report,lenses,...masks}
    }
    window.dropController=()=>controller.free()
    for(const p of meta.pages)if(p.id!==0)await load(p.id)
    return {...startup,width,height}
  },{record:plan.record,blockers:plan.blockers,subjects:plan.subjects})
  for(const [index,sample] of samples.entries()){
    const row=await page.evaluate(input=>runSample(input),sample)
    const {report}=row
    assert.ok(report.length<=report.requestedLength)
    assert.ok(report.resolved.fov>=sample.camera.fov-0.0001)
    assert.ok(report.resolved.fov<=Math.max(sample.camera.fov,sample.camera.arm.maxFov||0)+0.0001)
    if(index===0||sample.cut)assert.equal(report.reset,true)
    if(report.status!=='blockedOrigin'&&report.hit)assert.ok(report.length<=report.hit.distance+0.0001)
    if(sample.digest)assert.equal(row.digest,sample.digest)
    if(sample.status)assert.equal(report.status,sample.status)
    if(sample.hit)assert.equal(report.hit?.entity,sample.hit)
    if(sample.fit!==undefined)assert.equal(report.framing.fit,sample.fit)
    rows.push(row)
    if(shots.includes(index)){
      for(const [side,lens] of Object.entries(row.lenses)){
        await page.evaluate(async camera=>{
          await draw({...camera,cut:true,alpha:1,jitter:true},5)
          await new Promise(requestAnimationFrame)
        },{...lens,seconds:row.seconds})
        await page.screenshot({path:path.join(out,index+'-'+side+'.png')})
      }
    }
  }
  await page.evaluate(()=>dropController())
  assert.deepEqual(errors,[])
  const report={build:manifest.build,profile,width,height,planSha256:hash(planFile),startup,rows}
  fs.writeFileSync(path.join(out,'observations.json'),JSON.stringify(report,null,2))
  console.log({build:manifest.build,profile,startup,samples:rows.length,hits:rows.filter(r=>r.report.hit).length,
    cropped:rows.filter(r=>!r.report.framing.fit).length,counts:Object.fromEntries(['before','fixed','after'].map(side=>[side,{
      blocker:rows.reduce((n,r)=>n+r[side].blocker.pixels,0),visible:rows.filter(r=>r[side].subject.pixels>0).length,
      edge:rows.filter(r=>r[side].subject.edge>0).length}]))})
},{root,width,height,compact:profile==='compact',content:'.',client:'.'})
