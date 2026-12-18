// The browser owns devices, the local view and a private invitation. It has
// no host clock controls, source files or authoring session.
import {NetworkPeer} from './network.mjs'
import {SeatControls} from './network-controls.mjs'
import {NetworkEffects,openAudio} from './network-effects.mjs'

const el=id=>document.getElementById(id)
const dialog=document.querySelector('dialog')
const entry=document.querySelector('textarea')
let surface=el('world')
let manifest,peer,view,description,effects,controls,transportInfo=null
let phase='join',frames=0,lastFrame=0,viewport,resize=true,cut=true,camera,selection=[]
let residentScene
let pendingSync=false,nextSync,grace,failed,orders=0,receipts=0,lastReceipt,animation=0,lastPingAt=0
const errors=[]
const settings={locale:'',theme:'',scale:1,textScale:1,variables:{},
  reducedMotion:matchMedia('(prefers-reduced-motion: reduce)').matches}
const message=e=>String(e?.message||e||'Unknown player error').replace(/peer_[0-9a-f]{32}/g,'[invitation]').slice(0,360)
const record=e=>{if(errors.length<24)errors.push(message(e))}
const active=()=>phase==='playing'&&!dialog.open
const running=()=>['queued','running'].includes(peer?.clock?.state)
const text=(id,s)=>{const node=el(id);if(node.textContent!==s)node.textContent=s}
const focusGame=()=>surface.focus({preventScroll:true})
const unlock=()=>{if(effects?.mixer.ctx?.state!=='running')effects?.mixer.unlock()}

