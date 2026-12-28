// One local player per worker. No socket or authoring transport.
let Renderer, PlanarRenderer, pipelineBatch, compileLater, completing=null
let fixedProducts=true

const send = (type, data = {}, transfer = []) => postMessage({type, ...data}, transfer)
let g, renderer, output, wasm, source, manifest, scenery, base, width, height, resolveWidth, resolveHeight, quality, scale
// Optional host overrides forwarded to Renderer.connect, such as {textures:'astc'}.
let rendererOptions
let antiAliasing='tsr'
let timeline=null
let coarseMaterials, skyMap, materialRequests=[]
let controlKey=null, cutTick=-1, viewCutTick=-1, rttCutTick=-1, shownTick=-1, interfacePack=null, lastUiStatic=null, layout=null, remap={}
let levelCatalog=null,levelTerrain=null,levels=null,cellFeed=null,levelPrefix='',streamAbort=new AbortController(),rebuildLevel=false,levelHeld=false
let nextTile=0,program
let CameraController
let SoundProbe,occlusion=null
let armController=null, armFoundation=null, armActive=false

function discardArm(){
  armController?.free()
  armController=null
  armFoundation=null
  armActive=false
}
// Cameras of the game that were cut in a tick since the last picture and that
// no picture has shown, for frames that follow several ticks.
function missedCuts(){return JSON.parse(g.missed_cuts?.(shownTick)||'null')}
// One camera per local player when the game returns `views`, each with its
// screen area. A view's history restarts once per tick, like `camera.cut`.
function seatViews(data,sample,alpha,missed){
  // The planar renderer draws one camera.
  if(sample||data.camera||data.menu||!source.game.play||!g.game_views||!renderer.viewLayout)return []
  const views=JSON.parse(g.game_views(alpha,width,height))
  const fresh=viewCutTick!==g.tick()
  if(views.some(v=>v.cut)&&fresh)viewCutTick=g.tick()
  for(const [i,v] of views.entries()){
    v.fov=normal(v.fov*normal(data.fovScale??1,.6,1.5),5,155)
    if(data.reducedMotion)v.roll=0
    v.cut=v.cut&&fresh||!!missed?.views?.includes(i)
  }
  return views
}
function renderTargetViews(alpha,missed){
  if(!source.game.play||typeof g.game_render_targets!=='function'||!renderer.viewLayout)return null
  const rtt=JSON.parse(g.game_render_targets(alpha))
  const keys=Object.keys(rtt)
  if(!keys.length)return null
  const fresh=rttCutTick!==g.tick()
  if(fresh&&keys.some(k=>rtt[k].cut))rttCutTick=g.tick()
  for(const k of keys)rtt[k].cut=Boolean(rtt[k].cut)&&fresh||!!missed?.targets?.includes(k)
  return rtt
}
// Headset eyes for this frame, or null. The planar renderer draws one camera.
let stereoRefused=false,stereoCopy=null
function headset(data){
  if(!data.stereo)return null
  if(renderer.viewLayout)return data.stereo
  if(!stereoRefused)send('notice',{reason:'A headset needs the spatial renderer.'})
  stereoRefused=true
  return null
}
function copyEyes(){
  stereoCopy??=new OffscreenCanvas(output.width,output.height)
  if(stereoCopy.width!==output.width||stereoCopy.height!==output.height){stereoCopy.width=output.width;stereoCopy.height=output.height}
  stereoCopy.getContext('2d',{alpha:false}).drawImage(output,0,0)
  return stereoCopy.transferToImageBitmap()
}
function resolveArm(lens,opts,menu){
  if(!lens?.arm||menu){armActive=false;return}
  delete opts.arm
  const requested={...lens,fov:normal(lens.fov,5,155)}
  if(opts.clip!==undefined)requested.clip=opts.clip
  if(manifest.renderer==='planar'){
    armActive=false
    return {status:'unsupported',requested,reason:'A spring arm requires a spatial camera'}
  }
  try{
    const begin=now()
    if(armController&&armFoundation!==base)discardArm()
    const cold=!armController
    // The verified foundation is already resident. Never request detail
    // pages, extra modules, a physics tick or a renderer readback here.
    armController??=new CameraController(g,renderer,
        base.byteLength<=CameraController.foundationLimit()?base:new Uint8Array())
    armFoundation=base
    const report=JSON.parse(armController.solve(g,renderer,JSON.stringify(requested),
        opts.seconds,opts.cut||!armActive))
    armActive=true
    opts.eye=report.resolved.eye
    opts.fov=report.resolved.fov
    return {...report,requested,cold,cpuMs:now()-begin}
  }catch(e){
    armActive=false
    return {status:'unavailable',requested,reason:message(e)}
  }
}

// Workers that decode maps, each with the jobs it has. The second starts once
// the first is busy. Compact and Mobile keep to one.
const decoders=[]
function stopDecoder(decoder){
   decoder.worker.terminate()
   const i=decoders.indexOf(decoder)
   if(i>=0)decoders.splice(i,1)
}
function startDecoder(){
   const worker=new Worker(new URL('./materials.mjs',import.meta.url),{type:'module'})
   const decoder={worker,jobs:new Map(),bytes:0}
   decoders.push(decoder)
   worker.onmessage=({data})=>{
     const job=decoder.jobs.get(data.id)
     if(!job)return
     decoder.jobs.delete(data.id)
     if(data.error)job.reject(Error(data.error))
     else{decoder.bytes=data.bytes;job.resolve(data.tile)}
   }
   worker.onerror=event=>{
     for(const job of decoder.jobs.values())job.reject(Error('Material decode unavailable'))
     decoder.jobs.clear();stopDecoder(decoder)
     event.preventDefault()
   }
   try{worker.postMessage({module:program})}catch(e){stopDecoder(decoder);throw e}
   return decoder
}
// `virtual` asks for the tiles of a virtual page named by its mask, in the
// renderer's block format. Background and virtual work need the decoder.
// `edge` drops the levels finer than it from a material packet.
function maxDecoders(){
   return reduced()?1:Math.min(8,Math.max(2,(globalThis.navigator?.hardwareConcurrency||4)>>1))
}
function prepare(bytes,background=false,virtual=null,edge=undefined){
   let decoder=decoders.find(d=>!d.jobs.size)
   if(!decoder&&decoders.length<maxDecoders()){
      try{decoder=startDecoder()}
      catch(e){if(!decoders.length){if(background||virtual)throw e;return bytes}}
   }
   decoder??=decoders.reduce((a,b)=>b.jobs.size<a.jobs.size?b:a)
   return new Promise((resolve,reject)=>{
      const id=++nextTile
      decoder.jobs.set(id,{resolve,reject})
      decoder.worker.postMessage({id,bytes,background,virtual,edge,format:blockFormat()},[bytes.buffer])
   })
}
// Virtual material pages. The renderer names the pages its tile feedback
// wants, most urgent first, each with a mask of the tiles it lacks. Fetch at
// most `fetches` pages at once and decode `decodes()`, only the masked tiles. Recent
// compressed pages stay for a camera that turns back, up to `limit` bytes.
// A request that disappears before its turn is simply not served.
class VirtualPages{
  constructor({fetch,decode,limit=128*1024*1024,fetches=2,decodes=()=>1,idle=120}){
    Object.assign(this,{fetch,decode,limit,fetches,decodes,idleFrames:idle})
    this.cache=new Map();this.cached=0
    this.generation=0
    this.reset()
    this.stats={requested:0,fetched:0,fetchedBytes:0,decoded:0,decodeMs:0,hits:0,failed:0,applied:0,peakCached:0}
  }
  reset(){
    this.generation++
    this.pending=new Set();this.failed=new Set();this.ready=[]
    this.loading=0;this.decoding=0;this.idle=this.idleFrames
    this.cache.clear();this.cached=0
  }
  static file(slot,level,x,y){return 'materials/'+slot+'-v'+level+'-'+x+'-'+y+'.mat'}
  // Whether work is under way or was asked for recently.
  get busy(){return this.loading>0||this.decoding>0||this.ready.length>0||this.idle<this.idleFrames}
  pump(requests,format){
    this.idle=requests?.length?0:this.idle+1
    if(!requests)return
    const generation=this.generation
    for(let i=0;i+4<requests.length;i+=5){
      const [slot,level,x,y,mask]=requests.subarray?requests.subarray(i,i+5):requests.slice(i,i+5)
      const name=VirtualPages.file(slot,level,x,y)
      if(this.pending.has(name)||this.failed.has(name))continue
      const bytes=this.cache.get(name)
      if(bytes){
        if(this.decoding>=this.decodes())continue
        // Most recently used last.
        this.cache.delete(name);this.cache.set(name,bytes)
        this.stats.hits++
        this.pending.add(name);this.decoding++
        const start=performance.now()
        this.decode(bytes.slice(),mask,format).then(packet=>{
          if(generation!==this.generation)return
          this.stats.decoded++;this.stats.decodeMs+=performance.now()-start
          this.ready.push({slot,name,packet})
        },()=>{if(generation===this.generation){this.failed.add(name);this.pending.delete(name);this.stats.failed++}})
          .finally(()=>{if(generation===this.generation)this.decoding--})
      }else if(this.loading<this.fetches){
        this.pending.add(name);this.loading++;this.stats.requested++
        this.fetch(name).then(data=>{
          if(generation!==this.generation)return
          this.stats.fetched++;this.stats.fetchedBytes+=data.byteLength
          this.store(name,data)
        },()=>{if(generation===this.generation){this.failed.add(name);this.stats.failed++}})
          .finally(()=>{if(generation===this.generation){this.loading--;this.pending.delete(name)}})
      }
    }
  }
  store(name,data){
    this.cache.set(name,data);this.cached+=data.byteLength
    for(const [old,bytes] of this.cache){
      if(this.cached<=this.limit)break
      this.cache.delete(old);this.cached-=bytes.byteLength
    }
    this.stats.peakCached=Math.max(this.stats.peakCached,this.cached)
  }
  // The next decoded page, or null. Its name may be asked for again.
  take(){
    const item=this.ready.shift()
    if(!item)return null
    this.pending.delete(item.name)
    this.stats.applied++
    return item
  }
  report(){return {...this.stats,cachedBytes:this.cached,cachedPages:this.cache.size,limit:this.limit,
    loading:this.loading,decoding:this.decoding,ready:this.ready.length,failedPages:this.failed.size}}
}
// End of VirtualPages.
const virtualPages=new VirtualPages({
  fetch:name=>asset(levelPrefix+name,false,streamAbort.signal),
  // A decoder that cannot start rejects rather than throwing into the frame.
  decode:(bytes,mask,format)=>Promise.resolve().then(()=>prepare(bytes,false,{mask,format})),
  // After a jump of the camera many are wanted at once. One per decoder.
  fetches:8,decodes:()=>maxDecoders(),
})
// A save on its way to being the game. Without a state of this build it opens by a replay, which can
// take a minute. That goes on in slices between two messages, so pictures come and whoever turns back
// is heard. A tick is never cut. One with a state is there within the first slice.
class SaveOpening {
  constructor({begin,finish,tell,fail,later,first=50,slice=24}){
    Object.assign(this,{begin,finish,tell,fail,later,first,slice});this.replay=null
  }
  async start(request){
    this.leave()
    try{this.replay=this.begin(request)}catch(e){return this.fail(request,e)}
    return this.step(request,this.first)
  }
  async step(request,ms){
    const replay=this.replay
    try{
      if(!replay.advance(ms)){
        this.tell(request,replay.tick(),replay.ticks())
        this.later(()=>{if(this.replay===replay)return this.step(request,this.slice)})
        return
      }
    }catch(e){this.leave();return this.fail(request,e)}
    this.replay=null
    return this.finish(request,replay)
  }
  leave(){this.replay?.free();this.replay=null}
}
// End of SaveOpening.
const saveOpening=new SaveOpening({
  begin:data=>g.beginSave(data.record,data.state??new Uint8Array(),manifest.build),
  finish:openSave,
  tell:({request},tick,ticks)=>send('opening',{request,tick,ticks}),
  fail:({id,request},e)=>send('invalid',{id,request,reason:message(e)}),
  // A message to itself is quicker, but the page's messages could wait behind all of them.
  later:step=>setTimeout(()=>turn(step)),
})
// The game goes on with the run of a replay that is at its end.
async function openSave(data,replay){
  const {id,request}=data
  let mine=true
  try {
    let until
    await navigate(next=>{
      mine=false
      next.finishSave(replay)
      until=next.tick()
      if(data.rewind)next.seek(0)
    },()=>{
      if(data.interface&&interfacePack){
        const prior=renderer.interface_snapshot()
        try{renderer.interface_restore(data.interface);lastUiStatic=null}
        catch(e){renderer.interface_restore(prior);lastUiStatic=null;throw e}
      }
    })
    renderer?.seekTiles?.()
    hold=!renderer?.seekTiles||renderer.tilesFound()?null:{since:now(),draws:0}
    const nextId=data.restoredView?.external?JSON.parse(data.record).inputs.reduce((n,i)=>{
       const m=/^action-(\d+)$/.exec(i.id)
       return m?Math.max(n,Number(m[1])+1):n
    },1):undefined
    send('restored',{id,request,nextId,restoredView:data.restoredView?{...data.restoredView,until}:undefined})
  } catch(e) { send('invalid',{id,request,reason:message(e)}) }
  finally{if(mine)replay.free()}
}
let eventsIndex = 0, lastHud = -90, carry = 0, lastCommittedLook = [0, 0], mustRefresh = true, suspended = false
let opened = false // Whether `ready` was sent.
let recoveryCount = 0, lastLoss = -Infinity, activeLoads = 0, activePages = 0, loadGeneration = 0, backgroundRequest = false
// Slot and edge of the material maps among the active loads.
const reading = []
const held = new Set(), failed = new Set(), failedDetails = new Map(), complete = []
const now = () => performance.now()
const text = data => new TextDecoder().decode(data)
const message = e => String(e?.message || e)
const progress = (amount, caption) => send('load', {amount, caption})
const normal = (v, lo, hi) => Math.max(lo,Math.min(hi,Number(v)||0))

