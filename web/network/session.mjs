// The browser owns devices, the local view and a private invitation or room
// join code. It has no host clock controls, source files or authoring session.
import {LobbyClient,NetworkPeer} from './network.mjs'
import {SeatControls,connectInput} from './network-controls.mjs'
import {NetworkEffects,openAudio} from './network-effects.mjs'

const el=id=>document.getElementById(id)
const dialog=document.querySelector('dialog')
const entry=document.querySelector('textarea')
let surface=el('world')
let manifest,peer,lobby,view,description,effects,controls,transportInfo=null
let joinMode='invite',activeJoinCode='',activeEndpoint=''
let phase='join',frames=0,lastFrame=0,viewport,resize=true,cut=true,camera,cameraId='',selection=[]
let residentScene
let pendingSync=false,nextSync,lobbyPoll,grace,failed,orders=0,receipts=0,lastReceipt,animation=0,lastPingAt=0
const errors=[]
const settings={locale:'',theme:'',scale:1,textScale:1,variables:{},
  reducedMotion:matchMedia('(prefers-reduced-motion: reduce)').matches}
const message=e=>String(e?.message||e||'Unknown player error').replace(/(?:peer|spec)_[0-9a-f]{32}/g,'[invitation]').slice(0,360)
const record=e=>{if(errors.length<24)errors.push(message(e))}
const active=()=>phase==='playing'&&!dialog.open
const running=()=>['queued','running'].includes(peer?.clock?.state)
const text=(id,s)=>{const node=el(id);if(node&&node.textContent!==s)node.textContent=s}
const focusGame=()=>surface.focus({preventScroll:true})
const unlock=()=>{if(effects?.mixer.ctx?.state!=='running')effects?.mixer.unlock()}

