// Four Banners G10. Test the player's actual GPU indirect counters, scene
// assignments, committed skin palettes, isolated page masks and TAA surfaces.
// No editor, replay mutation, content rewrite or screenshot-based ID guessing.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {fixture} from '../runtime/harness.mjs'
import {motionQuality} from './motion-quality.mjs'

const options=Object.fromEntries(process.argv.slice(2).map(arg=>arg.replace(/^--/,'').split('=')))
const out=path.resolve(options.out||'target/motion-sweep')
fs.mkdirSync(out,{recursive:true})
const save=(name,value)=>fs.writeFileSync(path.join(out,name+'.json'),JSON.stringify(value,null,2))
const width=512,height=320
const root=options.root||'target',content=options.content||'demo',client=options.client||'client'
const sha=(folder,file)=>createHash('sha256').update(fs.readFileSync(path.resolve(root,folder,file))).digest('hex')

function init(){
  const report=()=>JSON.parse(r.report())
  const inventory=()=>JSON.parse(r.diagnosticRoster(g))
  const overview={eye:[11,53,58],target:[0,0,0],fov:57}
  const river={eye:[39,4.9,5],target:[48,-.12,-4],fov:48}
  const person=tag=>tag>=1&&tag<=200
  const mount=tag=>tag>=10001&&tag<=10200
  const cart=tag=>tag>=30000&&tag<30024
  const flag=tag=>tag>=40000&&tag<40024
  const animated=tag=>person(tag)||mount(tag)||cart(tag)||flag(tag)
  const angle=()=>g.tick()/60
  const stage=(cam,other={})=>({audit:true,alpha:1,jitter:false,seconds:angle(),wind:1.55,fog:1.35,...cam,...other})
  const key=frame=>frame.roster.map(r=>[r.tag,r.entity,r.owner,r.formation,r.role,r.mount,r.rider,r.crew])
  const summary=()=>({frame:r.frame_number(),digest:g.digest(),tick:g.tick(),save:g.save()})
  const shot=async cam=>{await draw(stage(cam,{cut:true}));return inventory()}
  const idCapture=async subject=>{
    const [x,y,z,rad]=subject.bounds
    const camera={eye:[x+rad*.62,y+rad*.59,z+rad*2.62],target:[x,y,z],fov:46}
    await draw(stage(camera,{debug:4,mask:[subject.tag,subject.tag,0,0],cut:true}))
    const ids=await r.objectIds(),gpu=JSON.parse(await r.gpuVisibility())
    let count=0
    for(const id of ids)if(id===subject.tag)count++
    const geo=report().geometry
    return {ids,count,gpu,pending:geo.parentCandidates,requested:geo.requested,drawn:geo.visibleInstances}
  }
  const matchMasks=(a,b,tag)=>{
    const [w,h]=report().internal
    let whole=0,uncovered=0
    const deep=[2,5,9].map(r=>({radius:r,protected:0,missing:0}))
    // Chebyshev distance to boundary by two passes.
    const field=new Uint16Array(w*h)
    for(let i=0;i<field.length;i++)if(b[i]===tag){
      whole++
      uncovered+=Number(a[i]!==tag)
      if(i>=w&&i%w&&i%w<w-1&&i<field.length-w)
        field[i]=1+Math.min(field[i-1],field[i-w],field[i-w-1],field[i-w+1])
    }
    for(let i=field.length-1;i>=0;i--)if(field[i]){
      field[i]=Math.min(field[i],1+Math.min(field[i+1],field[i+w],field[i+w-1],field[i+w+1]))
      for(const test of deep)if(field[i]>test.radius){
          test.protected++
          if(a[i]!==tag)test.missing++
      }
    }
    return {whole,uncovered,deep}
  }
  const regions=async before=>{
    const outputs=[]
    if(before){
      const data=inventory()
      window.baseRegions=data.regions
      window.parents=new Map()
    }
    for(const entry of baseRegions){
      const sample=entry.instanced?entry.sample:entry
      if(!sample)continue
      const record=await idCapture(sample)
      const {ids,...stats}=record
      if(before){
        parents.set(entry.tag,ids)
        outputs.push({page:entry.page,region:entry.tag,tag:sample.tag,...stats})
      }else{
        const masks=matchMasks(parents.get(entry.tag),ids,sample.tag)
        outputs.push({page:entry.page,region:entry.tag,tag:sample.tag,...stats,...masks})
      }
    }
    return {regions:inventory().regions,shots:outputs,digest:g.digest()}
  }
  const sight=async()=>{
    const data=await r.diagnosticFrame(g,JSON.stringify({passes:['ids']}))
    const bits=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
    const values=new Float32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
    const tags=new Uint32Array(bits.length/4), depth=new Float32Array(tags.length), cloth=new Uint8Array(tags.length)
    const counts={}
    for(let i=0;i<tags.length;i++){
      const tag=bits[4*i]
      tags[i]=tag;depth[i]=values[4*i+3]
      cloth[i]=Number(bits[4*i+1]===10||bits[4*i+1]===26)
      counts[tag]=(counts[tag]||0)+1
    }
    return {tags,depth,cloth,counts}
  }
  const fmt=tags=>({soldiers:tags.filter(person).length,mounts:tags.filter(mount).length,
                     carts:tags.filter(cart).length,banners:tags.filter(flag).length})
  const occlusion=async tag=>{
    const before=summary()
    const scene=await sight()
    const result=await r.diagnosticFrame(g,JSON.stringify({low:tag,high:tag,isolate:true,passes:['ids']}))
    const isolated=new Uint32Array(result.sight.buffer,result.sight.byteOffset,result.sight.byteLength/4)
    let whole=0,visible=0,mismatched=0
    const hidden={}
    for(let i=0;i<scene.tags.length;i++){
      if(scene.tags[i]===tag&&isolated[4*i]!==tag)mismatched++
      if(isolated[4*i]!==tag)continue
      whole++
      const other=scene.tags[i]
      if(other===tag)visible++
      else hidden[other]=(hidden[other]||0)+1
    }
    return {tag,visible,whole,mismatched,hidden,unchanged:JSON.stringify(before)===JSON.stringify(summary())}
  }
  Object.assign(window,{report,inventory,overview,river,person,mount,cart,flag,animated,stage,key,summary,shot,regions,sight,fmt,occlusion})
}

