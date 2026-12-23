// No animation callback, wall-clock scheduling or screen capture.
import init,* as player from './player.js'
import {pipelineBatch} from './pipelines.mjs'
const {Game,Renderer}=player
let g,r,settings,scene,wasm,tiles,settled,host
// Tell the worker that a step has finished, never that one has begun or been
// queued. Only this and written blocks extend its deadline after the replay.
const finished=()=>{window.filmStep().catch(()=>{})}
const read=async (path,text=false)=>{
  const reply=await fetch(path,{mode:'same-origin',redirect:'error'})
  if(!reply.ok)throw Error('film media unavailable: '+path)
  return text?reply.text():new Uint8Array(await reply.arrayBuffer())
}
// A replay seek can jump over any number of clocks and both directions
// through a scene transition. Only the committed level may reach a draw.
let levels,active,finishCells
function named(id){
  // A streamed world also opens cells that no scene names, as `c20_0_0`.
  return Object.hasOwn(finishCells?scene.game.play.levels.scenes:levels.scenes,id)||
    !!finishCells&&/^c-?\d+_-?\d+_-?\d+$/.test(id)
}
async function catalog(){
  const authored=scene.game.play?.levels
  if(!authored)return
  if(r.filmLevelVersion?.()!==1)throw Error('rebuild the film player with level support')
  levels=JSON.parse(await read('levels.json',true))
  const prefixes=Object.values(levels.scenes)
  if(levels.version!==1||levels.initial!==authored.initial||levels.scenes[levels.initial]!=='')
    throw Error('invalid film level catalog')
  if(authored.cells?.stream){
    const stream=levels.stream
    if(prefixes.length!==1||!stream||stream.size!==authored.cells.size||
       stream.named!==Object.keys(authored.cells.origins).length||stream.cells<stream.named||
       !Object.hasOwn(authored.scenes,levels.initial)||
       JSON.stringify(stream.initialCell)!==JSON.stringify(authored.cells.origins[levels.initial]))
      throw Error('invalid streamed film catalog')
    if(!r.cellWantsAt||!r.cellData)throw Error('rebuild the film player with streamed level support')
    finishCells=(await import('./levels.mjs')).finishCellFrame
  }else if(levels.stream||
    prefixes.length!==Object.keys(authored.scenes).length||new Set(prefixes).size!==prefixes.length||
    Object.keys(authored.scenes).some(id=>!Object.hasOwn(levels.scenes,id)||
      id!==levels.initial&&!/^levels\/[0-9a-f]{20}\/$/.test(levels.scenes[id])))
    throw Error('invalid film level catalog')
  const initial=JSON.parse(g.levelHeader())
  if(initial.scene!==levels.initial)throw Error('wrong initial level')
  active={level:initial.scene,levelSince:0,sky:!!initial.environment.sky?.asset}
}
async function finish(graph,prefix,sky){
  if(graph.backgroundWidth){
    const {prepare_background}=await import('./player.js')
    const bytes=prepare_background(await read(prefix+'background.sky'))
    let offset=0
    do{offset=r.backgroundSlice(bytes,offset)}while(offset)
  }
  for(const m of graph.materials||[])
    r.materials(await read(prefix+'materials/'+m.slot+'-'+(m.detailEdge??512)+'.mat'))
  for(const p of graph.pages)
    if(p.id!==0)r.page(p.id,await read(prefix+'scenery/'+p.name+'.mesh'))
  const report=JSON.parse(r.report())
  if(sky&&!report.sky.resident)throw Error('missing environment')
  if(graph.backgroundWidth&&report.sky.background?.width!==graph.backgroundWidth)throw Error('missing sky background detail')
  if(report.geometry.resident.length!==graph.pages.length)throw Error('missing geometry')
  if(levels){
    const resident=r.residentMaterials()
    for(const m of graph.materials||[])if(!(resident[m.slot]>=(m.detailEdge??512)))
      throw Error('incomplete film materials')
  }
  return {geometryPages:graph.pages.length,materials:graph.materials?.length||0}
}
async function seek(sample){
  const {tick,level,levelSince}=sample
  if(g.tick()!==tick&&g.seek(tick)!==tick)throw Error('take unavailable at tick '+tick)
  if(settings.tickHashes[tick]!==g.digest())throw Error('seek mismatch at tick '+tick)
  if(!levels)return false
  const status=JSON.parse(g.levelStatus())
  if(!named(level)||!Number.isInteger(levelSince)||levelSince>tick||
     status.id!==level||status.entered!==levelSince)throw Error('replay level mismatch at tick '+tick)
  if(finishCells&&sample.camera)await finishCells(r,g,sample.camera.eye,read)
  if(active.level===level&&active.levelSince===levelSince)return false
  const prefix=levels.scenes[level]
  const header=JSON.parse(g.levelHeader())
  if(header.scene!==level)throw Error('stale presentation at tick '+tick)
  const sky=!!header.environment.sky?.asset
  if(finishCells){
    // A new named region is a cut in the replay, but its root resources
    // are shared. Never replace the shell or retain old history across it.
    cache=undefined
    active={...active,level,levelSince,sky}
    return true
  }
  const raw=await read(prefix+'scenery.json',true)
  const graph=JSON.parse(raw)
  const [base,coarse,panorama]=await Promise.all([
    read(prefix+'scenery/foundation.mesh'),
    graph.materials?.length?read(prefix+'materials/coarse.mat'):new Uint8Array(),
    sky?read(prefix+'world.sky'):new Uint8Array()
  ])
  const prepared=await r.prepareLevel(g,level,raw,base,coarse,panorama)
  r.commitLevel(g,prepared)
  cache=undefined
  active={level,levelSince,sky,...await finish(graph,prefix,sky)}
  return true
}
export async function send(bytes){
  // As a blob, or the browser copies every stripe to its automation as text.
  const req=await fetch('readback',{method:'POST',body:new Blob([bytes]),mode:'same-origin',redirect:'error'})
  if(!req.ok)throw Error('readback failed: '+await req.text())
}
export async function start(config,onVerified){
  settings=config
  timeline=config.pluginHistory
  cache=run=undefined
  paths.clear()
  workerSteps=0
  module??=await WebAssembly.compileStreaming(fetch('player_bg.wasm'))
  const [world,orders,meta,base,runtime]=await Promise.all([
    read('world.json',true),read('orders.psbc'),read('scenery.json',true),
    read('scenery/foundation.mesh'),init({module_or_path:module})
  ])
  wasm=runtime
  const {width,height,shadows,recording,tickHashes}=config
  scene=JSON.parse(world)
  const graph=JSON.parse(meta)
  levels=active=finishCells=undefined
  const files=scene.game.play?.levels?.cells?.stream?JSON.parse(await read('manifest.json',true)).files:null
  g=files?.['navigation.tiles']?Game.with_navigation(world,orders,await read('navigation.tiles')):new Game(world,orders)
  const canvas=new OffscreenCanvas(width,height)
  r=await Renderer.connect(canvas,g,meta,base,false,width,height,1,
    undefined,undefined,undefined,'{"wholeTextures":true}',pipelineBatch())
  tiles=window.tileStream(r,decodePage,read,{whole:true,served:finished,limit:256*1024*1024})
  settled=host=undefined
  await catalog()
  const sky=active?.sky??!!scene.game.environment.sky?.asset
  if(sky)r.sky(await read('world.sky'))
  if(graph.materials?.length)r.materials(await read('materials/coarse.mat'))
  const residency=await finish(graph,'',sky)
  if(active)Object.assign(active,residency)
  if(typeof r.filmStart!=='function')throw Error('build a WebGPU client with offline film support')
  r.filmStart(shadows)
  if(timeline&&(r.filmHistoryVersion?.()!==1||timeline.version!==1||
      timeline.cameras.length!==timeline.ticks||timeline.ticks>tickHashes.length))
    throw Error('rebuild with a matching plugin history timeline')
  const report=JSON.parse(r.report())
  if(report.internal.some((n,i)=>n!==[width,height,width,height][i]))throw Error('requested resolution unavailable')
  // Replay every tick, including ticks outside the shutter windows. Rendering
  // the same frame again never queues a second copy of an input.
  g.reset(recording.seed,recording.seat)
  for(const command of config.inputText??recording.inputs)
    g.command(typeof command==='string'?command:JSON.stringify(command))
  const cuts=[]
  for(let tick=0;tick<=recording.ticks;tick++){
    if(tick&&g.advance(1)!==tick)throw Error('unexpected take end at '+tick)
    const digest=g.digest()
    if(tickHashes[tick]!==digest)throw Error('native / WebAssembly state mismatch at tick '+tick)
    if(levels){
      const {id:level,entered}=JSON.parse(g.levelStatus())
      if(cuts.at(-1)?.tick!==entered){
        const expected=config.levels?.[cuts.length]
        if(entered!==tick||expected?.tick!==tick||expected?.level!==level||!named(level))
          throw Error('native / WebAssembly level mismatch at tick '+tick)
        cuts.push({tick,level})
      }
    }
    // Return to the browser event loop during long takes. Only a committed
    // tick that passed both the state and scene checks can extend the wait.
    if(onVerified&&tick>0&&(tick%120===0||tick===recording.ticks))
      await onVerified(tick,digest)
  }
  if(levels&&cuts.length!==config.levels.length)throw Error('incomplete replay levels')
  if(JSON.parse(g.save()).integrity!==recording.integrity)throw Error('input ledger hash mismatch')
  return {device:report.device,verifiedTicks:tickHashes.length,finalState:g.digest(),
    width,height,...residency,...(levels?{levels:cuts}:{}),
    ...(timeline?{pluginHistory:{version:1,key:timeline.key,ticks:timeline.ticks}}:{}),
    actors:graph.actors||[],shadows,sky:report.sky,resources:report.allocations,
    wasmBytes:wasm.memory.buffer.byteLength,gpuBytes:JSON.parse(r.report()).memoryEstimate}
}
async function irradiance(){
  const probes=await r.probeField()
  let sum=0,n=0
  for(let i=0;i<probes.length;i+=36){
    if(probes[i+19]===0)continue
    sum+=.2126*probes[i]+.7152*probes[i+1]+.0722*probes[i+2];n++
  }
  if(!Number.isFinite(sum))throw Error('invalid irradiance field')
  return {valid:n,mean:n?sum/n:0}
}