function savedName(){
  try{return sessionStorage.getItem('pe_player_name')||''}catch{return ''}
}
function saveName(name){
  try{if(name)sessionStorage.setItem('pe_player_name',name)}catch{}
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
  setTimeout(()=>{if(btn.textContent==='Copied!'||btn.textContent===activeJoinCode)btn.textContent=prev},1600)
}
function connectOptions(endpointOverride=''){
  const ep=(endpointOverride||activeEndpoint||el('endpoint')?.value||el('lobbyEndpoint')?.value||'').trim()
  if(ep)return {transport:'ws',wsUrl:ep}
  if(transportInfo?.transport==='ws')return {transport:'ws',wsUrl:transportInfo.wsPath||'./ws',datagram:transportInfo.datagram}
  return {}
}
function setJoinMode(mode){
  joinMode=mode==='lobby'?'lobby':'invite'
  el('tabLobby')?.setAttribute('aria-selected',String(joinMode==='lobby'))
  el('tabInvite')?.setAttribute('aria-selected',String(joinMode==='invite'))
  if(phase==='join'){
    el('lobbyCodeForm').hidden=joinMode!=='lobby'
    el('joinForm').hidden=joinMode!=='invite'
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
  document.body.dataset.role=peer?.spectator?'spectator':'player'
  const playing=phase==='playing'
  if(!playing){
    effects?.caption('',0)
    text('announcement','')
  }
  el('play').hidden=!playing
  el('gate').hidden=playing
  const showTabs=phase==='join'&&Boolean(transportInfo?.lobby||activeEndpoint||activeJoinCode)
  el('modeTabs').hidden=!showTabs
  el('lobbyCodeForm').hidden=phase!=='join'||joinMode!=='lobby'
  el('joinForm').hidden=phase!=='join'||joinMode!=='invite'
  el('lobbyPanel').hidden=phase!=='lobby'
  el('join').disabled=phase!=='join'||!manifest
  el('enterLobby').disabled=phase!=='join'||!manifest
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
  const base=running()?'Playing'
    :peer.clock?.state==='expired'?'Clock expired'
    :peer.clock?.state==='paused'?'Host paused'
    :peer.tick===0?(peer.roster?.dedicated?'Waiting for players':'Waiting for host'):'Connected'
  return peer.spectator?'Spectating · '+base:base
}
function renderRosterUI(){
  const roster=peer?.roster
  const hasRoster=Boolean(roster&&Array.isArray(roster.seats))
  const readyBtn=el('readyQuick')
  const rosterBadge=el('rosterBadge')
  const camQuick=el('cameraQuick')
  const camIds=description?.cameras?Object.keys(description.cameras):[]

  if(peer&&!peer.spectator&&!peer.confirmedEnded&&!running()){
    const counts=hasRoster?` (${roster.readyCount}/${roster.minReady})`:''
    readyBtn.hidden=false
    readyBtn.classList.toggle('is-ready',Boolean(peer.ready))
    readyBtn.textContent=(peer.ready?'Ready ✓':'Ready')+counts
    readyBtn.setAttribute('aria-pressed',String(Boolean(peer.ready)))
  }else{
    readyBtn.hidden=true
  }

  if(peer?.spectator&&camIds.length>1){
    camQuick.hidden=false
    camQuick.textContent='Cam: '+(cameraId||camIds[0])
  }else{
    camQuick.hidden=true
  }

  if(hasRoster){
    const specCount=roster.spectators?.length||0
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
  const specCount=roster.spectators?.length||0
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
    }else if(peer.spectator){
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
  if(!peer.spectator&&!peer.confirmedEnded){
    rd.hidden=false
    rd.classList.toggle('is-ready',Boolean(peer.ready))
    rd.textContent=peer.ready?'Ready ✓ (click to unready)':'Mark ready'
  }else{
    rd.hidden=true
  }
}
function updateStatus(){
  text('status',clockLabel())
  document.body.dataset.lag=String(peer.status==='degraded')
  renderRosterUI()
  if(dialog.open){
    const rtt=peer.traffic?.rttMs
    const link=peer.pushEnabled?(rtt!=null?'WebSocket · '+rtt+' ms':'WebSocket'):'HTTP'
    text('clock',clockLabel()+' · '+link+' · Tick '+peer.tick+' · '+(peer.serverTick-peer.tick)+' ticks behind')
  }
}
function populateCameras(){
  const row=el('cameraRow')
  const sel=el('cameraSelect')
  const ids=description?.cameras?Object.keys(description.cameras):[]
  if(ids.length<=1){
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
function selectCamera(id){
  if(!description?.cameras?.[id])return
  cameraId=id
  camera=description.cameras[id]
  cut=true
  const sel=el('cameraSelect')
  if(sel&&sel.value!==id)sel.value=id
  renderRosterUI()
}
function cycleCamera(){
  const ids=description?.cameras?Object.keys(description.cameras):[]
  if(ids.length<=1)return
  const idx=ids.indexOf(cameraId)
  selectCamera(ids[(idx+1)%ids.length])
}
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
  if(!peer||peer.spectator||phase!=='playing')return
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
  if(!peer?.spectator||phase!=='playing')return
  try{
    await peer.claimSeat({seat,name:peer.name})
    document.body.dataset.role='player'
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
  if(phase!=='playing'||peer?.spectator)return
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
      if(!peer.spectator&&!peer.controller&&active()&&peer.pending<12){orders++;input(data)}
      break
    case 'camera':{
      const lens=data.id?description.cameras[data.id]:data.lens
      if(lens&&(![lens.eye,lens.target].every(v=>Array.isArray(v)&&v.length===3&&v.every(Number.isFinite))||
          Math.hypot(...lens.target.map((x,i)=>x-lens.eye[i]))<1e-4||!(lens.fov>=5&&lens.fov<=155))){
        record('The camera definition is incomplete.');break
      }
      cameraId=data.id||manifest.presentation?.camera||''
      camera=lens??description.cameras[manifest.presentation?.camera]
      cut=!!data.cut
      break
    }
    default:effects.caption('The host manages this action.')
  }
}
function predict(){
  if(peer.spectator)return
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
    if(document.hidden)sample()
    const interval=peer.pushEnabled?300:(running()||peer.pending?28:76)
    nextSync=setTimeout(poll,interval)
  }catch(e){connectionError(e)}
  finally{pendingSync=false}
}
function viewModel(mode){
  const caption=effects.settings.captions?effects.text:''
  text('announcement',caption)
  const net={seat:peer.seat,role:peer.role,spectator:peer.spectator,client:peer.client,name:peer.name,
    ready:peer.ready,roster:peer.roster,generation:peer.generation,status:peer.status,caption,
    confirmed:peer.tick,serverTick:peer.serverTick,slot:peer.slot,events:effects.recent}
  return {phase:mode,cursor:controls.cursor,title:description.name,description:description.description,
    teams:description.armies,cameras:description.cameras,view:camera,selected:selection,network:net,
    display:{profile:'compact',scale:.8,frameLimit:30,targetHz:30},settings:effects.settings,
    hasSave:false,persistence:{mode:'network'},caption:'',
    touch:navigator.maxTouchPoints>0}
}
async function enterSeat(){
  if(peer.spectator)return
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
    const frameDt=lastFrame>0?Math.min(0.1,(now-lastFrame)/1000):1/60
    if(peer.mode==='projected')peer.stepPrediction(frameDt)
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
      cameraId=manifest.presentation?.camera||Object.keys(description.cameras)[0]||''
      camera=description.cameras[cameraId]
      selection=[]
      cut=true
      populateCameras()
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
function seatDisplayName(){
  if(peer.spectator)return 'Spectator'
  return description.armies?.[peer.seat]?.name
    ||peer.roster?.seats?.[peer.seat]?.label
    ||'Seat '+(peer.seat+1)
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
  nextSync=setTimeout(poll,peer.pushEnabled?300:0)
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
    peer=await NetworkPeer.connect(linkOrInvitation,manifest.handshake,connectOpts)
    description=peer.description
    effects=new NetworkEffects(peer,manifest,description,context)
    // The peer has already started this module for its own copy of the game.
    connectInput(await import('./player.js'))
    controls=new SeatControls(peer,{layout:manifest.presentation?.controls??description.controls,
      surface,entry,mirror:el('semantics'),active,unlock,execute:command,error:record})
    prepare()
    cameraId=manifest.presentation?.camera||Object.keys(description.cameras)[0]||''
    camera=description.cameras[cameraId]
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
    const next=surface.cloneNode(false)
    surface.replaceWith(next)
    surface=next
    throw error
  }
}

function renderLobby(){
  if(!lobby?.roster)return
  const roster=lobby.roster
  const statusStr=lobby.ended?'Game complete'
    :['queued','running'].includes(lobby.clock?.state)?`In progress · Tick ${lobby.tick}`
    :lobby.tick>0?`Tick ${lobby.tick}`:'Waiting in lobby'
  text('lobbyMeta',`${statusStr} · ${lobby.code}`+(roster.dedicated?' · Dedicated server':''))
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
  if(roster.maxSpectators>0){
    specBar.hidden=false
    const count=roster.spectators?.length||0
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
    watch.disabled=count>=roster.maxSpectators
    watch.textContent=count>=roster.maxSpectators?'Spectator slots full':'Watch as spectator'
  }else{
    specBar.hidden=true
  }
}
function scheduleLobbyPoll(){
  clearTimeout(lobbyPoll)
  if(phase!=='lobby'||!lobby||lobby.pushEnabled)return
  lobbyPoll=setTimeout(async()=>{
    if(phase!=='lobby'||!lobby)return
    try{await lobby.refresh();renderLobby()}catch{}
    scheduleLobbyPoll()
  },1200)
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
  if(phase!=='join'||!manifest)return
  const name=(el('displayName')?.value||'').trim()
  saveName(name)
  const code=(el('joinCode')?.value||'').trim()
  const ep=(el('lobbyEndpoint')?.value||'').trim()
  await openLobby(code,ep)
}
async function join(event){
  event.preventDefault()
  if(phase!=='join'||!manifest)return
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
  if(!['error','reserved'].includes(phase))return
  if(!peer||!view){location.reload();return}
  if(failed==='leaving'){phase='playing';return leave()}
  show('joining','Restoring the latest confirmed game…')
  effects.mixer.unlock()
  try{
    if(peer.disconnected)await peer.reconnect()
    else{
      await peer.sync()
      if(!peer.spectator&&peer.controller&&!peer.confirmedEnded)await submit({})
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
    prediction:peer?.prediction??null,shard:peer?.shard??null,handoffs:peer?.handoffs??0,
    hotpatches:peer?.hotpatches??null,
    eventOrigin:peer?.eventOrigin,frames,report,receipts,lastReceipt,orders,selected:selection,cameraId,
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
  if(phase==='playing'&&event.code==='F2'){
    event.preventDefault()
    if(!event.repeat){
      if(dialog.open){controls.arm(event);dialog.close()}
      else session()
    }
  }else if(phase==='playing'&&peer?.spectator&&!dialog.open&&(event.code==='BracketLeft'||event.code==='BracketRight')){
    event.preventDefault()
    if(!event.repeat)cycleCamera()
  }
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
  const queryCode=(params.get('code')||'').trim()
  const queryName=(params.get('name')||savedName()).trim()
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
  const remote=Boolean(queryWs||transportInfo?.transport==='ws')
  text('eyebrowText',remote?'Multiplayer':'Local multiplayer')
  document.title=manifest.title+(remote?' · Multiplayer':' · Local multiplayer')
  text('heading',manifest.title)
  if(queryCode){
    el('joinCode').value=queryCode
    setJoinMode('lobby')
    await openLobby(queryCode,queryWs)
  }else if(transportInfo?.lobby){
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
