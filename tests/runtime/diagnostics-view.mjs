// Pinned local browser runner for view.diagnose. Geometry, poses and every
// measured channel come from one committed WebGPU presentation. The second
// observation changes only the private diagnostic fragment predicate.
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'

async function prepare({args,recording,recordingText,shots,folder,resources}) {
  if (!r.diagnosticFrame) return {unavailable:'Rebuild the player with the diagnosticFrame renderer API'}
  const level = () => g.levelStatus ? JSON.parse(g.levelStatus())?.id : undefined
  let current = level(), prefix = ''
  const header = () => g.levelHeader ? JSON.parse(g.levelHeader()) : {ids:world.scene.entities.map(e=>e.id)}
  const custom=args.camera??{}, alpha=custom.alpha??1
  const held=new Set(args.delayPages??[])
  if(held.size&&!r.clusterSnapshot)throw Error('Rebuild the player to inspect delayed pages')
  const shot=args.shot
  const preset=shot&&Object.hasOwn(shots,shot)?shots[shot]:null
  const tick=args.tick??recording?.ticks??preset?.tick??0
  const previous=Math.max(0,tick-1)
  if(recording){
    g.restore(recordingText??JSON.stringify(recording))
    if(g.digest()!==recording.digest)throw Error('Restore digest differs from the pinned recording')
    g.seek(previous)
  } else if(previous)g.advance(previous)

  const get=async key=>{
    if(!resources.includes(key))throw Error('Missing scene resource '+key)
    const response=await fetch(folder+'/'+key)
    if(!response.ok)throw Error('Scene resource failed '+key)
    return new Uint8Array(await response.arrayBuffer())
  }
  // Loading a level only changes the local renderer. Never draw the old level
  // over simulation state that already belongs to a different scene.
  async function install() {
    const destination=level()
    if(destination===current){
      for(const p of meta.pages.slice(1))if(!held.has(p.id))await load(p.id)
      return
    }
    const decode=b=>new TextDecoder().decode(b)
    const index=JSON.parse(decode(await get('levels.json')))
    prefix=index.scenes[destination]
    if(!/^levels\/[0-9a-f]{20}\/$/.test(prefix)&&prefix!=='')throw Error('Unknown active scene')
    const optional=k=>resources.includes(prefix+k)?get(prefix+k):new Uint8Array()
    const raw=decode(await get(prefix+'scenery.json'))
    const base=await Promise.all(['foundation',...(JSON.parse(raw).pages[0]?.parts??[]).map(part=>part.name)]
      .map(name=>get(prefix+'scenery/'+name+'.mesh'))).then(async files=>new Uint8Array(await new Blob(files).arrayBuffer()))
    const staged=await r.prepareLevel(g,destination,raw,base,
      await optional('materials/coarse.mat'),await optional('world.sky'))
    r.commitLevel(g,staged)
    current=destination
    window.meta=JSON.parse(raw)
    if(args.profile!=='compact'&&meta.backgroundWidth)await loadBackground(await get(prefix+'background.sky'))
    for(const m of meta.materials??[])r.materials(await get(prefix+'materials/'+m.slot+'-'+(args.profile==='compact'?256:m.detailEdge??512)+'.mat'))
    for(const p of meta.pages.slice(1))if(!held.has(p.id))r.page(p.id,await get(prefix+'scenery/'+p.name+'.mesh'))
  }
  const authored=()=>world.scene.entities.filter(e=>e.components.Camera)
  const lens=at=>{
    const active=new Set(header().ids)
    const cameras=authored().filter(c=>active.has(c.id))
    const found=shot?cameras.find(e=>e.id===shot):cameras[0]
    const game=JSON.parse(g.game_camera(alpha))
    if(shot&&!found&&!preset&&shot!=='$game')throw Error('Unknown camera '+shot)
    if(shot==='$game'&&!game)throw Error('The current scene has no game camera')
    const source=shot==='$game'||(!shot&&game)?game:
      found?{...found.components.Camera,eye:found.components.Transform.translation}:
      preset??{eye:[0,52,59],target:[0,0,0],fov:49}
    const camera={...source,...custom,alpha,scale:1,audit:true,shadowAttribution:true,jitter:false,debug:0,cut:false,clearGi:false}
    if(r.clusterSnapshot&&args.isolate)camera.clusterDepth??=false
    delete camera.tick
    camera.seconds=(custom.seconds??tick/60)-(tick-at)/60
    if(Math.hypot(...camera.eye.map((x,i)=>x-camera.target[i]))<.001)throw Error('Camera eye and target must be distinct')
    return camera
  }
  // Load the tiles before the warmup, whose cut then drops these draws.
  const stream=camera=>settleTiles(first=>draw({...camera,cut:first}),{prefix})
  // The final pair spans exactly one simulation step (except at tick zero
  // and a level cut) so velocity also has an explicit sampling interval.
  if(g.tick()!==previous)return {ended:g.tick(),requested:tick}
  await install()
  const before=lens(previous),now=()=>lens(g.tick())
  await follow(null,now,restBefore(tick))
  await settlePages(first=>draw({...before,cut:first}),held)
  let tiles=await stream(before)
  await drawStill({...before,clearGi:true},args.warmup)
  if(tick>0)g.advance(1)
  if(g.tick()!==tick)return {ended:g.tick(),requested:tick}
  const cut=current!==level()
  if(cut)await install()
  if(recording&&tick===recording.ticks&&g.digest()!==recording.digest)throw Error('Replay digest differs at the requested tick')
  const camera=lens(tick)
  await follow(null,now)
  for(const id of held)if(!meta.pages.some(p=>p.id===id))throw Error('Unknown delayed page '+id)
  if(cut){
    await settlePages(first=>draw({...camera,cut:first}),held)
    tiles=await stream(camera)
    await drawStill({...camera,clearGi:true},args.warmup)
  }
  const fingerprint=()=>[g.tick(),g.digest(),g.save(),g.game_camera(alpha),JSON.stringify(authored()),level()]
  const state=fingerprint()
  await draw(camera)
  const refinement=r.clusterSnapshot?JSON.parse(await r.clusterSnapshot(0,8192)):null
  if(refinement&&!refinement.valid)throw Error(refinement.errors.join('; '))
  // Tile feedback from the draws above maps back on its own, and a scene
  // without clusters has awaited nothing yet. A readback queued last lets
  // it all land before the baseline, so every counter stays compared.
  await r.linearPixels(0,0,1,1)
  const committed=r.report()
  const frame=JSON.parse(committed)
  if(frame.debug!==0||frame.tick!==tick)throw Error('No committed frame at the requested tick')
  window.verifyProbe=()=>{
    const [sameTick,digest,recording,gameCamera,sceneCameras,sameLevel]=fingerprint().map((v,i)=>v===state[i])
    // Timestamp queries from earlier submissions can resolve while mapping
    // the diagnostic buffers. Compare every non-timing field of both reports.
    const timing=key=>key==='timing'||key==='timings'
    const stable=part=>JSON.stringify(part,(key,value)=>timing(key)?undefined:value)
    const now=JSON.parse(r.report())
    window.probeChanged=Object.keys({...frame,...now}).filter(key=>!timing(key)&&stable(frame[key])!==stable(now[key]))
    return {sameTick,digest,recording,gameCamera,sceneCameras,sameLevel,presentation:!window.probeChanged.length}
  }
  const labels={...meta.labels}
  const subject=(entity,part)=>{
    if(!entity)return null
    if(part)throw Error('This object does not have selectable parts')
    const low=Number(Object.keys(labels).find(k=>labels[k]===entity)??(/^[0-9]+$/.test(entity)?entity:0))
    if(!Number.isInteger(low)||low<=0||low>0xffffff)throw Error('No object tag for '+entity)
    return {entity,part:null,low,high:low,cloth:false}
  }
  const {simulation,integrity,seed,seat}=JSON.parse(state[2])
  return {camera,tick,shot:shot??null,subject:subject(args.entity,args.part),labels,frame,refinement,materialTable:meta.materials??[],
    replay:{simulation,integrity,seed,seat,digest:state[1],gameCamera:JSON.parse(state[3]),scene:header().scene},
    sampling:{previousTick:cut?tick:previous,previousCamera:cut?camera:before,levelCut:cut,
      warmup:args.warmup,residency:held.size?'selected detail pages withheld before presentation':'all pages and profile material maps requested before presentation',
      delayPages:[...held],virtualTiles:tiles,
      temporal:'one held camera warmup followed by a committed frame without jitter',alpha}}
}