function temporalSetup(jitter){
  const f32=data=>{
    if(typeof Float16Array!=='undefined')return new Float16Array(data.buffer,data.byteOffset,data.byteLength/2)
    const words=new Uint16Array(data.buffer,data.byteOffset,data.byteLength/2)
    return Float32Array.from(words,b=>{
      const sign=b&32768?-1:1,e=(b>>10)&31,m=b&1023
      return e===31?NaN:sign*(e===0?m*2**-24:(1+m/1024)*2**(e-15))
    })
  }
  const tone=x=>Math.max(0,x)/(1+Math.max(0,x))
  const abs=(a,b)=>Math.abs(tone(a)-tone(b))
  function residual(a,b,i){
    return Math.max(abs(a[i],b[i]),abs(a[i+1],b[i+1]),abs(a[i+2],b[i+2]))
  }
  // A pixel centre has integer coordinates here. Reconstruct the exact
  // linear-clamp sample location from the recorded projection shift.
  function sample(image,w,h,x,y,k){
    x=Math.min(w-1,Math.max(0,x));y=Math.min(h-1,Math.max(0,y))
    const a=Math.floor(x),b=Math.floor(y),sx=x-a,sy=y-b
    const i=(a+b*w)*4+k,j=(Math.min(w-1,a+1)+b*w)*4+k,delta=b===h-1?0:w*4
    return ((1-sx)*image[i]+sx*image[j])*(1-sy)+((1-sx)*image[i+delta]+sx*image[j+delta])*sy
  }
  function read(raw){
    const f=JSON.parse(raw.report)
    const [w,h]=f.display
    if(!f.internal.every((v,i)=>f.display[i]===v))throw Error('need matching display and internal size')
    if(jitter!==f.jitter.some(x=>x!==0))throw Error('unexpected jitter')
    const input=f32(raw.input),motion=f32(raw.motion),display=f32(raw.output),prev=f32(raw.previous)
    const dx=f.jitter[0]*w*.5,dy=-f.jitter[1]*h*.5
    const src=jitter?new Float32Array(input.length):input
    if(jitter)for(let i=0;i<src.length;i+=4){
      const x=i/4%w+dx,y=Math.floor(i/4/w)+dy
      for(let k=0;k<4;k++)src[i+k]=sample(input,w,h,x,y,k)
    }
    return {f,w,h,src,display,prev,motion,input,dx,dy}
  }
  // Spot-check the actual temporal blend at a deterministic subset of
  // pixels. This also detects accidentally bypassing the temporal pass.
  function blendProof({f,w,h,display,src,prev,motion,input,dx,dy}){
    let used=0,rejected=0,worst=0,total=0,different=0
    for(let i=13;i<w*h;i+=251){
      const x=i%w,y=Math.floor(i/w),j=i*4
      const now=(a,b,k)=>sample(input,w,h,x+dx+a,y+dy+b,k)
      const mv=k=>sample(motion,w,h,x+dx,y+dy,k)
      const ox=x+dx-w*(mv(0)+f.previousJitter[0]*.5)
      const oy=y+dy-h*(mv(1)-f.previousJitter[1]*.5)
      const old=k=>sample(prev,w,h,ox,oy,k)
      const smooth=(lo,hi,n)=>{
        const p=Math.max(0,Math.min(1,(n-lo)/(hi-lo)))
        return p*p*(3-2*p)
      }
      const phase=d=>{const s=d-Math.floor(d);return s*(1-s)}
      const depth=[src[j+3],now(1,0,3),now(-1,0,3),now(0,1,3),now(0,-1,3)]
      const move=Math.hypot(ox-x,oy-y),threshold=Math.max(.32,depth[0]*.046)
      const invalid=ox<-.5||oy<-.5||ox>w-.5||oy>h-.5||f.reset
      const min=Math.min(...depth),max=Math.max(...depth)
      const previous=old(3)
      const margin=threshold+(max-min)*.7*(1-smooth(.012,.32,move))
      const supported=previous>=min-margin && previous<=max+margin
      const edge=jitter && supported && max-min>threshold ? 1-smooth(.25,1.45,move) : 0
      const stable=jitter?(1-smooth(.012,.3,move))*(1-smooth(.62,.91,mv(2))):0
      const still=stable*(1-Math.min(1,Math.max(0,mv(2))))
      const base=Math.abs(depth[0]-previous)>threshold ? 0 :
        (.883-mv(2)*.57)*(.394+.606*Math.exp(-.083*move))*(1-stable)+.87*stable
      const weight=invalid ? 0 : base*(1-edge)+((.91-.14*mv(2))*(1-stable)+.842*stable)*edge
      if(weight===0)rejected++;else used++
      let error=0
      for(let k=0;k<3;k++){
        const c=src[j+k],r=now(1,0,k),l=now(-1,0,k),u=now(0,-1,k),b=now(0,1,k)
        const lo=Math.min(c,r,l,u,b),hi=Math.max(c,r,l,u,b)
        const margin=.006+still*(.003+.06*(hi-lo))
        const bounded=Math.max(lo-margin,Math.min(hi+margin,old(k)))
        const laplace=(2*c-r-l)*phase(dx)+(2*c-u-b)*phase(dy)
        const gain=.66+0.49*smooth(.05,1.7,move)
        const limit=Math.min(.30*c+.003,.28*(hi-lo))
        const corrected=!jitter||f.reset?c:Math.max(0,c+Math.max(-limit,Math.min(limit,laplace*gain)))
        const fresh=corrected+(c-corrected)*stable*.94*(1-weight)
        error=Math.max(error,abs(display[j+k],fresh+weight*(bounded-fresh)))
      }
      if(residual(display,src,j)>.002)different++
      worst=Math.max(worst,error);total+=error
    }
    return {used,rejected,different,worst,mean:total/(used+rejected)}
  }
  function water(f,d,i){
    if(f.waterType===0||!d)return false
    const [w,h]=f.internal,m=f.inverse
    const u=((i%w+.5)/w)*2-1,v=1-(Math.floor(i/w)+.5)/h*2
    const inv=1/(m[3]*u+m[7]*v+m[11]*d+m[15])
    const p=j=>(m[j]*u+m[4+j]*v+m[8+j]*d+m[12+j])*inv
    const y=p(1)
    if(y>=f.waterY||f.eye[1]<=f.waterY)return false
    const ratio=(f.waterY-f.eye[1])/(y-f.eye[1])
    const x=f.eye[0]+ratio*(p(0)-f.eye[0])
    const z=f.eye[2]+ratio*(p(2)-f.eye[2])
    return f.waterType===2||Math.abs(z)<68&&Math.abs(x-(47.7+2.71*Math.sin(z*.093)+1.18*Math.cos(z*.15)))<4.67
  }
  const checkTemporal=async(cam,name)=>{
    // Collect a moving camera sample followed by a fixed, uncut hold. Use
    // the real HDR reconstruction input, not a second re-rendered reference.
    if(jitter)await draw(stage(cam,{jitter}),8)
    const first=await sight()
    const h0=read(await r.diagnosticHistory(g))
    const move={...cam,eye:[cam.eye[0]+.31,cam.eye[1],cam.eye[2]+.06],
             target:[cam.target[0]-.14,cam.target[1],cam.target[2]]}
    await draw(stage(move,{jitter}))
    const base=summary(), second=await sight()
    const raw=read(await r.diagnosticHistory(g))
    const {f,w,h,display,src,prev,motion}=raw
    if(f.reset||!f.fog)throw Error('unexpected history reset or missing fog')
    if(JSON.stringify(base)!==JSON.stringify(summary()))throw Error('observation mutated the frame')
    const departed=[],behind=[],wet=[],cloth=[],body=[]
    let invalid=0,motionPixels=0,copied=0
    for(let i=0;i<first.tags.length;i++){
      const j=i*4
      if(!Number.isFinite(display[j]+display[j+1]+display[j+2]+src[j]+src[j+1]+src[j+2]+motion[j]+motion[j+1]))invalid++
      if(motion[j]**2+motion[j+1]**2>1/(w*w))motionPixels++
      if(h0.display[j]===prev[j]&&h0.display[j+1]===prev[j+1]&&h0.display[j+2]===prev[j+2])copied++
      if(animated(first.tags[i])&&first.tags[i]!==second.tags[i])departed.push(j)
      if(animated(second.tags[i]))body.push(j)
      if(second.cloth[i])cloth.push(j)
      if(water(f,second.depth[i],i))wet.push(j)
      if(first.tags[i]&&first.tags[i]!==second.tags[i]&&Math.abs(prev[j+3]-src[j+3])>Math.max(.4,src[j+3]*.05))behind.push(j)
    }
    const groups={departed,behind,wet,cloth,body}
    const retained=new Set(departed.filter(i=>residual(display,src,i)>.05))
    const series=[]
    let t=0
    let held=raw
    for(const k of [0,2,5,9,16]){
      if(k>t)await draw(stage(move,{jitter}),k-t)
      t=k
      const now=k===0?raw:read(await r.diagnosticHistory(g))
      held=now
      const sample={hold:k,jitter:now.f.jitter}
      for(const [label,list]of Object.entries(groups)){
        let above=0,sum=0,worst=0
        for(const i of list){
          const d=residual(now.display,now.src,i)
          if(d>.05)above++
          if(label==='departed'&&d<=.05)retained.delete(i)
          sum+=d;worst=Math.max(worst,d)
        }
        sample[label]={count:list.length,mean:sum/Math.max(list.length,1),worst,above}
      }
      series.push(sample)
    }
    // A jittered static edge can differ from the current input even after
    // convergence. Compare to another 32 uncut presentations at the exact
    // same sub-pixel phase. Report raw residuals too, including edge pixels.
    await draw(stage(move,{jitter}),32)
    const late=read(await r.diagnosticHistory(g))
    if(late.f.reset||late.f.jitter.some((x,i)=>x!==held.f.jitter[i]))throw Error('hold phase changed')
    const settled={hold:48,above:0,unstableInput:0,worst:0,mean:0,retained:[]}
    const retainedIndices=new Set([...retained].map(i=>i/4))
    const components=[]
    for(const start of retainedIndices){
      retainedIndices.delete(start)
      const queue=[start]
      for(let j=0;j<queue.length;j++){
        const p=queue[j],x=p%w,y=Math.floor(p/w)
        for(let iy=Math.max(0,y-1);iy<=Math.min(h-1,y+1);iy++)
          for(let ix=Math.max(0,x-1);ix<=Math.min(w-1,x+1);ix++)
            if(retainedIndices.delete(iy*w+ix))queue.push(iy*w+ix)
      }
      components.push(queue.length)
    }
    settled.largestRetainedGroup=components.reduce((a,b)=>Math.max(a,b),0)
    for(const i of departed){
      const difference=residual(held.display,late.display,i)
      const inputDelta=residual(held.src,late.src,i)
      if(difference>.05)settled.above++
      if(inputDelta>.01)settled.unstableInput++
      if(retained.has(i)&&settled.retained.length<24)settled.retained.push({
        x:(i/4)%w,y:Math.floor(i/4/w),from:first.tags[i/4],to:second.tags[i/4],
        difference,inputDelta,earlier:residual(held.display,held.src,i),later:residual(late.display,late.src,i)})
      settled.worst=Math.max(settled.worst,difference)
      settled.mean+=difference/Math.max(1,departed.length)
    }
    return {name,tick:g.tick(),pixels:w*h,invalid,copied,motionPixels,visible:fmt(Object.keys(second.counts).map(Number)),
        fog:f.fog,series,blend:blendProof(raw),settled,persistentDeparted:retained.size,
        unchanged:base.digest===g.digest()&&base.save===g.save()}
  }
  Object.assign(window,{checkTemporal})
}