// Mutable GPU storage is not part of an authoritative gameplay save. Build
// it once per canonical tick, then borrow immutable snapshots for samples.
// Do this before an entire exposure so a scene-dependent compute dispatch
// never overwrites the GI or motion pair of a presentation sample.
let timeline,cache,workerSteps=0
function historyReport(){
  return {version:1,key:timeline.key,ticks:0,sceneDraws:0,computeOnly:0,hits:0,saves:0,restores:0,
    copyBytes:0,peakBytes:0,seconds:0,levels:[]}
}
function historyTransfer(mode,tick,slot,report){
  if(mode==='save'){
    r.filmHistorySave(g,timeline.key,slot)
    cache.rows[slot]={tick,used:++cache.clock,anchor:cache.anchors.has(tick)}
    report.saves++
  }else{
    r.filmHistoryRestore(g,timeline.key,slot)
    cache.rows[slot].used=++cache.clock
    report.restores++
  }
  report.copyBytes+=cache.info.checkpointBytes
}
// A long reverse shot cannot afford a complete replay for every missing
// predecessor. With m free slots and d traversals the binomial schedule
// covers C(m+d,d)-1 ticks. Split off the shorter d-1 prefix now, retain
// its final tick, and use m-1 slots for the suffix. Keep sparse anchors
// for unrelated seeks and never evict a tick in the current exposure.
function historySplits(previous,goal,requested){
  const splits=new Set()
  if(goal-previous<2)return splits
  let start=previous, room=cache.info.slots-requested.size+1
  for(const row of cache.rows)
    if(!requested.has(row.tick)&&(row.tick<=previous||row.anchor))room--
  for(const tick of cache.anchors){
    if(tick<=previous||tick>=goal)continue
    start=Math.max(start,tick)
    if(!requested.has(tick))room--
  }
  while(room>1&&start+1<goal){
    let depth=0,size=1
    while(size<=goal-start){depth++;size=size*(room+depth)/depth}
    start+=size*depth/(room+depth)
    splits.add(start)
    room--
  }
  return splits
}
async function historyPrepare(group,report){
  const started=performance.now()
  const first=group[0], from=first.levelSince??0
  if(!cache||cache.info.from!==from){
    await seek(first)
    const info=JSON.parse(r.filmHistoryStart(g,timeline.key))
    if(info.version!==1||info.key!==timeline.key||info.from!==from)
      throw Error('stale GPU history worker')
    // Spread at most a quarter of the slots over this level visit. A long
    // backward seek can start near its destination instead of at tick zero.
    const anchors=new Set(),count=Math.floor(info.slots/4)
    const end=settings.levels?.find(row=>row.tick>from)?.tick??timeline.ticks
    for(let i=1;i<=count;i++)anchors.add(from+Math.floor((end-from)*i/(count+1)))
    cache={info,rows:[],clock:0,anchors}
  }
  const {info,rows}=cache
  if(!report.levels.some(v=>v.from===from))report.levels.push({...info,level:first.level??null})
  if(!info.resources)return
  const requested=new Set(group.map(s=>s.tick))
  if(requested.size>info.slots)
    throw Error('exposure needs '+requested.size+' GPU history slots, only '+info.slots+' fit. Shorten the shutter or reduce mutable storage')
  const rowAt=tick=>{
    const row=timeline.cameras[tick]
    if(!row||row.tick!==tick||row.level!==first.level||(row.levelSince??0)!==from)
      throw Error('wrong scene for GPU history at tick '+tick)
    return row
  }
  const slotFor=tick=>rows.findIndex(v=>v.tick===tick)
  const save=(tick,goal)=>{
    // Keep this exposure pinned. Other slots retain both recent samples
    // and occasional earlier anchors for reverse playback and revisits.
    let slot=rows.length
    if(slot>=info.slots){
      slot=-1
      const rank=row=>(row.anchor?2:0)+(row.tick<=goal?1:0)
      for(const [i,v] of rows.entries()){
        if(requested.has(v.tick))continue
        if(slot<0||rank(v)<rank(rows[slot])||(rank(v)===rank(rows[slot])&&v.used<rows[slot].used))slot=i
      }
    }
    if(slot<0)throw Error('no free film history slot')
    historyTransfer('save',tick,slot,report)
  }
  let cursor=-1
  for(const tick of [...requested].sort((a,b)=>a-b)){
    rowAt(tick)
    if(slotFor(tick)>=0){report.hits++;continue}
    let previous=from-1
    for(const row of rows)if(row.tick<tick)previous=Math.max(previous,row.tick)
    if(previous>=from&&previous!==cursor){
      await seek(rowAt(previous))
      historyTransfer('restore',previous,slotFor(previous),report)
    }
    const splits=historySplits(previous,tick,requested)
    for(let t=previous+1;t<=tick;t++){
      if(++workerSteps>timeline.maxSteps)
        throw Error('film plugin history exceeded '+timeline.maxSteps+' canonical updates in one worker. Split the take or shorten reverse shots')
      const row=rowAt(t)
      await seek(row)
      r.filmHistoryStep(g,timeline.key,JSON.stringify({...row.camera,cut:true,clearGi:true,
        scale:1,jitter:false,gi:0,rays:timeline.rays,debug:0,audit:false}),row.cut)
      report.ticks++
      if(info.sceneDraw)report.sceneDraws++;else report.computeOnly++
      cursor=t
      if(t===tick||cache.anchors.has(t)||splits.has(t))save(t,tick)
      if((workerSteps&7)===0){await r.filmPixels(0,1);finished()}
    }
  }
  report.peakBytes=Math.max(report.peakBytes,rows.length*info.checkpointBytes)
  if(cursor>=0)await r.filmPixels(0,1)
  report.seconds+=(performance.now()-started)/1000
}
function historyUse(sample,report){
  if(!cache||cache.info.from!==(sample.levelSince??0))throw Error('film history level changed')
  if(!cache.info.resources)return
  const slot=cache.rows.findIndex(v=>v.tick===sample.tick)
  if(slot<0)throw Error('missing canonical GPU checkpoint at tick '+sample.tick)
  const started=performance.now()
  historyTransfer('restore',sample.tick,slot,report)
  report.seconds+=(performance.now()-started)/1000
}

