// Runs inside the private player page. All data comes from the actual
// submitted palettes, visibility buffers and HDR render target.
export function motionQuality(){
  const groups=['boots','hooves']
  const pivotHistory=new Map(),people=new Set()
  const intervals={boots:[],hooves:[]}
  const slips={boots:[],hooves:[]}
  const buckets=Object.fromEntries(['moving','turning','slope','turningOnSlope','starting','stopping'].map(k=>
    [k,{pairs:0,peakSeat:0,peakStirrup:0,peakReinGrip:0,peakReinJoin:0,peakYawStep:0,peakSlope:0}]))
  let missingAttachments=0
  const sampleMotion=(frame,current,previous,tick,reset)=>{
    if(reset)pivotHistory.clear()
    for(const rider of frame.roster){
      if(!rider.allocated||rider.hidden==='out')continue
      if((rider.kind==='rider'||rider.kind==='body')&&rider.speed>=.55)people.add(rider.tag)
      if(rider.kind!=='rider')continue
      const old=previous.get(rider.tag)
      const seat=rider.seat
      if(!seat||[seat.drift,seat.stirrup,seat.reinGrip,seat.reinJoin,rider.heading,rider.supportNormal?.[1]].some(v=>!Number.isFinite(v))){
        missingAttachments++
        continue
      }
      const dy=reset||!old?.allocated?0:rider.heading-old.heading
      const turn=Math.abs(Math.atan2(Math.sin(dy),Math.cos(dy)))
      const tilt=Math.acos(Math.min(1,Math.max(-1,rider.supportNormal[1])))
      const moving=rider.speed>=.55,turning=moving&&turn>=.02,slope=moving&&tilt>=.05
      const wasMoving=old?.speed>=.55
      const bucket={moving,turning,slope,turningOnSlope:turning&&slope,
        starting:!reset&&old?.allocated&&moving&&!wasMoving,stopping:!reset&&old?.allocated&&!moving&&wasMoving}
      for(const key of Object.keys(bucket))if(bucket[key]){
        const b=buckets[key]
        b.pairs++
        b.peakSeat=Math.max(b.peakSeat,seat.drift)
        b.peakStirrup=Math.max(b.peakStirrup,seat.stirrup)
        b.peakReinGrip=Math.max(b.peakReinGrip,seat.reinGrip)
        b.peakReinJoin=Math.max(b.peakReinJoin,seat.reinJoin)
        b.peakYawStep=Math.max(b.peakYawStep,turn)
        b.peakSlope=Math.max(b.peakSlope,tilt)
      }
    }
    if(reset)return
    for(const row of frame.contacts){
      const owner=current.get(row.kind==='mount'?row.tag-10000:row.tag)
      if(owner?.speed<.55||owner?.hidden==='out')continue
      const kind=row.kind==='mount'?'hooves':'boots'
      for(const p of row.points){
        if(Math.abs(p.gap)>.012||Math.abs(p.previousGap)>.012)continue
        const key=row.tag+'/'+p.point
        let anchor=pivotHistory.get(key)
        if(!anchor||anchor.tick!==tick-1||anchor.end.some((x,i)=>Math.abs(x-p.previous[i])>1e-4)){
          anchor={tag:row.tag,point:p.point,start:tick-1,origin:p.previous,path:0,peak:0}
          intervals[kind].push(anchor)
          pivotHistory.set(key,anchor)
        }
        const horizontal=Math.hypot(p.world[0]-anchor.origin[0],p.world[2]-anchor.origin[2])
        anchor.peak=Math.max(anchor.peak,horizontal)
        anchor.path+=p.horizontal
        anchor.end=p.world
        anchor.tick=tick
        if(p.horizontal>.01)slips[kind].push({tick,tag:row.tag,point:p.point,horizontal:p.horizontal,speed:owner.speed,clip:owner.pose})
      }
    }
  }
  const motionStats=()=>{
    const distribution=values=>{
      values.sort((a,b)=>a-b)
      const p=q=>values[Math.floor((values.length-1)*q)]??null
      return {count:values.length,median:p(.5),p95:p(.95),p99:p(.99),max:p(1)}
    }
    const supports={}
    for(const kind of groups){
      const holds=intervals[kind]
      const top=holds.toSorted((a,b)=>b.peak-a.peak).slice(0,4)
      supports[kind]={
        durationTicks:distribution(holds.map(v=>v.tick-v.start)),
        excursion:distribution(holds.map(v=>v.peak)),travel:distribution(holds.map(v=>v.path)),top,
        above1cm:slips[kind].length,largestSteps:slips[kind].toSorted((a,b)=>b.horizontal-a.horizontal).slice(0,4)
      }
    }
    return {people:people.size,missingAttachments,buckets,supports}
  }
  const fixedContacts=()=>{
    const results={}
    for(const row of inventory().contacts){
      const bucket=results[row.kind]??={pivots:0,peak:0,peakHorizontal:0}
      for(const p of row.points){
        bucket.pivots++
        if(p.travel>bucket.peak)Object.assign(bucket,{peak:p.travel,tag:row.tag,pivot:p.point})
        bucket.peakHorizontal=Math.max(bucket.peakHorizontal,p.horizontal)
      }
    }
    return results
  }

  // Choose the first standard of each owner by formation number, never by
  // visibility. Aim at the rest cloth center. Use the actual fluttering
  // projection, excluding pole and fittings, as the visibility denominator.
  const bannerShot=async owner=>{
    const flag=inventory().roster.filter(v=>v.kind==='banner'&&v.owner===owner).sort((a,b)=>a.formation-b.formation)[0]
    if(!flag?.cloth)throw Error('Missing banner palette for owner '+owner)
    const {center:target,normal,tint,emblem}=flag.cloth
    const eye=target.map((v,i)=>v+normal[i]*4.9+(i===1?.35:0))
    const camera={eye,target,fov:43}
    const digest=g.digest()
    await draw(stage(camera,{cut:true}))
    await draw(stage(camera),3)
    const tag=flag.tag
    const scene=await sight()
    const [w,h]=report().internal
    const color=await r.linearPixels(0,0,w,h)
    const isolated=await r.diagnosticFrame(g,JSON.stringify({low:tag,high:tag,isolate:true,passes:['ids']}))
    const mask=new Uint32Array(isolated.sight.buffer,isolated.sight.byteOffset,isolated.sight.byteLength/4)
    const luminance=[],obstacles={}
    let whole=0,matched=0,invalid=0,x0=w,x1=0,y0=h,y1=0
    const sum=[0,0,0]
    for(let i=0;i<w*h;i++){
      if(mask[4*i]!==tag||![10,26].includes(mask[4*i+1]))continue
      whole++
      const id=scene.tags[i]
      if(id!==tag||!scene.cloth[i]){
        obstacles[id]=(obstacles[id]||0)+1
        continue
      }
      const x=i%w,y=Math.floor(i/w)
      x0=Math.min(x0,x);x1=Math.max(x1,x);y0=Math.min(y0,y);y1=Math.max(y1,y)
      matched++
      let yLinear=0
      for(let c=0;c<3;c++){
        const v=color[3*i+c]
        if(!Number.isFinite(v))invalid++
        sum[c]+=v
        yLinear+=[.2126,.7152,.0722][c]*v
      }
      luminance.push(yLinear)
    }
    luminance.sort((a,b)=>a-b)
    const p=q=>luminance[Math.floor(q*(matched-1))]??0
    const rgb=sum.map(v=>v/Math.max(1,matched))
    const chroma=rgb.map(c=>c/Math.max(1e-6,rgb.reduce((a,b)=>a+b,0)))
    return {owner,tag,entity:flag.entity,tint,emblem,camera,tick:g.tick(),digest,
      unchanged:digest===g.digest(),whole,matched,visible:matched/Math.max(1,whole),
      invalid,obstacles,bounds:[x0,y0,x1,y1],rgb,chroma,
      p05:p(.05),p50:p(.5),p95:p(.95),contrast:(p(.95)+.05)/(p(.05)+.05)}
  }
  Object.assign(window,{sampleMotion,motionStats,fixedContacts,bannerShot})
}