function auditSetup(){
  const state={issues:[],sampled:0,delayed:0,firstSeen:new Set(),moving:new Set(),pairs:0,
    stirrups:0,seatMax:0,seatChange:0,stirrupMax:0,pairedSwitches:0,tierCount:[0,0,0],
    gpuChecks:0,gpuOccluded:0,steps:[],previous:new Map(),rootJitter:[],hooves:[],boots:[],guards:[],
    crossings:[],maximumPenetration:0,hoofTotals:0,bootTotals:0,airborne:0,horseFrames:0,humanAirborne:0,humanFrames:0}
  const issue=(kind,tag)=>{if(state.issues.length<24)state.issues.push({tick:g.tick(),kind,tag})}
  const expected=key(inventory())
  const saddleTag=inventory().roster.find(v=>v.kind==='rider').tag
  const saddle=frame=>{
    const target=frame.roster.find(v=>v.tag===saddleTag)
    const [x,y,z]=target.world
    return {eye:[x+2.44,y+2.43,z-3.04],target:[x,y+1.75,z],fov:44}
  }
  const check=async(frame,cam)=>{
    state.sampled++
    const tick=g.tick()
    const time=frame.summary.tick
    const current=new Map(frame.roster.map(a=>[a.tag,a]))
    if(time!==tick||JSON.stringify(key(frame))!==JSON.stringify(expected))issue('identity')
    if(frame.summary.duplicates.length||frame.summary.unexpected.length||frame.summary.missing.length)issue('allocation')
    if(frame.roster.some(v=>!v.allocated&&!v.hidden))issue('missing reason')
    if(frame.regions.some(p=>!p.available||!p.permanent&&p.resident!==p.ready))issue('geometry range')
    const {cast,geometry,reset}=report()
    if(geometry.parentCandidates)state.delayed++
    for(const actor of frame.roster){
      if(actor.allocated)state.firstSeen.add(actor.tag)
      if(actor.kind!=='rider')continue
      const mount=current.get(actor.mount),prev=state.previous.get(actor.tag)
      if(mount?.rider!==actor.tag||mount?.tier!==actor.tier||mount?.allocated!==actor.allocated)
        issue('inconsistent pair',actor.tag)
      if(actor.speed>.55)state.moving.add(actor.mount)
      if(!actor.allocated)continue
      if(!actor.seat){issue('missing seat',actor.tag);continue}
      state.pairs++
      state.tierCount[actor.tier]++
      const s=actor.seat
      state.seatMax=Math.max(state.seatMax,s.drift)
      state.seatChange=Math.max(state.seatChange,s.change)
      if(s.stirrup!==null){
        state.stirrups++
        state.stirrupMax=Math.max(state.stirrupMax,s.stirrup)
      }
      if(prev?.allocated&&prev.tier!==actor.tier){
        state.pairedSwitches++
        state.rootJitter.push(Math.abs((prev.seat.socket[1]-prev.world[1])-(s.socket[1]-actor.world[1])))
        state.crossings.push({tag:actor.tag,tick,from:prev.tier,to:actor.tier,drift:s.drift})
      }
    }
    if(!reset)for(const row of frame.contacts){
      const owner=current.get(row.kind==='mount'?row.tag-10000:row.tag)
      if(owner?.speed<.55||owner?.hidden==='out')continue
      if(row.kind==='mount'){
        state.horseFrames++
        state.hoofTotals+=row.points.length
        if(row.points.every(p=>p.gap>.012))state.airborne++
      }else{
        state.humanFrames++
        state.bootTotals+=row.points.length
        if(row.points.every(p=>p.gap>.012))state.humanAirborne++
      }
      for(const p of row.points){
        state.maximumPenetration=Math.max(state.maximumPenetration,-p.gap)
        if(Math.abs(p.gap)>.012||Math.abs(p.previousGap)>.012)continue
        const trace=row.kind==='mount'?state.hooves:state.boots
        trace.push(p.horizontal)
        if(p.horizontal>.02&&state.guards.length<20)
          state.guards.push({tick,tag:row.tag,point:p.point,travel:p.horizontal,speed:owner?.speed,phase:owner?.cycle,clip:owner?.pose})
      }
    }
    sampleMotion(frame,current,state.previous,tick,reset)
    state.previous=current
    if(tick%6===0){
      const gpu=JSON.parse(await r.gpuVisibility())
      state.gpuChecks++
      if(gpu.visible+gpu.culled!==geometry.clusters||gpu.indices<=0)issue('indirect counts')
      state.gpuOccluded+=gpu.occluded
      state.steps.push({tick,eye:cam.eye,parents:gpu.parents,pending:geometry.parentCandidates,
        children:gpu.children,occluded:gpu.occluded,cast:cast.submitted,tiers:cast.tiers})
    }
  }
  const leg=async (from,to,frames)=>{
    const lerp=(a,b,t)=>a+(b-a)*t
    const mix=(a,b,t)=>a.map((v,i)=>lerp(v,b[i],t))
    let cam,frame=inventory()
    for(let i=1;i<=frames;i++){
      const f=i/frames,t=f*f*(3-2*f)
      const a=typeof from==='string'?saddle(frame):from
      const b=typeof to==='string'?saddle(frame):to
      cam={eye:mix(a.eye,b.eye,t),target:mix(a.target,b.target,t),fov:lerp(a.fov,b.fov,t)}
      const next=g.tick()+1
      if(g.advance(1)!==next)throw Error('premature ending')
      const before=g.digest()
      await draw(stage(cam))
      frame=inventory()
      await check(frame,cam)
      if(g.digest()!==before)issue('camera changed simulation')
    }
    return cam
  }
  const numbers=list=>{
    list.sort((a,b)=>a-b)
    const percentile=q=>list[Math.min(list.length-1,Math.floor(q*(list.length-1)))]
    return {samples:list.length,mean:list.reduce((a,b)=>a+b,0)/Math.max(1,list.length),
      median:percentile(.5),p95:percentile(.95),p99:percentile(.99),maximum:list.at(-1),
      above2cm:list.filter(v=>v>.02).length,above8cm:list.filter(v=>v>.08).length}
  }
  const stats=()=>{
    const {firstSeen,moving,previous,hooves,boots,rootJitter,...totals}=state
    return {...totals,allocatedUnique:firstSeen.size,movingMounts:moving.size,motion:motionStats(),
      hooves:numbers(hooves),boots:numbers(boots),heightAtTierChange:numbers(rootJitter)}
  }
  Object.assign(window,{audit:state,stats,leg,saddleTag,saddle,expected})
}