let explicitTransfer
let brotliDecoder
let kept=null // The store of an earlier visit, see keep.mjs.
function loadTransfer() {
  if (!manifest.files['transfer.mjs']) return null
  return (brotliDecoder ??= import('./transfer.mjs').then(m=>m.unpack,()=>null))
}
async function checked(name, bytes, pin) {
  if (bytes.byteLength !== pin.bytes) throw Error('Incomplete file • '+name)
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
  if ([...hash].map(n=>n.toString(16).padStart(2,'0')).join('') !== pin.sha256) throw Error('Content has changed • '+name)
}
// Prefer native streaming. Probe only files that already have a Brotli copy.
// Missing timing information leaves the original loader in charge.
function transferFor(world) {
  if (!manifest.files['transfer.mjs'] || !Object.values(manifest.files).some(f=>f.startup && f.brotli?.direct === 1)) return
  const glue = manifest.files['player.js']
  const url = new URL('./player.js',import.meta.url)
  const timing = performance.getEntriesByName?.(url.href)?.at(-1)
  const encoding = world?.headers.get('Content-Encoding')
  if (encoding === 'br' || timing?.contentEncoding === 'br') return
  if (!(world && manifest.files['world.json']?.brotli) &&
      !(glue?.brotli && timing && [glue.bytes,glue.transfer].includes(timing.encodedBodySize))) return
  return loadTransfer()
}
// `into` has the room for it already. Otherwise it gets room of its own.
async function bodyBytes(name, response, size, nearingEnd, into) {
  if (!Number.isSafeInteger(size) || size<=0 || size>512*1024*1024 || !response.body) throw Error('Invalid transfer • '+name)
  const bytes = into || new Uint8Array(size)
  // Where the browser can, one small room is filled again and again. Otherwise every step
  // leaves its bytes behind until the browser clears them away.
  let reader, room, written = 0
  try { reader = response.body.getReader({mode:'byob'}); room = new ArrayBuffer(262144) }
  catch { reader = response.body.getReader() }
  try {
    for (;;) {
      const {value,done} = room ? await reader.read(new Uint8Array(room)) : await reader.read()
      if (done) break
      if (value.byteLength > size-written) {
        await reader.cancel().catch(()=>{})
        throw Error('Oversized file • '+name)
      }
      bytes.set(value,written)
      written += value.byteLength
      if (room) room = value.buffer
      if (size-written <= 65536) nearingEnd?.()
    }
  } finally { reader.releaseLock() }
  if (written !== size) throw Error('Incomplete file • '+name)
  return bytes
}
// The bytes are in `into`, if it is given and they came unpacked.
async function asset(name, module = false, signal, pending, nearingEnd, into) {
  const file = manifest.files[name]
  if (!file) throw Error('Missing file in this build • '+name)
  const url = new URL(name, import.meta.url)
  if (url.origin !== self.location.origin) throw Error('Invalid content reference')
  const compressedOnly = file.brotli?.only === 1
  if (compressedOnly && file.brotli?.direct !== 1) throw Error('Unsupported compressed file • '+name)
  const decoder = compressedOnly ? loadTransfer() : explicitTransfer
  if (compressedOnly && !decoder) throw Error('Missing Brotli decoder • '+name)
  let direct = compressedOnly || (!!decoder && file.brotli?.direct === 1)
  const keep = !pending && kept
  let error
  for (let attempt = keep ? -1 : 0; attempt < 2; attempt++) {
    const sum = (direct ? file.brotli : file).sha256
    try {
      const early = !attempt && pending ? await pending : null
      if (early?.error) throw early.error
      const stored = attempt < 0 ? await keep.read(sum) : null
      signal?.throwIfAborted()
      if (attempt < 0 && !stored) continue
      const res = stored ?? early?.response ?? await fetch(direct ? url.href+'.br' : url, {cache:attempt ? 'reload':'default',signal})
      if (!res.ok) {
        // Some CDNs hide sidecars. Keep ordinary raw / gzip hosting usable.
        if (!compressedOnly && [403,404,406].includes(res.status)) direct = false
        throw Error('Could not load '+name+' ('+res.status+')')
      }
      const packed = direct && res.headers.get('Content-Encoding') !== 'br'
      if (!packed) nearingEnd?.()
      const compiled = module && !packed && WebAssembly.compileStreaming ? WebAssembly.compileStreaming(res.clone()).catch(()=>null) : null
      let bytes = packed ? await bodyBytes(name,res,file.brotli.bytes,nearingEnd) :
        into && res.body ? await bodyBytes(name,res,file.bytes,undefined,into) : await res.arrayBuffer()
      if (packed) {
        await checked(name+'.br',bytes,file.brotli)
        // A validly pinned but unsupported stream can still be read through
        // the canonical URL. Never bypass the original length or digest.
        try {
          const unpack = await decoder
          if (!unpack) throw Error('Missing Brotli decoder • '+name)
          bytes = unpack(bytes,file.bytes)
        } catch(e) { if (!compressedOnly) direct = false; throw e }
      }
      await checked(name,bytes,file)
      if (keep && !stored) keep.add(sum,res.url)
      if (module) return (await compiled) || WebAssembly.compile(bytes)
      return bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes)
    } catch(e) {
      nearingEnd?.(); if(signal?.aborted)throw e; error = e
      if (attempt < 0) keep.drop(sum)
    }
  }
  throw error
}

