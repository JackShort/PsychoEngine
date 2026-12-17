// Run independently of the moving test. A static camera for every active
// region, placement in the manifest or scatter sample compares one detail publication at a time.
export async function measureRegions() {
  const q=window.qa, check=q.check, tick=188
  const order=['outcrops','village','imports','canopy','arcade']
  g.advance(tick)
  const digest=g.digest(), saved=g.save()
  check(digest===q.trace[tick],'headless region pose')
  const config={...q.stage(q.valley,tick),cut:true,jitter:false,clusterError:0,clusterDepth:false}
  await draw(config)
  const opening=q.poses(),items=[]
  for(const row of opening.regions){
    const group=meta.prototypes.find(p=>p.id===row.tag)
    const entries=row.instanced&&group.instances.length?group.instances:[null]
    check(row.available&&!row.ready&&row.parentTriangles>0,'missing fallback range',row)
    for(let index=0;index<entries.length;index++){
      let tag=row.tag,bounds=row.bounds
      const instance=entries[index]
      if(row.instanced){
        tag=instance?.tag??row.sample.tag
        if(index===0)bounds=row.sample.bounds
        else{
          const m=instance.matrix, b=row.bounds
          const transform=i=>m[12+i]+b[0]*m[i]+b[1]*m[4+i]+b[2]*m[8+i]
          const stretch=k=>Math.hypot(m[k],m[k+1],m[k+2])
          bounds=[transform(0),transform(1),transform(2),b[3]*Math.max(...[0,4,8].map(stretch))]
        }
      }
      const [x,y,z,radius]=bounds
      items.push({slot:row.tag,tag,index,page:row.page,name:group?.name??meta.labels[tag],
        eye:[x+radius*.62,y+radius*.59,z+radius*2.62],target:[x,y,z],fov:46})
    }
  }
  for(const p of order)q.request(p)
  let draws=0,proxies
  const capture=async item=>{
    const {tag,eye,target,fov}=item
    await draw({...config,eye,target,fov,mask:[tag,tag,0,0],debug:4})
    const ids=await r.objectIds(),gpu=JSON.parse(await r.gpuVisibility()),cut=gpu.refinement
    proxies??=cut.proxies.digest
    check(g.digest()===digest&&g.save()===saved,'region inspection changed replay')
    check(cut.valid&&cut.proxies.digest===proxies&&cut.pages.every(v=>v.resident===q.resident.has(v.id)),
       'invalid region cut',{slot:item.slot,index:item.index})
    check(gpu.visible+gpu.culled===q.report().geometry.clusters,'legacy geometry counters')
    let count=0
    // Only store the binary projection between passes. Keep all live ID
    // and material data on this browser and report aggregate values only.
    const bits=new Uint8Array(ids.length)
    for(let i=0;i<ids.length;i++)if(ids[i]===tag){bits[i]=1;count++}
    draws++
    return {ids:bits,count}
  }
  const difference=(before,after)=>{
    const diff=q.compare(before,after,new Set([1]))[1]
    if(!diff)return {before:before.count,after:0}
    return {before:before.count,after:after.count,more:before.count-after.count+diff.changed,...diff}
  }
  const rows=items.map(v=>({...v})),allParent=[]
  for(const item of items)allParent.push(await capture(item))
  for(const name of order){
    const page=q.page(name)
    const subjects=items.map((_,i)=>i).filter(i=>items[i].page===page.id)
    check(opening.regions.filter(v=>v.page===page.id).length===page.clusterCount,'manifest mismatch',name)
    if(name==='canopy'||name==='arcade')await q.deliver(name,name==='arcade'?'corrupt':'truncate')
    const waiting=new Map()
    for(const i of subjects)waiting.set(i,await capture(items[i]))
    await q.deliver(name,'deliver')
    for(const i of subjects){
      const detail=await capture(items[i])
      rows[i].direct=difference(waiting.get(i),detail)
      rows[i].labelShared=items.some((v,k)=>i!==k&&v.tag===items[i].tag)
    }
  }
  for(const [i,row] of rows.entries()){
    const full=await capture(row)
    row.combined=difference(allParent[i],full)
    if(!row.combined.before||!row.combined.after)
      check(false,'empty projected region',{tag:row.tag,index:row.index,coverage:row.combined})
    if(row.page===0)check(row.combined.before===row.combined.after&&!row.combined.changed,'changed permanent projection',row.tag)
    const foliage=row.page===q.page('canopy').id
    if(foliage||row.combined.deep?.[1].missed||row.direct?.deep?.[1].missed){
      const {sight}=await r.diagnosticFrame(g,JSON.stringify({low:row.tag,high:row.tag,isolate:true,passes:['ids','materialIds']}))
      const data=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
      if(foliage){
        // A protected tree ID can contain both the bark and a wall of
        // cutouts. Count the interior of the continuous opaque mask too.
        const ids=new Uint8Array(full.ids.length),mixed={},layers={}
        let mismatch=0,unknown=0
        for(let p=0;p<ids.length;p++){
          const front=Number(data[4*p]===row.tag)
          if(front!==full.ids[p])mismatch++
          if(!front)continue
          const kind=data[4*p+1]-1
          const material=layers[kind]??=meta.materials.find(v=>v.slot===kind-32)
          if(!material||kind<32||kind>=64)unknown++
          else if(!(material.flags&1))ids[p]=1
        }
        check(!mismatch&&!unknown,'invalid material observation',{tag:row.tag,mismatch,unknown})
        const event=(p,distance)=>{
          const kind=data[4*p+1]-1
          const m=mixed[kind]??={kind,name:layers[kind]?.id,cutout:!!(layers[kind]?.flags&1),missed:0,deep:0}
          m.missed++
          if(distance>9)m.deep++
        }
        const all=q.compare(allParent[i],full,new Set([1]),event)[1]
        const opaque=q.compare(allParent[i],{ids},new Set([1]))[1]
        row.foliage={mixed,opaque,mismatch,unknown}
        check(all.deep[1].missed===Object.values(mixed).reduce((a,b)=>a+b.missed,0),'material denominator')
      }
      for(const event of [row.combined,row.direct])for(const p of event?.examples||[]){
        const j=4*(p.y*q.width+p.x)
        p.fineTag=data[j];p.materialSlot=data[j+1]-1
      }
    }
  }
  await draw(config)
  const end=q.poses().regions
  check(end.every(a=>a.available&&(a.permanent||a.ready))&&g.digest()===digest&&g.save()===saved,'recovery or game mismatch')
  const slots=opening.regions.filter(v=>!v.permanent)
  const placed=new Set(rows.filter(v=>v.page).map(v=>v.slot))
  return {profile:q.report().profile,device:q.report().device,digest,tick,rows,draws,proxies,
    regions:opening.regions,loaded:end,issues:q.issues,tally:q.tally,
    delayed:slots.length,placed:placed.size,unplaced:slots.filter(p=>!placed.has(p.tag)).map(v=>v.tag),
    network:q.order}
}