async function collect({page,output,args,report},isolate,budget) {
  const {low=0,high=0,cloth=false}=report.subject??{}
  const scope=isolate?'isolated':'context'
  const opts={low,high,cloth,isolate,passes:args.passes,overlays:isolate?[]:args.overlays,
    navigation:args.navigation,groundY:args.groundY,xray:args.xray,
    ...(args.shadowHighlight&&!isolate&&{shadowHighlight:args.shadowHighlight})}
  const {sizes,result}=await page.evaluate(async options=>{
    window.probeData=await r.diagnosticFrame(g,JSON.stringify(options))
    const sizes={}
    for(const [key,data] of Object.entries(probeData))if(key!=='report')sizes[key]=data.byteLength
    return {sizes,result:JSON.parse(probeData.report)}
  },opts)
  const files={}
  for(const [key,n] of Object.entries(sizes)){
    if(!/^[A-Za-z]+$/.test(key)||!['sight',...opts.passes,...opts.overlays].includes(key))
      throw Error('Unknown readback key')
    if(!Number.isSafeInteger(n)||n<=0||(budget.remaining-=n)<0)throw Error('Readback budget exceeded')
    const name=scope+'-'+key+'.raw'
    const stream=fs.openSync(path.join(output,name),'wx')
    try{
      for(let offset=0;offset<n;offset+=524288){
        const end=Math.min(offset+524288,n)
        const encoded=await page.evaluate(({key,offset,end})=>{
          const a=probeData[key].subarray(offset,end)
          if(a.toBase64)return a.toBase64()
          let s=''
          for(let i=0;i<a.length;i+=16384)s+=String.fromCharCode(...a.subarray(i,i+16384))
          return btoa(s)
        },{key,offset,end})
        const bytes=Buffer.from(encoded,'base64')
        if(bytes.length!==end-offset||fs.writeSync(stream,bytes)!==bytes.length)throw Error('Incomplete buffer extraction')
      }
    }finally{fs.closeSync(stream)}
    files[key]={file:name,bytes:n}
  }
  await page.evaluate(()=>{delete window.probeData})
  const {frame,tick,width,height,matrix,inverse,drawGroups,drawDigest}=result
  const pairs={width:[width,report.viewport.width],height:[height,report.viewport.height],
    frame:[frame,report.frame.frame],tick:[tick,report.tick],matrix:[matrix,report.frame.matrix]}
  const apart=Object.entries(pairs).filter(([,[seen,kept]])=>JSON.stringify(seen)!==JSON.stringify(kept))
  if(apart.length)throw Error('Observation does not match the committed frame: '+
    apart.map(([name,[seen,kept]])=>`${name} ${JSON.stringify(seen)}, not ${JSON.stringify(kept)}`).join('; '))
  const signature={frame,tick,width,height,matrix,inverse,drawGroups,drawDigest}
  if(isolate){
    if(JSON.stringify(signature)!==JSON.stringify(report.presentation))throw Error('Isolated and context captures are not matched')
  }else{
    report.presentation=signature
    const {pose,physics,navigation,overlays,submissions}=result
    Object.assign(report,{pose,physics,navigation,overlays,submissions})
  }
  report.readbacks[scope]=files
}

export async function diagnose(ctx) {
  const {args,recording,recordingText,page,report,shots,folder,manifest,snap}=ctx
  report.layer='read-only WebGPU observation of a sealed replay'
  report.probeModule=createHash('sha256').update(fs.readFileSync(new URL(import.meta.url))).digest('hex')
  const data=await page.evaluate(prepare,{args,recording,recordingText,shots,folder,resources:Object.keys(manifest.files)})
  if(data.unavailable){report.reason=data.unavailable;return}
  if(data.ended!=null){
    report.tick=data.ended
    report.verdict='fail'
    report.reason='The run ended before the requested tick '+data.requested
    return
  }
  Object.assign(report,data,{readbacks:{}})
  await snap('presented')
  const budget={remaining:1024*1024*1024}
  await collect(ctx,false,budget)
  if(args.isolate)await collect(ctx,true,budget)
  report.unchanged=await page.evaluate(()=>verifyProbe())
  report.verdict=Object.values(report.unchanged).every(Boolean)?'pass':'fail'
  if(report.verdict==='fail'){
    const fields=await page.evaluate(()=>window.probeChanged)
    report.reason='Observation changed the presentation or replay state'+(fields.length?': '+fields.join(', '):'')
  }
}
