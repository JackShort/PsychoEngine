// No animation callback, wall-clock scheduling or screen capture. Path-traced
// frames come from the native player: crates/desktop/src/preview_worker/film.rs
// does there what this does here. Keep the two in step.
import init,* as player from './player.js'
import {pipelineBatch} from './pipelines.mjs'
const {Game,Renderer}=player
let g,r,settings,scene,wasm,tiles,settled,host,opened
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
// Pages with models that only the cells of a streamed world place. Together they
// can be larger than the renderer's pool, so each frame loads what it shows.
let cellModels=new Map(),cellPrefix=''
async function finish(graph,prefix,sky){
  const owned=new Set((graph.visuals?.models||[]).filter(m=>m.page!=null).flatMap(m=>[m.page,m.detail?.page]))
  cellModels=new Map(graph.pages.filter(p=>owned.has(p.id)).map(p=>[p.id,p.name]))
  cellPrefix=prefix
  if(graph.backgroundWidth){
    const {prepare_background}=await import('./player.js')
    const bytes=prepare_background(await read(prefix+'background.sky'))
    let offset=0
    do{offset=r.backgroundSlice(bytes,offset)}while(offset)
  }
  await maps(graph.materials||[],prefix)
  for(const p of graph.pages)
    if(p.id!==0&&!cellModels.has(p.id))r.page(p.id,await read(prefix+'scenery/'+p.name+'.mesh'))
  const report=JSON.parse(r.report())
  if(sky&&!report.sky.resident)throw Error('missing environment')
  if(graph.backgroundWidth&&report.sky.background?.width!==graph.backgroundWidth)throw Error('missing sky background detail')
  if(report.geometry.resident.filter(id=>!cellModels.has(id)).length!==graph.pages.length-cellModels.size)throw Error('missing geometry')
  if(levels){
    const resident=r.residentMaterials()
    for(const m of graph.materials||[])if(!(resident[m.slot]>=(m.detailEdge??512)))
      throw Error('incomplete film materials')
  }
  return {geometryPages:graph.pages.length-cellModels.size,materials:graph.materials?.length||0}
}
// Decoding a map takes far longer than reading or uploading it, so that runs in the decode
// workers. The maps go to the renderer in their own order.
async function maps(materials,prefix){
  const waiting=[]
  // The player of an older build takes no decoded maps. Where the texture pool is too small for
  // all detail, the renderer picks the levels of an undecoded map itself.
  const ahead=!!r.filmMaterial&&!r.materialGoals().length
  const load=async m=>{
    const bytes=await read(prefix+'materials/'+m.slot+'-'+(m.detailEdge??512)+'.mat')
    return ahead?decode({bytes,format:r.virtualFormat()},[bytes.buffer]):bytes
  }
  for(let next=0;next<materials.length||waiting.length;){
    while(next<materials.length&&waiting.length<2*DECODERS){
      waiting.push(load(materials[next++]))
      // The one in turn tells of a failure.
      waiting.at(-1).catch(()=>{})
    }
    const bytes=await waiting.shift()
    if(ahead)r.filmMaterial(bytes);else r.materials(bytes)
  }
}
// Bring the game to `tick`, from the native state before it if that is much closer than
// what the game has. After one that does not lead to the take, none is used again. `seen`
// hears of the ticks on the way when the whole take has to be replayed. The digest of a
// large game takes several times as long as its tick, so what only passes through a tick
// does not `compare` it, and one that many exposures share is compared once. Nothing but
// `reach` and `replay` moves the game.
let states,compared
async function reach(tick,seen,compare=true){
  if(g.tick()!==tick)compared=undefined
  const arrive=()=>{
    if(g.tick()!==tick&&g.seek(tick)!==tick)throw Error('take unavailable at tick '+tick)
    if(!compare||compared===tick)return
    if(settings.tickHashes[tick]!==g.digest())throw Error('native / WebAssembly state mismatch at tick '+tick)
    compared=tick
  }
  if(!states)return arrive()
  const {every,count}=states
  const index=Math.min(Math.floor(tick/every),count)
  try{
    if(index*every-g.nearest(tick)>every/4)g.resume(await read('states/'+index))
    // A game that starts at a state has not been further yet, so it cannot seek ahead.
    if(g.tick()<tick)g.advance(tick-g.tick())
    arrive()
  }catch(error){
    console.warn('the film replays its whole take: '+(error?.message??error))
    states=undefined
    await replay(seen)
    arrive()
  }
}
function rewind(){
  const {recording,inputText}=settings
  compared=undefined
  g.reset(recording.seed,recording.seat)
  // Rendering the same frame again never queues a second copy of an input.
  for(const command of inputText??recording.inputs)
    g.command(typeof command==='string'?command:JSON.stringify(command))
}
// Replay and compare every tick, and return to the browser's event loop on the way.
async function replay(seen){
  const {recording:{ticks},tickHashes}=settings
  rewind()
  for(let tick=0;tick<=ticks;tick++){
    if(tick&&g.advance(1)!==tick)throw Error('unexpected take end at '+tick)
    const digest=g.digest()
    if(tickHashes[tick]!==digest)throw Error('native / WebAssembly state mismatch at tick '+tick)
    if(tick>0&&(tick%120===0||tick===ticks))
      await (seen?seen(tick,digest):(finished(),new Promise(resolve=>setTimeout(resolve))))
  }
}
async function seek(sample,compare){
  const {tick,level,levelSince}=sample
  await reach(tick,undefined,compare)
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
    // are shared. Never replace the shell.
    active={...active,level,levelSince,sky}
    return true
  }
  const raw=await read(prefix+'scenery.json',true)
  const graph=JSON.parse(raw)
  const [base,coarse,panorama]=await Promise.all([
    foundation(prefix,graph.pages),
    graph.materials?.length?read(prefix+'materials/coarse.mat'):new Uint8Array(),
    sky?read(prefix+'world.sky'):new Uint8Array()
  ])
  const prepared=await r.prepareLevel(g,level,raw,base,coarse,panorama)
  r.commitLevel(g,prepared)
  active={level,levelSince,sky,...await finish(graph,prefix,sky)}
  return true
}
export async function send(bytes,at){
  // As a blob, or the browser copies every stripe to its automation as text.
  const req=await fetch('readback'+(at===undefined?'':'?at='+at),{method:'POST',body:new Blob([bytes]),mode:'same-origin',redirect:'error'})
  if(!req.ok)throw Error('readback failed: '+await req.text())
}
// Load the build. The caller does so while it still replays the take.
export function open(config){
  opened=load(config)
  // `start` tells of a failure.
  opened.catch(()=>{})
}
// The renderer takes the files of a foundation one after the other.
const foundation=(prefix,pages)=>Promise.all(['foundation',...(pages[0]?.parts??[]).map(part=>part.name)]
  .map(name=>read(prefix+'scenery/'+name+'.mesh'))).then(async files=>new Uint8Array(await new Blob(files).arrayBuffer()))
