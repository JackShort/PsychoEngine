// No animation callback, wall-clock scheduling or screen capture.
import init,{Game,Renderer} from './player.js'
let g,r,settings,scene,wasm
const read=async (path,text=false)=>{
  const reply=await fetch(path,{mode:'same-origin',redirect:'error'})
  if(!reply.ok)throw Error('film media unavailable: '+path)
  return text?reply.text():new Uint8Array(await reply.arrayBuffer())
}
// A replay seek can jump over any number of clocks and both directions
// through a scene transition. Only the committed level may reach a draw.
let levels,active
async function catalog(){
  const authored=scene.game.play?.levels
  if(!authored)return
  if(r.filmLevelVersion?.()!==1)throw Error('rebuild the film player with level support')
  levels=JSON.parse(await read('levels.json',true))
  const prefixes=Object.values(levels.scenes)
  if(levels.version!==1||levels.initial!==authored.initial||levels.scenes[levels.initial]!==''||
    prefixes.length!==Object.keys(authored.scenes).length||new Set(prefixes).size!==prefixes.length||
    Object.keys(authored.scenes).some(id=>!Object.hasOwn(levels.scenes,id)||
      id!==levels.initial&&!/^levels\/[0-9a-f]{20}\/$/.test(levels.scenes[id])))
    throw Error('invalid film level catalog')
  const initial=JSON.parse(g.levelHeader())
  if(initial.scene!==levels.initial)throw Error('wrong initial level')
  active={level:initial.scene,levelSince:0,sky:!!initial.environment.sky?.asset}
}
async function finish(graph,prefix,sky){
  for(const m of graph.materials||[])
    r.materials(await read(prefix+'materials/'+m.slot+'-'+(m.detailEdge??512)+'.mat'))
  for(const p of graph.pages)
    if(p.id!==0)r.page(p.id,await read(prefix+'scenery/'+p.name+'.mesh'))
  const report=JSON.parse(r.report())
  if(sky&&!report.sky.resident)throw Error('missing environment')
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
  if(!Object.hasOwn(levels.scenes,level)||!Number.isInteger(levelSince)||levelSince>tick||
     status.id!==level||status.entered!==levelSince)throw Error('replay level mismatch at tick '+tick)
  if(active.level===level&&active.levelSince===levelSince)return false
  const prefix=levels.scenes[level]
  const header=JSON.parse(g.levelHeader())
  if(header.scene!==level)throw Error('stale presentation at tick '+tick)
  const sky=!!header.environment.sky?.asset
  const raw=await read(prefix+'scenery.json',true)
  const graph=JSON.parse(raw)
  const [base,coarse,panorama]=await Promise.all([
    read(prefix+'scenery/foundation.mesh'),
    graph.materials?.length?read(prefix+'materials/coarse.mat'):new Uint8Array(),
    sky?read(prefix+'world.sky'):new Uint8Array()
  ])
  const prepared=await r.prepareLevel(g,level,raw,base,coarse,panorama)
  r.commitLevel(g,prepared)
  active={level,levelSince,sky,...await finish(graph,prefix,sky)}
  return true
}
export async function send(bytes){
  const req=await fetch('readback',{method:'POST',body:bytes,mode:'same-origin',redirect:'error'})
  if(!req.ok)throw Error('readback failed: '+await req.text())
}
export async function start(config){
  settings=config
  const [world,orders,meta,base,runtime]=await Promise.all([
    read('world.json',true),read('orders.psbc'),read('scenery.json',true),
    read('scenery/foundation.mesh'),init()
  ])
  wasm=runtime
  const {width,height,shadows,recording,tickHashes}=config
  scene=JSON.parse(world)
  const graph=JSON.parse(meta)
  g=new Game(world,orders)
  const canvas=new OffscreenCanvas(width,height)
  const [human,horse]=await Promise.all(['human','horse'].map(kind=>
    graph.actors?.includes(kind)?read('actors/'+kind+'.act'):new Uint8Array()))
  r=await Renderer.connect(canvas,g,meta,base,human,horse,false,width,height,1)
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
  // Replay every tick, including ticks outside the shutter windows. Rendering
  // the same frame again never queues a second copy of an input.
  g.reset(recording.seed,recording.seat)
  for(const command of config.inputText??recording.inputs)
    g.command(typeof command==='string'?command:JSON.stringify(command))
  const cuts=[]
  for(let tick=0;tick<=recording.ticks;tick++){
    if(tick&&g.advance(1)!==tick)throw Error('unexpected take end at '+tick)
    if(tickHashes[tick]!==g.digest())throw Error('native / WebAssembly state mismatch at tick '+tick)
    if(levels){
      const {id:level,entered}=JSON.parse(g.levelStatus())
      if(cuts.at(-1)?.tick!==entered){
        const expected=config.levels?.[cuts.length]
        if(entered!==tick||expected?.tick!==tick||expected?.level!==level||!Object.hasOwn(levels.scenes,level))
          throw Error('native / WebAssembly level mismatch at tick '+tick)
        cuts.push({tick,level})
      }
    }
    r.filmKey(g)
  }
  if(levels&&cuts.length!==config.levels.length)throw Error('incomplete replay levels')
  if(JSON.parse(g.save()).integrity!==recording.integrity)throw Error('input ledger hash mismatch')
  return {device:report.device,verifiedTicks:tickHashes.length,finalState:g.digest(),
    width,height,...residency,...(levels?{levels:cuts}:{}),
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
export async function plane({channel,debug,samples,previous,warmup,measure}){
  const {width,height,tileSize,rays,tickHashes}=settings
  const start=performance.now()
  let n=0,weight=0,draws=0,firstLight,lastLight
  const visits=[]
  const partial=new Map()
  const draw=async(sample,reset,audit=false)=>{
    const {tick,camera}=sample
    const changed=await seek(sample)
    if(levels){
      if(changed&&!reset)throw Error('replay level crossed without a camera cut')
      if(visits.at(-1)?.levelSince!==active.levelSince)visits.push({...active,tick})
    }
    const options={...camera,clearGi:reset,cut:reset,scale:1,jitter:false,gi:0,rays,debug,audit}
    if(!r.draw(g,JSON.stringify(options)))throw Error('GPU sample lost at tick '+tick)
    draws++
  }
  for(const sample of samples){
    if(settings.delayMs)await new Promise(resolve=>setTimeout(resolve,settings.delayMs))
    let cold=sample.reset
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
    if((n&7)===0)await r.filmPixels(0,1)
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
  delete report.cast.actors
  delete report.cast.humanRig
  delete report.cast.horseRig
  return {samples:n,draws,...(levels?{visits}:{}),seconds:(performance.now()-start)/1000,
    lighting:report.lighting,irradiance:{initial:firstLight,resolved:lastLight},
    ...(samples.at(-1).camera.filmLights?.length?{lastSampleLights:{
      tick:samples.at(-1).tick,shot:samples.at(-1).shot,
      sources:report.localLights,shadows:report.localShadows
    }}:{}),
    cast:report.cast,effects:report.effects,visibility:JSON.parse(visibility),
    wasmBytes:wasm.memory.buffer.byteLength,gpuBytes:report.memoryEstimate}
}
export async function mix(input){
  const {soundtrack}=await import('./mix.mjs')
  return soundtrack(input,scene.game.play?.audio,settings.build,send,scene.game.play?.plugins)
}

// Draw the full depth-tested ID buffer, then isolate each requested object
// group with the same camera and coverage shader. Union each group before
// comparing depths, so an actor overlapping their own mount counts once.
export async function masks({camera:sample,tags}){
  const {camera}=sample
  const {width,height,rays,tileSize}=settings
  await seek(sample)
  let draws=0
  const readIds=async(min,max)=>{
    const opts={...camera,clearGi:true,cut:true,scale:1,jitter:false,gi:0,rays,debug:4,mask:[min,max,0,0]}
    if(!r.draw(g,JSON.stringify(opts)))throw Error('lost mask sample')
    const ids=await r.objectIds()
    if(ids.length!==width*height)throw Error('incomplete ID buffer')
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
