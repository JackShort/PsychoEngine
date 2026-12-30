// The browser owns devices, the local view and a private invitation or room
// join code. It has no host clock controls, source files or authoring session.
import {LobbyClient,NetworkPeer,networkBindings} from './network.mjs'
import {SeatControls,connectInput} from './network-controls.mjs'
import {NetworkEffects,openAudio} from './network-effects.mjs'

const el=id=>document.getElementById(id)
const dialog=document.querySelector('dialog')
const entry=document.querySelector('textarea')
let surface=el('world')
let manifest,peer,lobby,view,description,effects,controls,transportInfo=null
let joinMode='invite',activeJoinCode='',activeEndpoint=''
let phase='join',frames=0,lastFrame=0,viewport,resize=true,cut=true,camera,cameraId=''
let residentScene
let pendingSync=false,nextSync,lobbyPoll,grace,failed,receipts=0,lastReceipt,animation=0,lastPingAt=0
const errors=[]
function page(op,values={}){
  const plan=JSON.parse(networkBindings().pe_net_query('page',JSON.stringify({...values,op})))
  if(plan?.error)throw Error(plan.error)
  return plan
}
function context(p=peer){
  if(!p||p.closed)return {phase}
  return {phase,mode:p.mode,clock:p.clock?.state,serverTick:p.serverTick,tick:p.tick,
    pending:p.pending,push:p.pushEnabled,status:p.status,spectator:p.spectator,seat:p.seat,
    ended:p===peer?p.confirmedEnded:p.ended,controller:p.controller,disconnected:p.disconnected,
    loading:view?.loading,dedicated:p.roster?.dedicated}
}
function phasePlan(mode=joinMode){
  return page('phase',{context:context(),mode,available:!!(transportInfo?.lobby||activeEndpoint||activeJoinCode),
    manifest:!!manifest,view:!!view,peer:!!peer,failed})
}
const cameraIds=()=>Object.keys(description?.cameras??{})
const statusPlan=()=>page('status',{context:context(),roster:peer?.roster,ids:cameraIds()})
const pacing=(now=performance.now())=>page('cadence',{context:context(),now,last:lastFrame,ping:lastPingAt,syncing:pendingSync})
const defaults=page('model')
const limits=page('limits')
const settings=page('settings',{reduced:matchMedia('(prefers-reduced-motion: reduce)').matches})
const message=e=>page('message',{text:String(e?.message||e||'Unknown player error')})
const record=e=>{if(errors.length<limits.errors)errors.push(message(e))}
const active=()=>phase==='playing'&&!dialog.open
const text=(id,s)=>{const node=el(id);if(node&&node.textContent!==s)node.textContent=s}
const focusGame=()=>surface.focus({preventScroll:true})
const unlock=()=>{if(effects?.mixer.ctx?.state!=='running')effects?.mixer.unlock()}

function savedName(){
  try{return sessionStorage.getItem(limits.storage)||''}catch{return ''}
}
function saveName(name){
  try{if(name)sessionStorage.setItem(limits.storage,name)}catch{}
}
function shareLink(){
  const u=new URL(location.href)
  if(activeEndpoint)u.searchParams.set('ws',activeEndpoint)
  if(activeJoinCode)u.searchParams.set('code',activeJoinCode)
  return u.href
}
async function copyShareLink(btn){
  if(!activeJoinCode)return
  const url=shareLink()
  const prev=btn.textContent
  try{
    await navigator.clipboard.writeText(url)
    btn.textContent='Copied!'
  }catch{
    btn.textContent=activeJoinCode
  }
  setTimeout(()=>{if(btn.textContent==='Copied!'||btn.textContent===activeJoinCode)btn.textContent=prev},limits.share)
}
function connectOptions(endpointOverride=''){
  return page('transport',{info:transportInfo,override:endpointOverride,active:activeEndpoint,
    address:el('endpoint')?.value,lobby:el('lobbyEndpoint')?.value})
}
function setJoinMode(mode){
  const plan=phasePlan(mode)
  joinMode=plan.mode
  el('tabLobby')?.setAttribute('aria-selected',String(joinMode==='lobby'))
  el('tabInvite')?.setAttribute('aria-selected',String(joinMode==='invite'))
  if(plan.lobby||plan.invite){
    el('lobbyCodeForm').hidden=!plan.lobby
    el('joinForm').hidden=!plan.invite
    text('detail',joinMode==='lobby'
      ?'Enter the room join code from your host to pick a seat or spectate.'
      :'Enter the invitation your host gave you.')
  }
}