// Cloth, hair, ribbons and the droplets that particles leave depend on where
// they have been. Before an exposure, take them from rest through the ticks
// that lead there. Every draw then goes on from the tick before its own, so a
// picture never depends on the frame before it or on a resumed worker.
let run
const paths=new Map()
async function simulate(group,message,report){
  await seek(group[0])
  run=undefined
  if(!r.filmSimulates?.())return true
  for(const {run,first,rows} of message.leads??[]){
    const path=paths.get(run.join())??[]
    if(path.length<first-run[1])return false
    if(rows.length)path.splice(first-run[1],Infinity,...rows)
    paths.set(run.join(),path)
  }
  const lead=message.leads?.find(row=>row.shot===group[0].shot)??message.leads?.[0]
  // The caller sends them and asks again.
  if(!lead)return false
  const started=performance.now()
  const [shot,from]=run=lead.run
  const path=paths.get(run.join())
  const goals=[...new Set(group.map(sample=>sample.tick-1))].filter(tick=>tick>=from).sort((a,b)=>a-b)
  const starts=r.filmSimulationOpen(shot,from,Uint32Array.from(goals))
  for(const [i,goal] of goals.entries())
    for(let tick=starts[i]+1;tick<=goal;tick++){
      const row=path[tick-from]
      if(row?.tick!==tick)throw Error('no way through tick '+tick)
      await seek(row)
      r.filmSimulationStep(g,JSON.stringify({...row.camera,clearGi:true,cut:true,scale:1,jitter:false,gi:0,
        rays:settings.rays,debug:0,audit:false,filmRun:run}),tick===goal)
      // Bound the backlog.
      if((++report.ticks&15)===0){await r.filmPixels(0,1);finished()}
    }
  report.seconds+=(performance.now()-started)/1000
  return true
}