await fixture(async page=>{
  const snapshot=async name=>page.screenshot({path:path.join(out,name+'.png')})
  await page.evaluate(init)
  await page.evaluate(motionQuality)
  await page.evaluate(temporalSetup,options.jitter==='1')
  const first=await page.evaluate(async()=>{
    const initial=summary()
    const ledger=await shot(overview)
    const front=await sight()
    const obscured=[]
    for(const row of ledger.roster){
      if(front.counts[row.tag])continue
      const mask=await occlusion(row.tag)
      obscured.push({...mask,reason:mask.whole?'occluded':row.hidden||'no covered pixel at this resolution'})
    }
    return {initial,ledger,obscured,seen:fmt(Object.keys(front.counts).map(Number)),pages:meta.pages.map(({id,name,clusterCount})=>({id,name,clusterCount}))}
  })
  save('opening',first)
  await snapshot('parent-valley')
  const before=await page.evaluate(()=>regions(true))
  save('delayed',before)
  await page.evaluate(async()=>{await shot(overview)})
  await page.evaluate(auditSetup)
  const delayed=await page.evaluate(async()=>{
    const starts=await leg(overview,river,58)
    return {starts,requested:[...r.requests()],gpu:JSON.parse(await r.gpuVisibility())}
  })
  await snapshot('river')
  const fog=await page.evaluate(cam=>checkTemporal(cam,'river'),delayed.starts)
  await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))if(p.name!=='arcade')await load(p.id)
    await leg(river,overview,56)
  })
  const waiting=await page.evaluate(()=>({requested:[...r.requests()],status:report().geometry.resident}))
  await page.evaluate(async()=>{
    for(const p of meta.pages)if(p.name==='arcade')await load(p.id)
    await leg(overview,'rider',74)
  })
  await snapshot('saddle')
  const saddleData=await page.evaluate(async()=>{
    const person=await occlusion(saddleTag),mount=await occlusion(saddleTag+10000)
    const ledger=inventory(),cam=saddle(ledger)
    return {person,mount,ledger,cam}
  })
  fs.renameSync(path.join(out,'saddle.png'),path.join(out,'approach.png'))
  save('rider',saddleData)
  const inspection=await page.evaluate(async()=>{
    const candidates=inventory().roster.filter(row=>row.kind==='rider')
    const riders=[...new Map(candidates.slice().reverse().map(row=>[row.owner,row])).values()]
    const choices=[]
    for(const row of riders)for(let i=0;i<10;i++){
      const p=row.world
      const a=i*Math.PI/5
      const cam={eye:[p[0]+Math.cos(a)*3.84,p[1]+1.64,p[2]+Math.sin(a)*3.84],target:[p[0],p[1]+1.55,p[2]],fov:50}
      await draw(stage(cam))
      const visible=await sight()
      const rider=visible.counts[row.tag]||0,mounts=visible.counts[row.mount]||0
      choices.push({cam,tag:row.tag,mount:row.mount,rider,mounts,score:rider*mounts})
    }
    choices.sort((a,b)=>b.score-a.score)
    const {cam,tag,mount:horse}=choices[0]
    await draw(stage(cam),7)
    return {cam,choices,person:await occlusion(tag),mount:await occlusion(horse)}
  })
  await snapshot('saddle')
  save('inspection',inspection)
  const close=await page.evaluate(cam=>checkTemporal(cam,'saddle'),inspection.cam)
  const flag=await page.evaluate(async()=>{
    const row=inventory().roster.find(r=>r.tag===saddleTag)
    const data=report().cast.actors.filter(v=>v.formation===row.formation)
    const [x,y,z]=[0,1,2].map(i=>data.reduce((sum,v)=>sum+v.world[i],0)/data.length)
    const cam={eye:[x+2.72,y+3.49,z-3.1],target:[x,y+2.91,z],fov:51}
    await leg('rider',cam,28)
    return {cam,tag:40000+row.formation}
  })
  await snapshot('banner')
  const cloth=await page.evaluate(cam=>checkTemporal(cam,'banner'),flag.cam)
  const coverage=await page.evaluate(async()=>{
    const result=await leg('rider',overview,52)
    await draw(stage(result),3)
    const visible=await sight()
    return {stats:stats(),final:summary(),timing:report().frame,visible:fmt(Object.keys(visible.counts).map(Number)),gpu:JSON.parse(await r.gpuVisibility())}
  })
  await snapshot('child-valley')
  const fixedTiers=await page.evaluate(async tag=>{
    const subject=()=>inventory().roster.find(v=>v.tag===tag)
    const p=subject().world
    const digest=g.digest(),samples=[]
    for(const radius of [1.9,6.4,28,6.4,1.9]){
      await draw(stage({eye:[p[0]+radius,p[1]+1.35,p[2]],target:[p[0],p[1]+1.35,p[2]],fov:45}))
      const actor=subject()
      if(!actor.allocated||!actor.seat)throw Error('tier test lost the mounted actor')
      samples.push({radius,tier:actor.tier,phase:actor.cycle,...actor.seat,held:fixedContacts()})
    }
    const span=key=>Math.max(...samples.map(v=>Math.hypot(...v[key].map((a,i)=>a-samples[0][key][i]))))
    return {tag,tick:g.tick(),unchanged:digest===g.digest(),samples,pelvis:span('pelvis'),socket:span('socket')}
  },inspection.person.tag)
  const replay=await page.evaluate(async initial=>{
    const saved=g.save(),tick=g.tick(),digest=g.digest()
    g.seek(0)
    const reset=await shot(overview)
    const opening=summary()
    g.advance(tick)
    const skipped=g.digest()
    g.restore(initial.save)
    const restoreStart=g.digest()
    g.restore(saved)
    const end=await shot(overview)
    return {opening:opening.digest,restoreStart,skipped,end:g.digest(),digest,tick,
      sameRoster:[reset,end].every(frame=>JSON.stringify(key(frame))===JSON.stringify(expected)),resetDigest:initial.digest}
  },first.initial)
  // Wind and animation change silhouettes. Measure both LODs at the
  // original tick with identical camera, weather, isolation and cut state.
  const refined=await page.evaluate(async()=>{
    g.seek(0)
    await shot(overview)
    return regions(false)
  })
  save('refined',refined)
  await page.evaluate(async()=>{
    g.seek(184)
    if(g.tick()!==184)throw Error('Could not reach the fixed banner inspection')
    await shot(overview)
  })
  const banners=[]
  for(let owner=0;owner<4;owner++){
    banners.push(await page.evaluate(id=>bannerShot(id),owner))
    await snapshot('standard-'+owner)
  }
  const expectedPages=first.pages.filter(p=>p.id!==0&&p.id<32)
  const regions=expectedPages.map(p=>{
    const entries=before.regions.filter(c=>c.page===p.id)
    const selected=before.shots.filter(m=>m.page===p.id)
    const later=refined.shots.filter(m=>m.page===p.id)
    return {...p,entries:entries.length,placed:selected.length,
      nonempty:selected.filter(m=>m.count>0).length,
      fineVisible:later.filter(m=>m.count>0).length,
      parentPixels:selected.reduce((n,s)=>n+s.count,0),childPixels:later.reduce((n,s)=>n+s.count,0),
      protected:later.reduce((n,s)=>n+s.deep[1].protected,0),missing:later.reduce((n,s)=>n+s.deep[1].missing,0)}
  })
  const permanent=refined.shots.filter(row=>row.page===0)
  const armies=[]
  for(let owner=0;owner<4;owner++){
    const rows=first.ledger.roster.filter(r=>r.owner===owner)
    const count=role=>rows.filter(r=>r.role===role).length
    armies.push({owner,infantry:count('infantry'),riders:count('cavalry'),mounts:count('mount'),crew:count('crew'),
                 vehicles:count('vehicle'),banners:count('banner')})
  }
  const temporal=[fog,close,cloth]
  const source={width,height,client:sha(client,'player_bg.wasm'),scene:sha(content,'world.json'),
                manifest:sha(content,'scenery.json'),code:sha(content,'orders.psbc'),
                ...await page.evaluate(()=>({browser:navigator.userAgent,device:report().device}))}
  const result={source,timeline:coverage.stats,roster:first.ledger.summary,armies,openingVisible:first.seen,endingVisible:coverage.visible,
    batches:first.ledger.batches,obscured:first.obscured,regions,permanent:permanent.map(v=>({tag:v.tag,pixels:v.whole,missing:v.uncovered})),
    waiting,delayed,replay,fixedTiers,banners,occlusion:[saddleData.person,saddleData.mount,inspection.person,inspection.mount],temporal,
    method:{footThreshold:.012,footSpeedMinimum:.55,contact:"Calibrated pivot travel in horizontal metres across adjacent frames within the clearance threshold.",
            jitter:options.jitter==='1',compact:options.compact==='1',
            residual:"Maximum RGB channel difference in x/(1+x), comparing temporal output and the corresponding bilinear HDR input sample with the recorded projection shift.",
            retained:"Departed actor pixels above 0.05 at every 0/2/5/9/16-frame hold sample.",
            settled:"At departed pixels compare outputs after 16 and 48 holds at identical sub-pixel phase. Record any input changes too.",
            protected:"Matched, isolated region IDs inside a five-pixel erosion of the refined silhouette. One placement per prototype."}}
  save('result',result)
  console.log('G10 sample',out)
  console.log('Cloth',JSON.stringify(banners.map(v=>[v.owner,v.matched,v.visible,v.contrast])))
  console.log('Contact and occupancy',JSON.stringify({hooves:result.timeline.hooves,boots:result.timeline.boots,
    switches:result.timeline.pairedSwitches,seats:result.timeline.seatMax,issues:result.timeline.issues,moving:result.timeline.movingMounts}))
  console.log('Page masks',JSON.stringify(regions))
  console.log('Temporal',JSON.stringify(temporal.map(t=>({name:t.name,departed:t.series[0].departed.count,retained:t.persistentDeparted,settled:t.settled.above,
              wet:t.series[0].wet.count,cloth:t.series[0].cloth.count,moving:t.motionPixels}))))
  assert.equal(first.ledger.summary.expected,272)
  assert(armies.every(a=>a.infantry===36&&a.riders===10&&a.mounts===10&&a.crew===4&&a.vehicles===2&&a.banners===6))
  assert(first.ledger.roster.filter(v=>v.kind==='vehicle').every(v=>v.crew.length===2&&v.ready))
  assert.equal(result.timeline.issues.length,0)
  assert.equal(result.timeline.allocatedUnique,272)
  assert.equal(result.timeline.movingMounts,40)
  assert(result.timeline.delayed>0&&result.timeline.tierCount.every(n=>n>0)&&result.timeline.pairedSwitches>0)
  assert(result.timeline.seatMax<.001&&result.timeline.seatChange<.001)
  assert(fixedTiers.unchanged&&fixedTiers.pelvis<.001&&fixedTiers.socket<.001)
  assert(new Set(fixedTiers.samples.map(s=>s.tier)).size===3)
  assert(result.timeline.hooves.samples>8000&&result.timeline.boots.samples>20000)
  assert(result.timeline.hooves.p95<.0001&&result.timeline.boots.p95<.002)
  assert(result.timeline.hooves.maximum<.0002&&result.timeline.boots.maximum<.02)
  assert(result.timeline.maximumPenetration<.0001)
  assert(result.timeline.airborne<.4*result.timeline.horseFrames&&result.timeline.humanAirborne<.5*result.timeline.humanFrames)
  const motion=result.timeline.motion
  assert.equal(motion.people,200)
  assert.equal(motion.missingAttachments,0)
  assert(Object.values(motion.buckets).every(b=>b.pairs>0&&b.peakSeat<.001&&b.peakStirrup<.001&&
    b.peakReinGrip<.001&&b.peakReinJoin<.001&&b.peakYawStep<4.4/60+.0001))
  assert(motion.supports.hooves.excursion.max<.0002&&motion.supports.boots.excursion.p95<.010)
  assert(fixedTiers.samples.every(s=>s.held.body.pivots>0&&s.held.mount.pivots>0&&
    s.held.body.peak<.0001&&s.held.mount.peak<.0001))
  assert.equal(new Set(banners.map(v=>v.digest)).size,1)
  assert.equal(new Set(banners.map(v=>v.emblem)).size,4)
  for(const flag of banners){
    assert(flag.emblem===flag.owner&&flag.unchanged&&!flag.invalid&&flag.visible>=.8&&flag.matched>=500&&flag.contrast>1.5)
    for(const other of banners)if(other.owner!==flag.owner)
      assert(Math.hypot(...flag.chroma.map((x,i)=>x-other.chroma[i]))>.05)
  }
  assert(first.obscured.every(o=>o.unchanged&&!o.mismatched&&!o.visible))
  assert(before.digest===refined.digest&&before.digest===first.initial.digest)
  assert(before.regions.every(r=>r.available&&!r.ready))
  assert(refined.regions.every(r=>r.available&&(r.permanent||r.ready)))
  assert(permanent.every(v=>v.whole>0&&v.uncovered===0))
  assert(regions.every(p=>p.entries===p.clusterCount&&p.placed===p.nonempty))
  assert(replay.sameRoster&&replay.opening===replay.resetDigest&&replay.restoreStart===replay.opening)
  assert(replay.skipped===replay.digest&&replay.end===replay.digest)
  assert(temporal.every(t=>t.invalid===0&&t.copied===t.pixels&&t.motionPixels>0&&t.unchanged))
  assert(temporal.every(t=>t.blend.used>0&&t.blend.different>0&&t.blend.mean<.002))
  assert(temporal.every(t=>t.settled.above===0&&t.settled.largestRetainedGroup<=2))
  assert(fog.series[0].wet.count>0&&cloth.series[0].cloth.count>0&&close.series[0].departed.count>0)
  assert(result.occlusion.every(t=>t.whole>0&&t.unchanged&&!t.mismatched))
  assert(inspection.person.visible>500&&inspection.mount.visible>500)
  console.log('Verified roster, parent ranges, paired palettes, coverage and replay. See result.json for image and slide residuals.')
},{root,content,client,width,height,compact:options.compact==='1'})