function nextGeneration(){
  stopReader(false)
  streamAbort.abort()
  streamAbort=new AbortController()
  // Discard partial detail alongside completed jobs. Its GPU upload state
  // belongs to the previous material set and is never inherited.
  for(const item of complete)item.decode?.free()
  complete.length=0
  backgroundRequest=false
  virtualPages.reset()
  return ++loadGeneration
}
function selectLevel(game){
  const header=JSON.parse(game.levelHeader())
  source.scene={...source.scene,scene:header.scene,entities:header.ids.map(id=>levelCatalog.get(id))}
  // A streamed world's shell has no ground. The cell renderer draws it.
  const terrain=levels?.index.stream?{...levelTerrain,form:'void'}:source.game.play.levels.scenes[header.scene]?.terrain??levelTerrain
  source.game={...source.game,scene:header.scene,terrain,environment:header.environment}
}
// `kept` says that the renderer kept what it had loaded, as this is another
// place in the same streamed world. What is on its way goes on too.
function publishLevel(bundle,game,kept=false){
  discardArm()
  if(bundle){
    selectLevel(game)
    // Keep the interface's named lens list in step with resident scenery.
    send('levelCameras',{cameras:source.scene.entities.filter(e=>e.components.Camera).map(e=>({
      id:e.id,eye:e.components.Transform.translation,...e.components.Camera
    }))})
    if(!kept){
      nextGeneration()
      held.clear();held.add(0);failed.clear();if(typeof failedDetails!=='undefined')failedDetails.clear()
      levelPrefix=bundle.prefix
      scenery=bundle.scenery
      base=bundle.base
      coarseMaterials=bundle.materials
      skyMap=bundle.sky
      queueMaterials(renderer.residentMaterials?.())
    }
  }
  mustRefresh=true;rebuildLevel=true;levelHeld=false;cutTick=-1;viewCutTick=-1;rttCutTick=-1;shownTick=-1;controlKey=null
}
async function navigate(mutate,beforeCommit){
  if(levels)g=await levels.navigate(g,renderer,mutate,beforeCommit)
  else if(beforeCommit){
     const next=g.navigationCopy()
     try{mutate(next);beforeCommit()}catch(e){next.free();throw e}
     g.free();g=next
  }else mutate(g)
  // Only successful navigation replaces the current sequence.
  if(timeline){g.sequence_clear();timeline=null}
  changed()
}
// The device of the newest connection: `lost` says why it stopped, and `since`
// when. Null until there is a device.
let graphics=null
// Whether this page has been offered an adapter.
let adapterSeen=false
// How long a device's loss may take to be reported after a call that failed
// because of it, and a connection may take to give up after that report.
const lossDelay=1000,giveUp=5000
// Longer than a first visit takes. The loading screen then says what it waits
// for, as the desktop player's title does. A driver may also never return.
const slowConnect=60000
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms))
// After a restore the picture before it stays on screen until the texture tiles
// of the new view are here, at most `holdMs`. In a game just opened, up to
// `compileMs` go first to the pipelines that ask for them. Play stands still.
const holdMs=400,compileMs=2000
let hold=null,restored=null
// Chrome throws from createBuffer when the GPU process has died and the buffer
// should start out mapped. The renderer cannot catch that, and it would stop
// the game's wasm instance for good. Give it memory of its own and a buffer on
// the dead device, so that it goes on until it sees the loss.
function watchDevices(adapter=self.GPUAdapter?.prototype,device=self.GPUDevice?.prototype){
  if(!adapter||!device)return
  const request=adapter.requestDevice,create=device.createBuffer
  adapter.requestDevice=async function(...args){
    adapterSeen=true
    const made=await request.apply(this,args),state={device:made,lost:null,since:0,failed:false}
    made.lost.then(info=>{state.lost=`${info.reason} ${info.message}`;state.since=now()})
    return (graphics=state).device
  }
  device.createBuffer=function(desc){
    try{return create.call(this,desc)}
    catch(e){
      if(!desc.mappedAtCreation)throw e
      const buffer=create.call(this,{label:desc.label,size:desc.size,usage:desc.usage})
      buffer.getMappedRange=(offset=0,size=desc.size-offset)=>new ArrayBuffer(size)
      buffer.unmap=()=>{}
      if(graphics?.device===this)graphics.failed=true
      // Out of memory on a device that works is still the end.
      Promise.race([this.lost,pause(lossDelay)]).then(info=>{if(!info)setTimeout(()=>{throw e})})
      return buffer
    }
  }
}
// Create a renderer. A device that is lost meanwhile rejects as `device_lost`,
// whatever the first call to fail said. Only a connection that has ended may
// be followed by another, so one that goes on without its device is `final`.
async function createRenderer(){
  graphics=null
  const batch=pipelineBatch(),begin=now()
  let watch,report=slowConnect,said
  const stuck=new Promise((_,reject)=>{
    watch=setInterval(()=>{
      if(graphics?.lost&&now()-graphics.since>=giveUp)reject(Object.assign(Error('device_lost: '+graphics.lost),{final:true}))
      const age=now()-begin
      if(age<slowConnect||opened)return
      const {ready,total,waiting}=batch?.progress()??{ready:0,total:0,waiting:[]}
      const caption=waiting.length?`Still compiling shaders (${ready} of ${total}). A first visit can take several minutes.`:
        total?'Still preparing the graphics.':'Still waiting for the graphics processor.'
      if(caption!==said)send('load',{amount:.66,caption:said=caption,slow:true})
      if(age>=report){
        report=age*2
        console.warn(`${caption} ${Math.round(age/1000)} s so far.${waiting.length?' Not compiled: '+waiting.join(', '):''}`)
      }
    },1000)
  })
  try{
    const next=await Promise.race([stuck,manifest.renderer==='planar'?
      PlanarRenderer.connect(output,reduced(),width,height):
      Renderer.connect(output,g,JSON.stringify(scenery),base,reduced(),width,height,scale,fixedProducts,resolveWidth,resolveHeight,connectOptions(),batch)])
    if(graphics?.failed&&!graphics.lost)await Promise.race([graphics.device.lost,pause(lossDelay)])
    if(!graphics?.lost)return next
    next.free()
    throw Error('device_lost: '+graphics.lost)
  }catch(e){
    // Without a device the GPU process may have died before it could give one.
    if(!graphics)throw Object.assign(Error(message(e)),{unavailable:true})
    if(!graphics.lost)await Promise.race([graphics.device.lost,pause(lossDelay)])
    if(!graphics.lost||e?.final)throw e
    throw Error('device_lost: '+graphics.lost)
  }finally{
    clearInterval(watch)
    // An attempt that failed half way must not keep the device's own calls.
    batch?.finish()
    if(said)send('load',{amount:.66,caption:'Preparing lighting',slow:false})
  }
}
async function connect() {
  const generation = nextGeneration()
  held.clear()
  failed.clear()
  if(typeof failedDetails!=='undefined')failedDetails.clear()
  const restoreUI=interfacePack&&renderer?.interface_snapshot()
  discardArm()
  renderer?.free()
  renderer = null
  const next = await createRenderer()
  if (generation !== loadGeneration) { next.free(); return }
  // The display preference survives device loss and output/profile reconnects.
  next.setAntiAliasing?.(antiAliasing)
  // Debug draw is off unless this export's manifest opted in.
  if(manifest.debugDraw===true)next.set_debug_draw?.(true)
  if(interfacePack){
    next.interface_load(interfacePack)
    // A host drawing just the scene never submitted a UI model. Replaying
    // the empty snapshot would run the UI scripts against a null game.
    if(restoreUI&&JSON.parse(restoreUI).model!=null)next.interface_restore(restoreUI)
  }
  lastUiStatic=null
  if(skyMap)next.sky(skyMap)
  if(coarseMaterials)next.materials(coarseMaterials)
  // The coarse packet can already contain full Compact layers.
  queueMaterials(next.residentMaterials?.())
  renderer = next
  held.add(0)
  mustRefresh = true
  await openingModels(generation)
}
// The models of the cells around the player belong to the first picture. Later
// ones arrive while the cells still show their form from afar.
async function openingModels(generation){
  await Promise.all([...(renderer.cellPages?.(g)??[])].map(async id=>{
    const file=pageFile(id),url=levelPrefix+'scenery/'+file.name+'.mesh'
    held.add(id)
    try{
      const bytes=await asset(url)
      if(generation===loadGeneration)renderer.page(id,bytes)
    }catch(e){
      if(generation===loadGeneration)lostPage(id,file,url,e)
    }
  }))
}
function lostPage(id,file,url,e){
  failed.add(id)
  recordDetailFailure(`mesh:${id}`, {kind:'mesh', id, name:file.name+'.mesh', url, reason:message(e)}, 'Detail unavailable. Keeping distant scenery.')
}
function queueMaterials(resident){
  const edge=reduced()?256:512
  const layers=scenery.materials||[]
  materialRequests=[]
  detailJobs.clear()
  backgroundRequest=!!(skyMap?.length && !reduced() && scenery.backgroundWidth)
  for(const layer of layers){
    if(!(resident?.[layer.slot]>=edge))
      materialRequests.push({slot:layer.slot,edge,extra:false,flags:layer.flags,early:layer.loadEarly})
  }
  // Ties go to the earlier request, so a colour map precedes the relief map
  // over it wherever pooling put their slots.
  const relief=new Set(layers.map(layer=>layer.reliefMap))
  const extras=[...layers].sort((a,b)=>relief.has(a.slot)-relief.has(b.slot))
  if(!reduced())for(const layer of extras){
    if(layer.detailEdge&&!(resident?.[layer.slot]>=layer.detailEdge))
      materialRequests.push({slot:layer.slot,edge:layer.detailEdge,extra:true,flags:layer.flags,early:layer.loadEarly})
  }
}
// Reconsider outstanding layers at dispatch, after the actual camera and poses
// have been submitted. No slot implies a character, landscape or other role.
// `bases` are the slots whose base map is on its way. Detail follows it, so
// that it never replaces its own detail.
function nextMaterial(allowExtra=true,readingExtra=false,bases=[]){
  const coverage=renderer.materialDemand?.()
  const model=32,fur=8,armour=16,leaves=2
  const pendingBase=new Set()
  for(const layer of materialRequests)if(!layer.extra)pendingBase.add(layer.slot)
  let best=-1,tier=-1,score=-1,tie=-1
  for(let i=0;i<materialRequests.length;i++){
    const layer=materialRequests[i]
    if(layer.extra&&(!allowExtra||pendingBase.has(layer.slot)||bases.includes(layer.slot)))continue
    // `loadEarly` counts as filling the screen before its model is drawn.
    const projected=layer.early?1:coverage?.[layer.slot]||0
    // Terrain, built-in actors and procedural foliage do not use Visual
    // bounds. Let them precede tiny props, while close-ups win immediately.
    const shared=!(layer.flags&model)
    const area=shared?Math.max(projected,1/64):projected
    // Prioritize visible/shared base (3) -> visible foreground detail (2) ->
    // offscreen base (1) -> offscreen detail (0) so unseen assets never block
    // high-resolution upgrades of hero surfaces currently on screen.
    const layerTier=layer.extra?(projected>0?2:0):(area>0?3:1)
    const category=layer.early?3:shared?(layer.flags&(fur|armour)?2:layer.flags&leaves?1:0):0
    if(layerTier>tier||(layerTier===tier&&(area>score||(area===score&&category>tie)))){
      best=i;tier=layerTier;score=area;tie=category
    }
  }
  // Detail starts on an idle queue. Let it drain for hinted or visible detail
  // instead of refilling it with offscreen base layers. One of those may still
  // use the time another detail map takes to read and decode.
  if(!allowExtra&&!readingExtra&&tier<2&&materialRequests.some(l=>l.extra&&(l.early||coverage?.[l.slot]>0)&&!pendingBase.has(l.slot)))return null
  return best<0?null:materialRequests.splice(best,1)[0]
}
// Slots whose detail is being fetched, decoded or uploaded.
const detailJobs=new Set()
// While the texture pool holds every detail layer, each is queued once and
// this does nothing. Otherwise the renderer names the edge each slot should
// load now, or zero, and the queue follows it: a slot can lose its place and
// ask again later. The file is the full one, and its finer levels are dropped.
function followGoals(){
  const goals=renderer.materialGoals?.()
  if(!goals?.length)return
  const queued=new Set()
  materialRequests=materialRequests.filter(layer=>{
    if(!layer.extra)return true
    layer.file??=layer.edge
    layer.edge=goals[layer.slot]
    if(!layer.edge||queued.has(layer.slot))return false
    queued.add(layer.slot)
    return true
  })
  for(const layer of scenery.materials||[]){
    const {slot,detailEdge:file}=layer
    if(goals[slot]&&file&&!queued.has(slot)&&!detailJobs.has(slot)&&!failedDetails.has('mat:'+slot+'-'+file))
      materialRequests.push({slot,edge:goals[slot],file,extra:true,flags:layer.flags,early:layer.loadEarly})
  }
}
// A request leaving the queue does not make its texture visible. The renderer
// updates a slot's edge only when all rows and mip levels are resident.
function earlyMaterials(){
  const resident=renderer.residentMaterials?.()
  // With a small texture pool a layer is ready once it has all it may hold.
  const goals=renderer.materialGoals?.()
  let ready=0,total=0,failed=0
  for(const layer of scenery.materials||[]){
    if(!layer.loadEarly)continue
    const edge=reduced()?256:layer.detailEdge||512
    total++
    if(resident?.[layer.slot]>=edge||goals?.length&&resident?.[layer.slot]>=512&&!goals[layer.slot])ready++
    // A failed base packet can still be replaced by the full pyramid.
    else if(failedDetails.has('mat:'+layer.slot+'-'+edge))failed++
  }
  return {ready,total,...(failed&&{failed})}
}
// Whether a base map in nextMaterial's first tier is still waiting.
function awaitingVisibleBase(){
  if(!materialRequests.some(l=>!l.extra))return false
  const coverage=renderer.materialDemand?.()
  return materialRequests.some(l=>!l.extra&&(l.early||!(l.flags&32)||coverage?.[l.slot]>0))
}
// Mobile is Compact's content (256 px materials, no extra detail or photographed
// sky) with smaller renderer targets. Standard and Compact pass no tier, so
// their Renderer.connect call is the same as before the Mobile tier existed.
// Declared here, inside the part of this file that
// tests/unit/material-queue.test.mjs runs on its own.
function reduced(){return quality==='compact'||quality==='mobile'}
function connectOptions(){
  const options=['mobile','compact','standard','high','ultra'].includes(quality)?{...rendererOptions,tier:quality}:rendererOptions
  return options&&JSON.stringify(options)
}
async function start(data) {
  if (!self.navigator.gpu) throw Error('WebGPU is unavailable in this browser.')
  if (!self.isSecureContext) throw Error('Open the game over HTTPS or localhost.')
  watchDevices()
  const start = now()
  output = data.canvas
  width = data.width
  height = data.height
  resolveWidth = data.resolveWidth
  resolveHeight = data.resolveHeight
  quality = data.quality
  rendererOptions = data.renderer
  antiAliasing = data.antiAliasing??'tsr'
  scale = data.scale
  // The required world response also detects gzip-only static hosting.
  // Verify its bytes against this build just like every other asset.
  const pending = fetch(new URL('./world.json',import.meta.url))
    .then(response=>({response}),error=>({error}))
  const [res, bindings, {LevelStream,CellFeed,readFoundation}, pipelines, store] = await Promise.all([
    fetch(new URL('./manifest.json',import.meta.url)), import('./player.js'), import('./levels.mjs'), import('./pipelines.mjs'),
    import('./keep.mjs').then(({openKept})=>openKept(data.keep,import.meta.url))
  ])
  const {default:init,initSync,Game}=bindings
  Renderer=bindings.Renderer
  PlanarRenderer=bindings.PlanarRenderer
  ;({pipelineBatch,compileLater}=pipelines)
  CameraController=bindings.CameraController
  SoundProbe=bindings.SoundProbe
  if (!res.ok) throw Error('The game manifest is missing.')
  manifest = await res.json()
  if (manifest.schema !== 1 || manifest.build !== data.build) throw Error('Build mismatch. Reload this tab.')
  kept = store
  progress(.12,'Loading game files')
  const planar=manifest.renderer==='planar'
  explicitTransfer = transferFor((await pending).response)
  // Overlap the non-streaming decoder and compilation with the final coarse
  // material bytes. The entire base set remains required for the first frame.
  const coarse = !planar && manifest.files['materials/coarse.mat']
  const wasmDirect = manifest.files['player_bg.wasm']?.brotli?.only === 1 ||
    (!!explicitTransfer && manifest.files['player_bg.wasm']?.brotli?.direct === 1)
  const overlap = wasmDirect && coarse?.transfer >= 262144
  let nearingEnd
  const tail = overlap ? new Promise(resolve=>{nearingEnd=resolve}) : null
  const ordersKey = manifest.files['orders.venom'] ? 'orders.venom' : 'orders.psbc'
  const gameWasmKey = (typeof manifest.gameWasm === 'string' && manifest.files[manifest.gameWasm])
    ? manifest.gameWasm
    : (manifest.files['scripts/game.wasm'] ? 'scripts/game.wasm' : null)
  const [module, world, code, meta, foundation, materials, skyData, uiData, levelIndex, walkTiles, gameWasmModule] = await Promise.all([
    asset('player_bg.wasm',true,undefined,null,nearingEnd), asset('world.json',false,undefined,pending),asset(ordersKey),
    planar?null:asset('scenery.json'),planar?null:readFoundation(manifest.files,'',(key,into)=>asset(key,false,undefined,null,undefined,into)),
    !coarse ? null : tail ? tail.then(()=>asset('materials/coarse.mat')) : asset('materials/coarse.mat'),
    !planar&&manifest.files['world.sky']?asset('world.sky'):null,
    manifest.files['interface.pui']?asset('interface.pui'):null,
    manifest.files['levels.json']?asset('levels.json'):null,
    manifest.files['navigation.tiles']?asset('navigation.tiles'):null,
    gameWasmKey?asset(gameWasmKey,true):null
  ])
  const loaded = now()
  source = JSON.parse(text(world))
  scenery = planar ? {materials:[],pages:[]} : JSON.parse(text(meta))
  base = foundation
  skyMap=skyData
  interfacePack=uiData
  coarseMaterials=materials
  program=module
  if(bindings.pe_cpu_run && !self.crossOriginIsolated)
    throw Error('This threaded player requires cross-origin isolation. Serve it with COOP same-origin and COEP require-corp, or use a standard build.')
  wasm = typeof init==='function' ? await init({module}) : initSync({module})
  startTicks(bindings,module,wasm.memory)
  g = walkTiles ? Game.with_navigation(text(world),code,walkTiles) : new Game(text(world),code)
  if(gameWasmModule && typeof bindings.instantiateGameWasm==='function'){
    const compiledGame = await bindings.instantiateGameWasm(gameWasmModule)
    g.attachGameWasm?.(compiledGame)
  }
  if(source.game.play?.levels){
    if(!levelIndex)throw Error('Missing level index')
    levels=new LevelStream(JSON.parse(text(levelIndex)),manifest.files,{
      asset,send,publish:publishLevel,now,
      resident:()=>({prefix:levelPrefix,scenery,base,materials:coarseMaterials,sky:skyMap})
    })
    const catalog=source.game.play.levels,entries=Object.keys(catalog.scenes)
    const streamed=!!levels.index.stream
    if(levels.index.initial!==JSON.parse(g.levelStatus()).id ||
       (levels.index.cancelInput??null)!==(catalog.cancelInput??null) ||
       !streamed&&(entries.length!==Object.keys(levels.index.scenes).length ||
       entries.some(id=>!Object.hasOwn(levels.index.scenes,id))))throw Error('Level index mismatch')
    if(streamed)cellFeed=new CellFeed(manifest.files,asset)
    levelCatalog=new Map(source.scene.entities.map(e=>[e.id,e]))
    levelTerrain=source.game.terrain
    selectLevel(g)
  }
  const boot = now()
  progress(.48,'Preparing the world')
  const terrain = planar?new Float32Array():g.terrain()
  const initial = JSON.parse(g.hud(false))
  const landmarks = source.scene.entities.filter(e=>e.components.Prop || e.components.Collider || e.components.Camera)
  const audioModule=source.game.play?.audio?.graphs||manifest.presentation?.audio?.graphs?module:undefined
  const mapping=interfacePack?resolveControls({},true):undefined
  send('world',{game:source.game,mapping,presentation:manifest.presentation,player:module,audioModule,initial,terrain,landmarks,simulation:JSON.parse(g.status()).simulation},[terrain.buffer])
  progress(.66,planar?'Preparing sprites':'Preparing lighting')
  try { await connect() }
  catch(e) { if(!await recover(e,data))return }
  const ready = now()
  const report = JSON.parse(renderer.report())
  send('ready',{embed:1,build:manifest.build,device:report.device,profile:quality,roster:manifest.counts,
       renderFeatures:{spatial:!planar,antiAliasing:typeof renderer.setAntiAliasing==='function'},
       ...(interfacePack&&manifest.presentation?.startup?.waitForEarlyMaterials===true&&{earlyMaterials:earlyMaterials()}),
       metrics:{load:loaded-start,wasm:boot-loaded,graphics:ready-boot,total:ready-start,memory:wasm.memory.buffer.byteLength,...(recoveryCount&&{restarts:recoveryCount})}})
  opened = true
}
function backgroundError(e){
  recordDetailFailure('sky', {kind:'sky', id:'sky', name:'background.sky', url:levelPrefix+'background.sky', reason:message(e)}, 'Extra sky detail unavailable. Keeping the base sky.')
}
function recordDetailFailure(key, entry, text) {
  if (typeof failedDetails !== 'undefined') failedDetails.set(key, entry)
  send('notice', {text, reason: entry.reason, kind: entry.kind, id: entry.id, name: entry.name, url: entry.url})
}
// Zero when the graphics card takes no block format.
function blockFormat(){return renderer?.virtualFormat?.()??0}
// Whether the decoder made this packet, and whether it holds blocks.
const packetKind=bytes=>bytes[0]===77&&bytes[1]===76&&bytes[3]===49?bytes[2]:0
const prepared=bytes=>packetKind(bytes)===86||encoded(bytes) // MLV1, MLB1
const encoded=bytes=>packetKind(bytes)===66
// Page IDs can be sparse. Scanning a whole city for every request
// costs more than dispatching the reads. Opening and live swaps may
// retain different catalogues, each immutable for its own generation.
const pageFiles=new WeakMap()
function pageFile(id){
  const pages=scenery.pages
  let files=pageFiles.get(pages)
  if(!files){
    files=new Map()
    for(const file of pages)if(!files.has(file.id))files.set(file.id,file)
    pageFiles.set(pages,files)
  }
  return files.get(id)
}
// Hand the oldest finished read, or its next rows, to the renderer.
function upload() {
  if (!complete.length) return false
  const item = complete.shift()
  const {id,bytes,edge,extra,file=edge} = item
  try {
     if(item.background){
        item.offset=renderer.backgroundSlice(bytes,item.offset??0)
        if(item.offset)complete.push(item)
     }else if(id>=0){
       // Preserve completed read order. Only uploads touch GPU memory.
       if(item.decode){
         let released=true
         try{
           if(!pageWorker||now()-item.sent>800)renderer.page(id,bytes)
           else if(!renderer.uploadPage(item.decode)){
             complete.unshift(item)
             released=false
             return false
           }
         }finally{if(released)item.decode.free()}
       }else renderer.page(id,bytes)
     }
     else if(edge>512 && renderer.materialSlice && prepared(bytes)){
        // From the decoder. Keep a single transferred packet and
        // yield to ready mesh pages between bounded whole-row uploads.
        item.offset=renderer.materialSlice(-1-id,edge,bytes,item.offset??0)
        // The renderer takes one map's rows at a time.
        if(item.offset)complete.some(i=>!i.background&&i.id<0&&i.edge>512)?complete.unshift(item):complete.push(item)
     }else renderer.materials(bytes) // Conventional maps or MAT1 fallback.
     if(extra&&!item.offset)detailJobs.delete(-1-id)
  } catch (e) {
     if(item.background)backgroundError(e)
     else{
       failed.add(id)
       if(extra)detailJobs.delete(-1-id)
       const page = id>=0 ? pageFile(id) : null
       const name = page ? page.name+'.mesh' : `material-${-1-id}-${file}`
       const url = page ? levelPrefix+'scenery/'+page.name+'.mesh' : levelPrefix+'materials/'+(-1-id)+'-'+file+'.mat'
       // Only the completion queue uses negative material IDs. Retrying
       // needs the original nonnegative slot, resolution and priority.
       const failure=id>=0 ? {kind:'mesh',id} : {kind:'material',id:-1-id,edge:file,extra}
       recordDetailFailure(id>=0 ? `mesh:${id}` : `mat:${-1-id}-${file}`, {...failure,name,url,reason:message(e)}, 'Detail unavailable. Keeping distant scenery.')
     }
  }
  return true
}
function loadMaterial({slot,edge,extra,file=edge}) {
  const job=loadGeneration
  const map={slot,edge}
  activeLoads++;reading.push(map)
  if(extra)detailJobs.add(slot)
  const url=levelPrefix+'materials/'+slot+'-'+file+'.mat'
  asset(url,false,streamAbort.signal).then(bytes=>prepare(bytes,false,null,edge<file?edge:undefined))
    .then(bytes=>{if(job===loadGeneration)complete.push({id:-slot-1,edge,file,extra,bytes})})
    .catch(e=>{if(job===loadGeneration)detailJobs.delete(slot),recordDetailFailure(`mat:${slot}-${file}`,{kind:'material',id:slot,name:`${slot}-${file}.mat`,url,edge:file,extra:!!extra,reason:message(e)},extra?'Extra material detail unavailable. Keeping the resident maps.':'Using base material detail.')})
    .finally(()=>{activeLoads--;reading.splice(reading.indexOf(map),1)})
}
// Under the loading screen nobody plays, and frames come 30 times a second at
// most. One upload a frame, the rule during play, left most of each frame idle
// and made the wait a count of frames. Upload for this long instead.
const startupUploadMs=12
// Reads at once, and the decoded bytes they may hold while loading early maps.
const startupReads=4,startupBytes=256*1024*1024
// How long a frame during play may go on uploading geometry pages and maps
// whose blocks are ready, how many maps are read at once, and how many pages
// may be on their way or wait for their upload. A page holds some 20 KB.
const playUploadMs=2,playReads=3,playPages=64
const isPage=item=>item.id>=0
// Base maps go first, and detail waits for the last of them, so none can
// replace its own detail.
function startEarly(){
  followGoals()
  // Two maps of RGBA8 with their mips, as `prepare` returns them.
  const bytes=edge=>edge*edge*32/3
  while(activeLoads<startupReads){
    const edges=[...reading.map(r=>r.edge),...complete.map(i=>i.edge||0)]
    let next=materialRequests.findIndex(r=>r.early&&!r.extra)
    if(next<0&&edges.every(edge=>edge>512))next=materialRequests.findIndex(r=>r.early)
    if(next<0)return
    const held=edges.reduce((sum,edge)=>sum+bytes(edge),0)
    if(edges.length&&held+bytes(materialRequests[next].edge)>startupBytes)return
    loadMaterial(materialRequests.splice(next,1)[0])
  }
}
// Geometry reads can finish by the dozen between pictures. Keep network
// callbacks and the original integrity checks off the WebGPU worker. One
// bounded set of reads is shared by the local and background paths.
let pageReader, localReads=false
const pageReads=new Map()
function readLocal({id,file,url}) {
  const job=loadGeneration
  asset(url,false,streamAbort.signal)
    .then(bytes=>{ if(job===loadGeneration)complete.push({id,bytes}) })
    .catch(e=>{ if(job===loadGeneration)lostPage(id,file,url,e) })
    .finally(()=>activePages--)
}
function stopReader(retry){
  pageReader?.terminate()
  pageReader=null
  if(retry){
    localReads=true
    for(const item of pageReads.values())readLocal(item)
  }else activePages-=pageReads.size
  pageReads.clear()
}
function startReader(){
  if(localReads||pageReader||!pageWorker)return
  try{
    const reader=pageReader=new Worker(readerURL,{type:'module',name:'PsychoEngine page reads'})
    reader.onerror=reader.onmessageerror=event=>{
      if(reader!==pageReader)return
      event.preventDefault?.()
      stopReader(true)
    }
    reader.onmessage=({data})=>{
      if(reader!==pageReader)return
      for(const {id,bytes,error,sum,url} of data){
        if(sum){kept?.add(sum,url);continue}
        const read=pageReads.get(id)
        if(!read)continue
        pageReads.delete(id)
        activePages--
        if(bytes)complete.push({id,bytes})
        else lostPage(id,read.file,read.url,Error(error))
      }
    }
  }catch{stopReader(true)}
}
function readPages(items){
  if(!items.length)return
  startReader()
  if(!pageReader){for(const item of items)readLocal(item);return}
  for(const item of items)pageReads.set(item.id,item)
  try{
    pageReader.postMessage({
      files:items.map(({id,url})=>({id,url,pin:manifest.files[url]})),
      decoder:!!manifest.files['transfer.mjs'],direct:!!explicitTransfer,store:!!kept,
    })
  }catch{stopReader(true)}
}
// This worker loads only the requested files. A change of scene terminates
// it, cancelling all pending reads before another generation can see them.
const replies=[]
function returnPage(row){
  replies.push(row)
  if(replies.length===1)setTimeout(()=>{
    const batch=replies.splice(0)
    postMessage(batch,batch.filter(r=>r.bytes).map(r=>r.bytes.buffer))
  },0)
}
let readerStore
async function fetchPages({files,decoder,direct,store}){
  // A hosted build may use the cross-build store. Read its old responses
  // here. Keep the rate-limited writer and quota accounting on one worker.
  if(store){
    readerStore??=openPageStore().then(cache=>{
      if(cache)cache.add=(sum,url)=>returnPage({sum,url})
      return cache
    }).catch(()=>null)
    kept=await readerStore
  }
  manifest??={files:Object.create(null)}
  if(decoder)manifest.files['transfer.mjs']=true
  if(direct)explicitTransfer=loadTransfer()
  for(const {id,url,pin} of files){
    manifest.files[url]=pin
    asset(url).then(bytes=>returnPage({id,bytes}),e=>returnPage({id,error:message(e)}))
    delete manifest.files[url]
  }
}
function stream(earlyOnly=false) {
  // Leave bandwidth and memory to the maps the menu waits for, then use the
  // normal camera-driven stream.
  if(earlyOnly){
    const begin=now()
    let more
    do{more=upload();startEarly()}while(more&&now()-begin<startupUploadMs)
    return
  }
  // One upload a frame, and more while the next is only a copy.
  const begin=now()
  if(renderer.preparePage&&pageWorker){
    // Bound the number of decoded pages and their total input. Leave very
    // large pages on the ordinary path rather than retaining a second copy.
    let count=0,bytes=0
    for(const item of complete){
      if(!isPage(item)||item.background)continue
      if(++count>24||(bytes+=item.bytes.byteLength)>12*1024*1024)break
      if(!item.decode){
        item.decode=renderer.preparePage(item.id,item.bytes)
        item.sent=now()
        if(!item.decode)break
      }
    }
  }
  const copy=item=>isPage(item)||!item.background&&encoded(item.bytes)
  const budget=pageWorker&&complete.length&&isPage(complete[0])?1:playUploadMs
  while(upload()&&now()-begin<budget&&complete.length&&copy(complete[0]));
  // A graphics card without block formats takes a 2048 pair as 42.7 MiB with
  // mips. Then one map starts a frame, detail waits for an idle queue, and at
  // most one large packet is in flight. In blocks a pair is a quarter of that,
  // so only the reads are bounded.
  // Camera demand can move an upgrade ahead of offscreen base layers.
  // Gate the selected job, including retries, while a sliced packet is live.
  followGoals()
  const blocks=blockFormat()!==0
  const reads=blocks?playReads:2,staged=complete.filter(i=>!isPage(i)).length
  while(materialRequests.length&&activeLoads<reads&&staged<reads){
    const detail=reading.filter(r=>r.edge>512)
    const layer=blocks
      // Two at a time, one per decoder. The third read stays free for base maps.
      ?nextMaterial(detail.length<2,detail.length>0,
        [...reading.filter(r=>r.edge<=512).map(r=>r.slot),...complete.filter(i=>i.id<0&&i.edge<=512).map(i=>-1-i.id)])
      :nextMaterial(activeLoads+activePages===0&&complete.length===0,detail.length>0)
    if(layer)loadMaterial(layer)
    if(!layer||!blocks)break
  }
  if(backgroundRequest&&!materialRequests.length&&!activeLoads&&!activePages&&!complete.length){
    const job=loadGeneration
    backgroundRequest=false
    activeLoads++
    asset(levelPrefix+'background.sky',false,streamAbort.signal)
      .then(data=>job===loadGeneration?prepare(data,true):null)
      .then(bytes=>{if(job===loadGeneration)complete.push({background:true,bytes})})
      .catch(e=>{if(job===loadGeneration)backgroundError(e)})
      .finally(()=>activeLoads--)
  }
  // Virtual tiles follow the visible base maps, which stand in for them
  // meanwhile. Offscreen base maps and extra detail stream beside them.
  if(renderer.virtualRequests&&!awaitingVisibleBase()){
    // As many as the next upload has room for.
    let page
    while(renderer.virtualRoom()&&(page=virtualPages.take()))try{renderer.virtualTiles(page.slot,page.packet)}catch(e){
      recordDetailFailure(`virtual:${page.slot}`,{kind:'virtual',id:page.slot,name:`virtual-${page.slot}`,url:'',reason:message(e)},'Virtual material tiles unavailable. Keeping the resident maps.')
    }
    virtualPages.pump(renderer.virtualRequests(),renderer.virtualFormat())
  }
  if(decoders.length&&!materialRequests.length&&!activeLoads&&!virtualPages.busy&&decoders.every(d=>!d.jobs.size))for(const d of decoders.slice())stopDecoder(d)
  if(kept&&!materialRequests.length)kept.write(manifest)
  // An evicted hierarchy page, or one refused room, may be fetched again.
  if (renderer.released) for (const id of renderer.released()) held.delete(id)
  let pages = activePages+complete.filter(isPage).length
  if (pages >= playPages) return
  const batch=[]
  for (const id of renderer.requests()) {
    if (pages >= playPages) break
    if (held.has(id) || failed.has(id)) continue
    const file = pageFile(id)
    if (!file) continue
    held.add(id)
    pages++
    activePages++
    batch.push({id,file,url:levelPrefix+'scenery/'+file.name+'.mesh'})
  }
  readPages(batch)
}
// Maps load with the frames, which stop while the tab is hidden. The ones the
// menu waits for go on loading here, at the loading screen's pace.
let unseen
function streamUnseen(request){
  clearTimeout(unseen)
  if(!request.on||suspended||!renderer)return
  stream(true)
  const {ready,total,failed=0}=earlyMaterials()
  if(ready+failed<total)unseen=setTimeout(()=>self.onmessage({data:request}),33)
}
function state(all=false,listener) {
  lastHud = g.tick()
  const hud = JSON.parse(g.hud(false))
  const events = JSON.parse(g.events(all ? 0 : eventsIndex))
  eventsIndex = all ? events.length : eventsIndex + events.length
  const receipts = hud.receipt?[hud.receipt]:[]
  const write = g.takeProgress()
  if(write)send('progress',{write:JSON.parse(write)})
  // Occlusion for the sounds now playing, measured beside the simulation.
  if(all)occlusion?.jump()
  const acoustics = occlusion?.measure(g,(listener||hud.play?.camera)?.eye,events)
  send('state',{hud,events,all,receipts:receipts.slice(-16),...(listener&&{listener}),...(acoustics&&{acoustics})})
}
async function stepLevels(data,steps){
  const baseKey=data.input!==undefined?JSON.stringify(data.input):null
  const applyControls=pulse=>{
    if(data.input===undefined)return
    const key=pulse?JSON.stringify({...data.input,...pulse}):baseKey
    if(pulse||key!==controlKey)g.controls(key)
    controlKey=pulse?null:key
  }
  const {advanced,held,resetCarry}=await levels.step(g,renderer,steps,data.input,data.pulse,applyControls)
  levelHeld=held
  // A real-time wait is measured separately and never accumulates tick debt.
  carry=resetCarry?0:carry-advanced
}
// Wasm evaluates time, input replay, track values, and crossed events. Keep
// one status for paused redraws. Reading status must never repeat a cue.
function syncSequence(op,status){
  const prior=timeline
  timeline=status.loaded?status:null
  const sample=timeline?.sample
  if(op==='load'||op==='clear'||op==='seek'){
    carry=0;queuedThrough=0;queuedLook.length=0;lastCommittedLook=[0,0];controlKey=null;cutTick=-1;viewCutTick=-1;rttCutTick=-1;shownTick=-1;mustRefresh=true
  }
  if(op!=='step'||!sample)return
  if(sample.shot!==prior?.sample.shot)mustRefresh=true
  const finished=!!prior?.playing&&!timeline.playing
  const {frame,seconds,cues,markers,triggers}=sample
  if(finished||cues.length||markers.length||triggers.length)
    send('sequence',{frame,seconds,cues,markers,triggers,finished})
}
function configureTarget(data) {
  if(data.antiAliasing!==undefined&&data.antiAliasing!==antiAliasing&&renderer.setAntiAliasing?.(data.antiAliasing)){
    antiAliasing=data.antiAliasing
  }
  if (Math.abs(data.scale-scale)>.002 || width!==data.width || height!==data.height || resolveWidth!==data.resolveWidth || resolveHeight!==data.resolveHeight) {
    width=data.width; height=data.height; resolveWidth=data.resolveWidth; resolveHeight=data.resolveHeight; scale=data.scale
    renderer.resize(width,height,scale,resolveWidth,resolveHeight)
  }
}
// The first frame waited only for the pipelines this world draws with, and a
// new level can need more.
function completeLater(){
  if(completing===renderer||renderer.frame_number()<3||renderer.laterPipeline?.()===undefined)return
  const owner=completing=renderer
  compileLater(owner,()=>owner===renderer,turn).then(()=>{if(completing===owner)completing=null},e=>console.warn('Later pipelines:',e))
}
// A pointer sample for a tick already computing would invalidate all
// outstanding work. Accept it exactly once at the first unsent tick, as on
// desktop. Carry held inputs into further catch-up steps, never the pulse.
function scheduleLive(data,depth){
  const held=JSON.stringify(data.input)
  let first=0
  if(data.pulse||controlKey!==held){
    const row=data.pulse?JSON.stringify({...data.input,...data.pulse}):held
    first=ticks.queue_live(g,row,queuedThrough)
    if(first)queuedThrough=first
    controlKey=data.pulse?null:held
  }
  const count=Math.max(0,first-g.tick())
  if(data.pulse&&count&&depth>count){
    ticks.start(g,count)
    const release=ticks.queue_live(g,held,queuedThrough)
    if(release){queuedThrough=release;controlKey=held}
  }
  ticks.start(g,Math.max(depth,count))
  return first
}

