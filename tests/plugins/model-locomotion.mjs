// Fixed-tick choreography through the sealed player. The render loop samples
// one pose per tick so advancing/rewinding without rendering can be compared.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'

const out=path.resolve(process.argv[2])
const setup=JSON.parse(fs.readFileSync(path.join(out,'setup.json')))
const app='app-'+setup.build
const root=path.join(out,'project','.engine','builds',setup.build)
const width=672,height=432
await fixture(async page=>{
  await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
  })
  const data=[]
  let start=0
  for(const end of [18,65,105,123,166,204]){
    const rows=await page.evaluate(async({start,end,motion})=>{
      const rows=[]
      for(let tick=start+1;tick<=end;tick++){
        if(g.advance(1)!==tick)throw Error('unexpected tick '+g.tick())
        const z=-3.1+(Math.max(0,Math.min(tick,92)-24)+Math.max(0,Math.min(tick,181)-143))*motion.walkSpeed/60
                  +Math.max(0,Math.min(tick,143)-92)*motion.runSpeed/60
        const a=tick*.003,c=Math.cos(a),d=Math.sin(a)
        const x=tick*.008+z*d,y=1.15+.16/Math.cos(.1)-z*Math.tan(.1)
        const camera={eye:[x+2.1*c+2.9*d,y+1.26,z*c+2.9*c-2.1*d],target:[x,y+.979,z*c],fov:36,
          sun:[.7,.95,.45],strength:4.1,exposure:1.15,fog:.004,jitter:false,alpha:1,audit:true}
        let midpoint
        if(tick%4===0){
          const digest=g.digest()
          await draw({...camera,alpha:.5})
          midpoint=JSON.parse(r.report()).geometry.visuals.audit.find(v=>v.id==='runner')?.locomotion?.contacts
          if(!midpoint||digest!==g.digest())throw Error('midpoint altered the game at '+tick)
        }
        await draw(camera)
        const visuals=JSON.parse(r.report()).geometry.visuals
        const subject=visuals.audit.find(v=>v.id==='runner')
        if(!subject?.locomotion||subject.status!=='submitted'||visuals.missingClips||visuals.unresolvedTargets)
          throw Error('unresolved character '+JSON.stringify({subject,missing:visuals.missingClips,unresolved:visuals.unresolvedTargets}))
        if(!subject.clips.length)throw Error('no active selection')
        const xyz=subject.world.slice(12,15)
        const delta=Math.hypot(xyz[0]-x,xyz[1]-y,xyz[2]-z*c)
        rows.push({...subject.locomotion,decisionTick:subject.locomotion.tick,tick,digest:g.digest(),clip:subject.clips[0].name,
          xyz,displacementError:delta,drawn:subject.drawn,plants:visuals.footPlants,midpoint})
      }
      return rows
    },{start,end,motion:setup.motion})
    data.push(...rows)
    await page.screenshot({path:path.join(out,'tick-'+end+'.png')})
    start=end
  }
  const replay=await page.evaluate(()=>{
    const before=g.digest(),record=g.save()
    g.seek(107)
    const checkpoint=g.digest()
    g.advance(97)
    const after=g.digest()
    g.restore(record)
    return {before,checkpoint,after,restored:g.digest(),identical:record===g.save()}
  })
  fs.writeFileSync(path.join(out,'frames.json'),JSON.stringify(data))
  const dist=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))
  const intervals=new Map()
  const anchors=new Map(),support={samples:0,releasing:0,maxDrift:0,maxReleaseDrift:0,maxSlopeError:0}
  const inDeck=(p,t)=>{
    const x=p[0]-t*.008,y=p[1]-1.15,z=p[2],a=t*.003,c=Math.cos(a),s=Math.sin(a)
    const back=x*s+z*c
    return [x*c-z*s,y*Math.cos(.1)+back*Math.sin(.1),back*Math.cos(.1)-y*Math.sin(.1)]
  }
  let plants=0,full=0,raw=0,corrected=0,moving=0,maxError=0,maxAngle=0,steps=0
  const interpolated={samples:0,maxError:0,maxLocalDrift:0}
  const forefeet={samples:0,maxRawAngle:0,maxAngle:0}
  for(const [index,row]of data.entries()){
    assert.equal(row.tick,index+1)
    assert(row.decisionTick<=row.tick)
    assert.equal(row.clip,row.decision.clip)
    for(const p of row.contacts){
      const id=p.node+'/'+p.since
      const local=inDeck(p.anchor,row.tick)
      if(!anchors.has(id))anchors.set(id,local)
      const drift=dist(local,anchors.get(id)),a=row.tick*.003
      const normal=[Math.sin(a)*Math.sin(.1),Math.cos(.1),Math.cos(a)*Math.sin(.1)]
      support.samples++
      support.maxDrift=Math.max(support.maxDrift,drift)
      support.maxSlopeError=Math.max(support.maxSlopeError,dist(normal,p.normal))
      if(!p.contact){
        support.releasing++
        support.maxReleaseDrift=Math.max(support.maxReleaseDrift,drift)
      }
      if(!p.contact)continue
      plants++
      assert.equal(p.support,'deck')
      assert(p.solved&&p.normal[1]>.94&&p.normal[1]<.9999)
      const prev=intervals.get(id)
      if(p.weight>=.999){
        full++
        if(p.toe?.weight>=.999){
          forefeet.samples++
          forefeet.maxRawAngle=Math.max(forefeet.maxRawAngle,p.toe.rawAngle)
          forefeet.maxAngle=Math.max(forefeet.maxAngle,p.toe.angle)
        }
        maxError=Math.max(maxError,p.error)
        maxAngle=Math.max(maxAngle,p.angle)
        if(prev?.weight>=.999){
          raw+=dist(prev.rawLocal,p.rawLocal)
          corrected+=dist(prev.local,p.local)
          moving+=dist(prev.worldSole,p.worldSole)
          steps++
          if(row.midpoint){
            const half=row.midpoint.find(q=>p.node===q.node&&q.since===p.since)
            assert(half?.solved&&half.weight>=.999)
            interpolated.samples++
            interpolated.maxError=Math.max(interpolated.maxError,half.error)
            interpolated.maxLocalDrift=Math.max(interpolated.maxLocalDrift,dist(half.local,p.local))
          }
        }
      }
      intervals.set(id,p)
    }
  }
  const gaps=[]
  for(const [key,check]of Object.entries(setup.checks)){
    const row=data[Number(key)-1]
    if(row.digest!==check.digest)gaps.push({tick:row.tick,native:check.digest,wasm:row.digest,
      selected:row.decision,expected:check.decision})
  }
  const report={build:setup.build,frames:data.length,plants,full,intervals:intervals.size,steps,
      raw,corrected,moving,maxError,maxAngle,maxActorError:Math.max(...data.map(r=>r.displacementError)),
      jumps:data.filter(r=>r.jumped).map(r=>[r.tick,r.clip,r.decision.reason,r.decision.frame]),
      nativeChecks:Object.keys(setup.checks).length,gaps,replay,interpolated,support,forefeet}
  console.log('Contact audit',JSON.stringify(report).slice(0,1550))
  fs.writeFileSync(path.join(out,'webgpu.json'),JSON.stringify(report,null,2))
  assert(steps>50&&full>100)
  assert(interpolated.samples>20&&interpolated.maxError<.005&&interpolated.maxLocalDrift<.005)
  assert(support.releasing>0&&support.maxDrift<.0001&&support.maxSlopeError<.0001)
  assert(raw>.01&&corrected<raw*.25&&moving>corrected)
  assert(report.maxActorError<.001)
  assert.equal(replay.before,replay.after)
  assert.equal(replay.before,replay.restored)
  assert(replay.identical)
  assert.equal(replay.checkpoint,data[106].digest)
  assert.equal(gaps.length,0)
  if(process.argv.includes('--toes')){
    assert(forefeet.samples>100)
    assert(forefeet.maxAngle<forefeet.maxRawAngle&&forefeet.maxAngle<.005)
  }
},{root,client:app,content:app,width,height})
