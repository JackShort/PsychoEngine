// The simulated host uses public Psychoscript, registry and CLI calls. Game
// inputs below use only the shipped controls. Diagnostics are read-only.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {randomUUID,createHash} from 'node:crypto'
import fs from 'node:fs'
import {createRequire} from 'node:module'
import net from 'node:net'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {delay,openGPU} from './harness.mjs'

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..')
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const tag='local-game/'+randomUUID()
const evidence=process.env.NETWORK_GAMES_REPORT&&path.resolve(process.env.NETWORK_GAMES_REPORT)
if(evidence)fs.mkdirSync(path.dirname(evidence),{recursive:true})
let next=0
const key=()=>tag+'/'+(++next)
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
const errors=[],profiles=[]
const sessions=[]
const clean=s=>String(s).replace(/(peer|loopback|session|s)_[0-9a-f]{32}/g,'[private]')
function invoke(args,data,expected){
  const p=spawnSync(engine,args,{input:data?JSON.stringify(data):'',encoding:'utf8',maxBuffer:8e6,cwd:root})
  if(p.error)throw p.error
  if(!p.stdout)throw Error(clean(p.stderr.slice(0,900)))
  const out=JSON.parse(p.stdout)
  if(expected){
    assert.notEqual(p.status,0)
    assert.match(clean(out.message+' '+out.code),expected)
  }else if(p.status)throw Error(args.includes('script.run')?'Psychoscript '+clean(p.stdout.slice(0,1300)):args[0]+' '+clean(p.stdout.slice(0,1300)))
  return out
}
function project(id,build){
  const dir=path.join(root,'examples',id)
  const {session}=invoke(['session.open','-'],{project:dir,requestKey:key()})
  sessions.push(session)
  const read=(op,args,err)=>invoke([op,'-'],{session,...args},err)
  const write=(op,args,err)=>read(op,{requestKey:key(),...args},err)
  if(!build){
    const job=write('build.create',{})
    const done=read('job.wait',{job:job.id,timeoutMs:150000})
    assert.equal(done.state,'succeeded',JSON.stringify(done.error))
    build=done.build
  }
  const program=input=>invoke(['--session',session,'script.run','examples/programs/network-game.psy',
    '--key',key(),'--input',JSON.stringify({build,...input})]).result
  const verify=(network,file)=>{
    const requests=[
      {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',clientInfo:{name:'game-check',version:'1'},capabilities:{}}},
      {method:'notifications/initialized'},
      {id:2,method:'tools/list'},
      {id:3,method:'tools/call',params:{name:'network_verify',arguments:{network,session,path:file}}}
    ]
    const p=spawnSync(engine,['mcp','--session',session,'--tools','network'],{
      input:requests.map(req=>JSON.stringify({jsonrpc:'2.0',...req})).join('\n')+'\n',
      cwd:root,encoding:'utf8',maxBuffer:16e6})
    assert.equal(p.status,0,clean(p.stderr))
    const replies=p.stdout.trim().split('\n').map(JSON.parse)
    const tools=replies.find(x=>x.id===2).result.tools
    for(const name of ['network_verify','network_export','network_listen'])assert(tools.some(t=>t.name===name))
    return replies.find(x=>x.id===3).result.structuredContent.manifestSha256
  }
  return {id,dir,read,write,program,build,verify}
}

function socket(url,invitation,message,wire){
  const host=new URL(url)
  assert.equal(host.protocol,'tcp:')
  assert.equal(host.hostname,'127.0.0.1')
  return new Promise((resolve,reject)=>{
    const s=net.createConnection({host:host.hostname,port:Number(host.port)})
    let result=''
    s.setEncoding('utf8')
    s.setTimeout(6000,()=>s.destroy(Error('No host reply')))
    const data=JSON.stringify({invitation,message})+'\n'
    const start=performance.now()
    s.on('connect',()=>s.write(data))
    s.on('data',text=>result+=text)
    s.on('error',reject)
    s.on('end',()=>{
      wire.bytesSent+=Buffer.byteLength(data)
      wire.bytesReceived+=Buffer.byteLength(result)
      wire.durations.push(performance.now()-start)
      try{resolve(JSON.parse(result))}catch{reject(Error('Missing JSON reply'))}
    })
  })
}
async function native({build,read,write}){
  const {network,handshake}=write('network.open',{build,seats:[{axes:['moveX']}],graceTicks:12})
  const client='native'
  try{
    const joined=write('network.join',{network,handshake,client,seat:0})
    const host=write('network.listen',{network,clients:[client],transport:'tcp-json',ttlSeconds:70})
    assert.equal(host.transport,'tcp-json')
    assert.equal(host.playable,false)
    const wire={bytesSent:0,bytesReceived:0,durations:[]}
    let invitation=host.invitations[client]
    const exchange=async(message,status=200)=>{
      const response=await socket(host.url,invitation,message,wire)
      assert.equal(response.status,status,clean(response.body?.message))
      return response.body
    }
    const start=await exchange({op:'sync',handshake})
    assert.equal(start.generation,joined.generation)
    assert.equal(start.network,network)
    const send={op:'input',sequence:1,input:{moveX:.5}}
    const first=await exchange(send)
    const step=write('network.advance',{network,ticks:5,settle:true})
    assert.deepEqual(await exchange(send),first)
    const state=await exchange({op:'sync',handshake,after:0})
    assert.equal(state.ack,1)
    assert.equal(state.digest,step.server.digest)
    const leave=await exchange({op:'disconnect'})
    assert.deepEqual(await exchange({op:'disconnect'}),leave)
    write('network.advance',{network,ticks:2,settle:true})
    const resume={op:'rejoin',attempt:randomUUID(),handshake}
    const rotated=await exchange(resume)
    assert.equal(rotated.generation,joined.generation+1)
    assert(rotated.invitation!==invitation)
    assert((await exchange(resume)).invitation===rotated.invitation)
    await exchange({op:'sync',handshake},404)
    invitation=rotated.invitation
    const back=await exchange({op:'sync',handshake,after:5})
    assert.equal(back.to,7)
    assert.equal(back.ack,1)
    await exchange({op:'input',sequence:2,input:{moveX:-.5}})
    const played=write('network.play',{network,listener:host.listener,ticks:18})
    let latest=back
    for(let i=0;i<55&&latest.to<played.clock.targetTick;i++){
      await delay(25)
      latest=await exchange({op:'sync',handshake,after:latest.to})
    }
    assert.equal(latest.to,played.clock.targetTick)
    assert.equal(latest.ack,2)
    assert.equal(read('network.history',{network,client,kind:'decision'}).total,2)
    const compare=read('network.compare',{network})
    assert(compare.converged)
    wire.durations.sort((a,b)=>a-b)
    const requests=wire.durations.length
    const timing=q=>Number(wire.durations[Math.ceil(requests*q)-1].toFixed(3))
    const summary={transport:host.transport,build,confirmed:latest.to,ack:latest.ack,
      wire:{requests,bytesSent:wire.bytesSent,bytesReceived:wire.bytesReceived,p50Ms:timing(.5),p95Ms:timing(.95)},
      generation:latest.generation,duplicateReceipts:3,clock:latest.clock.state,
      staleInvitationRejected:true,digest:latest.digest,mismatches:compare.mismatches}
    console.log('Native transport',JSON.stringify(summary))
    return summary
  }finally{write('network.close',{network})}
}

const inspect=page=>page.evaluate(async()=> (await import('./network-session.mjs')).inspect())
async function until(page,test,label,limit=10000){
  const start=Date.now()
  let state
  while(Date.now()-start<limit){
    state=await inspect(page)
    if(test(state))return state
    if(state.phase==='error'||state.errors?.length)throw Error(clean(label+' '+JSON.stringify([state.failure,state.errors])))
    await delay(36)
  }
  throw Error(clean(label+' timed out '+JSON.stringify({phase:state?.phase,tick:state?.tick,server:state?.serverTick,
    pending:state?.pending,frames:state?.frames,ack:state?.ack,receipt:state?.lastReceipt,levels:state?.input?.levels,
    ui:state?.ui?.stack,errors:state?.errors,diagnostics:errors.slice(-3),active:state?.input?.active,focused:state?.input?.focused,
    hidden:state?.input?.hidden,modal:state?.ui?.modal,editing:state?.ui?.editing,bindings:state?.input?.bindings?.map(b=>b.keys),target:await page.evaluate(()=>document.activeElement?.id)})))
}
async function capture(page,name){
  const bytes=await page.screenshot()
  const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
  const {width,height,data}=PNG.sync.read(bytes)
  const colors=new Set()
  for(let y=30;y<height-80;y+=4)for(let x=65;x<width-65;x+=4)colors.add(data.readUInt32BE(4*(y*width+x)))
  assert(colors.size>128,'No scene rendered')
  const file=name+'.png'
  if(evidence)fs.writeFileSync(path.join(path.dirname(evidence),file),bytes)
  return {file,width,height,colors:colors.size,sha256:hash(bytes)}
}
async function join(browser,host,client,seat,shots,game){
  const touch=game==='low-signal'&&seat===1
  const page=await browser.newPage({viewport:{width:800,height:496},hasTouch:touch})
  page.on('pageerror',e=>errors.push(clean(e.message).slice(0,220)))
  page.on('console',m=>{
    if(m.type()==='error'&&!(page.simulatingLoss&&m.text().includes('ERR_INTERNET_DISCONNECTED')))
      errors.push(clean(m.text()).slice(0,220))
  })
  await page.addInitScript(()=>{
    globalThis.committed=[]
    document.addEventListener('network-event',({detail})=>{
      committed.push({id:detail.id,kind:detail.kind,tick:detail.tick,recovered:detail.recovered})
    })
  })
  await page.goto(host.url)
  const button=page.locator('#join')
  if(!await button.isEnabled())throw Error(clean([await page.locator('#reason').textContent(),errors]))
  if(!seat){
    if(game==='periastron')shots.join=await capture(page,'network-join')
    await page.fill('#invitation','incomplete')
    await button.click()
    await page.locator('#reason').waitFor({state:'visible'})
    assert.match(await page.locator('#reason').textContent(),/invitation/i)
  }
  await page.fill('#invitation',host.invitations[client])
  await button.click()
  await page.waitForFunction(()=>document.body.dataset.phase!=='joining',null,{timeout:30000})
  if(await page.locator('#reason').isVisible())throw Error(clean(client+' '+[await page.locator('#reason').textContent(),errors]))
  const initial=await until(page,s=>s.frames>=3&&s.ui?.stack?.length,client+' initial game')
  assert.equal(initial.phase,'playing')
  assert.equal(initial.client,client)
  assert.equal(initial.seat,seat)
  if(game!=='four-banners')assert(initial.input.bindings.length)
  assert(initial.ui.semantics.some(x=>x.id==='pause'))
  assert.equal(initial.effects.delivered,0)
  assert.equal(initial.effects.audio.state,'running')
  assert.deepEqual(initial.effects.audio.errors,[])
  assert.equal(await page.inputValue('#invitation'),'')
  assert.equal(await page.evaluate(()=>localStorage.length+sessionStorage.length),0)
  assert(!JSON.stringify(initial).includes(host.invitations[client]))
  return page
}

async function screen(host,browser,game,network,players,read,write){
  const shots={}
  const pages=await Promise.all(players.map((p,i)=>join(browser,host,p.client,i,shots,game)))
  const [a,b]=pages
  const court=game==='after-hours'
  const aligned=async(current=pages,check)=>{
    const results=await Promise.all(current.map(page=>until(page,s=>
      s.tick===check.tick&&s.predictedTick===check.tick&&s.report?.displayed===check.tick&&!s.pending,'confirmed frame '+check.tick)))
    for(const s of results){
      assert.equal(s.digest,check.server.digest)
      assert.equal(s.predicted,check.server.digest)
    }
    return results
  }
  const advance=(ticks,current)=>aligned(current,write('network.advance',{network,ticks,settle:true}))
  const level=(page,key,value)=>until(page,s=>(s.input?.levels?.[key]??0)===value&&s.receipts>=s.input.submitted,'device '+key+' = '+value)
  const down=async(page,code,field)=>{await page.keyboard.down(code);return level(page,field,1)}
  const up=async(page,code,field)=>{await page.keyboard.up(code);return level(page,field,0)}
  const marker=(await inspect(a)).ui.stack
  console.log(game,'portable HUD',JSON.stringify(marker).slice(0,120))
  // Exercise the authored portable pause action via its accessibility node.
  await a.locator('#semantics [data-node="pause"]').evaluate(button=>button.click())
  await a.locator('dialog').waitFor({state:'visible',timeout:3000})
  assert((await inspect(a)).ui.commands>0)
  assert((await a.locator('#bindings dt').count())>0)
  assert(await a.locator('dialog').evaluate(d=>d.scrollHeight<=d.clientHeight+1),'Session actions clipped')
  if(!court)shots.controls=await capture(a,'network-controls')
  await a.click('#sound')
  assert.equal((await inspect(a)).effects.audio.running,false)
  await a.click('#sound')
  await a.click('#resume')
  await a.waitForFunction(()=>document.activeElement?.id==='world',null,{timeout:2500})
  if(process.env.NETWORK_CURSOR_CHECK){
    const wanted=court?'hidden':'captured'
    const live=await until(a,s=>s.input.cursor?.actual===wanted,'seat '+wanted+' pointer')
    assert.equal(live.input.cursor.mode,wanted)
    assert.equal(await a.evaluate(()=>document.pointerLockElement===document.querySelector('#world')),!court)
    if(!court){
      const other=await inspect(b)
      assert.equal(other.input.cursor.mode,'visible')
      await a.keyboard.press('Escape')
      await a.locator('dialog').waitFor({state:'visible',timeout:3000})
      const local=await inspect(a)
      assert.equal(local.input.cursor.actual,'visible')
      assert.equal(local.phase,'playing')
      assert.equal((await inspect(b)).phase,'playing')
      assert.equal(await a.evaluate(()=>document.pointerLockElement),null)
      await a.click('#resume')
      await until(a,s=>s.input.cursor.locked,'seat recapture')
    }
    console.log(game,'local mouse',wanted,'verified')
  }
  // No simulation advances until the host grants a fixed interval.
  if(court){
    await down(a,'KeyD','moveX')
    await b.mouse.move(395,214)
    await b.mouse.down()
    await level(b,'shoot',1)
  }else{
    await down(a,'KeyW','moveY')
    await down(b,'KeyF','track')
    await down(b,'Space','fire')
  }
  const predictions=await Promise.all(pages.map(p=>until(p,s=>s.predictedTick>=2,'prediction')))
  assert.notEqual(predictions[0].predicted,predictions[1].predicted)
  for(const s of predictions){
    assert.equal(s.tick,0)
    assert.equal(s.effects.delivered,0)
    assert.equal(s.effects.audio.scheduled,0)
  }
  const committed=await advance(6)
  for(const s of committed){
    assert(s.corrections>0)
    assert.equal(s.effects.duplicates,0)
    assert(s.ack>=1)
  }
  if(court){
    await up(a,'KeyD','moveX')
    await advance(36)
    shots.meter=await capture(b,'network-after-hours-charge')
    await b.mouse.up()
    await level(b,'shoot',0)
    const released=await advance(1)
    for(const s of released){
      assert.equal(s.effects.byKind['game.release'],1)
      assert(s.effects.audio.scheduled>0)
      assert.equal(s.effects.labels,1)
    }
    await b.waitForFunction(()=>document.getElementById('announcement').textContent==='Shot released')
    const caption=await b.locator('#announcement').boundingBox()
    assert(caption.width>50&&caption.width<300&&caption.height>14&&caption.height<65)
    shots.label=await capture(b,'network-caption')
  }else{
    for(const s of committed)assert(s.effects.audio.scheduled>0)
    shots.play=await capture(b,'network-periastron')
  }
  const before=await inspect(a)
  await a.keyboard.press('F2')
  await a.click('#disconnect')
  const parked=await until(a,s=>s.phase==='reserved','disconnect')
  assert(parked.graceUntil>before.tick+180)
  assert.equal(parked.status,'disconnected')
  if(!court)shots.parked=await capture(a,'network-reserved')
  const gap=court?188:6
  await advance(gap,[b])
  await a.click('#reconnect')
  const back=await until(a,s=>s.phase==='playing'&&s.tick===before.tick+gap,'rejoin')
  assert.equal(back.generation,before.generation+1)
  assert.equal(back.eventGap,0)
  if(court){
    assert.equal(back.effects.byKind['game.release'],1)
    assert.equal(back.effects.byKind['game.basket'],1)
    assert(back.effects.recent.some(x=>x.kind==='game.basket'&&x.recovered))
    assert(back.effects.lateLabels>=1)
    await until(a,s=>s.frames>=back.frames+5,'reconnected frame')
    assert.equal(await a.locator('#announcement').textContent(),'')
    shots.play=await capture(a,'network-after-hours')
  }
  // Rejoining can receive later events but cannot replay the earlier cues.
  const grant=write('network.play',{network,listener:host.listener,ticks:100})
  await until(a,s=>s.clock?.state==='running'&&s.tick>back.tick,'host clock')
  await down(a,'KeyD','moveX')
  await up(a,'KeyD','moveX')
  await until(a,s=>s.tick===grant.clock.targetTick,'host completion')
  if(!court){
    await up(b,'Space','fire')
    await up(b,'KeyF','track')
  }
  let results=await advance(6)
  let recovery
  if(!court){
    // Stall one seat's replicated stream. The HUD must show the interruption
    // while the second player's simulation continues to receive updates.
    const client=players[0].client
    const old=results[0]
    write('network.link',{network,client,link:{seed:316,loss:1,retry:3}})
    const stalled=write('network.advance',{network,ticks:16})
    const held=await until(a,s=>s.status==='degraded'&&s.serverTick===stalled.tick,'degraded badge')
    assert.equal(held.tick,old.tick)
    assert(held.predictedTick<=held.tick+12)
    assert.equal(await a.locator('#status').textContent(),'Catching up')
    assert(stalled.clients.find(c=>c.client===client).wire.state.dropped>0)
    await until(b,s=>s.tick>old.tick,'independent peer')
    write('network.link',{network,client,link:{}})
    await advance(0)
    // Interrupt HTTP replies briefly. The retry panel must recover without
    // rotating a live invitation or repeating effects already delivered.
    a.simulatingLoss=true
    await a.route('**/messages',r=>r.abort('internetdisconnected'))
    await a.locator('#retry').waitFor({state:'visible',timeout:4000})
    const lost=await inspect(a)
    assert.equal(lost.phase,'error')
    assert.match(lost.failure,/interrupted/)
    shots.retry=await capture(a,'network-retry')
    await a.unroute('**/messages')
    await a.click('#retry')
    await until(a,s=>s.phase==='playing'&&s.receipts>old.receipts,'recover connection')
    a.simulatingLoss=false
    results=await advance(4)
    assert.equal(results[0].generation,old.generation)
    recovery={confirmed:held.tick,server:held.serverTick,visibleLag:true,
      transportRetries:results[0].retries,restored:results[0].tick,keptSeat:true}
  }
  const compared=read('network.compare',{network})
  assert.equal(compared.mismatches,0)
  assert(compared.converged)
  const recording=read('network.recording',{network})
  const clients=[]
  let shared
  for(const [i,page] of pages.entries()){
    const s=results[i]
    const events=await page.evaluate(()=>committed)
    const ids=events.map(row=>row.id)
    assert.equal(new Set(ids).size,ids.length)
    if(!shared)shared=ids
    assert.deepEqual(ids,shared)
    assert.equal(s.effects.delivered,events.length)
    assert.equal(s.effects.duplicates,0)
    assert.equal(s.effects.audio.duplicates,0)
    assert.equal(s.effects.audio.events,s.effects.byKind.audio)
    assert.equal(s.eventGap,0)
    if(!court){assert(s.effects.byKind['game.down']>0);assert(s.effects.labels>0)}
    assert.deepEqual(s.effects.audio.errors,[])
    assert.deepEqual(s.errors,[])
    assert(s.effects.audio.scheduled>0)
    assert(s.traffic.mediaBytes>0)
    assert.equal(s.ack,s.receipts)
    assert.equal(read('network.recording',{network,client:s.client}).eventHash,recording.eventHash)
    clients.push({client:s.client,generation:s.generation,seat:s.seat,frames:s.frames,
      tick:s.tick,ack:s.ack,clock:s.clock?.state,predicted:s.predictedTick,digest:s.digest,corrections:s.corrections,
      input:s.input.bindings.map(b=>b.ref),commands:s.ui.commands,screen:s.ui.stack,
      effects:{delivered:s.effects.delivered,labels:s.effects.labels,lateLabels:s.effects.lateLabels,
        byKind:s.effects.byKind,recovered:events.filter(e=>e.recovered).length,duplicates:s.effects.duplicates},
      audio:{state:s.effects.audio.state,events:s.effects.audio.events,scheduled:s.effects.audio.scheduled,
        duplicates:s.effects.audio.duplicates,late:s.effects.audio.late,output:s.effects.audio.physicalOutput}})
  }
  await Promise.all(pages.map(page=>page.close()))
  return {shots,clients,recovery,converged:compared.converged,mismatches:compared.mismatches,
    eventHash:recording.eventHash,eventIdSha256:hash(JSON.stringify(shared))}
}
async function armyScreen(host,browser,game,network,players,read,write){
  const pages=[],shots={}
  for(const [i,player] of players.entries()){
    const page=await join(browser,host,player.client,i,shots,game)
    const s=await inspect(page)
    assert.equal(s.selected.length,6)
    assert(s.selected.every(id=>Math.floor(id/6)===i),'wrong army in portable HUD')
    assert(s.ui.semantics.some(item=>item.id==='advance'))
    assert.equal(s.ui.semantics.filter(item=>item.id.startsWith('group-')).length,24)
    pages.push(page)
  }
  for(const [i,page] of pages.entries()){
    await page.keyboard.press('Digit1')
    await until(page,s=>s.selected.length===1&&s.selected[0]===i*6,'own first formation')
    await page.keyboard.press('KeyG')
    await until(page,s=>s.receipts===1,'order')
  }
  const first=write('network.advance',{network,ticks:8,settle:true})
  assert(first.converged)
  for(const page of pages){
    const result=await until(page,s=>s.ack===1&&s.predicted===first.server.digest,'army order confirmed')
    const decision=read('network.history',{network,client:result.client,kind:'decision'})
    assert.equal(decision.total,1)
    assert.equal(decision.rows[0].accepted,true)
    assert.deepEqual(result.errors,[])
  }
  shots.overview=await capture(pages[2],'network-four-banners')
  await pages[2].keyboard.press('KeyF')
  await until(pages[2],s=>s.ui.semantics.some(item=>item.id==='overview'),'follow camera')
  await pages[2].click('#session')
  await pages[2].click('#disconnect')
  await until(pages[2],s=>s.phase==='reserved','reserve army seat')
  write('network.advance',{network,ticks:4,settle:true})
  await pages[2].click('#reconnect')
  await until(pages[2],s=>s.phase==='playing'&&s.generation===2&&s.tick===12,'rejoin army')
  await pages[2].keyboard.press('KeyH')
  await until(pages[2],s=>s.receipts===2,'second army order')
  const hostEnd=write('network.advance',{network,ticks:8,settle:true})
  assert(hostEnd.converged)
  const clients=[]
  let shared
  for(const [i,page] of pages.entries()){
    const result=await until(page,s=>s.tick===hostEnd.tick&&s.predicted===hostEnd.server.digest,'army digest')
    assert.equal(result.ack,i===2?2:1)
    assert.equal(result.digest,hostEnd.server.digest)
    assert.deepEqual(result.errors,[])
    const ids=await page.evaluate(()=>committed.map(e=>e.id))
    assert.equal(new Set(ids).size,ids.length)
    if(!shared)shared=ids
    assert.deepEqual(shared,ids)
    assert.equal(result.effects.audio.duplicates,0)
    assert.deepEqual(result.effects.audio.errors,[])
    clients.push({client:result.client,generation:result.generation,seat:i,selected:result.selected,clearance:result.report.clearance,
        tick:result.tick,ack:result.ack,digest:result.digest,commands:result.ui.commands,
        corrections:result.corrections,orders:result.orders,events:ids.length,duplicateAudio:result.effects.audio.duplicates})
  }
  shots.follow=await capture(pages[2],'network-four-banners-follow')
  assert.equal(clients[2].clearance.reason,'actor')
  assert(clients[2].clearance.lift>0)
  let continuity
  if(process.argv.includes('--morale')){
    for(const [i,page] of pages.entries()){
      await page.keyboard.press('KeyA')
      await until(page,s=>s.selected.length===6,'select all')
      await page.keyboard.press('KeyG')
      await until(page,s=>s.receipts===clients[i].ack+1,'advance all')
    }
    const live=write('network.play',{network,listener:host.listener,ticks:960})
    const ends=await Promise.all(pages.map(page=>until(page,s=>s.clock?.state==='finished'&&
      s.tick===live.clock.targetTick&&s.predicted===s.digest&&!s.pending,'army clock',80000)))
    const records=await Promise.all(pages.map(page=>page.evaluate(()=>committed)))
    const ids=records[0].map(x=>x.id)
    const morale=records[0].filter(x=>x.kind==='formation.morale')
    assert.equal(new Set(ids).size,ids.length)
    for(const [i,state] of ends.entries()){
      assert.equal(state.digest,ends[0].digest)
      assert.deepEqual(records[i].map(x=>x.id),ids)
      assert.equal(state.effects.delivered,ids.length)
      assert.equal(state.effects.duplicates,0)
      assert.equal(state.effects.audio.duplicates,0)
      assert.deepEqual(state.effects.audio.errors,[])
      assert.deepEqual(state.errors,[])
    }
    console.log('Shared effect counts',JSON.stringify(ends[0].effects.byKind))
    assert(morale.length>0)
    continuity={tick:ends[0].tick,digest:ends[0].digest,firstMorale:morale[0].tick,morale:morale.length,
      observed:ids.length,idSha256:hash(JSON.stringify(ids)),peers:ends.map(s=>({
        seat:s.seat,ack:s.ack,corrections:s.corrections,events:s.effects.delivered,
        audio:s.effects.audio.events,scheduled:s.effects.audio.scheduled,duplicateAudio:s.effects.audio.duplicates,
        morale:s.effects.byKind['formation.morale']}))}
    shots.contact=await capture(pages[2],'network-four-banners-contest')
  }
  await Promise.all(pages.map(page=>page.close()))
  const {converged,mismatches}=read('network.compare',{network})
  assert(converged&&mismatches===0)
  return {shots,clients,converged,mismatches,continuity,eventIdSha256:hash(JSON.stringify(shared))}
}

// Reproduce a checked route by splitting its authored inputs across real
// keyboards, a virtual gamepad and emulated touches on the authored UI.
// No browser calls a gameplay method or writes a snapshot.
async function routeScreen(host,browser,game,network,players,read,write){
  const shots={}
  const climb=game==='witchlight'
  const route=JSON.parse(fs.readFileSync(path.join(root,'examples',game,'routes',climb?'ascent.json':'flood.json')))
  const pages=[]
  for(const [index,player] of players.entries())pages.push(await join(browser,host,player.client,index,shots,game))
  const map=new Map()
  const controller=async pressed=>pages[1].evaluate(held=>{
    const pad={connected:true,id:'virtual',index:0,axes:[0,0,0,0],
      buttons:Array.from({length:17},(_,i)=>({pressed:held&&i===0,value:held&&i===0?1:0}))}
    Object.defineProperty(navigator,'getGamepads',{configurable:true,value:()=>[pad]})
  },pressed)
  const touch=climb?null:await pages[1].context().newCDPSession(pages[1])
  if(climb){
    await controller(false)
    await until(pages[1],s=>s.input.padConnected,'gamepad connected')
  }
  for(const page of pages){
    const initial=await inspect(page)
    for(const b of initial.input.bindings)if(b.sign===1)map.set(b.id,{page,code:b.keys[0]})
    if(climb)assert.equal(initial.report.level,'wood')
  }
  let controls={},tick=0,latest,results
  async function step(target){
    if(target<=tick)return
    // Each network.advance owns the room for one atomic transaction.
    // Keep the host available to the three polling players while advancing
    // long gaps between inputs. Explicit route checkpoints stay unchanged.
    while(tick<target){
      const count=Math.min(48,target-tick)
      latest=write('network.advance',{network,ticks:count,settle:true})
      assert(latest.converged)
      if(latest.server.ended){
        // Authored routes may provide extra ticks after a winning move.
        // Check their objectives at the real terminal tick.
        assert.equal(target,route.ticks)
        assert(latest.tick>=tick&&latest.tick<=tick+count)
        tick=latest.tick
        break
      }
      assert.equal(latest.tick,tick+count)
      tick=latest.tick
    }
    results=await Promise.all(pages.map(page=>until(page,s=>
      s.tick===tick&&s.report?.displayed===tick&&!s.pending&&!s.report?.loading,'show '+game+' tick '+tick,25000)))
    for(const result of results){
      assert.equal(result.digest,latest.server.digest)
      assert.equal(result.predicted,latest.server.digest)
      assert.deepEqual(result.errors,[])
    }
    if(climb&&tick===90)shots.wood=await capture(pages[0],'network-wood')
    if(climb&&tick===325){
      assert.equal(results[0].report.level,'summit')
      await until(pages[0],s=>s.frames>results[0].frames+2,'warm scene')
      shots.summit=await capture(pages[0],'network-summit')
    }
    if(!climb&&tick===136)shots.station=await capture(pages[1],'network-low-signal')
  }
  for(const action of route.commands){
    await step(action.tick-1)
    const fields=[...new Set([...Object.keys(controls),...Object.keys(action.input)])]
    for(const field of fields){
      if(action.input[field]===controls[field])continue
      const {page,code}=map.get(field)
      const value=action.input[field]??0
      assert([1,0].includes(value))
      if(!climb&&page===pages[1]){
        const item=(await inspect(page)).ui.semantics.find(n=>n.id===field)
        assert(item?.interactive,field+' touch control')
        const box=item.bounds
        const point={id:1,x:box.x+box.width/2,y:box.y+box.height/2}
        await touch.send('Input.dispatchTouchEvent',{type:value?'touchStart':'touchEnd',touchPoints:value?[point]:[]})
      }else if(climb&&field==='cast')await controller(!!value)
      else await page.keyboard[value?'down':'up'](code)
      const sent=await until(page,s=>(s.input?.levels?.[field]??0)===value&&s.receipts===s.input.submitted,
        'press '+field+' on tick '+action.tick)
      assert.equal(sent.lastReceipt.tick,action.tick)
    }
    controls=action.input
  }
  await step(route.ticks)
  const checks={},fields=[]
  for(const [name,expected] of Object.entries(route.expect)){
    if(name.startsWith('events/')){
      for(const result of results)assert.equal(result.effects.byKind[name.slice(7)],expected,name)
    }else if(name==='level'){
      for(const result of results)assert.equal(result.report.level,expected)
    }else fields.push('/play/'+name)
    checks[name]=expected
  }
  const state=read('network.inspect',{network,fields})
  for(const f of fields)assert.equal(state.fields[f].value,checks[f.slice(6)],f)
  const clients=[]
  let ids
  for(const [i,page] of pages.entries()){
    const result=results[i]
    const events=await page.evaluate(()=>committed.map(e=>e.id))
    if(!ids)ids=events
    assert.deepEqual(events,ids)
    assert.equal(new Set(events).size,events.length)
    assert.equal(result.effects.audio.duplicates,0)
    assert.deepEqual(result.effects.audio.errors,[])
    assert.equal(result.ack,result.receipts)
    assert.equal(result.report.switches,climb?1:0)
    clients.push({seat:result.seat,client:result.client,generation:result.generation,tick:result.tick,
      device:i===1?(climb?'virtual gamepad':'emulated touch'):'keyboard',commands:result.ui.commands,
      level:result.report.level,switches:result.report.switches,frames:result.frames,
      ack:result.ack,corrections:result.corrections,digest:result.digest,events:events.length,
      audio:result.effects.audio.events,duplicateAudio:result.effects.audio.duplicates})
  }
  if(touch){
    await touch.detach()
    assert(clients[1].commands>=7)
  }
  await Promise.all(pages.map(page=>page.close()))
  const {converged,mismatches}=read('network.compare',{network})
  assert(converged&&mismatches===0)
  return {shots,clients,converged,mismatches,checks,route:route.id,eventIdSha256:hash(JSON.stringify(ids))}
}

async function trial(browser,{dir,id,read,write,build,program,verify},input){
  fs.mkdirSync(path.join(dir,'dist'),{recursive:true})
  const scratch=fs.mkdtempSync(path.join(dir,'dist','network-test-'))
  const dest=path.join(scratch,'game')
  const target=path.relative(dir,dest)
  let network
  try{
    const result=program({seed:41,snapshotTicks:2,graceTicks:600,ttlSeconds:['witchlight','low-signal'].includes(id)?600:210,...input,path:target})
    const {game,host}=result
    network=result.network
    assert.equal(game.path,target)
    assert.equal(game.build,build)
    assert.equal(game.verified,true)
    assert.equal(host.playable,true)
    assert.equal(host.packageSha256,game.manifestSha256)
    const data=fs.readFileSync(path.join(dest,'manifest.json'))
    assert.equal(hash(data),host.packageSha256)
    const m=JSON.parse(data)
    assert.equal(m.kind,'local-network-game')
    assert.equal(m.requiresHost,true)
    assert(!/peer_[a-f0-9]{32}|loopback_[a-f0-9]{32}/.test(data.toString()))
    for(const name of ['index.html','network.mjs','network-session.mjs','network.css','input.mjs',
        'audio.mjs','player.js','player_bg.wasm','orders.psbc','world.json','interface.pui'])assert(m.files[name],name)
    for(const name of Object.keys(m.files))assert(!/\.(?:psy|glb|gltf|fbx)$/.test(name))
    const offline=JSON.parse(fs.readFileSync(path.join(dir,'.engine','builds',build,'manifest.json')))
    assert(!Object.keys(offline.files).some(name=>name.startsWith('network')))
    // Mutate only a file produced for this temporary test package.
    const file=path.join(dest,'network.css')
    const saved=fs.readFileSync(file)
    fs.appendFileSync(file,'\n')
    read('network.verify',{network,path:target},/digest mismatch/)
    fs.writeFileSync(file,saved)
    assert.equal(read('network.verify',{network,path:target}).manifestSha256,game.manifestSha256)
    assert.equal(verify(network,target),game.manifestSha256)
    const run={'four-banners':armyScreen,witchlight:routeScreen,'low-signal':routeScreen}[id]??screen
    const measured=await run(host,browser,id,network,input.players,read,write)
    const report={id,build,buildManifestSha256:m.handshake.manifestSha256,playerSha256:m.files["player_bg.wasm"].sha256,seal:game.manifestSha256,renderer:m.renderer,files:game.files,bytes:game.bytes,
      offlineIndependent:true,changedFileRejected:true,mcpVerified:true,transport:host.transport,...measured}
    console.log(id,'verified',JSON.stringify(report.clients))
    return report
  }finally{
    if(network)write('network.close',{network})
    fs.rmSync(scratch,{recursive:true,force:true})
  }
}
const flight={players:[{client:'pilot'},{client:'systems'}],
  seats:[{axes:['moveX','moveY','lookX','lookY','boost','lift'],entities:['flight']},{axes:['track','fire']}],
  effects:{'game.down':{label:'Relay clear',durationMs:1700}}}
const court={players:[{client:'guard'},{client:'shooter'}],
  seats:[{axes:['moveX','moveY']},{axes:['shoot']}],
  effects:{'game.release':{label:'Shot released',durationMs:1000},'game.basket':{label:'Basket',durationMs:1600}}}
let browser
try{
  const pilot=project('periastron',process.env.NETWORK_BUILD)
  const tcp=await native(pilot)
  if(!process.argv.includes('--native')){
    browser=await openGPU({args:['--disable-background-timer-throttling','--disable-renderer-backgrounding']})
    const selected=new Set(process.argv.slice(2))
    const run=(name,standard=false)=>selected.has('--all')||selected.has('--'+name)||selected.has('--'+name+'-only')||(!selected.size&&standard)
    if(run('flight',true))profiles.push(await trial(browser,pilot,flight))
    if(run('court',true))profiles.push(await trial(browser,project('after-hours',process.env.NETWORK_SECOND_BUILD),court))
    if(run('battle')){
      const houses=['oak','sun','river','thorn']
      profiles.push(await trial(browser,project('four-banners',process.env.NETWORK_BATTLE_BUILD),{
        players:houses.map(client=>({client})),seatMenus:houses.map(id=>['choose-'+id,'begin'])}))
    }
    if(run('quest'))profiles.push(await trial(browser,project('witchlight',process.env.NETWORK_QUEST_BUILD),{
      seed:1,players:[{client:'guide'},{client:'keeper'},{client:'runner'}],
      seats:[{axes:['moveX','moveY','lookX','lookY']},{axes:['cast']},{axes:['run']}]}))
    if(run('horror'))profiles.push(await trial(browser,project('low-signal',process.env.NETWORK_HORROR_BUILD),{
      seed:1,players:[{client:'scout'},{client:'operator'}],
      seats:[{axes:['moveX','moveY','lookX','lookY','quiet']},{axes:['use','boost']}]}))
    assert(profiles.length>0,'Choose --flight, --court, --battle, --quest, --horror or --all.')
    assert.deepEqual(errors,[])
    const report={program:'examples/programs/network-game.psy',test:'tests/network-games.mjs',
      hostSha256:hash(fs.readFileSync(engine)),browser:browser.version(),viewport:[800,496],
      packagedShell:Object.fromEntries(['web/network.mjs','web/network-render.mjs',...fs.readdirSync(path.join(root,'web/network')).sort().map(file=>'web/network/'+file)].map(file=>[file,hash(fs.readFileSync(path.join(root,file)))])),
      tcp,profiles,errors}
    if(evidence)fs.writeFileSync(evidence,JSON.stringify(report,null,2)+'\n')
  }
}finally{
  await browser?.close()
  if(errors.length)console.warn(errors.slice(0,4))
  for(const session of sessions)invoke(['session.close','-'],{session,requestKey:key()})
}