// Decoding a page takes far longer than finding or uploading its tiles, so it
// runs in the player's decode workers.
const decoders=[]
let module,jobs=0
function decodePage(bytes,mask,format){
  if(decoders.length<4){
    const worker=new Worker(new URL('./materials.mjs',import.meta.url),{type:'module'})
    const waiting=new Map()
    worker.onmessage=({data})=>{
      const job=waiting.get(data.id)
      waiting.delete(data.id)
      if(data.error)job.reject(Error(data.error));else job.resolve(data.tile)
    }
    worker.onerror=event=>{
      for(const job of waiting.values())job.reject(Error('texture page decoder failed: '+event.message))
      waiting.clear()
    }
    worker.postMessage({module})
    decoders.push({worker,waiting})
  }
  const id=++jobs,{worker,waiting}=decoders[id%decoders.length]
  return new Promise((resolve,reject)=>{
    waiting.set(id,{resolve,reject})
    worker.postMessage({id,bytes,virtual:{mask,format}},[bytes.buffer])
  })
}
// Load the virtual texture tiles that the samples between two cuts want, and
// show those alone. What an earlier frame left in the cache stays hidden, so a
// picture never depends on the frame before it or on a resumed worker. Finding
// the tiles takes one draw a sample that shades nothing, read back together.
async function loadTiles(group){
  // The next level may stream tiles where this one does not.
  await seek(group[0])
  if(!tiles.streams())return null
  // The passes of one frame share their samples, and nothing evicts between.
  const key=JSON.stringify(group.map(({tick,camera})=>[tick,camera]))
  if(settled?.key===key)return settled.report
  settled=undefined
  if(!r.filmTilesOpen)throw Error('This player cannot film virtual textures. Build the project again.')
  const prefix=levels&&!finishCells?levels.scenes[group[0].level]:''
  const scratch=timeline&&historyReport()
  const start=performance.now()
  let frames=0,pages=0
  r.filmTilesOpen()
  for(const sample of group){
    await seek(sample)
    if(scratch)historyUse(sample,scratch)
    if(!r.draw(g,JSON.stringify({...sample.camera,filmRun:run,tilesOnly:true,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays:settings.rays,debug:0,audit:false})))
      throw Error('GPU sample lost at tick '+sample.tick)
    r.filmTiles(!frames,++frames===group.length)
    // Bound the backlog even for long exposures.
    if((frames&7)===0){await r.filmPixels(0,1);finished()}
  }
  for(let n=0;;n++){
    const names=await tiles.serveTiles(prefix)
    finished()
    if(!names.length&&!JSON.parse(r.report()).virtualTexture.staged)break
    if(n===256)throw Error('unresolved texture tiles at tick '+group[0].tick)
    pages+=names.length
  }
  r.filmTilesShow()
  const {requestedTiles,blurredLayers}=JSON.parse(r.report()).virtualTexture
  settled={key,report:{frames,pages,tiles:requestedTiles,blurredLayers,settled:true,
    seconds:(performance.now()-start)/1000}}
  return settled.report
}

