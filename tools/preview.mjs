// Private WebGPU player for one authoring session. Only sealed files can be
// served to the page. The worker never accepts a JavaScript program.
import net from 'node:net'
import path from 'node:path'
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {fileURLToPath} from 'node:url'
import {initFixture,listenLocal,openGPU,previewFiles} from '../tests/runtime/harness.mjs'
import {diagnose as runWebGpuDiagnose} from '../tests/runtime/diagnostics-view.mjs'
import {shots as presetShots} from '../tests/runtime/shots.mjs'

const dir=process.argv[2], channel=path.basename(dir)
const engineRoot=fileURLToPath(new URL('..',import.meta.url))
let browser, active, timer, closing=false, mixSink=null
// What the capture is doing. `steps` counts everything it finishes, down to
// single draws and files, so the engine can tell slow work from a stuck page.
// Only work that got further counts. Reporting the same place again, from a
// timer for example, or asking for the same file again does not.
let work={phase:'load'}, steps=0
const asked=new Set()
// The page being used or loaded. Closing it stops whatever it is doing, even
// inside one long call. `cancelled` covers the moments without a page.
let current=null, cancelled=false
const step=(phase,completed,total)=>{
  const further=!phase||phase!==work.phase||completed===undefined||completed>work.completed
  if(phase)work={phase,completed,total}
  if(further)steps++
}
const hash=data=>createHash('sha256').update(data).digest('hex')
const origin='http://127.0.0.1/'
async function loadScene(q){
  const {width,height,build,seal}=q
  const key=[width,height,build,seal,!!q.compact,q.candidate?.id??'sealed'].join('/')
  step('load')
  const warm=!!browser?.isConnected()
  if(!warm){browser=await openGPU();active=null}
  if(closing){await browser.close();throw Error('Preview is closing')}
  if(active?.key===key && !active.page.isClosed())return {warm,loaded:false}
  const manifest=fs.readFileSync(path.join(q.dir,'manifest.json'))
  if(hash(manifest)!==seal)throw Error('Manifest changed during preview')
  const {files}=JSON.parse(manifest)
  const ordersName = Object.hasOwn(files, 'orders.venom') ? 'orders.venom' : 'orders.psbc'
  const candidate=new Map()
  if(q.candidate){
    if(q.candidate.parent!==seal)throw Error('Candidate belongs to a different build')
    for(const [name,id] of [[ordersName,'code'],['world.json','world']]){
      const data=fs.readFileSync(path.join(q.work,name))
      if(hash(data)!==q.candidate[id])throw Error('Changed candidate '+name)
      candidate.set(name,data)
    }
  }
  const read=name=>{
    const f=Object.hasOwn(files,name)&&files[name]
    if(!f||f.path!=='app-'+build+'/'+name||name.includes('..'))throw Error('Invalid file '+name)
    const data=fs.readFileSync(path.join(q.dir,f.path))
    if(hash(data)!==f.sha256)throw Error('Changed file '+name)
    return candidate.get(name)??data
  }
  // Keep WebGPU resources for script and lighting edits. Rebuild the
  // deterministic simulation at the requested tick using the new bytecode.
  const signature=String(!!q.compact)+'/'+Object.entries(files).filter(([n])=>!['orders.venom','orders.psbc','world.json','manifest.json'].includes(n))
    .map(([n,f])=>n+'='+f.sha256).sort().join(',')
  if(active && active.signature===signature && active.width===width && active.height===height && !active.page.isClosed()){
    const changed=await active.page.evaluate(({text,code})=>{
      const next=JSON.parse(text)
      const stable=project=>{
        const copy=structuredClone(project)
        delete copy.scripts
        delete copy.files
        for(const key of ['sun','sunStrength','clouds','rain','fog','wind','exposure','dayCycle'])delete copy.game.environment[key]
        return JSON.stringify(copy)
      }
      if(stable(next)!==stable(world))return false
      const updated=new g.constructor(text,Uint8Array.from(atob(code),c=>c.charCodeAt(0)))
      const initial=updated.save()
      g.free()
      window.g=updated
      window.opening=initial
      window.world=next
      return true
    },{text:read('world.json').toString(),code:read(ordersName).toString('base64')})
    if(changed){
      active.key=key
      active.code=read(ordersName)
      return {warm,loaded:false,reloaded:true}
    }
  }
  const page=await browser.newPage({viewport:{width,height},serviceWorkers:'block'})
  try {
    current=page
    if(cancelled)throw Error('Capture cancelled')
    const deliver=previewFiles(read)
    await page.exposeFunction('previewStep',step)
    await page.route('**/*',async route=>{
      const url=route.request().url()
      if(!asked.has(url)){asked.add(url);step()}
      if(url===origin)return route.fulfill({contentType:'text/html',body:'<!doctype html><style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style><canvas></canvas>'})
      if(url===origin+'__mix_chunk'&&route.request().method()==='POST'&&mixSink){
        const chunk=route.request().postDataBuffer()
        if(!chunk||chunk.length%4!==0||mixSink.written+chunk.length>mixSink.limit)return route.fulfill({status:400,body:'bad audio chunk'})
        fs.writeSync(mixSink.fd,chunk,0,chunk.length)
        mixSink.written+=chunk.length
        return route.fulfill({status:204,body:''})
      }
      const prefix=origin+'app-'+build+'/'
      if(!url.startsWith(prefix))return route.abort()
      const name=url.slice(prefix.length)
      if(name==='mix.mjs'){
        return route.fulfill({body:fs.readFileSync(path.join(engineRoot,'tests/runtime/cinema-mix.mjs')),contentType:'text/javascript'})
      }
      if(name==='manifest.json'){
        return route.fulfill({body:manifest,contentType:'application/json'})
      }
      const file=Object.hasOwn(files,name)&&files[name]
      if(!file&&(name==='audio.mjs'||name==='audio-graphs.mjs'||name==='levels.mjs')){
        return route.fulfill({body:fs.readFileSync(path.join(engineRoot,'web',name)),contentType:'text/javascript'})
      }
      if(!file||file.path!=='app-'+build+'/'+name||name.includes('..'))return route.abort()
      try {
        await deliver(route,name,file.type)
      }catch{await route.abort().catch(()=>{})}
    })
    await page.goto(origin)
    await page.evaluate(installReplay)
    await page.evaluate(installLevels,!!q.compact)
    await page.evaluate('window.lensOf='+lensOf)
    const app='app-'+build
    await initFixture(page,{width,height,client:app,content:app,scale:1,compact:!!q.compact,previewRanges:true,wholeTextures:true})
    await page.evaluate(async app=>{
      if(world.game.play?.levels?.cells?.stream)window.finishCells=(await import('./'+app+'/levels.mjs')).finishCellFrame
      await fillPages()
      window.opening=g.save()
      window.shownLevel=levelNow()
    },app)
    await active?.page.close()
    active={page,key,signature,width,height,code:read(ordersName),build}
    return {warm,loaded:true}
  }catch(e){await page.close();throw e}
}
// Simulate in short slices. A whole recording in one call would block the page
// for minutes and look the same as a crash.
function installReplay(){
  window.advanceTo=async(tick,phase='replay',total=tick)=>{
    for(;;){
      const start=performance.now()
      while(g.tick()<tick&&performance.now()-start<250){
        const from=g.tick()
        g.advance(Math.min(4,tick-from))
        if(g.tick()===from)return
      }
      if(g.tick()>=tick)return
      await previewStep(phase,g.tick(),total)
    }
  }
  // Play the whole recording and check it, as g.restore does, then go to `tick`.
  window.replayTo=async(recording,tick)=>{
    if(!recording){
      g.restore(opening)
      return advanceTo(tick)
    }
    if(recording.epochs?.length)g.restore(JSON.stringify(recording))
    else{
      g.reset(recording.seed,recording.seat)
      for(const input of recording.inputs)g.command(typeof input==='string'?input:JSON.stringify(input))
      await advanceTo(recording.ticks)
      // `integrity` covers the seed, every input, the length and the digest.
      const played=JSON.parse(g.save())
      for(const key of ['version','simulation','ticks','digest','integrity'])
        if(played[key]!==recording[key])throw Error('Recording mismatch: '+key)
    }
    if(g.digest()!==recording.digest)throw Error('Recording digest mismatch')
    if(tick>recording.ticks)throw Error('Requested tick exceeds recording')
    // Going back uses a snapshot when one is held. They cover the last 5,760
    // ticks. Before that the run starts over, so take it in slices again.
    if(recording.ticks-tick>5000){
      g.seek(0)
      await advanceTo(tick)
    }else g.seek(tick)
  }
}
// Give the renderer the scene of the level that the simulation is in. A clip
// can cross into another one, and the next capture can start before that.
function installLevels(compact){
  window.levelNow=()=>g.levelStatus?JSON.parse(g.levelStatus())?.id:null
  window.levelPrefix=''
  window.showLevel=async()=>{
    const id=levelNow()
    if(id===shownLevel)return
    const {stream,scenes}=JSON.parse(await fetchItem('levels.json',true))
    // The cells of a streamed world share the scene of the opening one.
    if(!stream){
      const prefix=scenes[id],raw=await fetchItem(prefix+'scenery.json',true),graph=JSON.parse(raw)
      const materials=graph.materials??[],none=new Uint8Array()
      const prepared=await r.prepareLevel(g,id,raw,await fetchFoundation(prefix,graph.pages),
        materials.length?await fetchItem(prefix+'materials/coarse.mat'):none,
        JSON.parse(g.levelHeader()).environment.sky?.asset?await fetchItem(prefix+'world.sky'):none)
      shownLevel=null
      r.commitLevel(g,prepared)
      if(!compact&&graph.backgroundWidth)await loadBackground(await fetchItem(prefix+'background.sky'))
      for(const m of materials)r.materials(await fetchItem(prefix+'materials/'+m.slot+'-'+(compact?256:m.detailEdge??512)+'.mat'))
      showPages(graph.pages,prefix)
      await fillPages()
      levelPrefix=prefix
    }
    shownLevel=id
  }
}
// Run the interface from the first tick, beside the game.
async function openInterface({options,size,app,tick,profile}){
  const digest=g.digest()
  const {presentation}=await (await fetch(app+'/manifest.json')).json()
  window.host=await interfaceHost({r,g,read:fetchItem,world,presentation,size,options,audio:'./'+app+'/audio.mjs',profile})
  window.interfaceTo=to=>host.advance(to,async t=>{t?g.advance(1):g.seek(0)},t=>previewStep('interface',t,tick))
  await interfaceTo(tick)
  if(g.digest()!==digest)throw Error('Replay for the interface reached another state')
}
async function pose({tick,recording}){
  leavePast()
  await replayTo(recording,tick)
  if(g.tick()!==tick)throw Error('Run ended at '+g.tick()+', requested '+tick)
  return g.digest()
}
// The camera `spec` of a view at the game's tick.
function lensOf(spec){
  const cameras=world.scene.entities.filter(e=>e.components.Camera)
  let cam
  if(spec==null||spec==='$game')cam=JSON.parse(g.game_camera(1))
  if(!cam&&typeof spec==='object'&&spec!==null)cam=spec
  if(!cam){
    const c=spec==null?cameras[0]:cameras.find(e=>e.id===spec)
    if(!c)throw Error('Unknown camera '+spec+'. Available cameras: '+cameras.map(c=>c.id).join(', '))
    cam={...c.components.Camera,eye:c.components.Transform.translation}
  }
  const {eye,target,fov=48,roll=0}=cam
  if(![eye,target].every(p=>Array.isArray(p)&&p.length===3&&p.every(Number.isFinite))||
     Math.hypot(...eye.map((x,i)=>x-target[i]))<.001||!Number.isFinite(fov)||fov<1||fov>=179||!Number.isFinite(roll))
    throw Error('Use distinct eye and target vectors with three numbers and a field of view in degrees')
  const lens={eye,target,fov,roll}
  // What a camera may set beyond its pose, passed on as the player does.
  for(const key of ['nearMeters','farMeters','viewmodelFov','viewmodelNearMeters','viewmodel','grade','optics','filmLights','up'])
    if(cam[key]!=null)lens[key]=cam[key]
  return lens
}
async function drawView({spec,tick,interfaceMode,count,first,clip=false,jitter=true,debug=0}){
  const look=()=>lensOf(spec)
  await along(tick,spec,look,interfaceMode?interfaceTo:to=>advanceTo(to,'replay',tick))
  if(tick!==g.tick())throw Error('Simulation ended before tick '+tick)
  await showLevel()
  // The other passes do not show water or fire.
  await follow(spec,look,first?restBefore(tick):undefined,!!debug)
  const lens=look(),{eye}=lens,past=pastRun()
  const present=async(reset,extra)=>{
    await new Promise(requestAnimationFrame)
    if(!r.draw(g,JSON.stringify({...lens,...past,scale:1,alpha:1,seconds:tick/60,jitter,cut:reset,clearGi:reset,...extra})))throw Error('No frame presented')
    await previewStep()
  }
  if(first)r.freshCapture?.(clip)
  // Every frame shows all of a streamed world that its camera can see. A
  // file that can't be used, or a minute of loading, leaves the rest out.
  let cells
  if(window.finishCells){
    const end=performance.now()+60000
    let missing=0
    await finishCells(r,g,eye,path=>{
      if(performance.now()>end)throw Error('Streamed cells took too long')
      return fetchItem(path)
    }).catch(()=>{
      const want=JSON.parse(r.cellWantsAt(g,...eye))
      missing=want.cells.length+want.pages.length
    })
    cells={missing,settled:!missing}
  }
  await settlePages(present)
  const observed=debug?{debug}:{}
  // A held view loads all its tiles before the warmup, which starts afresh.
  // These draws are always beauty, since only that pass asks for tiles.
  // This renderer stays warm between requests, so its frame count already
  // varies and nothing is gained from whole dither periods. The later frames
  // of a clip are drawn once each and take their tiles as the player does.
  const tiles=first?await settleTiles(present,{period:1,prefix:levelPrefix}):null
  // With 8 warmup frames or more the bounce light of a still comes to rest first,
  // in frames without a picture, and the still goes on until its level of detail
  // has too, as in the desktop's preview worker.
  const settle=first&&count>8
  if(settle&&r.lightSettling){
    for(let i=0;i<120;i++){await present(i===0,{...observed,settle});if(!r.lightSettling())break}
    observed.clearGi=false
  }
  for(let i=0,calm=0;i<count||settle&&calm<8&&i<count+120;i++){
    await present(first&&i===0,observed)
    calm=r.settling?.()?0:calm+1
  }
  if(!first)await serveTiles(levelPrefix)
  let layer=null
  if(interfaceMode==='layer'){
    const bytes=await host.pixels()
    layer=''
    for(let i=0;i<bytes.length;i+=32768)layer+=String.fromCharCode(...bytes.subarray(i,i+32768))
    layer=btoa(layer)
  }
  return {lens,tiles,layer,cells}
}
function wavHeader(samples){
  const len=samples*4
  const h=Buffer.alloc(44)
  h.write('RIFF',0)
  h.writeUInt32LE(len+36,4)
  h.write('WAVEfmt ',8)
  h.writeUInt32LE(16,16)
  h.writeUInt16LE(1,20)
  h.writeUInt16LE(2,22)
  h.writeUInt32LE(48000,24)
  h.writeUInt32LE(192000,28)
  h.writeUInt16LE(4,32)
  h.writeUInt16LE(16,34)
  h.write('data',36)
  h.writeUInt32LE(len,40)
  return h
}
async function renderClipAudio({spec,tick,samples,recording,build,app}){
  const prerollTicks=tick<=1800?tick:300
  const baseTick=tick-prerollTicks
  const offset=prerollTicks*800
  const totalSamples=offset+samples
  const targetEndTick=tick+Math.ceil(samples/800)
  const maxTick=recording?Math.min(targetEndTick,recording.ticks):targetEndTick
  await replayTo(recording,baseTick)
  const [{soundtrack},{audioConfig,Mixer,heard=camera=>camera},{presentation}]=await Promise.all([
    import('./'+app+'/mix.mjs'),
    import('./'+app+'/audio.mjs'),
    fetch(app+'/manifest.json').then(r=>r.json())
  ])
  const baseAudio=audioConfig(world.game.play?.audio,presentation?.audio)||{}
  const cameras=world.scene.entities.filter(e=>e.components.Camera)
  const resolveLens=()=>{
    let cam
    if(spec==null||spec==='$game')cam=JSON.parse(g.game_camera(1))
    if(!cam&&typeof spec==='object'&&spec!==null)cam=spec
    if(!cam){
      const c=spec==null?cameras[0]:cameras.find(e=>e.id===spec)
      if(!c)throw Error('Unknown camera '+spec)
      cam={...c.components.Camera,eye:c.components.Transform.translation}
    }
    return {eye:cam.eye,target:cam.target,fov:cam.fov??48,roll:cam.roll??0,cut:!!cam.cut}
  }
  // What a player's probe measures beside the game, tick by tick: the walls
  // before each 3D sound, and where the zones tied to an entity stand.
  let probe
  if(baseAudio.graphMix?.spatial||baseAudio.graphMix?.zones?.some(z=>z.entity)){
    const m=new Mixer(baseAudio,{sound:true,volume:1},build)
    await m.graphLoad
    if(m.errors.length)throw Error('Occlusion: '+m.errors.join(', '))
    const [{Occlusion},{SoundProbe}]=await Promise.all([import('./'+app+'/audio-graphs.mjs'),import('./'+app+'/player.js')])
    if(m.occlusion)probe=new Occlusion(SoundProbe,m.occlusion)
  }
  // Fallback physics-collider occlusion & dynamic entity-tied room tracking for WASM builds
  // whose SoundProbe does not yet emit `{voice, obstruction}` / `{rooms}` rows directly.
  const gm=baseAudio.graphMix||{}
  const tiedZones=(gm.zones||[]).filter(z=>z&&typeof z.entity==='string')
  const tiedEntityIds=[...new Set(tiedZones.map(z=>z.entity))]
  const prevZonePos=new Map()
  const occRaw=gm.spatial&&typeof gm.spatial==='object'?gm.spatial.occlusion:undefined
  const occEnabled=Boolean(gm.spatial&&typeof gm.spatial==='object')&&occRaw!==false&&occRaw?.enabled!==false
  const occCfg=occEnabled?{
    defaultMat:{transmission:occRaw?.default?.transmission??0.12,lowpass:occRaw?.default?.lowpass??900},
    materials:occRaw?.materials||{},
    surfaces:occRaw?.surfaces||{},
    layers:Array.isArray(occRaw?.layers)?occRaw.layers:[],
    ignore:new Set(Array.isArray(occRaw?.ignore)?occRaw.ignore:[]),
    rays:Math.max(1,Math.min(64,occRaw?.rays??5)),
    radius:occRaw?.radius??0.35,
    clearance:occRaw?.clearance??0.5,
  }:null
  const occBodies=[]
  const dynamicBodyIds=[]
  if(occCfg){
    for(const ent of (world.scene?.entities||[])){
      const body=ent?.components?.Body
      if(!body||body.sensor)continue
      const tr=ent.components?.Transform||{}
      const kind=body.kind||'dynamic'
      const pos=Array.isArray(tr.translation)&&tr.translation.length===3?[...tr.translation]:[0,0,0]
      const rot=Array.isArray(tr.rotation)&&tr.rotation.length===4?[...tr.rotation]:[0,0,0,1]
      const shape=body.shape||{type:'box',halfExtents:[0.5,0.5,0.5]}
      let half=[0.5,0.5,0.5]
      if(shape.type==='box'&&Array.isArray(shape.halfExtents))half=[...shape.halfExtents]
      else if(shape.type==='sphere'&&Number.isFinite(shape.radius))half=[shape.radius,shape.radius,shape.radius]
      else if(shape.type==='capsule'&&Number.isFinite(shape.radius))half=[shape.radius,shape.radius+(shape.halfHeight||0),shape.radius]
      occBodies.push({id:ent.id,kind,pos,rot,half,layer:body.layer??0xffffffff})
      if(kind!=='static'&&dynamicBodyIds.length<16)dynamicBodyIds.push(ent.id)
    }
  }
  const DISC=[[1,0],[-1,0],[0,1],[0,-1],[0.70710677,0.70710677],[-0.70710677,-0.70710677],[0.70710677,-0.70710677],[-0.70710677,0.70710677]]
  const occMaterial=b=>{
    let mname=occCfg.surfaces[b.id]
    if(!mname){
      const hit=occCfg.layers.find(l=>(l.mask&b.layer)!==0)
      if(hit)mname=hit.material
    }
    const m=mname&&occCfg.materials[mname]
    return m?{transmission:m.transmission??occCfg.defaultMat.transmission,lowpass:m.lowpass??occCfg.defaultMat.lowpass}:occCfg.defaultMat
  }
  const rayHitBox=(ox,oy,oz,dx,dy,dz,maxD,b)=>{
    const [cx,cy,cz]=b.pos,[hx,hy,hz]=b.half
    const [qx,qy,qz,qw]=b.rot
    // Rotate ray into box local frame by q^-1 = (-qx,-qy,-qz,qw)
    const rx=ox-cx,ry=oy-cy,rz=oz-cz
    const rotInv=(vx,vy,vz)=>{
      const tx=2*(-qy*vz+qz*vy),ty=2*(-qz*vx+qx*vz),tz=2*(-qx*vy+qy*vx)
      return [vx+qw*tx+(-qy*tz+qz*ty),vy+qw*ty+(-qz*tx+qx*tz),vz+qw*tz+(-qx*ty+qy*tx)]
    }
    const [lox,loy,loz]=rotInv(rx,ry,rz)
    const [ldx,ldy,ldz]=rotInv(dx,dy,dz)
    let tmin=0,tmax=maxD
    const slab=(o,d,h)=>{
      if(Math.abs(d)<1e-8)return o>=-h&&o<=h
      const inv=1/d
      let t1=(-h-o)*inv,t2=(h-o)*inv
      if(t1>t2){const tmp=t1;t1=t2;t2=tmp}
      if(t1>tmin)tmin=t1
      if(t2<tmax)tmax=t2
      return tmin<=tmax
    }
    if(!slab(lox,ldx,hx)||!slab(loy,ldy,hy)||!slab(loz,ldz,hz))return null
    return tmin>=0&&tmin<=maxD?tmin:null
  }
  const measureFallbackPath=(eye,src)=>{
    const lx=src[0]-eye[0],ly=src[1]-eye[1],lz=src[2]-eye[2]
    const dist=Math.hypot(lx,ly,lz)
    if(dist<0.002)return [1,20000,1,20000]
    const dx=lx/dist,dy=ly/dist,dz=lz/dist
    const px=Math.abs(dy)>0.9?1:0,py=Math.abs(dy)>0.9?0:1,pz=0
    let ux=dy*pz-dz*py,uy=dz*px-dx*pz,uz=dx*py-dy*px
    const ul=Math.hypot(ux,uy,uz)||1
    ux/=ul;uy/=ul;uz/=ul
    const vx=dy*uz-dz*uy,vy=dz*ux-dx*uz,vz=dx*uy-dy*ux
    const nearC=Math.min(occCfg.clearance,0.5*dist),farC=occCfg.clearance
    const rays=occCfg.rays,extra=Math.max(0,rays-1)
    let passSum=0,hzSum=0
    for(let ri=0;ri<rays;ri++){
      let tx=src[0],ty=src[1],tz=src[2]
      if(ri>0){
        const j=ri-1
        let ox,oy
        if(j<DISC.length){ox=DISC[j][0];oy=DISC[j][1]}
        else{const idx=(j-DISC.length)+0.5,r=Math.min(1,Math.sqrt(idx/Math.max(1,extra-DISC.length))),a=idx*2.3999632;ox=Math.cos(a)*r;oy=Math.sin(a)*r}
        tx+=(ux*ox+vx*oy)*occCfg.radius;ty+=(uy*ox+vy*oy)*occCfg.radius;tz+=(uz*ox+vz*oy)*occCfg.radius
      }
      const sx=tx-eye[0],sy=ty-eye[1],sz=tz-eye[2],sd=Math.hypot(sx,sy,sz)
      let oneT=1,oneLp=20000
      if(sd>=0.002){
        const rdx=sx/sd,rdy=sy/sd,rdz=sz/sd
        for(const b of occBodies){
          if(occCfg.ignore.has(b.id))continue
          const ht=rayHitBox(eye[0],eye[1],eye[2],rdx,rdy,rdz,sd-0.001,b)
          if(ht!==null&&ht>=nearC&&ht<=sd-farC){
            const m=occMaterial(b)
            oneT*=m.transmission
            if(m.lowpass<oneLp)oneLp=m.lowpass
          }
        }
      }
      passSum+=oneT;hzSum+=oneLp
    }
    return [passSum/rays,hzSum/rays,1,20000]
  }
  const graphSpecs=baseAudio.graphs||{}
  const graphCues=baseAudio.cues||{}
  const isContinuousCue=cue=>{
    const gname=graphCues[cue]?.graph??cue
    return Boolean(graphSpecs[gname]?.continuous)
  }
  const finiteCueSamples=cue=>{
    const gname=graphCues[cue]?.graph??cue
    const dur=graphSpecs[gname]?.duration
    return Number.isFinite(dur)?Math.ceil(dur*48000):48000
  }
  const fallbackTracked=[]
  let fallbackVoiceSeq=0
  const streamCfg=world.game?.play?.levels?.cells?.stream
  const streamCellSize=world.game?.play?.levels?.cells?.size||0
  const streamFocusId=streamCfg?.recenter!=null?(Array.isArray(streamCfg.focus)?streamCfg.focus[0]:world.game?.play?.levels?.cells?.focus):null
  let prevFocusPos=null
  const recenterShift=[0,0,0]
  const sampleActors=ids=>{
    if(!ids.length||typeof g.motion_sample!=='function')return {}
    try{return JSON.parse(g.motion_sample(ids,1))?.actors||{}}catch{return {}}
  }
  const rooms=[]
  const acoustics=[]
  const listeners=[]
  const events=[]
  const seenCooldown=new Map()
  const cursors=new Map()
  let eventCursor=0
  if(baseTick>0){
    const prior=JSON.parse(g.events(0))
    for(const e of prior){
      if(e.tick>=baseTick)break
      eventCursor++
      if(e.kind!=='audio')continue
      try{
        const d=JSON.parse(e.detail)
        if(d?.cursor){
          if(d.cursor.playing)cursors.set(d.cursor.instance,d.cursor)
          else cursors.delete(d.cursor.instance)
        }
      }catch{}
    }
  }
  const flushCursor=(inst,endSample)=>{
    const row=cursors.get(inst)
    if(!row||!row.playing)return
    const startTick=Math.max(baseTick,row.tick)
    const startSample=(startTick-baseTick)*800
    const untilSample=Math.min(endSample,totalSamples)
    if(untilSample<=startSample||startSample>=totalSamples)return
    const elapsedTicks=startTick-row.tick
    const rate=row.rate||1
    const srcRate=row.sourceRate||48000
    const pos=(row.sourceSample||0)+(row.sourceFraction||0)+elapsedTicks*srcRate/60*rate
    const wrapped=row.loop&&row.frames>0?((pos%row.frames)+row.frames)%row.frames:pos
    if(!row.loop&&row.frames>0&&wrapped>=row.frames)return
    const whole=Math.floor(wrapped)
    const frac=wrapped-whole
    events.push({
      id:'cursor-'+inst+'-'+row.generation+'-'+row.revision+'-'+startSample,
      cue:row.cue,sample:startSample,untilSample,tick:row.tick,
      cursor:{...row,sourceSample:whole,sourceFraction:frac,rate}
    })
  }
  let shown=performance.now()
  for(let t=baseTick;t<=maxTick;t++){
    if(performance.now()-shown>250){
      await previewStep('listen',t-baseTick,maxTick-baseTick)
      shown=performance.now()
    }
    if(t>baseTick){
      g.advance(1)
      if(g.tick()!==t)break
    }
    const lens=resolveLens()
    const play=JSON.parse(g.hud()).play
    const tension=typeof play?.tension==='number'?Math.max(0,Math.min(1,play.tension)):0
    // Detect floating-origin recenter shift when WASM hud does not yet emit `play.soundFrame`.
    let effSoundFrame=play?.soundFrame
    let synthShift=false
    if(!effSoundFrame&&streamFocusId&&streamCellSize>0){
      const fa=sampleActors([streamFocusId])[streamFocusId]
      const fp=fa?.translation
      if(Array.isArray(fp)&&fp.length===3){
        if(prevFocusPos){
          for(let ax=0;ax<3;ax++){
            const jump=prevFocusPos[ax]-fp[ax]
            if(Math.abs(jump)>=streamCellSize*0.8){
              recenterShift[ax]+=Math.round(jump/streamCellSize)*streamCellSize
            }
          }
        }
        prevFocusPos=[...fp]
      }
      if(recenterShift[0]||recenterShift[1]||recenterShift[2]){
        effSoundFrame={offset:recenterShift,carried:true}
        synthShift=true
      }
    }
    const ear=heard(lens,effSoundFrame)
    const sample=(t-baseTick)*800
    const batch=JSON.parse(g.events(eventCursor))
    eventCursor+=batch.length
    const measured=probe?.measure(g,lens.eye,batch)||[]
    if(probe?.error)throw Error('Occlusion: '+probe.error)
    const hasNativeRooms=measured.some(r=>Array.isArray(r?.rooms))
    const hasNativeObs=measured.some(r=>r?.voice!=null&&Array.isArray(r?.obstruction)&&r.obstruction.length===4)
    for(const {voice,obstruction} of measured)if(voice!=null&&Array.isArray(obstruction)&&obstruction.length===4&&sample<totalSamples)acoustics.push({voice,sample,obstruction})
    let place=measured.find(r=>Array.isArray(r?.rooms))
    // Fallback entity-tied rooms pose tracking when SoundProbe didn't emit `{rooms}` rows
    if(!hasNativeRooms&&tiedZones.length&&sample<totalSamples){
      const sampled=sampleActors(tiedEntityIds)
      const roomRows=[]
      let bestSend=0,bestZone=null
      for(const z of tiedZones){
        const a=sampled[z.entity]
        const ent=world.scene?.entities?.find(e=>e.id===z.entity)
        const basePos=a?.translation??ent?.components?.Transform?.translation
        if(!Array.isArray(basePos)||basePos.length!==3)continue
        const pos=[basePos[0]+(synthShift?recenterShift[0]:0),basePos[1]+(synthShift?recenterShift[1]:0),basePos[2]+(synthShift?recenterShift[2]:0)]
        const rot=Array.isArray(a?.rotation)&&a.rotation.length===4?a.rotation:(ent?.components?.Transform?.rotation??[0,0,0,1])
        const prev=prevZonePos.get(z.id)
        const isCut=t===baseTick||ear.cut
        const vel=prev&&!isCut?[(pos[0]-prev[0])*60,(pos[1]-prev[1])*60,(pos[2]-prev[2])*60]:[0,0,0]
        prevZonePos.set(z.id,pos)
        roomRows.push({zone:z.id,at:pos,rotation:rot,velocity:vel,level:1})
        if(Array.isArray(z.center)&&Array.isArray(z.halfExtents)){
          const [rx,ry,rz]=[ear.eye[0]-pos[0],ear.eye[1]-pos[1],ear.eye[2]-pos[2]]
          const [qx,qy,qz,qw]=[-rot[0],-rot[1],-rot[2],rot[3]]
          const [tx,ty,tz]=[2*(qy*rz-qz*ry),2*(qz*rx-qx*rz),2*(qx*ry-qy*rx)]
          const lx=rx+qw*tx+(qy*tz-qz*ty),ly=ry+qw*ty+(qz*tx-qx*tz),lz=rz+qw*tz+(qx*ty-qy*tx)
          const dx=Math.max(0,Math.abs(lx-z.center[0])-z.halfExtents[0])
          const dy=Math.max(0,Math.abs(ly-z.center[1])-z.halfExtents[1])
          const dz=Math.max(0,Math.abs(lz-z.center[2])-z.halfExtents[2])
          const d=Math.hypot(dx,dy,dz)
          const send=d===0?(z.send??0):(z.fade>0&&d<z.fade?(z.send??0)*(1-d/z.fade):0)
          if(send>bestSend){bestSend=send;bestZone=z.id}
        }
      }
      place={rooms:roomRows,...(bestZone?{room:{zone:bestZone,send:bestSend}}:{}),cut:false}
    }
    if(place)rooms.push({sample,rooms:place.rooms})
    listeners.push({
      sample,
      eye:ear.eye,target:ear.target,roll:ear.roll,
      cut:t===baseTick||t===1||ear.cut||!!place?.cut,tension,...(place?.room&&{room:place.room})
    })
    const batchFallbackObs=new Map()
    if(occCfg&&!hasNativeObs){
      if(dynamicBodyIds.length){
        const dyn=sampleActors(dynamicBodyIds)
        for(const b of occBodies){
          const a=dyn[b.id]
          if(Array.isArray(a?.translation)&&a.translation.length===3)b.pos=[...a.translation]
          if(Array.isArray(a?.rotation)&&a.rotation.length===4)b.rot=[...a.rotation]
        }
      }
      for(const e of batch){
        if(e.kind!=='audio'&&!(baseAudio.events&&Object.hasOwn(baseAudio.events,e.kind)))continue
        let pkt
        if(e.kind==='audio'){try{pkt=JSON.parse(e.detail)}catch{continue}}
        else{const m=baseAudio.events[e.kind];pkt=typeof m==='string'?{cue:m}:(m&&typeof m==='object'?m:null)}
        if(!pkt||typeof pkt!=='object'||pkt.cursor)continue
        const delta=Number.isInteger(pkt.offsetSamples)&&pkt.offsetSamples>=0&&pkt.offsetSamples<800?pkt.offsetSamples:0
        const evS=(e.tick-baseTick)*800+delta
        if(pkt.move){
          for(const tv of fallbackTracked){
            if(tv.name===pkt.move&&!tv.replaced){
              const dt=Math.max(0,evS-tv.epoch)/48000
              tv.at=Array.isArray(pkt.at)?[...pkt.at]:[tv.at[0]+tv.vel[0]*dt,tv.at[1]+tv.vel[1]*dt,tv.at[2]+tv.vel[2]*dt]
              tv.vel=Array.isArray(pkt.velocity)?[...pkt.velocity]:[0,0,0]
              tv.epoch=evS
            }
          }
          continue
        }
        if(pkt.stop){
          for(const tv of fallbackTracked){
            if(tv.name===pkt.stop&&!tv.replaced){tv.stopped=true;tv.end=Math.min(tv.end,evS+48000)}
          }
          continue
        }
        if(pkt.cue&&Array.isArray(pkt.at)&&pkt.at.length===3){
          if(e.voice==null)e.voice='v'+(fallbackVoiceSeq++)
          const isC=isContinuousCue(pkt.cue)
          const vname=isC?(pkt.instance??pkt.cue):e.voice
          if(isC){
            for(const tv of fallbackTracked){
              if(tv.name===vname){tv.replaced=true;if(!tv.stopped)tv.end=Math.min(tv.end,evS)}
            }
          }
          const end=isC?Number.MAX_SAFE_INTEGER:(evS+finiteCueSamples(pkt.cue)*2+800)
          fallbackTracked.push({name:vname,voice:e.voice,replaced:false,stopped:false,start:evS,end,at:[...pkt.at],vel:Array.isArray(pkt.velocity)?[...pkt.velocity]:[0,0,0],epoch:evS})
        }
      }
      for(const tv of fallbackTracked){
        const smp=Math.max(sample,tv.start)
        if(tv.start>=sample+800||tv.end<=smp||smp>=totalSamples)continue
        const dt=Math.max(0,smp-tv.epoch)/48000
        const src=[tv.at[0]+tv.vel[0]*dt,tv.at[1]+tv.vel[1]*dt,tv.at[2]+tv.vel[2]*dt]
        const obs=measureFallbackPath(lens.eye,src)
        acoustics.push({voice:tv.voice,sample:smp,obstruction:obs})
        batchFallbackObs.set(tv.voice,obs)
      }
    }
    for(let idx=0;idx<batch.length;idx++){
      const e=batch[idx]
      const mapped=baseAudio.events&&Object.hasOwn(baseAudio.events,e.kind)?baseAudio.events[e.kind]:null
      if(e.kind!=='audio'&&!mapped)continue
      let data
      if(e.kind==='audio'){
        try{data=JSON.parse(e.detail)}catch{continue}
      }else if(typeof mapped==='string'){
        data={cue:mapped}
      }else if(mapped&&typeof mapped==='object'){
        const spacing=mapped.minTicks||0
        const prev=seenCooldown.get(e.kind)
        if(prev!=null&&e.tick-prev<spacing)continue
        seenCooldown.set(e.kind,e.tick)
        data={...mapped}
        delete data.minTicks
      }else continue
      if(!data||typeof data!=='object')continue
      if(data.cursor){
        const inst=data.cursor.instance
        const curSample=(e.tick-baseTick)*800
        if(cursors.has(inst))flushCursor(inst,curSample)
        if(data.cursor.playing)cursors.set(inst,data.cursor)
        else cursors.delete(inst)
        continue
      }
      const delta=Number.isInteger(data.offsetSamples)&&data.offsetSamples>=0&&data.offsetSamples<800?data.offsetSamples:0
      const evSample=(e.tick-baseTick)*800+delta
      if(evSample<0||evSample>=totalSamples)continue
      const clean={...data}
      delete clean.offsetSamples
      if(typeof clean.spatial!=='object'||clean.spatial===null||Array.isArray(clean.spatial))delete clean.spatial
      if(synthShift&&Array.isArray(clean.at)&&clean.at.length===3){
        clean.at=[clean.at[0]+recenterShift[0],clean.at[1]+recenterShift[1],clean.at[2]+recenterShift[2]]
      }
      clean.id='ev-'+e.tick+'-'+(eventCursor-batch.length+idx)
      clean.tick=e.tick
      clean.sample=evSample
      if(e.voice!=null){
        clean.voice=e.voice
        const nativeObs=measured.find(r=>r.voice===e.voice&&Array.isArray(r.obstruction)&&r.obstruction.length===4)?.obstruction
        const obs=nativeObs??batchFallbackObs.get(e.voice)
        if(obs)clean.obstruction=obs
      }
      events.push(clean)
    }
  }
  probe?.free()
  for(const inst of cursors.keys())flushCursor(inst,totalSamples)
  events.sort((a,b)=>a.sample-b.sample)
  const send=async interleaved=>{
    const pcm16=new Int16Array(interleaved.length)
    for(let i=0;i<interleaved.length;i++){
      const v=interleaved[i]
      pcm16[i]=Math.max(-32768,Math.min(32767,Math.round(v*32768)))
    }
    const res=await fetch('/__mix_chunk',{method:'POST',body:pcm16.buffer})
    if(!res.ok)throw Error('Failed to write preview audio chunk')
  }
  const report=await soundtrack(
    {samples,offset,events,listeners,audio:{},rooms,acoustics},
    baseAudio,build,send,
    (done,total)=>previewStep('audio',done,total)
  )
  return {...report,eventCount:events.length,listenerCount:listeners.length,prerollTicks}
}
// Each series gets its own command stream and temporal state. A second
// view of a fixed tick must not generate a second simulation advance.
async function resetSeries({seed,seat=0,commands=[],state,code}){
  if(window.baseGame){
    g.free()
    window.g=baseGame
    delete window.baseGame
  }
  if(state!==undefined){
    const scene=structuredClone(world)
    if(!scene.game.play)throw Error("Changing initial state requires a scripted game")
    scene.game.play.state=state
    const next=new g.constructor(JSON.stringify(scene),Uint8Array.from(atob(code),c=>c.charCodeAt(0)))
    window.baseGame=g
    window.g=next
  }
  leavePast()
  g.reset(seed??world.game.seed,seat)
  for(const [i,cmd] of commands.entries()){
    g.command(JSON.stringify({seat,id:'sample-'+i,...cmd}))
  }
  return {seed:seed??world.game.seed,seat}
}
async function inspectTile(){
  const report=JSON.parse(r.report())
  return {frame:r.frame_number(),tick:g.tick(),digest:g.digest(),internal:report.internal}
}
async function sweep(q,status,page){
  const {width,height,warmup,work,series,jitter}=q, tiles=[], images=[]
  const total=series.reduce((n,row)=>n+row.samples.length,0)
  step('frames',0,total)
  try{
  for(const [index,row] of series.entries()){
    const {seed,seat}=await page.evaluate(resetSeries,{...row,code:row.state===undefined?undefined:active.code.toString("base64")})
    const commandDigest=hash(JSON.stringify([row.state,row.commands??[]]))
    for(const sample of row.samples){
      const {camera:spec,tick,label}=sample
      const {lens,tiles:virtualTiles,cells:streamedCells}=await page.evaluate(drawView,{spec,tick,count:warmup+1,first:true,jitter})
      const stamp=await page.evaluate(inspectTile)
      if(stamp.tick!==tick)throw Error('Sampled a different tick')
      const png=await page.screenshot({type:'png',timeout:15000})
      fs.writeFileSync(path.join(work,'tile-'+tiles.length+'.png'),png)
      images.push(png.toString('base64'))
      step('frames',tiles.length+1,total)
      tiles.push({series:index,seed,seat,label,commandDigest,lens,sha256:hash(png),...(virtualTiles&&{virtualTiles}),...(streamedCells&&{streamedCells}),...stamp})
    }
  }
  } finally {
    await page.evaluate(()=>{
      if(window.baseGame){g.free();window.g=baseGame;delete window.baseGame}
    })
  }
  const columns=Math.min(tiles.length,q.columns??3)
  const {sheet,thumb}=await page.evaluate(async({images,width,height,labels,columns})=>{
    const canvas=document.createElement('canvas'),rows=Math.ceil(images.length/columns)
    canvas.width=width*columns
    canvas.height=(height+32)*rows
    const ctx=canvas.getContext('2d')
    ctx.fillStyle='#101b22'
    ctx.fillRect(0,0,canvas.width,canvas.height)
    ctx.font='500 16px monospace'
    ctx.fillStyle='#d3eeeb'
    for(const [i,png] of images.entries()){
      const x=width*(i%columns),y=(height+32)*Math.floor(i/columns)
      const img=new Image()
      img.src='data:image/png;base64,'+png
      await img.decode()
      ctx.drawImage(img,x,y,width,height)
      ctx.fillText(labels[i],x+10,y+height+21,width-20)
    }
    const preview=document.createElement('canvas')
    const scale=Math.min(1,720/canvas.width,500/canvas.height)
    preview.width=Math.round(canvas.width*scale)
    preview.height=Math.round(canvas.height*scale)
    preview.getContext('2d').drawImage(canvas,0,0,preview.width,preview.height)
    return {sheet:canvas.toDataURL().split(',')[1],thumb:preview.toDataURL('image/jpeg',.8).split(',')[1]}
  },{images,width,height,columns,labels:tiles.map(t=>t.label)})
  fs.writeFileSync(path.join(work,'image.png'),sheet,'base64')
  fs.writeFileSync(path.join(work,'thumb.jpg'),thumb,'base64')
  const details=await page.evaluate(()=>{
    const report=JSON.parse(r.report())
    return {device:report.device,exposure:world.game.environment.exposure}
  })
  return {...status,tiles,columns,warmup,jitter,resolution:[width,height],...details,
    tick:tiles[0].tick,lenses:tiles.map(t=>t.lens),browser:browser.version()}
}
async function runDiagnose(q,status,page){
  const {width,height,work,build,seal}=q
  const args={
    tick:q.tick,
    warmup:q.warmup??8,
    profile:q.profile??(q.compact?'compact':'standard'),
    shot:q.shot,
    camera:q.camera,
    entity:q.entity,
    part:q.part,
    isolate:q.isolate??Boolean(q.entity),
    passes:Array.isArray(q.passes)&&q.passes.length?q.passes:['color'],
    overlays:Array.isArray(q.overlays)?q.overlays:[],
    navigation:q.navigation,
    groundY:q.groundY,
    xray:q.xray===true,
    shadowHighlight:q.shadowHighlight,
    delayPages:q.delayPages,
  }
  const manifest=JSON.parse(fs.readFileSync(path.join(q.dir,'manifest.json'),'utf8'))
  const recordingText=typeof q.recording==='string'?q.recording:q.recording?JSON.stringify(q.recording):undefined
  const recording=typeof q.recording==='string'?JSON.parse(q.recording):q.recording??null
  step('diagnose',0,args.passes.length+1)
  await page.evaluate(({seed,seat,commands,hasRecording})=>{
    leavePast()
    if(!hasRecording){
      if(window.opening)g.restore(window.opening)
      if(seed!=null||(Array.isArray(commands)&&commands.length)){
        g.reset(seed??world.game.seed,seat??0)
        for(const [i,cmd] of (commands??[]).entries()){
          g.command(typeof cmd==='string'?cmd:JSON.stringify({seat:seat??0,id:'diag-'+i,...cmd}))
        }
      }
    }
  },{seed:q.seed,seat:q.seat,commands:q.commands,hasRecording:Boolean(recording)})
  const deviceInfo=await page.evaluate(()=>{
    try{return JSON.parse(r.report()).device??null}catch{return null}
  })
  const report={
    verdict:'error',
    runner:'browser',
    profile:args.profile,
    build:build||active.build,
    seal:seal??null,
    browser:browser.version(),
    adapter:deviceInfo?.adapter??deviceInfo?.description??'webgpu',
    platform:process.platform+' '+process.arch,
    viewport:{width,height},
    captures:[],
    errors:[],
    external:[],
    harness:hash(fs.readFileSync(new URL(import.meta.url))),
    presentedFile:'presented.png',
    ...status,
  }
  const snap=async(name)=>{
    const png=await page.screenshot({type:'png',timeout:15000})
    fs.writeFileSync(path.join(work,name+'.png'),png)
    step('diagnose')
  }
  await runWebGpuDiagnose({
    args,
    recording,
    recordingText,
    page,
    report,
    shots:presetShots,
    folder:'app-'+active.build,
    manifest,
    snap,
    output:work,
  })
  fs.writeFileSync(path.join(work,'report.json'),JSON.stringify(report))
  return {
    ok:true,
    ...status,
    reportFile:'report.json',
    presentedFile:'presented.png',
    verdict:report.verdict,
    browser:report.browser,
    adapter:report.adapter,
    ...(report.reason?{reason:report.reason}:{}),
  }
}
async function capture(q){
  const {views,width,height,tick,warmup,frames,fps,work}=q
  if(q.pathTrace)throw Error('Only the native preview worker traces pictures')
  const status=await loadScene(q),page=current=active.page
  // The warm renderer is reused. Set the presentation-only debug pass for this request alone.
  await page.evaluate(on=>{r.set_debug_draw?.(on);r.interface_close?.()},q.debugDraw===true)
  if(q.op==='diagnose'||q.mode==='diagnose')return runDiagnose(q,status,page)
  if(q.series)return sweep(q,status,page)
  const digest=await page.evaluate(pose,{tick,recording:q.recording})
  if(q.interface)await page.evaluate(openInterface,{options:q.interface,size:[width,height],app:'app-'+active.build,tick,profile:q.compact?'compact':'standard'})
  const lenses=[],images=[],virtualTiles=[],streamedCells=[]
  let done=0
  step('frames',0,views.length*frames)
  if(frames>1)fs.mkdirSync(path.join(work,'png'))
  for(const spec of views){
    for(let i=0;i<frames;i++){
      const t=tick+Math.round(i*60/fps)
      const {lens,tiles,layer,cells}=await page.evaluate(drawView,{spec,tick:t,interfaceMode:q.interface?.mode,count:i===0?warmup+1:1,first:i===0,clip:frames>1,jitter:q.jitter,debug:q.debug||0})
      const image=await page.screenshot({type:'png',timeout:15000})
      if(i===0){images.push(image.toString('base64'));lenses.push(lens);if(tiles)virtualTiles.push(tiles)}
      if(cells&&(i===0||!cells.settled))streamedCells[images.length-1]=cells
      if(layer)fs.writeFileSync(path.join(work,'interface-'+(images.length-1)+'.rgba'),layer,'base64')
      if(frames>1)fs.writeFileSync(path.join(work,'png',String(i).padStart(6,'0')+'.png'),image)
      step('frames',++done,views.length*frames)
    }
  }
  let audioReport=null
  if(frames>1&&q.audio){
    const wavPath=path.join(work,'mix.wav')
    const fd=fs.openSync(wavPath,'wx',0o600)
    try{
      fs.writeSync(fd,wavHeader(q.audioSamples))
      mixSink={fd,written:0,limit:q.audioSamples*4}
      audioReport=await page.evaluate(renderClipAudio,{
        spec:views[0],tick,samples:q.audioSamples,recording:q.recording,build:active.build,app:'app-'+active.build
      })
      if(mixSink.written!==mixSink.limit)throw Error('Incomplete audio mix: '+mixSink.written+' vs '+mixSink.limit)
    }finally{
      mixSink=null
      fs.closeSync(fd)
    }
  }
  const {sheet,thumb}=await page.evaluate(async({images,width,height})=>{
    const cols=Math.ceil(Math.sqrt(images.length)), rows=Math.ceil(images.length/cols)
    const surface=document.createElement('canvas')
    surface.width=cols*width;surface.height=rows*height
    const ctx=surface.getContext('2d')
    for(const [i,png] of images.entries()){
      const img=new Image()
      img.src='data:image/png;base64,'+png
      await img.decode()
      ctx.drawImage(img,i%cols*width,Math.floor(i/cols)*height)
    }
    const thumb=document.createElement('canvas')
    const scale=Math.min(1,768/surface.width,512/surface.height)
    thumb.width=Math.max(1,Math.round(surface.width*scale))
    thumb.height=Math.max(1,Math.round(surface.height*scale))
    thumb.getContext('2d').drawImage(surface,0,0,thumb.width,thumb.height)
    return {sheet:images.length>1?surface.toDataURL().split(',')[1]:null,thumb:thumb.toDataURL('image/jpeg',.82).split(',')[1]}
  },{images,width,height})
  fs.writeFileSync(path.join(work,'image.png'),sheet??images[0],'base64')
  fs.writeFileSync(path.join(work,'thumb.jpg'),thumb,'base64')
  return {...status,frames,fps,tick,digest,warmup,lenses,resolution:[width,height],...(virtualTiles.length&&{virtualTiles}),...(streamedCells.length&&{streamedCells}),...(audioReport?{audioReport}:{})}
}
async function shutdown(){
  if(closing)return
  closing=true
  clearTimeout(timer)
  closeIPC()
  await browser?.close().catch(()=>{})
  // A host can route the worker's diagnostic output to this file.
  try{fs.unlinkSync(path.join(dir,'stderr'))}catch{}
  try{fs.rmdirSync(dir)}catch{}
}
// The engine clears the folder of a cancelled capture too, whichever is last.
// Windows refuses one that is open or already being removed. What stays then
// must not end this process, which the next capture may be waiting for.
const clear=folder=>void fs.promises.rm(folder,{recursive:true,force:true,maxRetries:5,retryDelay:50}).catch(()=>{})
let pending=Promise.resolve(),count=0
function expire(){timer=setTimeout(shutdown,180000)}
const server=net.createServer(socket=>{
  socket.on('error',()=>{})
  socket.setTimeout(250000,()=>socket.destroy())
  let input=''
  socket.setEncoding('utf8')
  socket.on('data',function read(chunk){
    input+=chunk
    if(input.length>4*1024*1024)return socket.destroy()
    if(!input.includes('\n'))return
    socket.off('data',read)
    let q
    try{q=JSON.parse(input)}catch{return socket.destroy()}
    if(q.channel!==channel||closing)return socket.destroy()
    clearTimeout(timer)
    // Closing stops a capture in progress instead of waiting behind it.
    if(q.close){socket.end('{"closed":true}\n');return void shutdown()}
    count++
    let state='queued'
    // The engine hears every second that this process lives, and how far the
    // capture has got. A request waiting its turn sees the steps of the one
    // before it, since that is what it depends on.
    const beat=setInterval(()=>{
      if(socket.writable)socket.write(JSON.stringify({steps,progress:state==='queued'?{phase:'queued'}:work})+'\n')
    },1000)
    // The engine hangs up to cancel, and the system does it if the engine dies.
    socket.once('close',()=>{
      if(state==='active'){cancelled=true;current?.close().catch(()=>{})}
      if(state!=='done')state='gone'
    })
    socket.resume()
    const finish=reply=>{
      clearInterval(beat)
      if(state==='gone')return clear(q.work)
      state='done'
      socket.end(JSON.stringify(reply)+'\n')
    }
    pending=pending.then(async()=>{
      try{
        if(closing)throw Error('Preview is closing')
        if(state==='gone')throw Error('Capture cancelled')
        state='active'
        cancelled=false
        asked.clear()
        finish(await capture(q))
      }catch(e){finish({error:closing?'Preview closed before the capture finished':String(e.message).slice(0,1600)})}
      finally{if(!--count&&!closing)expire()}
    })
  })
})
const closeIPC=await listenLocal(server,path.join(dir,'gpu'))
expire()