async function load(config){
  settings=config
  run=undefined
  paths.clear()
  module??=await WebAssembly.compileStreaming(fetch('player_bg.wasm'))
  const list=read('scenery.json',true)
  const [world,orders,meta,base,runtime]=await Promise.all([
    read('world.json',true),read('orders.venom').catch(()=>read('orders.psbc')),list,
    list.then(text=>foundation('',JSON.parse(text).pages)),init({module_or_path:module})
  ])
  wasm=runtime
  const {width,height,shadows}=config
  scene=JSON.parse(world)
  const graph=JSON.parse(meta)
  levels=active=finishCells=undefined
  const manifest=JSON.parse(await read('manifest.json',true))
  const {files}=manifest
  g=files['navigation.tiles']?Game.with_navigation(world,orders,await read('navigation.tiles')):new Game(world,orders)
  // Typed projects ship their program separately from the order table. Bind
  // exactly the guest authenticated by the worker before replaying tick zero.
  const guest=manifest.gameWasm??(files['scripts/game.wasm']?'scripts/game.wasm':null)
  if(guest!==null){
    if(guest!=='scripts/game.wasm'||!files[guest]?.sha256)throw Error('missing sealed game program')
    if(typeof player.instantiateGameWasm!=='function'||typeof g.attachGameWasm!=='function')
      throw Error('rebuild the film player with typed script support')
    g.attachGameWasm(await player.instantiateGameWasm(await read(guest)))
  }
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
  const report=JSON.parse(r.report())
  if(report.internal.some((n,i)=>n!==[width,height,width,height][i]))throw Error('requested resolution unavailable')
  return {graph,report,residency}
}
export async function start(config,onVerified){
  const {graph,report,residency}=await opened
  Object.assign(settings,config)
  const {width,height,shadows,recording}=settings
  // The end of the take shows that this browser agrees with the native replay and its
  // states. Every sample then compares its own tick.
  states=config.states?.count?config.states:undefined
  if(states){rewind();await reach(recording.ticks,onVerified)}
  else await replay(onVerified)
  if(levels){
    const last=config.levels?.at(-1),{id:level,entered}=JSON.parse(g.levelStatus())
    if(last?.level!==level||last.tick!==entered||!config.levels.every(row=>named(row.level)))
      throw Error('native / WebAssembly level mismatch')
  }
  if(JSON.parse(g.save()).integrity!==recording.integrity)throw Error('input ledger hash mismatch')
  return {device:report.device,finalState:g.digest(),
    width,height,...residency,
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

// Cloth, hair, ribbons and the droplets that particles leave depend on where
// they have been. Before an exposure, take them from rest through the ticks
// that lead there. Every draw then goes on from the tick before its own, so a
// picture never depends on the frame before it or on a resumed worker.
let run
// The same for plugins that simulate on the GPU, such as fire and rough seas.
// They step by the same rows, but a draw goes on from the last one.
let past
const paths=new Map()
const onTheWay=camera=>({...camera,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays:settings.rays,debug:0,audit:false})
async function simulate(group,message,report){
  await seek(group[0])
  run=past=undefined
  const simulates=r.filmSimulates?.(),keeps=!message.debug&&r.filmHistory?.(g)
  // The worker sends no tick twice, so keep those that only a later pass needs.
  let whole=true
  for(const {run,first,rows} of message.leads??[]){
    const path=paths.get(run.join())??[]
    if(path.length<first-run[1]){whole=false;continue}
    if(rows.length)path.splice(first-run[1],Infinity,...rows)
    paths.set(run.join(),path)
  }
  const lead=message.leads?.find(row=>row.shot===group[0].shot)??message.leads?.[0]
  // The caller sends them and asks again.
  if(!simulates&&!keeps)return true
  if(!lead||!whole)return false
  if(keeps)past={run:lead.run,report}
  if(!simulates)return true
  const started=performance.now()
  const [shot,from]=run=lead.run
  const path=paths.get(run.join())
  const known=states
  const goals=[...new Set(group.map(sample=>sample.tick-1))].filter(tick=>tick>=from).sort((a,b)=>a-b)
  const starts=r.filmSimulationOpen(shot,from,Uint32Array.from(goals),false)
  for(const [i,goal] of goals.entries())
    for(let tick=starts[i]+1;tick<=goal;tick++){
      const row=path[tick-from]
      if(row?.tick!==tick)throw Error('no way through tick '+tick)
      // The renderer holds the simulation at a goal and every 64 ticks. If a state turns
      // out wrong there, so were the ticks before. Go on from what it held until then.
      await seek(row,tick===goal||(tick-from)%64===0)
      if(known&&!states)return simulate(group,message,report)
      r.filmSimulationStep(g,JSON.stringify({...onTheWay(row.camera),filmRun:run}),tick===goal)
      // Bound the backlog.
      if((++report.ticks&15)===0){await r.filmPixels(0,1);finished()}
    }
  report.seconds+=(performance.now()-started)/1000
  return true
}
// Bring the plugins to the tick before a draw, which steps the last one itself.
// The first draw of an exposure never goes on from another exposure.
async function follow(tick,afresh){
  if(!past)return
  const started=performance.now(),{run,report}=past,known=states
  const path=paths.get(run.join())
  for(let at=r.filmHistoryOpen(...run,tick,afresh)+1;at<tick;at++){
    const row=path[at-run[1]]
    if(row?.tick!==at)throw Error('no way through tick '+at)
    // As in `simulate`.
    await seek(row,at===tick-1||(at-run[1])%64===0)
    if(known&&!states)return follow(tick,true)
    r.filmHistoryStep(g,JSON.stringify({...onTheWay(row.camera),filmHistory:run}),at===tick-1)
    if((++report.ticks&15)===0){await r.filmPixels(0,1);finished()}
  }
  report.seconds+=(performance.now()-started)/1000
}

// Decoding a page takes far longer than finding or uploading its tiles, so it
// runs in the player's decode workers.
const decoders=[]
const DECODERS=Math.min(8,Math.max(2,navigator.hardwareConcurrency>>1))
let module,jobs=0
function decode(work,transfer){
  if(decoders.length<DECODERS){
    const worker=new Worker(new URL('./materials.mjs',import.meta.url),{type:'module'})
    const waiting=new Map()
    worker.onmessage=({data})=>{
      const job=waiting.get(data.id)
      waiting.delete(data.id)
      if(data.error)job.reject(Error(data.error));else job.resolve(data.tile)
    }
    worker.onerror=event=>{
      for(const job of waiting.values())job.reject(Error('texture decoder failed: '+event.message))
      waiting.clear()
    }
    worker.postMessage({module})
    decoders.push({worker,waiting})
  }
  const id=++jobs,{worker,waiting}=decoders[id%decoders.length]
  return new Promise((resolve,reject)=>{
    waiting.set(id,{resolve,reject})
    worker.postMessage({id,...work},transfer)
  })
}
const decodePage=(bytes,mask,format)=>decode({bytes,virtual:{mask,format}},[bytes.buffer])
const unshaded=camera=>JSON.stringify({...onTheWay(camera),filmRun:run,tilesOnly:true})
// Load the models around the camera of each sample, and those that pictures of
// distant models show. A draw that shades nothing finds out what is missing.
let modelsFor
async function loadModels(samples){
  if(!cellModels.size)return
  const key=JSON.stringify(samples.map(({tick,camera})=>[tick,camera]))
  if(modelsFor===key)return
  for(const sample of samples){
    await seek(sample)
    const refused=new Set()
    while(true){
      if(!r.draw(g,unshaded(sample.camera)))throw Error('GPU sample lost at tick '+sample.tick)
      const ids=[...r.requests()].filter(id=>cellModels.has(id)&&!refused.has(id))
      if(!ids.length)break
      for(const id of ids){
        r.page(id,await read(cellPrefix+'scenery/'+cellModels.get(id)+'.mesh'))
        if([...r.released()].includes(id))refused.add(id)
      }
      await r.filmPixels(0,1);finished()
    }
  }
  modelsFor=key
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
  const start=performance.now()
  let frames=0,pages=0
  r.filmTilesOpen()
  for(const sample of group){
    await seek(sample)
    if(!r.draw(g,unshaded(sample.camera)))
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
  const {channel,debug,samples,previous,warmup,measure}=message
  const {width,height,tileSize,rays,tickHashes}=settings
  const start=performance.now()
  const simulation={ticks:0,seconds:0}
  let n=0,weight=0,draws=0,firstLight,lastLight
  const visits=[],virtualTiles=[]
  const partial=new Map()
  const draw=async(sample,reset,audit=false)=>{
    const {tick,camera}=sample
    await follow(tick,reset)
    const changed=await seek(sample)
    if(levels){
      if(changed&&!reset)throw Error('replay level crossed without a camera cut')
      if(visits.at(-1)?.levelSince!==active.levelSince)visits.push({...active,tick})
    }
    const options={...camera,filmRun:run,filmHistory:past?.run,clearGi:reset,cut:reset,scale:1,jitter:false,gi:0,rays,debug,audit}
    if(!r.draw(g,JSON.stringify(options)))throw Error('GPU sample lost at tick '+tick)
    if(cellModels.size&&r.cellPages(g).length)
      throw Error('The models around the camera at tick '+tick+' need more memory than the geometry budget allows')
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
      if(!await simulate(poses,message,simulation))return {lead:true}
      await loadModels(poses)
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
  // Two stripes are on their way while the next is read back.
  const sent=[]
  for(let row=0;row<height;row+=tileSize){
    const rows=Math.min(tileSize,height-row)
    const bytes=await r.filmPixels(row,rows)
    if(bytes.byteLength!==width*rows*16)throw Error('incomplete stripe')
    if(sent.length===2)await sent.shift()
    sent.push(send(bytes,row*width*16))
    // Whoever waits for it hears of a failure.
    sent.at(-1).catch(()=>{})
  }
  await Promise.all(sent)
  return {samples:n,draws,...(levels?{visits}:{}),seconds:(performance.now()-start)/1000,
    ...(run||past?{simulation}:{}),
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
  await host.advance(sample.tick,tick=>reach(tick,undefined,false),()=>{finished();return new Promise(resolve=>setTimeout(resolve))})
  const simulation={ticks:0,seconds:0}
  if(!await simulate([sample],message,simulation))return {lead:true}
  await loadModels([sample])
  await follow(sample.tick,true)
  await seek(sample)
  if(!r.draw(g,JSON.stringify({...sample.camera,filmRun:run,filmHistory:past?.run,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays,debug:0,audit:false})))
    throw Error('GPU sample lost at tick '+sample.tick)
  const pixels=await host.pixels(sample.camera.alpha??1)
  for(let row=0;row<height;row+=tileSize)
    await send(pixels.subarray(row*width*4,Math.min(row+tileSize,height)*width*4))
  return {tick:sample.tick,...(run||past?{simulation}:{})}
}
export {interface_ as interface}
export async function mix(input){
  const {soundtrack}=await import('./mix.mjs')
  let heard=0
  return soundtrack(input,scene.game.play?.audio,settings.build,send,position=>{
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
  // Water and fire have no object, so their history does not matter here.
  if(!await simulate([sample],{...message,debug:4},{ticks:0,seconds:0}))return {lead:true}
  await loadModels([sample])
  await loadTiles([sample])
  await seek(sample)
  let draws=0
  const readIds=async(min,max)=>{
    const opts={...camera,filmRun:run,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays,debug:4,mask:[min,max,0,0]}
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
  return {masks:tags.length,draws,...(levels?{visit:active}:{})}
}