function show(next,detail='',reason=''){
  clearTimeout(nextSync)
  cancelAnimationFrame(animation)
  if(dialog.open)dialog.close()
  phase=next
  document.body.dataset.phase=phase
  const playing=phase==='playing'
  if(!playing){
    effects?.caption('',0)
    text('announcement','')
  }
  el('play').hidden=!playing
  el('gate').hidden=playing
  el('joinForm').hidden=phase!=='join'
  el('join').disabled=phase!=='join'||!manifest
  el('reason').hidden=!reason
  el('reconnect').hidden=phase!=='reserved'
  el('retry').hidden=phase!=='error'
  el('another').hidden=!peer||!['reserved','error'].includes(phase)
  text('detail',detail)
  text('reason',reason)
}
function connectionError(reason){
  if(phase==='error'||phase==='reserved'||phase==='leaving'||phase==='closed')return
  failed=message(reason)
  controls?.reset()
  effects?.mixer.suspend()
  show('error','The game connection was interrupted. Check that the local host is still running.',failed)
  el('retry').focus()
}
function destroy(){
  clearTimeout(nextSync)
  cancelAnimationFrame(animation)
  controls?.close();controls=null
  effects?.close();effects=null
  peer?.close();peer=null
  view=null
}
function size(){
  const box=el('platform')
  const w=Math.max(64,box.clientWidth),h=Math.max(64,box.clientHeight)
  const ratio=Math.min(devicePixelRatio||1,2,3840/w,2160/h)
  const scene=Math.min(ratio,1280/w,960/h)
  const css=getComputedStyle(box)
  const safeArea=['Top','Right','Bottom','Left'].map(k=>parseFloat(css['padding'+k])||0)
  viewport={...settings,size:[w,h],pixelRatio:Math.max(.25,ratio),safeArea}
  resize=false
  return {width:Math.max(64,Math.round(w*ratio)),height:Math.max(64,Math.round(h*ratio)),
    resolveWidth:Math.max(64,Math.round(w*scene)),resolveHeight:Math.max(64,Math.round(h*scene)),scale:.8}
}
function clockLabel(){
  if(view?.loading)return 'Loading scene'
  if(peer.status==='degraded')return 'Catching up'
  if(peer.confirmedEnded)return 'Game complete'
  if(running())return 'Playing'
  if(peer.clock?.state==='expired')return 'Clock expired'
  if(peer.clock?.state==='paused')return 'Host paused'
  return peer.tick===0?'Waiting for host':'Connected'
}
function updateStatus(){
  text('status',clockLabel())
  document.body.dataset.lag=String(peer.status==='degraded')
  if(dialog.open){
    const rtt=peer.traffic?.rttMs
    const link=peer.pushEnabled?(rtt!=null?'WebSocket · '+rtt+' ms':'WebSocket'):'HTTP'
    text('clock',clockLabel()+' · '+link+' · Tick '+peer.tick+' · '+(peer.serverTick-peer.tick)+' ticks behind')
  }
}
function session(){
  if(!active())return
  controls.reset()
  el('sound').checked=effects.settings.sound
  dialog.showModal()
  updateStatus()
  sample()
}
async function submit(value){
  const receipt=await peer.send(value)
  receipts++
  lastReceipt={sequence:receipt.sequence,tick:receipt.requestedTick}
}
function input(value){
  if(peer.game.ended())return
  submit(value).catch(e=>{
    if(phase!=='playing')return
    if(e.retryable)return connectionError(e)
    controls.reset()
    effects.caption(message(e))
    record(e)
  })
}
function sample(){
  if(phase!=='playing')return
  const levels=controls.sample()
  if(levels!==undefined)input(levels)
}
function command(name,data){
  switch(name){
    case 'resume':dialog.close();break
    case 'pause':case 'menu':case 'start':case 'restart':session();break
    case 'axis':break
    case 'audio':
      for(const k in effects.settings)if(typeof data[k]===typeof effects.settings[k])effects.settings[k]=data[k]
      effects.setSound(effects.settings.sound)
      break
    case 'settings':
      for(const k of ['scale','textScale','reducedMotion','theme','locale'])
        if(typeof data[k]===typeof settings[k])settings[k]=data[k]
      resize=true
      break
    case 'sound':effects.mixer.play(data.cue,data);break
    case 'select':selection=(data.ids||[]).filter(x=>Number.isInteger(x)&&x>=0).slice(0,256);break
    case 'order':
      if(!peer.controller&&active()&&peer.pending<12){orders++;input(data)}
      break
    case 'camera':{
      const lens=data.id?description.cameras[data.id]:data.lens
      if(lens&&(![lens.eye,lens.target].every(v=>Array.isArray(v)&&v.length===3&&v.every(Number.isFinite))||
          Math.hypot(...lens.target.map((x,i)=>x-lens.eye[i]))<1e-4||!(lens.fov>=5&&lens.fov<=155))){
        record('The camera definition is incomplete.');break
      }
      camera=lens??description.cameras[manifest.presentation?.camera]
      cut=!!data.cut
      break
    }
    default:effects.caption('The host manages this action.')
  }
}
function predict(){
  if(peer.pending||running())peer.predict(peer.serverTick+2)
  else if(peer.tick===peer.serverTick)peer.align()
}
async function poll(){
  if(phase!=='playing'||pendingSync)return
  pendingSync=true
  try{
    await peer.sync()
    if(phase!=='playing')return
    effects.consume(peer)
    predict()
    if(peer.pushEnabled&&performance.now()-lastPingAt>=2000){
      lastPingAt=performance.now()
      peer.ping().then(()=>{if(phase==='playing')updateStatus()}).catch(()=>{})
    }
    updateStatus()
    // Background tabs may not draw frames. Release controls on focus loss.
    if(document.hidden)sample()
    const interval=peer.pushEnabled?300:(running()||peer.pending?28:76)
    nextSync=setTimeout(poll,interval)
  }catch(e){connectionError(e)}
  finally{pendingSync=false}
}
function viewModel(mode){
  // Keep committed captions available to every player, including games
  // without a caption widget. The listener renders the live region once.
  const caption=effects.settings.captions?effects.text:''
  text('announcement',caption)
  const net={seat:peer.seat,client:peer.client,generation:peer.generation,status:peer.status,caption,
    confirmed:peer.tick,serverTick:peer.serverTick,slot:peer.slot,events:effects.recent}
  return {phase:mode,cursor:controls.cursor,title:description.name,description:description.description,
    teams:description.armies,cameras:description.cameras,view:camera,selected:selection,network:net,
    display:{profile:'compact',scale:.8,frameLimit:30,targetHz:30},settings:effects.settings,
    hasSave:false,persistence:{mode:'network'},caption:'',
    touch:navigator.maxTouchPoints>0}
}
// Some games initialize local camera, selection and interface state through
// menu actions. Run the authored path offscreen before showing the existing
// match. Ignore every world, clock, audio and persistence command here.
async function enterSeat(){
  const nodes=manifest.seatMenus?.[peer.seat]
  if(!nodes?.length)return
  const semantics=new Map()
  async function menu(events){
    await new Promise(requestAnimationFrame)
    const model=viewModel('menu')
    if(!view.draw({camera,selected:selection,cut:true,interface:{model,viewport,events,timeMs:performance.now()}}))
      throw Error('The game menu is unavailable.')
    const packet=view.feedback
    if(packet?.errors?.length)throw Error(packet.errors[0])
    if(packet?.semantics){
      semantics.clear()
      for(const n of packet.semantics)semantics.set(n.id,n)
    }
    for(const action of packet?.commands||[]){
      if(action.kind==='platform'&&['camera','select'].includes(action.name))command(action.name,action.data||{})
    }
  }
  await menu([])
  for(const node of nodes){
    // Entry transitions may begin at zero opacity. Resolve the semantic
    // node only once it is in scope and accepts activation.
    const until=performance.now()+1800
    let item=semantics.get(node)
    while((!item?.interactive||item.disabled)&&performance.now()<until){
      await menu([])
      item=semantics.get(node)
    }
    if(!item?.interactive||item.disabled)throw Error('The game menu could not activate '+node+'.')
    await menu([{type:'activate',node,source:'accessibility'}])
  }
}
function frame(now){
  if(phase!=='playing')return
  if(now-lastFrame<30){animation=requestAnimationFrame(frame);return}
  try{
    predict()
    if(!view.ready()){
      updateStatus()
      sample()
      animation=requestAnimationFrame(frame)
      return
    }
    if(residentScene!==view.level){
      residentScene=view.level
      description=peer.description
      camera=description.cameras[manifest.presentation?.camera]
      selection=[]
      cut=true
      updateStatus()
    }
    if(resize){const {width,height,resolveWidth,resolveHeight,scale}=size();view.resize(width,height,scale,resolveWidth,resolveHeight)}
    const events=controls.drain()
    const model=viewModel(peer.confirmedEnded?'result':'playing')
    if(view.draw({camera,selected:selection,cut,interface:{model,viewport,events,timeMs:now}})){
      cut=false
      frames++
      controls.feedback(view.feedback,events)
      sample()
      lastFrame=now
    }
  }catch(error){
    record(error)
    connectionError(error)
    return
  }
  animation=requestAnimationFrame(frame)
}
function start(){
  failed=null
  grace=null
  show('playing')
  controls.forget()
  el('play').inert=false
  updateStatus()
  effects.consume(peer)
  effects.mixer.unlock()
  peer.onupdate=()=>{
    if(phase!=='playing')return
    effects.consume(peer)
    predict()
    updateStatus()
  }
  if(peer.pushEnabled){
    lastPingAt=performance.now()
    peer.ping().then(()=>{if(phase==='playing')updateStatus()}).catch(()=>{})
  }
  cut=true
  focusGame()
  animation=requestAnimationFrame(frame)
  nextSync=setTimeout(poll,peer.pushEnabled?300:0)
}
function prepare(){
  text('player',peer.client)
  const seat=description.armies?.[peer.seat]?.name||'Seat '+(peer.seat+1)
  text('seat',seat)
  text('room',peer.client+' · '+seat)
  surface.setAttribute('aria-label',description.name+' · '+peer.client)
  const list=el('bindings')
  list.replaceChildren()
  for(const binding of controls.bindings){
    const label=document.createElement('dt'),keys=document.createElement('dd')
    label.textContent=binding.label
    keys.textContent=binding.devices.join(' · ')||'Touch'
    list.append(label,keys)
  }
}
async function join(event){
  event.preventDefault()
  if(phase!=='join'||!manifest)return
  const invitation=el('invitation').value.trim()
  el('invitation').value=''
  const endpointInput=el('endpoint')?.value.trim()||''
  const connectOpts=endpointInput
    ?{transport:'ws',wsUrl:endpointInput}
    :(transportInfo?.transport==='ws'?{transport:'ws',wsUrl:transportInfo.wsPath||'./ws'}:{})
  show('joining','Checking your invitation…')
  const context=openAudio()
  try{
    peer=await NetworkPeer.connect(invitation,manifest.handshake,connectOpts)
    description=peer.description
    effects=new NetworkEffects(peer,manifest,description,context)
    controls=new SeatControls(peer,{layout:manifest.presentation?.controls??description.controls,
      surface,entry,mirror:el('semantics'),active,unlock,execute:command,error:record})
    prepare()
    camera=description.cameras[manifest.presentation?.camera]
    text('detail','Preparing the game and your controls…')
    el('play').inert=true
    el('play').hidden=false
    view=await peer.attach(surface,{...size(),portable:true,compact:true,clearance:true,planar:manifest.renderer==='planar'})
    residentScene=view.level
    await Promise.all([effects.prepared,enterSeat()])
    await peer.sync()
    start()
  }catch(error){
    if(!effects)context?.close().catch(()=>{})
    destroy()
    // A failed renderer may already own the previous canvas.
    const next=surface.cloneNode(false)
    surface.replaceWith(next)
    surface=next
    show('join','Enter the invitation your host gave you.',message(error))
    el('invitation').focus()
  }
}
async function leave(){
  if(phase!=='playing')return
  controls.reset()
  show('leaving','Reserving your seat…')
  effects.mixer.suspend()
  try{
    const info=await peer.disconnect()
    grace=info.graceUntil
    show('reserved','You can return to this seat before the host reaches tick '+grace+'. Keep this tab open.')
    el('reconnect').focus()
  }catch(error){
    // Repeat the original disconnect to recover a lost reservation receipt.
    show('error','The host could not confirm your reservation.',message(error))
    failed='leaving'
  }
}
async function reconnect(){
  if(!['error','reserved'].includes(phase))return
  if(!peer||!view){location.reload();return}
  if(failed==='leaving'){phase='playing';return leave()}
  show('joining','Restoring the latest confirmed game…')
  effects.mixer.unlock()
  try{
    if(peer.disconnected)await peer.reconnect()
    else{
      await peer.sync()
      if(peer.controller&&!peer.confirmedEnded)await submit({})
    }
    start()
  }catch(error){
    effects.mixer.suspend()
    show(peer.disconnected?'reserved':'error','Check the host and your seat reservation.',message(error))
  }
}