function show(next,detail='',reason=''){
  clearTimeout(nextSync)
  clearTimeout(lobbyPoll)
  cancelAnimationFrame(animation)
  if(dialog.open)dialog.close()
  phase=next
  document.body.dataset.phase=phase
  const plan=phasePlan()
  document.body.dataset.role=plan.role
  const playing=plan.show
  if(!playing){
    effects?.caption('',0)
    text('announcement','')
  }
  el('play').hidden=!playing
  el('gate').hidden=playing
  el('modeTabs').hidden=!plan.tabs
  el('lobbyCodeForm').hidden=!plan.lobby
  el('joinForm').hidden=!plan.invite
  el('lobbyPanel').hidden=!plan.panel
  el('join').disabled=!plan.join
  el('enterLobby').disabled=!plan.join
  el('reason').hidden=!reason
  el('reconnect').hidden=!plan.reconnect
  el('retry').hidden=!plan.retry
  el('another').hidden=!plan.another
  text('detail',detail)
  text('reason',reason)
}
function connectionError(reason){
  if(!phasePlan().fail)return
  failed=message(reason)
  controls?.reset()
  effects?.mixer.suspend()
  show('error','The game connection was interrupted. Check that the local host is still running.',failed)
  el('retry').focus()
}
function destroyLobby(){
  clearTimeout(lobbyPoll)
  lobby?.close()
  lobby=null
}
function destroy(){
  clearTimeout(nextSync)
  clearTimeout(lobbyPoll)
  cancelAnimationFrame(animation)
  controls?.close();controls=null
  effects?.close();effects=null
  peer?.close();peer=null
  view=null
}
function size(){
  const box=el('platform')
  const css=getComputedStyle(box)
  const safeArea=['Top','Right','Bottom','Left'].map(k=>parseFloat(css['padding'+k])||0)
  const plan=page('size',{width:box.clientWidth,height:box.clientHeight,ratio:devicePixelRatio,safeArea})
  viewport={...settings,...plan.viewport}
  resize=false
  return plan.size
}
function renderRosterUI(plan=statusPlan()){
  const roster=peer?.roster
  const hasRoster=plan.roster
  const readyBtn=el('readyQuick')
  const rosterBadge=el('rosterBadge')
  const camQuick=el('cameraQuick')
  const camIds=cameraIds()

  if(plan.quick){
    const counts=hasRoster?` (${roster.readyCount}/${roster.minReady})`:''
    readyBtn.hidden=false
    readyBtn.classList.toggle('is-ready',Boolean(peer.ready))
    readyBtn.textContent=(peer.ready?'Ready ✓':'Ready')+counts
    readyBtn.setAttribute('aria-pressed',String(Boolean(peer.ready)))
  }else{
    readyBtn.hidden=true
  }

  if(plan.camera){
    camQuick.hidden=false
    camQuick.textContent='Cam: '+(cameraId||camIds[0])
  }else{
    camQuick.hidden=true
  }

  if(hasRoster){
    const specCount=plan.spectators
    rosterBadge.hidden=false
    rosterBadge.textContent=`${roster.claimedCount}/${roster.seats.length}`+(specCount?` · ${specCount} watching`:'')
  }else{
    rosterBadge.hidden=true
  }

  if(!dialog.open)return
  const section=el('rosterSection')
  if(!hasRoster){
    section.hidden=true
    return
  }
  section.hidden=false
  const specCount=plan.spectators
  text('rosterSummary',`${roster.readyCount}/${roster.claimedCount} ready`+(specCount?` · ${specCount} watching`:''))
  el('copyDialogLink').hidden=!activeJoinCode
  const ul=el('rosterList')
  ul.replaceChildren()
  for(const s of roster.seats){
    const li=document.createElement('li')
    const who=document.createElement('div')
    who.className='who'
    const dot=document.createElement('span')
    dot.className='dot'+(s.online?' online':'')
    const strong=document.createElement('strong')
    strong.textContent=s.status==='open'?s.label:(s.name||s.client)+(s.client===peer.client?' (you)':'')
    const sub=document.createElement('span')
    sub.className='muted'
    sub.textContent=s.status==='open'?'Open':s.label
    who.append(dot,strong,sub)

    const right=document.createElement('div')
    right.className='state'
    if(s.status==='claimed'){
      const pill=document.createElement('span')
      pill.className='pill '+(s.ready?'ready':'open')
      pill.textContent=s.ready?'Ready ✓':'Waiting'
      right.append(pill)
    }else if(s.status==='reserved'){
      const pill=document.createElement('span')
      pill.className='pill reserved'
      pill.textContent='Reserved'
      right.append(pill)
    }else if(plan.claim){
      const claimBtn=document.createElement('button')
      claimBtn.type='button'
      claimBtn.className='primary'
      claimBtn.textContent='Claim seat'
      claimBtn.onclick=()=>promoteSpectator(s.seat)
      right.append(claimBtn)
    }else{
      const pill=document.createElement('span')
      pill.className='pill open'
      pill.textContent='Open'
      right.append(pill)
    }
    li.append(who,right)
    ul.append(li)
  }
  const specRow=el('dialogSpectators')
  specRow.replaceChildren()
  if(roster.spectators?.length){
    specRow.hidden=false
    for(const sp of roster.spectators){
      const chip=document.createElement('span')
      chip.className='chip'
      const dot=document.createElement('span')
      dot.className='dot spec'
      chip.append(dot,document.createTextNode(sp.name+(sp.id===peer.client?' (you)':'')))
      specRow.append(chip)
    }
  }else{
    specRow.hidden=true
  }
  const rd=el('readyDialog')
  if(plan.ready){
    rd.hidden=false
    rd.classList.toggle('is-ready',Boolean(peer.ready))
    rd.textContent=peer.ready?'Ready ✓ (click to unready)':'Mark ready'
  }else{
    rd.hidden=true
  }
}
function updateStatus(){
  const plan=statusPlan()
  text('status',plan.clock)
  document.body.dataset.lag=String(plan.lag)
  renderRosterUI(plan)
  if(dialog.open){
    const rtt=peer.traffic?.rttMs
    const link=peer.pushEnabled?(rtt!=null?'WebSocket · '+rtt+' ms':'WebSocket'):'HTTP'
    text('clock',plan.clock+' · '+link+' · Tick '+peer.tick+' · '+(peer.serverTick-peer.tick)+' ticks behind')
  }
}
function populateCameras(){
  const row=el('cameraRow')
  const sel=el('cameraSelect')
  const ids=cameraIds()
  if(!statusPlan().showCameras){
    row.hidden=true
    return
  }
  row.hidden=false
  sel.replaceChildren()
  for(const id of ids){
    const opt=document.createElement('option')
    opt.value=id
    opt.textContent=id
    if(id===cameraId)opt.selected=true
    sel.append(opt)
  }
}
function changeCamera(method,id){
  const plan=page('camera',{method,id,ids:cameraIds(),current:cameraId,default:manifest.presentation?.camera})
  if(!plan)return
  cameraId=plan.id
  camera=description.cameras[cameraId]
  cut=plan.cut
  if(method==='initial')return
  const sel=el('cameraSelect')
  if(sel&&sel.value!==cameraId)sel.value=cameraId
  renderRosterUI()
}
const selectCamera=id=>changeCamera('select',id)
const cycleCamera=()=>changeCamera('cycle')
function session(){
  if(!active())return
  controls.reset()
  el('sound').checked=effects.settings.sound
  populateCameras()
  dialog.showModal()
  updateStatus()
  if(!peer.pushEnabled)peer.fetchRoster().then(()=>updateStatus()).catch(()=>{})
  sample()
}
async function toggleReady(){
  if(!phasePlan().ready)return
  const next=!peer.ready
  el('readyQuick').disabled=true
  el('readyDialog').disabled=true
  try{
    await peer.setReady(next)
    updateStatus()
  }catch(e){
    effects?.caption(message(e))
    record(e)
  }finally{
    el('readyQuick').disabled=false
    el('readyDialog').disabled=false
  }
}
async function promoteSpectator(seat){
  if(!phasePlan().claim)return
  try{
    await peer.claimSeat({seat,name:peer.name})
    document.body.dataset.role=phasePlan().role
    controls.close()
    controls=new SeatControls(peer,{layout:manifest.presentation?.controls??description.controls,
      surface,entry,mirror:el('semantics'),active,unlock,execute:command,error:record})
    prepare()
    if(dialog.open)dialog.close()
    updateStatus()
    effects.caption('Joined '+seatDisplayName())
    focusGame()
  }catch(e){
    effects?.caption(message(e))
    record(e)
  }
}
async function submit(value){
  const receipt=await peer.send(value)
  receipts++
  lastReceipt={sequence:receipt.sequence,tick:receipt.requestedTick}
}
function input(value){
  if(peer.spectator||peer.game.ended())return
  submit(value).catch(e=>{
    if(phase!=='playing')return
    if(e.retryable)return connectionError(e)
    controls.reset()
    effects.caption(message(e))
    record(e)
  })
}
function sample(){
  if(!pacing().sample)return
  const levels=controls.sample()
  if(levels!==undefined)input(levels)
}
function command(name,data){
  const plan=page('command',{name,data,settings,audio:effects.settings,
    cameras:description.cameras,default:manifest.presentation?.camera})
  switch(plan.action){
    case 'resume':dialog.close();break
    case 'menu':session();break
    case 'ignore':break
    case 'audio':
      Object.assign(effects.settings,plan.fields)
      effects.setSound(effects.settings.sound)
      break
    case 'settings':
      Object.assign(settings,plan.fields)
      resize=true
      break
    case 'sound':effects.mixer.play(data.cue,data);break
    case 'camera':
      cameraId=plan.id
      camera=plan.lens??undefined
      cut=plan.cut
      break
    case 'invalid':record(plan.reason);break
    case 'unavailable':effects.caption(plan.reason);break
  }
}
function predict(plan=pacing()){
  if(plan.predict!==undefined)peer.predict(plan.predict)
  else if(plan.align)peer.align()
}
async function poll(){
  if(!pacing().sync)return
  pendingSync=true
  try{
    await peer.sync()
    const plan=pacing()
    if(!plan.frame)return
    effects.consume(peer)
    predict(plan)
    if(plan.ping){
      lastPingAt=performance.now()
      peer.ping().then(()=>{if(phase==='playing')updateStatus()}).catch(()=>{})
    }
    updateStatus()
    if(document.hidden)sample()
    nextSync=setTimeout(poll,plan.interval)
  }catch(e){connectionError(e)}
  finally{pendingSync=false}
}
function viewModel(mode){
  const caption=effects.settings.captions?effects.text:''
  text('announcement',caption)
  const net={seat:peer.seat,role:peer.role,spectator:peer.spectator,client:peer.client,name:peer.name,
    ready:peer.ready,roster:peer.roster,generation:peer.generation,status:peer.status,caption,
    confirmed:peer.tick,serverTick:peer.serverTick,slot:peer.slot,events:effects.recent}
  return {phase:mode,cursor:controls.cursor,controller:controls.controller,title:description.name,description:description.description,
    cameras:description.cameras,view:camera,network:net,
    ...defaults,settings:effects.settings,
    touch:navigator.maxTouchPoints>0}
}
async function enterSeat(){
  const {nodes,timeout}=page('menu',{context:context(),nodes:manifest.seatMenus?.[peer.seat]})
  if(!nodes.length)return
  const semantics=new Map()
  async function menu(events){
    await new Promise(requestAnimationFrame)
    const model=viewModel('menu')
    if(!view.draw({camera,cut:true,interface:{model,viewport,events,timeMs:performance.now()}}))
      throw Error('The game menu is unavailable.')
    const packet=view.feedback
    const {cameras}=page('menu',{packet:{errors:packet?.errors,commands:packet?.commands}})
    if(packet?.semantics){
      semantics.clear()
      for(const n of packet.semantics)semantics.set(n.id,n)
    }
    for(const action of cameras)command(action.name,action.data||{})
  }
  await menu([])
  for(const node of nodes){
    const until=performance.now()+timeout
    for(;;){
      const plan=page('menu',{node,item:semantics.get(node),now:performance.now(),until})
      if(plan.events){await menu(plan.events);break}
      await menu([])
    }
  }
}
function frame(now){
  try{
    const plan=pacing(now)
    if(!plan.frame)return
    if(plan.smoothing!==undefined)peer.stepPrediction(plan.smoothing)
    predict(plan)
    if(!view.ready()){
      updateStatus()
      sample()
      animation=requestAnimationFrame(frame)
      return
    }
    if(residentScene!==view.level){
      residentScene=view.level
      description=peer.description
      changeCamera('initial')
      populateCameras()
      updateStatus()
    }
    if(resize){const {width,height,resolveWidth,resolveHeight,scale}=size();view.resize(width,height,scale,resolveWidth,resolveHeight)}
    const events=controls.drain()
    const model=viewModel(plan.result?'result':'playing')
    if(view.draw({camera,cut,interface:{model,viewport,events,timeMs:now}})){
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
function seatDisplayName(){return statusPlan().label}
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
  peer.onroster=()=>{
    if(phase==='playing')updateStatus()
  }
  peer.onmigrate=()=>{
    if(phase!=='playing')return
    effects.caption('The host changed. Play continues.')
    predict()
    updateStatus()
  }
  peer.onhandoff=info=>{
    if(phase!=='playing')return
    effects.caption('Entered sector '+(info?.shard||'')+'.')
    predict()
    updateStatus()
  }
  peer.onhotpatch=()=>{
    if(phase!=='playing')return
    updateStatus()
  }
  if(peer.pushEnabled){
    lastPingAt=performance.now()
    peer.ping().then(()=>{if(phase==='playing')updateStatus()}).catch(()=>{})
  }
  cut=true
  focusGame()
  animation=requestAnimationFrame(frame)
  nextSync=setTimeout(poll,pacing().initial)
}
function prepare(){
  const label=peer.name||peer.client
  const seat=seatDisplayName()
  text('player',label)
  text('seat',seat)
  text('room',label+' · '+seat)
  text('dialogEyebrow',peer.spectator?'Spectator mode':'Multiplayer')
  text('disconnect',peer.spectator?'Leave spectator':'Disconnect')
  text('hint',peer.spectator
    ?'You are watching in read-only spectator mode. Claim any open seat above to join the match.'
    :'The host controls time. Other players can keep playing while you view this panel.')
  surface.setAttribute('aria-label',description.name+' · '+label)
  const list=el('bindings')
  list.replaceChildren()
  if(peer.spectator){
    const dt=document.createElement('dt'),dd=document.createElement('dd')
    dt.textContent='Mode'
    dd.textContent='Read-only spectator'
    list.append(dt,dd)
  }else{
    for(const binding of controls.bindings){
      const lbl=document.createElement('dt'),keys=document.createElement('dd')
      lbl.textContent=binding.label
      keys.textContent=binding.devices.join(' · ')||'Touch'
      list.append(lbl,keys)
    }
  }
}
async function attachAndPlay(linkOrInvitation,connectOpts={}){
  const context=openAudio()
  try{
    const params=new URLSearchParams(location.search)
    const fullRollback=Boolean(connectOpts?.fullRollback??manifest?.network?.fullRollback??transportInfo?.fullRollback??(params.get('rollback')==='1'))
    const voipEnabled=Boolean(connectOpts?.voip??manifest?.network?.voip??transportInfo?.voip??(params.get('voip')==='1'))
    peer=await NetworkPeer.connect(linkOrInvitation,manifest.handshake,{...connectOpts,manifest,fullRollback})
    if(transportInfo?.rtcSignaling||manifest?.network?.webrtc||voipEnabled){
      peer.connectWebRtc()
    }
    description=peer.description
    // Captions and device bindings share this page's compiled player.
    connectInput(networkBindings())
    effects=new NetworkEffects(peer,manifest,description,context)
    if(voipEnabled){
      const voipCfg=typeof manifest?.network?.voip==='object'&&manifest.network.voip!==null?manifest.network.voip:{}
      const audio=effects.mixer
      audio.enableVoip({localSeat:peer.seat??0,...voipCfg})
      const peerVoip=peer.startVoip({
        ...voipCfg,
        audioContext:audio.ctx??context??null,
        audioMixer:audio,
        onRemoteSeatSpatial:(seatId,seat)=>audio.setVoipSeatSpatial(seatId,{
          worldPos:seat?.worldPos,gain:seat?.gain,muted:seat?.muted,
        }),
      })
      if(peerVoip){
        audio.voip=peerVoip
        if(voipCfg.autoCapture)peerVoip.startCapture().catch(e=>record(e))
      }
    }
    controls=new SeatControls(peer,{layout:manifest.presentation?.controls??description.controls,
      surface,entry,mirror:el('semantics'),active,unlock,execute:command,error:record})
    prepare()
    changeCamera('initial')
    text('detail','Preparing the game and your controls…')
    el('play').inert=true
    el('play').hidden=false
    view=await peer.attach(surface,{...size(),portable:true,compact:true,planar:manifest.renderer==='planar'})
    residentScene=view.level
    await Promise.all([effects.prepared,enterSeat()])
    await peer.sync()
    start()
  }catch(error){
    if(!effects)context?.close().catch(()=>{})
    destroy()
    const next=surface.cloneNode(false)
    surface.replaceWith(next)
    surface=next
    throw error
  }
}

function renderLobby(){
  if(!lobby?.roster)return
  const roster=lobby.roster
  const plan=page('status',{context:context(lobby),code:lobby.code,roster})
  text('lobbyMeta',plan.lobby)
  text('seatSummary',`${roster.openCount} open · ${roster.readyCount}/${roster.claimedCount} ready`)
  const list=el('seatList')
  list.replaceChildren()
  for(const s of roster.seats){
    const card=document.createElement('div')
    card.className='seat-card'
    card.setAttribute('role','listitem')
    const info=document.createElement('div')
    info.className='seat-info'
    const title=document.createElement('div')
    title.className='seat-title'
    const dot=document.createElement('span')
    dot.className='dot'+(s.online?' online':'')
    title.append(dot,document.createTextNode(s.label))
    if(s.status==='claimed'){
      const pill=document.createElement('span')
      pill.className='pill '+(s.ready?'ready':'open')
      pill.textContent=s.ready?'Ready ✓':'Claimed'
      title.append(pill)
    }else if(s.status==='reserved'){
      const pill=document.createElement('span')
      pill.className='pill reserved'
      pill.textContent='Reserved'
      title.append(pill)
    }else{
      const pill=document.createElement('span')
      pill.className='pill open'
      pill.textContent='Open'
      title.append(pill)
    }
    const meta=document.createElement('div')
    meta.className='seat-meta'
    if(s.status==='claimed'){
      meta.textContent=`Player: ${s.name||s.client}`+(s.axes?.length?' · '+s.axes.join(', '):'')
    }else if(s.status==='reserved'){
      meta.textContent=`Reserved by ${s.name||s.client} until tick ${s.reservedUntil}`
    }else{
      meta.textContent=s.axes?.length?'Controls: '+s.axes.join(', '):'Available player seat'
    }
    info.append(title,meta)
    card.append(info)
    if(s.status==='open'){
      const btn=document.createElement('button')
      btn.type='button'
      btn.className='primary'
      btn.textContent='Claim seat'
      btn.dataset.seat=String(s.seat)
      btn.onclick=()=>claimFromLobby(s.seat)
      card.append(btn)
    }
    list.append(card)
  }
  const specBar=el('spectatorBar')
  if(plan.watch){
    specBar.hidden=false
    const count=plan.spectators
    text('spectatorSummary',`${count} / ${roster.maxSpectators}`)
    const chips=el('lobbySpectators')
    chips.replaceChildren()
    for(const sp of roster.spectators||[]){
      const chip=document.createElement('span')
      chip.className='chip'
      const dot=document.createElement('span')
      dot.className='dot spec'
      chip.append(dot,document.createTextNode(sp.name))
      chips.append(chip)
    }
    const watch=el('watchBtn')
    watch.disabled=plan.full
    watch.textContent=plan.full?'Spectator slots full':'Watch as spectator'
  }else{
    specBar.hidden=true
  }
}
function scheduleLobbyPoll(){
  clearTimeout(lobbyPoll)
  const plan=page('status',{context:context(lobby)})
  if(!lobby||!plan.poll)return
  lobbyPoll=setTimeout(async()=>{
    if(phase!=='lobby'||!lobby)return
    try{await lobby.refresh();renderLobby()}catch{}
    scheduleLobbyPoll()
  },plan.interval)
}
async function openLobby(code,endpointOverride=''){
  const cleanCode=code.trim()
  const ep=endpointOverride.trim()
  if(ep){
    activeEndpoint=ep
    if(el('endpoint'))el('endpoint').value=ep
    if(el('lobbyEndpoint'))el('lobbyEndpoint').value=ep
  }
  show('joining','Connecting to room lobby…')
  try{
    destroyLobby()
    lobby=await LobbyClient.open(cleanCode,connectOptions(ep))
    activeJoinCode=cleanCode
    const initName=(el('displayName')?.value||el('lobbyName')?.value||savedName()).trim()
    if(el('lobbyName'))el('lobbyName').value=initName
    if(el('displayName'))el('displayName').value=initName
    lobby.onroster=()=>{if(phase==='lobby')renderLobby()}
    show('lobby','Choose an open seat or watch as a spectator.')
    renderLobby()
    scheduleLobbyPoll()
  }catch(error){
    destroyLobby()
    setJoinMode('lobby')
    show('join','Enter the room join code from your host.',message(error))
    el('joinCode').focus()
  }
}
async function claimFromLobby(seat){
  if(phase!=='lobby'||!lobby)return
  const name=(el('lobbyName')?.value||'').trim()
  saveName(name)
  show('joining','Claiming seat…')
  try{
    const claimed=await lobby.claim({seat,name,handshake:manifest.handshake})
    lobby=null
    await attachAndPlay(claimed.transport)
  }catch(error){
    if(lobby){
      show('lobby','Choose an open seat or watch as a spectator.',message(error))
      renderLobby()
      scheduleLobbyPoll()
    }else{
      await openLobby(activeJoinCode,activeEndpoint)
      text('reason',message(error))
      el('reason').hidden=false
    }
  }
}
async function spectateFromLobby(){
  if(phase!=='lobby'||!lobby)return
  const name=(el('lobbyName')?.value||'').trim()
  saveName(name)
  show('joining','Joining as spectator…')
  try{
    const joined=await lobby.spectate({name,handshake:manifest.handshake})
    lobby=null
    await attachAndPlay(joined.transport)
  }catch(error){
    if(lobby){
      show('lobby','Choose an open seat or watch as a spectator.',message(error))
      renderLobby()
      scheduleLobbyPoll()
    }else{
      await openLobby(activeJoinCode,activeEndpoint)
      text('reason',message(error))
      el('reason').hidden=false
    }
  }
}
async function enterLobbyForm(event){
  event.preventDefault()
  if(!phasePlan().join)return
  const name=(el('displayName')?.value||'').trim()
  saveName(name)
  const code=(el('joinCode')?.value||'').trim()
  const ep=(el('lobbyEndpoint')?.value||'').trim()
  await openLobby(code,ep)
}
async function join(event){
  event.preventDefault()
  if(!phasePlan().join)return
  const invitation=el('invitation').value.trim()
  el('invitation').value=''
  const endpointInput=el('endpoint')?.value.trim()||''
  if(endpointInput)activeEndpoint=endpointInput
  show('joining','Checking your invitation…')
  try{
    await attachAndPlay(invitation,connectOptions(endpointInput))
  }catch(error){
    setJoinMode('invite')
    show('join','Enter the invitation your host gave you.',message(error))
    el('invitation').focus()
  }
}
async function leave(){
  if(phase!=='playing')return
  controls.reset()
  if(peer.spectator){
    show('leaving','Leaving spectator mode…')
    effects.mixer.suspend()
    try{await peer.leaveSpectator()}catch{}
    destroy()
    const next=surface.cloneNode(false)
    surface.replaceWith(next)
    surface=next
    if(activeJoinCode){
      await openLobby(activeJoinCode,activeEndpoint)
    }else{
      show('join','Enter the invitation your host gave you.')
    }
    return
  }
  show('leaving','Reserving your seat…')
  effects.mixer.suspend()
  try{
    const info=await peer.disconnect()
    grace=info.graceUntil
    show('reserved','You can return to this seat before the host reaches tick '+grace+'. Keep this tab open.')
    el('reconnect').focus()
  }catch(error){
    show('error','The host could not confirm your reservation.',message(error))
    failed='leaving'
  }
}
async function reconnect(){
  const {recover}=phasePlan()
  if(recover==='ignore')return
  if(recover==='reload'){location.reload();return}
  if(recover==='leave'){phase='playing';return leave()}
  show('joining','Restoring the latest confirmed game…')
  effects.mixer.unlock()
  try{
    if(recover==='reconnect')await peer.reconnect()
    else{
      await peer.sync()
      if(phasePlan().clear)await submit({})
    }
    start()
  }catch(error){
    effects.mixer.suspend()
    show(peer.disconnected?'reserved':'error','Check the host and your seat reservation.',message(error))
  }
}

// Read-only diagnostics accessible from the same origin. Invitations, join
// codes and transport objects never cross this boundary.
export function inspect(){
  const report=peer&&view&&!view.closed?view.report():null
  return structuredClone({phase,build:manifest?.build,game:description?.id,title:manifest?.title,
    lobby:Boolean(lobby||transportInfo?.lobby||activeJoinCode),
    network:peer?.network??lobby?.network,mode:peer?.mode??'lockstep',client:peer?.client,name:peer?.name,
    role:peer?.role??null,spectator:peer?.spectator??false,ready:peer?.ready??false,
    roster:peer?.roster??lobby?.roster??null,
    seat:peer?.seat??null,generation:peer?.generation,
    graceUntil:grace,status:peer?.status,tick:peer?.tick??lobby?.tick,serverTick:peer?.serverTick,
    digest:peer?.digest,predicted:peer?.game.digest(),predictedTick:peer?.game.tick(),ack:peer?.ack,
    clock:peer?peer.clock:(lobby?.clock??null),pending:peer?.pending,retries:peer?.retries,
    traffic:peer?.traffic??lobby?.traffic??null,
    pushEnabled:peer?.pushEnabled??lobby?.pushEnabled??false,
    transport:peer?.traffic?.transport??lobby?.traffic?.transport??transportInfo?.transport??'http',
    reconciliation:peer?.reconciliation,corrections:peer?.corrections.length,eventGap:peer?.eventGap,
    prediction:peer?.prediction??null,fullRollback:peer?.fullRollback??false,
    webrtc:peer?.rtc?.telemetry??null,voip:peer?.voip?.telemetry??null,
    shard:peer?.shard??null,handoffs:peer?.handoffs??0,
    hotpatches:peer?.hotpatches??null,
    eventOrigin:peer?.eventOrigin,frames,report,receipts,lastReceipt,cameraId,
    ...controls?.report(),effects:effects?.report(),errors,failure:failed})
}

el('joinForm').addEventListener('submit',join)
el('lobbyCodeForm').addEventListener('submit',enterLobbyForm)
el('tabLobby').addEventListener('click',()=>{setJoinMode('lobby');el('joinCode').focus()})
el('tabInvite').addEventListener('click',()=>{setJoinMode('invite');el('invitation').focus()})
el('watchBtn').addEventListener('click',spectateFromLobby)
el('lobbyBack').addEventListener('click',()=>{
  destroyLobby()
  setJoinMode('lobby')
  show('join','Enter the room join code from your host.')
  el('joinCode').focus()
})
el('copyShare').addEventListener('click',e=>copyShareLink(e.currentTarget))
el('copyDialogLink').addEventListener('click',e=>copyShareLink(e.currentTarget))
el('readyQuick').addEventListener('click',toggleReady)
el('readyDialog').addEventListener('click',toggleReady)
el('cameraQuick').addEventListener('click',cycleCamera)
el('cameraSelect').addEventListener('change',e=>selectCamera(e.target.value))
el('rosterBadge').addEventListener('click',session)
el('session').addEventListener('click',session)
el('resume').addEventListener('click',e=>{controls.arm(e);dialog.close()})
el('disconnect').addEventListener('click',leave)
el('reconnect').addEventListener('click',reconnect)
el('retry').addEventListener('click',reconnect)
el('another').addEventListener('click',()=>location.reload())
el('sound').addEventListener('change',e=>effects.setSound(e.target.checked))
dialog.addEventListener('close',()=>{if(active())focusGame()})
addEventListener('keydown',event=>{
  const action=page('keyboard',{code:event.code,repeat:event.repeat,dialog:dialog.open,context:context()})
  if(!action)return
  event.preventDefault()
  if(action==='resume'){controls.arm(event);dialog.close()}
  if(action==='menu')session()
  if(action==='cycle')cycleCamera()
})
addEventListener('resize',()=>{resize=true})
addEventListener('pagehide',event=>{
  if(!event.persisted){phase='closed';destroyLobby();destroy()}
})
document.addEventListener('visibilitychange',()=>{
  if(phase==='playing'){
    if(document.hidden){controls.reset();sample();effects.mixer.suspend()}
    else effects.mixer.unlock()
  }
})
try{
  const reply=await fetch('./manifest.json',{cache:'no-store',mode:'same-origin',redirect:'error'})
  if(!reply.ok)throw Error('The local game package was not found.')
  manifest=await reply.json()
  try{
    const tr=await fetch('./transport.json',{cache:'no-store',mode:'same-origin',redirect:'error'})
    if(tr.ok)transportInfo=await tr.json()
  }catch{}
  const params=new URLSearchParams(location.search)
  const {address:queryWs,code:queryCode,name:queryName,remote,open}=page('boot',{
    supported:!!(isSecureContext&&navigator.gpu&&surface.transferControlToOffscreen),kind:manifest.kind,schema:manifest.schema,
    ws:params.get('ws'),relay:params.get('relay'),code:params.get('code'),name:params.get('name'),
    saved:savedName(),lobby:!!transportInfo?.lobby,transport:transportInfo?.transport})
  if(queryWs){
    activeEndpoint=queryWs
    if(el('endpoint'))el('endpoint').value=queryWs
    if(el('lobbyEndpoint'))el('lobbyEndpoint').value=queryWs
    if(el('remoteDetails'))el('remoteDetails').open=true
    if(el('lobbyRemoteDetails'))el('lobbyRemoteDetails').open=true
  }
  if(queryName){
    if(el('displayName'))el('displayName').value=queryName
    if(el('lobbyName'))el('lobbyName').value=queryName
  }
  text('eyebrowText',remote?'Multiplayer':'Local multiplayer')
  document.title=manifest.title+(remote?' · Multiplayer':' · Local multiplayer')
  text('heading',manifest.title)
  if(open==='join'){
    el('joinCode').value=queryCode
    setJoinMode('lobby')
    await openLobby(queryCode,queryWs)
  }else if(open==='lobby'){
    setJoinMode('lobby')
    show('join','Enter the room join code from your host to pick a seat or spectate.')
    el('joinCode').focus()
  }else{
    setJoinMode('invite')
    show('join','Enter the invitation your host gave you.')
    el('invitation').focus()
  }
}catch(error){
  show('error','The game could not start.',message(error))
}