export async function plane(message){
  const {channel,debug,samples,previous,warmup,measure,pluginHistory}=message
  if(timeline?.key!==pluginHistory?.key)throw Error('mismatched plane history schedule')
  const history=timeline&&historyReport()
  const {width,height,tileSize,rays,tickHashes}=settings
  const start=performance.now()
  const simulation={ticks:0,seconds:0}
  let n=0,weight=0,draws=0,firstLight,lastLight
  const visits=[],virtualTiles=[]
  const partial=new Map()
  const draw=async(sample,reset,audit=false)=>{
    const {tick,camera}=sample
    const changed=await seek(sample)
    if(levels){
      if(changed&&!reset)throw Error('replay level crossed without a camera cut')
      if(visits.at(-1)?.levelSince!==active.levelSince)visits.push({...active,tick})
    }
    const options={...camera,filmRun:run,clearGi:reset,cut:reset,scale:1,jitter:false,gi:0,rays,debug,audit}
    if(history)historyUse(sample,history)
    if(!r.draw(g,JSON.stringify(options)))throw Error('GPU sample lost at tick '+tick)
    draws++
  }
  for(const sample of samples){
    if(settings.delayMs)await new Promise(resolve=>setTimeout(resolve,settings.delayMs))
    let cold=sample.reset
    if(n===0||cold){
      let end=n+1
      while(end<samples.length&&!samples[end].reset)end++
      const group=samples.slice(n,end)
      const poses=channel==='motion'&&previous?[...group,previous]:group
      if(history)await historyPrepare(poses,history)
      if(!await simulate(poses,message,simulation))return {lead:true}
      const report=await loadTiles(group)
      if(report)virtualTiles.push(report)
    }
    if(channel==='motion'&&previous){
      await draw(previous,true);cold=false
    }
    if(cold){
      for(let k=0;k<warmup;k++){
        await draw(sample,k===0)
        if(measure&&k===0)firstLight=await irradiance()
      }
      cold=warmup===0
    }
    await draw(sample,cold,measure&&n===samples.length-1)
    if(sample.camera.filmLights?.length){
      const names=r.filmPartialLights()
      if(names)for(const light of JSON.parse(names)){
        const key=JSON.stringify([sample.shot,light])
        const row=partial.get(key)||{shot:sample.shot,light,firstSample:n,count:0}
        row.count++
        partial.set(key,row)
      }
    }
    r.filmSample(sample.weight,n===0,channel==='motion')
    n++;weight+=sample.weight
    // Bound the backlog even for long exposures.
    if((n&7)===0){await r.filmPixels(0,1);finished()}
  }
  if(!n||Math.abs(weight-1)>.00001)throw Error('invalid shutter weights '+weight)
  if(measure)lastLight=await irradiance()
  const report=JSON.parse(r.report())
  if(partial.size)report.lighting.partialFixtureWarnings=[...partial.values()]
  if(report.geometry.visuals?.missingClips)throw Error("unresolved animation clip")
  if(report.geometry.requested?.length)throw Error('unresolved geometry during capture')
  const visibility=await r.gpuVisibility()
  if(JSON.parse(visibility).requestedMask)throw Error('unresolved fine geometry')
  for(let row=0;row<height;row+=tileSize){
    const rows=Math.min(tileSize,height-row)
    const bytes=await r.filmPixels(row,rows)
    if(bytes.byteLength!==width*rows*16)throw Error('incomplete stripe')
    await send(bytes)
  }
  return {samples:n,draws,...(levels?{visits}:{}),seconds:(performance.now()-start)/1000,
    ...(history?{pluginHistory:history}:{}),
    ...(run?{simulation}:{}),
    ...(virtualTiles.length?{virtualTiles}:{}),
    lighting:report.lighting,irradiance:{initial:firstLight,resolved:lastLight},
    ...(samples.at(-1).camera.filmLights?.length?{lastSampleLights:{
      tick:samples.at(-1).tick,shot:samples.at(-1).shot,
      sources:report.localLights,shadows:report.localShadows
    }}:{}),
    effects:report.effects,visibility:JSON.parse(visibility),
    wasmBytes:wasm.memory.buffer.byteLength,gpuBytes:report.memoryEstimate}
}
// The player's interface at a frame's own tick, over nothing. The scene draw
// before it gives its camera, and the depth that hides markers in the world.
export async function interface_(message){
  const {sample,options}=message
  const {width,height,rays,tileSize}=settings
  host??=await window.interfaceHost({r,g,read,world:scene,size:[width,height],options,audio:'./audio.mjs',
    presentation:JSON.parse(await read('manifest.json',true)).presentation})
  const history=timeline&&historyReport()
  if(history)await historyPrepare([sample],history)
  await host.advance(sample.tick,tick=>{
    if(g.seek(tick)!==tick||g.digest()!==settings.tickHashes[tick])throw Error('interface replay mismatch at tick '+tick)
  },()=>{finished();return new Promise(resolve=>setTimeout(resolve))})
  const simulation={ticks:0,seconds:0}
  if(!await simulate([sample],message,simulation))return {lead:true}
  await seek(sample)
  if(history)historyUse(sample,history)
  if(!r.draw(g,JSON.stringify({...sample.camera,filmRun:run,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays,debug:0,audit:false})))
    throw Error('GPU sample lost at tick '+sample.tick)
  const pixels=await host.pixels(sample.camera.alpha??1)
  for(let row=0;row<height;row+=tileSize)
    await send(pixels.subarray(row*width*4,Math.min(row+tileSize,height)*width*4))
  return {tick:sample.tick,...(run?{simulation}:{})}
}
export {interface_ as interface}
export async function mix(input){
  const {soundtrack}=await import('./mix.mjs')
  let heard=0
  return soundtrack(input,scene.game.play?.audio,settings.build,send,scene.game.play?.plugins,position=>{
    if(position>heard){heard=position;finished()}
  })
}