// Read-only diagnostics accessible from the same origin. Invitations and the
// transport object never cross this boundary.
export function inspect(){
  const report=peer&&view&&!view.closed?view.report():null
  return structuredClone({phase,build:manifest?.build,game:description?.id,title:manifest?.title,
    network:peer?.network,client:peer?.client,seat:peer?.seat,generation:peer?.generation,
    graceUntil:grace,status:peer?.status,tick:peer?.tick,serverTick:peer?.serverTick,
    digest:peer?.digest,predicted:peer?.game.digest(),predictedTick:peer?.game.tick(),ack:peer?.ack,
    clock:peer?.clock,pending:peer?.pending,retries:peer?.retries,traffic:peer?.traffic,
    pushEnabled:peer?.pushEnabled??false,transport:peer?.traffic?.transport??transportInfo?.transport??'http',
    reconciliation:peer?.reconciliation,corrections:peer?.corrections.length,eventGap:peer?.eventGap,
    eventOrigin:peer?.eventOrigin,frames,report,receipts,lastReceipt,orders,selected:selection,
    ...controls?.report(),effects:effects?.report(),errors,failure:failed})
}

el('joinForm').addEventListener('submit',join)
el('session').addEventListener('click',session)
el('resume').addEventListener('click',e=>{controls.arm(e);dialog.close()})
el('disconnect').addEventListener('click',leave)
el('reconnect').addEventListener('click',reconnect)
el('retry').addEventListener('click',reconnect)
el('another').addEventListener('click',()=>location.reload())
el('sound').addEventListener('change',e=>effects.setSound(e.target.checked))
dialog.addEventListener('close',()=>{if(active())focusGame()})
addEventListener('keydown',event=>{
  if(phase==='playing'&&event.code==='F2'){
    event.preventDefault()
    if(!event.repeat){
      if(dialog.open){controls.arm(event);dialog.close()}
      else session()
    }
  }
})
addEventListener('resize',()=>{resize=true})
// WebKit and Chromium can emit visibilitychange after pagehide. Mark the
// seat closed before disposing adapters and ignoring late poll receipts.
addEventListener('pagehide',event=>{
  if(!event.persisted){phase='closed';destroy()}
})
document.addEventListener('visibilitychange',()=>{
  if(phase==='playing'){
    if(document.hidden){controls.reset();sample();effects.mixer.suspend()}
    else effects.mixer.unlock()
  }
})
try{
  if(!isSecureContext||!navigator.gpu||!surface.transferControlToOffscreen)throw Error('Use a browser with WebGPU in a secure context (localhost or HTTPS).')
  const reply=await fetch('./manifest.json',{cache:'no-store',mode:'same-origin',redirect:'error'})
  if(!reply.ok)throw Error('The local game package was not found.')
  manifest=await reply.json()
  if(manifest.kind!=='local-network-game'||manifest.schema!==1)throw Error('Unsupported local game package.')
  try{
    const tr=await fetch('./transport.json',{cache:'no-store',mode:'same-origin',redirect:'error'})
    if(tr.ok)transportInfo=await tr.json()
  }catch{}
  const params=new URLSearchParams(location.search)
  const queryWs=params.get('ws')||params.get('relay')||''
  if(queryWs&&el('endpoint')){
    el('endpoint').value=queryWs
    const details=el('remoteDetails')
    if(details)details.open=true
  }
  const remote=Boolean(queryWs||transportInfo?.transport==='ws')
  document.title=manifest.title+(remote?' · Multiplayer':' · Local multiplayer')
  text('heading',manifest.title)
  show('join','Enter the invitation your host gave you.')
  el('invitation').focus()
}catch(error){
  show('error','The game could not start.',message(error))
}