async function render(data) {
  // The page asked for this picture before it heard that the save is open.
  if (!renderer || suspended || data.opening&&!saveOpening.replay) { send('skip'); return }
  const before = now()
  if(data.menu||data.stereo||timeline)hold=null
  const rate = hold?0:normal(data.speed,0,16)
  const pulseLook=[Number(data.pulse?.lookDX)||0,Number(data.pulse?.lookDY)||0]
  const tickBefore=g.tick()
  // Levels and timelines own their stepping. Never predict a seek or a pause.
  const predict=!!(ticks&&!levels&&rate&&!timeline&&!data.menu&&!data.stereo&&data.stopAtTick===undefined)
  if(!predict)ticks?.stop()
  const pipeline=!!(predict&&ticks.publish_live&&source.game.play&&data.input!==undefined&&rate===1&&tickRuntime.pe_cpu_async())
  let inputTick=0
  const advance=n=>predict?ticks.advance(g,n):g.advance_profiled(n)
  if(timeline){
    const seconds=normal(data.elapsed,0,.24)*rate
    if(timeline.playing&&seconds>0){
      g.sequence_step(seconds)
      syncSequence('step',JSON.parse(g.sequence_status()))
    }
  }else if (rate && !g.ended()) {
    carry += normal(data.elapsed,0,.24)*60*rate
    const maxSteps = Math.max(30,Math.ceil(rate*15))
    const steps = Math.min(maxSteps,Math.floor(carry),data.stopAtTick===undefined?maxSteps:Math.max(0,data.stopAtTick-g.tick()))
    if(steps&&levels)await stepLevels(data,steps)
    else if(steps&&pipeline){
      ticks.publish_live(g,steps)
      const paid=g.tick()-tickBefore
      carry-=paid
      if(paid&&!g.ended()){
        inputTick=scheduleLive(data,Math.min(4,Math.max(1,Math.floor(carry+1.34))))
      }
    }
    else if (steps) {
      let consumed=0
      if (source.game.play && data.input !== undefined) {
        const key=JSON.stringify(data.input)
        if(data.pulse){
          const before=JSON.stringify({...data.input,...data.pulse})
          g.controls(before);controlKey=null
          advance(1);consumed=1
        }
        if(steps>consumed&&key!==controlKey&&!g.ended()){g.controls(key);controlKey=key}
      }
      // Never defer a pulse or drop elapsed time. For steady playback
      // publish the finished prefix and carry any unpaid ticks forward.
      const defer=predict&&!data.pulse&&ticks.advance_live
      if(steps>consumed&&!g.ended()){
        if(defer)ticks.advance_live(g,steps-consumed)
        else advance(steps-consumed)
      }
      carry-=defer&&!g.ended()?g.tick()-tickBefore:steps
    }
  }
  if(predict&&!pipeline&&!g.ended()&&tickRuntime.pe_cpu_async())ticks.start(g,4)
  const advanced=Math.max(0,g.tick()-tickBefore)
  // A submitted mouse delta stays in the visual preview until the camera
  // pose contains it. The last tick contributes only its uninterpolated part.
  let uncommittedLook=[0,0]
  if(data.menu||!rate||g.ended()||timeline){
    lastCommittedLook=[0,0]
    queuedLook.length=0
  }else{
    if(advanced)lastCommittedLook=[0,0]
    if(inputTick&&(pulseLook[0]||pulseLook[1]))queuedLook.push([inputTick,pulseLook])
    while(queuedLook.length&&queuedLook[0][0]<=g.tick()){
      const [at,delta]=queuedLook.shift()
      if(at===g.tick())lastCommittedLook=delta
    }
    if(!pipeline&&advanced===1)lastCommittedLook=pulseLook
    if(!advanced)uncommittedLook=pulseLook
    for(const [,delta] of queuedLook){
      uncommittedLook[0]+=delta[0]
      uncommittedLook[1]+=delta[1]
    }
  }
  configureTarget(data)
  const drawn = now()
  const sample=timeline?.sample
  // Poses interpolate between the previous tick and this one, also when play is catching up.
  const alpha=sample?.alpha??(rate && !levelHeld && !g.ended() ? normal(carry,0,1) : 1)
  const lens = sample?.camera ?? data.camera ?? (source.game.play ? JSON.parse(g.game_camera(alpha)) : null)
  const missed=missedCuts()
  const fresh = lens?.cut && cutTick !== g.tick()
  if(fresh)cutTick=g.tick()
  const cut = fresh || !sample&&!data.camera&&missed?.camera
  if (!sample && lens && source.game.play && !data.menu) {
    lens.fov *= normal(data.fovScale ?? 1,.6,1.5)
    if (data.reducedMotion) lens.roll=0
  }
  const shading=data.shading||sample?.lighting?.shading?{...data.shading,...sample?.lighting?.shading}:undefined
  const opts = {...lens, ...sample?.lighting, ...(shading&&{shading}), scale, alpha,
     seconds:sample?.seconds??(data.menu?data.time:Math.max(0,g.tick()-1+alpha)/60),
     cut:Boolean(data.cut || mustRefresh || cut), clearGi:data.rebuild || rebuildLevel, live:true}
  if(hold)opts.tilesOnly=true
  // Only renderer preferences. Never put cache state into the simulation.
  if(data.clip!==undefined)opts.clip=data.clip
  if(Number.isFinite(data.clusterErrorScale))opts.clusterErrorScale=data.clusterErrorScale
  if(Number.isInteger(data.shadowCacheMiB))opts.shadowCacheMiB=data.shadowCacheMiB
  if(Number.isInteger(data.gpuBudgetMiB))opts.gpuBudgetMiB=data.gpuBudgetMiB
  if(data.shadowAttribution||data.liveEdit?.shadowAttribution)opts.shadowAttribution=true
  if(data.freezeShadowAttribution||data.liveEdit?.freezeShadowAttribution)opts.freezeShadowAttribution=true
  // Headset eyes sit at the game camera, after the spring arm has placed it.
  const stereo=headset(data)
  const views=stereo?[]:seatViews(data,sample,alpha,missed)
  if(views.length)opts.views=views
  if(stereo){
    opts.stereo=stereo
    if(data.xrHands)opts.xrHands=data.xrHands
  }
  if(opts.cut)lastCommittedLook=[0,0]
  if(!stereo&&!views.length&&!sample&&!data.camera&&!data.menu&&rate&&!g.ended()&&data.lookPreview){
    const lp=data.lookPreview
    const carryBack=opts.cut?0:Math.max(0,1-alpha)
    const dx=uncommittedLook[0]+carryBack*lastCommittedLook[0]
    const dy=uncommittedLook[1]+carryBack*lastCommittedLook[1]
    if(dx!==0||dy!==0){
      const limit=Math.PI*2
      const yawRad=Number.isFinite(lp.yawRad)?lp.yawRad:1
      const pitchRad=Number.isFinite(lp.pitchRad)?lp.pitchRad:1
      opts.lookPreview={
        yaw:Math.max(-limit,Math.min(limit,dx*yawRad)),
        pitch:Math.max(-limit,Math.min(limit,dy*pitchRad)),
        maxPitchDeg:Number.isFinite(lp.maxPitchDeg)?lp.maxPitchDeg:89,
        viewmodel:lp.viewmodel!==false,
      }
    }
  }
  const renderTargets=renderTargetViews(alpha,missed)
  if(renderTargets)opts.renderTargets=renderTargets
  const cameraArm=views.length?undefined:resolveArm(lens,opts,data.menu)
  if(data.interface&&interfacePack){
    const ui=data.interface
    const staticKey=JSON.stringify([ui.model,ui.viewport,ui.diegetic??null])
    if(staticKey===lastUiStatic&&(!ui.events||!ui.events.length)&&typeof renderer.interface_tick==='function'){
      renderer.interface_tick(ui.timeMs)
    }else{
      renderer.interface_frame(JSON.stringify(ui))
      lastUiStatic=staticKey
    }
  }
  // Surface acquisition can fail after input has already advanced the game.
  if (!renderer.draw(g,JSON.stringify(opts))) { send('skip',{sequence:data.sequence,tick:g.tick(),...(inputTick&&{inputTick})}); return }
  if(hold){
    stream()
    hold.draws++
    completeLater()
    const found=renderer.tilesFound(),ms=now()-hold.since
    if(found!==undefined)hold.until??=ms+holdMs
    if(found||ms>(hold.until??compileMs)){restored={found:!!found,draws:hold.draws,ms:Math.round(ms)};hold=null}
    send('skip',{sequence:data.sequence,tick:g.tick(),...(inputTick&&{inputTick})});return
  }
  shownTick=g.tick()
  // The page copies the eyes into the headset layer. Chromium 147 crashes
  // uploading a WebGPU canvas bitmap to WebGL, so the eyes pass through a 2D
  // canvas. The page's own canvas keeps the frame as a mirror.
  const image=stereo?copyEyes():null
  if(cellFeed){
    cellFeed.tick(renderer,g)
    if(cellFeed.frame%240===1)send('level',{phase:'cells',...cellFeed.report()})
  }
  if(cameraArm){cameraArm.tick=g.tick();cameraArm.frame=renderer.frame_number()}
  const submitted=now()
  // Before opening controls are usable, only opted-in startup maps may load.
  // A completed upload affects the next draw. Sample before and after dispatch
  // so this frame cannot claim detail while applying or requesting more work.
  const settled=()=>!materialRequests.length&&!activeLoads&&!activePages&&!complete.length&&!backgroundRequest
  const detail=!data.deferDetail&&settled()
  if(!data.deferDetail)stream(data.earlyOnly)
  const streamed=now()
  if (mustRefresh || (g.tick()!==lastHud && (Math.abs(lastHud-g.tick())>=(source.game.play?1:3) || g.ended() || !rate))) state(!!timeline&&g.tick()<lastHud,cameraArm?.resolved)
  const refreshed=mustRefresh
  mustRefresh = false
  const matrix = renderer.matrix()
  const breakdown=renderer.cpu()
  // The first submitted frame of a resident world owns the new lighting,
  // geometry and memory figures. A skipped surface must retain the cut.
  const fullReport=rebuildLevel||refreshed||data.reportDisplay||data.liveEdit?.requestShadowSnapshot
  if(fullReport||(data.sequence&31)===0){
     rebuildLevel=false
     // The report reads the latest timestamp row without taking it, so it goes first.
     const snapshot=JSON.parse(!fullReport&&renderer.frameReport?renderer.frameReport():renderer.report())
     const cpu=g.timings(),gpu=renderer.timings()
     const budgets = typeof g.budgetTelemetry === 'function' ? JSON.parse(g.budgetTelemetry()) : undefined
     send('statistics',{gpu,cpu,level:levels?source.game.scene:null,inheritedMaterials:snapshot.inheritedMaterials,renderer:snapshot.mode==='planar'?'planar':'spatial',plane:snapshot.plane,interface:snapshot.interface,bytes:snapshot.memoryEstimate,memoryBudgetMiB:snapshot.tier?.gpuBudgetMiB,memoryPools:snapshot.memoryPools,scalableTargetBytes:snapshot.scalableTargetBytes,gi:snapshot.lighting.bytes,lights:snapshot.localLights,...(snapshot.omittedLights&&{omittedLights:snapshot.omittedLights}),pluginLights:snapshot.pluginLights,grade:snapshot.grade,optics:snapshot.optics,localShadows:snapshot.localShadows,localLightShadowModes:snapshot.localLightShadowModes,sunCascadeRefresh:snapshot.sunCascadeRefresh,sunShadows:snapshot.shading?.sunShadows,...(snapshot.sunShadowAttribution&&{sunShadowAttribution:snapshot.sunShadowAttribution}),opaqueTriangles:snapshot.opaqueTriangles,overdraw:snapshot.overdraw,timing:snapshot.timing,probes:snapshot.lighting,
        internal:snapshot.internal,upscaling:snapshot.shading?.upscaling,shading:snapshot.shading,jitter:snapshot.jitter,sky:snapshot.sky,terrainLayers:snapshot.terrainLayers,effects:snapshot.effects,programs:snapshot.graphics,atmosphere:snapshot.atmosphere,slots:snapshot.materials,visibility:snapshot.geometry,
        profile:snapshot.profile,device:snapshot.device,frame:snapshot.frame,tick:g.tick(),output:snapshot.output,
        ...(budgets&&{budgets}),
        ...(snapshot.virtualTexture?.enabled&&{virtualTexture:{...snapshot.virtualTexture,layers:undefined,transfer:virtualPages.report(),...(restored&&{restored})}})},[gpu.buffer,cpu.buffer])
  }
  const feedback=interfacePack?renderer.interface_feedback():null
  const failedDetail=failedDetails.size?[...failedDetails.values()]:[]
  const settledNow=detail&&settled()
  completeLater()
  send('frame',{matrix,frame:renderer.frame_number(),...(inputTick&&{inputTick}),alpha,interface:feedback?JSON.parse(feedback):null,tick:g.tick(),simulation:drawn-before,encode:submitted-drawn,stream:streamed-submitted,
      ...(data.earlyOnly&&{earlyMaterials:earlyMaterials()}),
      ...(cameraArm&&{cameraArm}),...((views.length||image)&&{views:JSON.parse(renderer.viewLayout()).views.map(v=>v.port)}),...(image&&{stereo:image}),
      breakdown,worker:now()-before,memory:decoders.reduce((sum,d)=>sum+d.bytes,wasm.memory.buffer.byteLength),
      detail:settledNow,detailComplete:settledNow&&failedDetail.length===0,...(failedDetail.length&&{failedDetail}),
      complete:Math.max(1,held.size-activeLoads-activePages-complete.length),sequence:data.sequence},image?[matrix.buffer,image]:[matrix.buffer])
}
function checkpoint(id) {
  if (!g) return
  // The state lets this build open the save at once. A recovery save does without: it is
  // written when something has failed, and asks the game for as little as possible.
  let kept,state
  if(id!=='recovery')try{kept=g.keep();state=kept.state(manifest.build)}catch{}
  const record=kept?.record()??g.save()
  kept?.free()
  send('snapshot',{id,tick:g.tick(),record,state,hud:JSON.parse(g.hud()),interface:interfacePack?renderer.interface_snapshot():null})
}
function changed() {
  armActive=false
  carry=0;queuedThrough=0;queuedLook.length=0;lastCommittedLook=[0,0];mustRefresh=true;controlKey=null;cutTick=-1;viewCutTick=-1;rttCutTick=-1;shownTick=-1
  state(true)
}
function resolveControls(proposal,init=false){
   if(init)layout=JSON.stringify(manifest.presentation?.controls??source.game.play?.controls??null)
   const result=JSON.parse(g.bindings(layout,JSON.stringify(proposal)))
   remap=proposal
   return result
}
async function handle(data) {
  const {op,id}=data
  // A load, edit or command can change a run at the same tick.
  if(ticks&&op!=='frame'&&op!=='unseen')ticks.stop()
  switch (op) {
    case 'init': return start(data)
    case 'frame': return render(data)
    case 'unseen': return streamUnseen(data)
    case 'acoustics':
      // Sound plays without occlusion if this cannot start.
      occlusion?.free()
      try{occlusion=new (await import('./audio-graphs.mjs')).Occlusion(SoundProbe,data.config)}
      catch{occlusion=null}
      return
    case 'retryDetail': {
      const entries = [...failedDetails.values()]
      let retried = 0
      const pages = []
      for (const entry of entries) {
        if (entry.kind === 'mesh') {
          failed.delete(entry.id)
          if (entry.id !== 0) held.delete(entry.id)
          pages.push(entry.name)
          retried++
        } else if (entry.kind === 'material') {
          failed.delete(-entry.id - 1)
          const layer = (scenery?.materials || []).find(l => l.slot === entry.id)
          materialRequests.push({slot: entry.id, edge: entry.edge || 512, extra: !!entry.extra, flags: layer?.flags ?? 0, early: layer?.loadEarly})
          pages.push(entry.name)
          retried++
        } else if (entry.kind === 'sky') {
          backgroundRequest = !!(skyMap?.length && !reduced() && scenery?.backgroundWidth)
          pages.push(entry.name)
          retried++
        }
      }
      if (virtualPages?.failed?.size) {
        retried += virtualPages.failed.size
        virtualPages.failed.clear()
      }
      failed.clear()
      failedDetails.clear()
      if (retried > 0) mustRefresh = true
      send('embedResult', {id, value: {retried, pages}})
      return
    }
    case 'embed': {
      try {
        const {gameControls}=await import('./embed.mjs')
        const api=gameControls(g)
        if(!Object.hasOwn(api,data.method))throw Error('Unsupported embedding operation')
        const value=await api[data.method](...data.args)
        if(data.method==='sequence'){
          const action=data.args[0].op
          syncSequence(action,action==='step'||action==='seek'?JSON.parse(g.sequence_status()):value)
        }
        send('embedResult',{id,value})
      } catch(e) { send('embedResult',{id,error:message(e)}) }
      return
    }
    case 'rebind':{
      try{
        let proposal=data.reset?{}:{...remap,...data.remap}
        if(data.ref){
          if(data.key===null)delete proposal[data.ref]
          else proposal={...proposal,[data.ref]:data.key}
        }
        const mapping=resolveControls(proposal)
        send('bindings',{mapping,remap,loading:data.loading})
      }catch(e){send('bindingError',{reason:message(e),loading:data.loading})}
      return
    }
    case 'reset':
      saveOpening.leave() // Or its run would take the place of the new one.
      try{await navigate(next=>next.reset(data.seed,data.seat));return send('reset',{id})}
      catch(e){return send('invalid',{id,reason:message(e)})}
    case 'progress':
      try{g.offerProgress(JSON.stringify(data.document))}
      catch(e){send('notice',{text:'Your progress could not be read. '+message(e)})}
      return
    case 'save': return checkpoint(id)
    case 'restore':return saveOpening.start(data)
    case 'leaveSave':return saveOpening.leave()
    case 'seek':
      try {await navigate(next=>next.seek(data.tick));send('seeked',{id,tick:g.tick()})}
      catch(e){send('invalid',{id,reason:message(e)})}
      return
    case 'output':
      // Another output mode or display range: a new surface configuration.
      rendererOptions={...rendererOptions,...data.output}
      suspended=true
      await connect()
      suspended=false
      send('recovered',{id,quality,tick:g.tick()})
      return
    case 'quality':
      if (quality===data.quality) return send('recovered',{id,quality,tick:g.tick()})
      quality=data.quality
      suspended=true
      await connect()
      suspended=false
      send('recovered',{id,quality,tick:g.tick()})
      return
  }
}
// A page whose graphics crashed twice is refused an adapter until it reloads,
// which reads like a computer without a graphics processor. Only the latter is
// told to look at its settings. `device_lost` leads to the advice to reload.
const secondFailure=e=>(e?.unavailable&&adapterSeen?'device_lost: ':'')+message(e)
async function recover(e,request){
   const reason = message(e)
   const lost = !e?.final && (reason.includes('device_lost') || reason.includes('Device was lost'))
   if (g && !opened && (lost || e?.unavailable) && recoveryCount<1){
       // Nothing was playable yet, so nothing needs saving or restoring. One
       // new start tells a crash from a device that cannot run the game. The
       // browser first needs a moment to replace its GPU process.
       recoveryCount++
       console.warn('Starting the graphics again. '+reason)
       progress(.66,'Restarting the graphics')
       try{
           await pause(lossDelay)
           // After one crash the browser offers an adapter again. Look now,
           // because a second crash would hide it.
           adapterSeen||=!!await self.navigator.gpu.requestAdapter().catch(()=>null)
           await connect()
           return true
       }catch(second){return fatal(secondFailure(second))}
   }
   // Losses a minute apart, such as one for each sleep, never add up.
   if (opened && performance.now()-lastLoss>=60000) recoveryCount=0
   if (g && opened && lost && recoveryCount<2){
       recoveryCount++
       lastLoss=performance.now()
       suspended=true
       checkpoint('recovery')
       send('recovering',{reason,tick:g.tick()})
       try{
           await connect()
           suspended=false
           send('recovered',{id:request.op==='quality'?request.id:undefined,quality,tick:g.tick()})
           return true
       }catch(second){return fatal(secondFailure(second))}
   }
   fatal(reason)
}
function fatal(reason){
   suspended=true
   saveOpening.leave()
   if (g) {try {checkpoint('recovery')}catch{}}
   send('error',{reason,tick:g?.tick()??0})
}
let work=Promise.resolve()
// Run `step` between two messages.
function turn(step){
  const done=work.then(step)
  work=done.catch(()=>{})
  return done
}
// This worker keeps all WebGPU objects. An opt-in atomic build can run the
// simulation on another worker with the same module and memory and its own
// stack. The default module has no dependency on shared memory or isolation.
async function openPageStore(){
  const {openKept}=await import('./keep.mjs')
  return openKept(true,import.meta.url)
}
let readerURL=null,readWorker=false
try{
  readerURL=new URL('./runtime.mjs?geometry-reads',import.meta.url)
  readWorker=new URL(import.meta.url).search===readerURL.search
}catch{}
let ticks,tickRuntime,tickWorker,pageWorker,discardWorker
const queuedLook=[]
let queuedThrough=0
const drawWorkers=[]
function startDrawWorkers(bindings,module,memory){
  if(!bindings.pe_prepare_run || drawWorkers.length)return
  // Leave cores for the presenter, the simulation, the browser and streaming.
  const count=Math.min(4,Math.floor(navigator.hardwareConcurrency/2)-1)
  for(let i=0;i<count;i++){
    let worker
    try{
      worker=new Worker(new URL('./runtime.mjs?prepare',import.meta.url),{type:'module',name:'PsychoEngine draw lists '+(i+1)})
      worker.onerror=worker.onmessageerror=()=>console.warn('Draw-list worker unavailable')
      worker.postMessage({op:'prepare-worker',module,memory,thread:bindings.pe_thread_stack?.(2)})
      drawWorkers.push(worker)
    }catch{
      worker?.terminate()
      break
    }
  }
}
function startTicks(bindings,module,memory){
  if(!bindings.pe_cpu_run||tickWorker||navigator.hardwareConcurrency<2)return
  try{
    tickWorker=new Worker(new URL('./runtime.mjs?simulation',import.meta.url),{type:'module',name:'PsychoEngine simulation'})
    const failed=()=>{
      ticks?.free()
      ticks=null
      console.warn('Simulation worker unavailable. Continuing on the player worker.')
    }
    tickWorker.onerror=failed
    tickWorker.onmessageerror=failed
    tickWorker.postMessage({op:'tick-worker',module,memory,thread:bindings.pe_thread_stack?.(1)})
    tickRuntime=bindings
    ticks=new bindings.PendingTick()
    startDrawWorkers(bindings,module,memory)
    if(bindings.pe_discard_run && navigator.hardwareConcurrency>=4)startDiscard(module,memory)
    if(bindings.pe_page_run && navigator.hardwareConcurrency>=4)startPages(module,memory)
  }catch{
    tickWorker?.terminate()
    ticks=null
  }
}
function startDiscard(module,memory){
  try{
    discardWorker=new Worker(new URL('./runtime.mjs?discard',import.meta.url),{type:'module',name:'PsychoEngine snapshot cleanup'})
    discardWorker.onerror=discardWorker.onmessageerror=()=>console.warn('Snapshot worker unavailable. Releasing snapshots locally.')
    discardWorker.postMessage({op:'discard-worker',module,memory,thread:tickRuntime.pe_thread_stack?.(4)})
  }catch{
    discardWorker?.terminate()
  }
}
function startPages(module,memory){
  try{
    pageWorker=new Worker(new URL('./runtime.mjs?geometry',import.meta.url),{type:'module',name:'PsychoEngine geometry'})
    pageWorker.onerror=pageWorker.onmessageerror=()=>{pageWorker=null}
    pageWorker.postMessage({op:'page-worker',module,memory,thread:tickRuntime.pe_thread_stack?.(3)})
  }catch{pageWorker=null}
}
async function runTicks({module,memory,op,thread}){
  const bindings=await import('./player.js')
  bindings.initSync({module,memory,thread,thread_stack_size:2097152})
  if(op==='discard-worker')bindings.pe_discard_run()
  else if(op==='page-worker')bindings.pe_page_run()
  else {
    // Panic=abort skips Rust destructors. Only this worker can know its
    // callback has stopped. Never retire a live worker on a timeout.
    try{
      if(op==='prepare-worker')bindings.pe_prepare_run()
      else bindings.pe_cpu_run()
    }catch(error){
      bindings.pe_prepare_stopped?.()
      throw error
    }
  }
}
self.onmessage=e=>{
  if(readWorker){
    fetchPages(e.data).catch(e=>{setTimeout(()=>{throw e},0)})
    return
  }
  if(e.data.op==='tick-worker'||e.data.op==='page-worker'||e.data.op==='prepare-worker'||e.data.op==='discard-worker'){
    runTicks(e.data).catch(reason=>{setTimeout(()=>{throw reason})})
    return
  }
  work=work.then(()=>handle(e.data)).catch(error=>recover(error,e.data))
}