// Draw the full depth-tested ID buffer, then isolate each requested object
// group with the same camera and coverage shader. Union each group before
// comparing depths, so an actor overlapping their own mount counts once.
export async function masks(message){
  const {camera:sample,tags}=message
  const {camera}=sample
  const {width,height,rays,tileSize}=settings
  const history=timeline&&historyReport()
  if(history)await historyPrepare([sample],history)
  if(!await simulate([sample],message,{ticks:0,seconds:0}))return {lead:true}
  await loadTiles([sample])
  await seek(sample)
  let draws=0
  const readIds=async(min,max)=>{
    const opts={...camera,filmRun:run,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays,debug:4,mask:[min,max,0,0]}
    if(history)historyUse(sample,history)
    if(!r.draw(g,JSON.stringify(opts)))throw Error('lost mask sample')
    const ids=await r.objectIds()
    if(ids.length!==width*height)throw Error('incomplete ID buffer')
    finished()
    if(JSON.parse(await r.gpuVisibility()).requestedMask)throw Error('unresolved mask geometry')
    draws++
    return ids
  }
  const full=await readIds(0,0)
  for(const list of tags){
    const ids=[...new Set(list)].sort((a,b)=>a-b)
    if(ids.some(v=>!Number.isInteger(v)||v<=0||v>0xffffff))throw Error('invalid object ID')
    const output=new Uint32Array(full.length)
    const group=new Set(ids)
    for(let n=0;n<ids.length;){
      const first=ids[n++]
      while(n<ids.length&&ids[n]===ids[n-1]+1)n++
      const last=ids[n-1]
      const isolated=await readIds(first,last)
      for(let i=0;i<output.length;i++){
        const v=isolated[i]
        if(!v)continue
        if(v<first||v>last)throw Error('mask isolation leaked object '+v)
        output[i]=group.has(full[i])?1:full[i]+2
      }
    }
    for(let start=0;start<output.length;start+=width*tileSize){
      await send(new Uint8Array(output.buffer,start*4,Math.min(width*tileSize,output.length-start)*4))
    }
  }
  return {masks:tags.length,draws,...(levels?{visit:active}:{}),...(history?{pluginHistory:history}:{})}
}
