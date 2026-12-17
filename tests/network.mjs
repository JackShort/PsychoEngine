// Public protocol check. No source, demo or live game edits.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {randomUUID,createHash} from 'node:crypto'
import {createRequire} from 'node:module'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {openGPU} from './harness.mjs'
import {trafficCheck} from './network-traffic.mjs'
import {diagnosticCheck} from './network-diagnostics.mjs'

const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..')
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const key='transport/'+randomUUID()
const presentation=process.argv.includes('--render')
const realtime=process.argv.includes('--realtime')
async function drawReplica(page,label){
  const result=await page.evaluate(async()=>{
    const before=peer.game.digest()
    if(!window.view){
      const canvas=document.createElement('canvas')
      canvas.width=480;canvas.height=270
      document.body.append(canvas)
      window.view=await peer.attach(canvas,{compact:true})
    }
    for(let i=0;i<4;i++){
      await new Promise(resolve=>requestAnimationFrame(resolve))
      if(!view.draw())throw Error('Peer draw skipped')
    }
    await new Promise(resolve=>requestAnimationFrame(resolve))
    const {displayed,confirmed,corrections,renderer}=view.report()
    return {displayed,confirmed,corrections,internal:renderer.internal,device:renderer.device,
      before,after:peer.game.digest(),mediaBytes:peer.traffic.mediaBytes}
  })
  assert.equal(result.after,result.before)
  assert.deepEqual(result.internal,[480,270,480,270])
  assert(result.mediaBytes>0)
  const image=await page.locator('canvas').screenshot()
  const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
  const {width,height,data}=PNG.sync.read(image)
  assert.deepEqual([width,height],[480,270])
  const colors=new Set()
  for(let i=0;i<data.length;i+=4)colors.add(data.readUInt32BE(i))
  assert(colors.size>32,'blank peer rendering')
  if(process.env.NETWORK_REPORT){
    const dest=path.resolve(process.env.NETWORK_REPORT)
    const frame=dest.replace(/\.json$/,'')+'-'+label+'.png'
    fs.writeFileSync(frame,image)
    result.path=frame
  }
  return {...result,colors:colors.size,sha256:createHash('sha256').update(image).digest('hex')}
}
let i=0
const sessions=[]
function cli(op,args={},failure){
  const proc=spawnSync(engine,[op,'-'],{input:JSON.stringify(args),encoding:'utf8',maxBuffer:8e6,cwd:root})
  if(proc.error)throw proc.error
  const data=JSON.parse(proc.stdout)
  if(op==='session.open'&&!proc.status)sessions.push(data.session)
  if(failure){
    assert.notEqual(proc.status,0)
    assert.match(data.message+' '+data.code,failure)
  }else if(proc.status!==0)throw Error(op+' '+proc.stdout.slice(0,1200))
  return data
}
function open(game,build){
  const project=path.join(root,'examples',game)
  const {session}=cli('session.open',{project,requestKey:key+'/new/'+game})
  const read=(op,args)=>cli(op,{session,...args})
  const write=(op,args,err)=>cli(op,{session,requestKey:key+'/'+(++i),...args},err)
  if(!build){
    const job=write('build.create',{})
    const end=read('job.wait',{job:job.id,timeoutMs:120000})
    assert.equal(end.state,'succeeded',JSON.stringify(end.error))
    build=end.build
  }
  return {session,build,write,read,project}
}
function program({session,build}){
  const command=['--session',session,'script.run','examples/programs/network-check.psy',
    '--key',key+'/check/'+(++i),'--input',JSON.stringify({build})]
  const proc=spawnSync(engine,command,{encoding:'utf8',cwd:root,maxBuffer:5e6})
  assert.equal(proc.status,0,proc.stdout.slice(0,900)+' '+proc.stderr)
  return JSON.parse(proc.stdout).result
}
function mcp(session,network){
  const lines=[
    {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',clientInfo:{name:'peer-check',version:'1'},capabilities:{}}},
    {method:'notifications/initialized'},
    {id:2,method:'tools/list'},
    {id:3,method:'tools/call',params:{name:'network_compare',arguments:{network,session}}}
  ]
  const proc=spawnSync(engine,['mcp','--session',session,'--tools','network'],{
    input:lines.map(x=>JSON.stringify({jsonrpc:'2.0',...x})).join('\n')+'\n',encoding:'utf8',cwd:root,maxBuffer:16e6})
  assert.equal(proc.status,0,proc.stderr)
  const replies=proc.stdout.trim().split('\n').map(JSON.parse)
  assert(replies.find(x=>x.id===2).result.tools.some(t=>t.name==='network_inspect'))
  const result=replies.find(x=>x.id===3).result.structuredContent
  assert.equal(result.first.tick,18)
  assert.equal(result.converged,true)
}

const seats=[{axes:['moveX','lift'],entities:['flight']},{axes:['track','fire']}]
async function browserCheck({build,write,read}){
  const {network,handshake}=write('network.open',{build,seed:41,snapshotTicks:2,maxPrediction:12,seats})
  let browser
  try{
    write('network.join',{network,client:'pilot',seat:0,handshake,interest:{ids:['flight']},link:{latency:7}})
    write('network.join',{network,client:'systems',seat:1,handshake,interest:{ids:['flight','foe0']}})
    const {url,invitations,listener}=write('network.listen',{network,clients:['pilot','systems'],ttlSeconds:120,presentation})
    browser=await openGPU()
    const connect=async id=>{
      const page=await browser.newPage()
      await page.goto(url)
      const started=await page.evaluate(async({handshake,invitation,simulateLostReceipt})=>{
        const {NetworkPeer,ReliableTransport}=await import(new URL('network.mjs',document.baseURI).href)
        class LoseFirstReply extends ReliableTransport{
          async exchange(message){
            const response=await super.exchange(message)
            if(message.op==='input'&&message.sequence===1){
              if(!this.first){
                this.first=JSON.stringify(response)
                throw Object.assign(Error('Simulate one lost receipt'),{retryable:true})
              }
              if(this.first!==JSON.stringify(response))throw Error('Retry changed the proposal receipt')
            }
            return response
          }
        }
        const peer=await NetworkPeer.connect(simulateLostReceipt?new LoseFirstReply(invitation):invitation,handshake)
        window.peer=peer
        return {tick:peer.tick,client:peer.client,digest:peer.digest,actors:peer.replicated}
      },{handshake,invitation:invitations[id],simulateLostReceipt:id==='pilot'})
      assert.equal(started.client,id)
      assert.equal(started.tick,0)
      return page
    }
    const [a,b]=await Promise.all([connect('pilot'),connect('systems')])
    const clients=[a,b]
    const guesses=await Promise.all(clients.map((page,index)=>page.evaluate(async axis=>{
      await peer.send(axis,1)
      return {head:peer.predict(9),digest:peer.game.digest(),pending:peer.pending}
    },index?{track:1,fire:1}:{moveX:.9,lift:.5})))
    assert.notEqual(guesses[0].digest,guesses[1].digest)
    const views={}
    if(presentation){
      views.speculative=await drawReplica(a,'pilot-predicted')
      assert.equal(views.speculative.displayed,9)
      assert.equal(views.speculative.confirmed,0)
    }
    const host=write('network.advance',{network,ticks:9,settle:true})
    assert(host.converged)
    const peers=await Promise.all(clients.map(p=>p.evaluate(()=>peer.sync())))
    assert.deepEqual(peers.map(p=>p.retries),[1,0])
    assert.equal(read('network.history',{network,client:'pilot',kind:'decision'}).total,1)
    for(const p of peers){
      assert.equal(p.digest,host.server.digest)
      assert.equal(p.predicted,p.digest)
      assert.equal(p.ack,1)
      assert.equal(p.tick,9)
      assert(p.corrections>0)
      assert(p.reconciliation.branches>0)
      assert.equal(p.reconciliation.branchFallbacks,0)
      assert(p.traffic.requests>=3&&p.traffic.sent>0&&p.traffic.received>0)
    }
    if(presentation){
      views.pilot=await drawReplica(a,'pilot-confirmed')
      views.systems=await drawReplica(b,'systems-confirmed')
      for(const view of [views.pilot,views.systems]){
        assert.equal(view.confirmed,9)
        assert.equal(view.displayed,9)
        assert.equal(view.after,host.server.digest)
        assert(view.corrections>0)
      }
    }
    const again=await Promise.all(clients.map(p=>p.evaluate(()=>peer.sync())))
    assert.deepEqual(again.map(p=>p.events),peers.map(p=>p.events))
    assert.deepEqual(await a.evaluate(()=>peer.replicated),['flight'])
    assert.equal(await a.evaluate(()=>peer.actor('foe0')),null)
    assert((await b.evaluate(()=>peer.actor('flight',.5))).translation.every(Number.isFinite))
    const late=write('network.advance',{network,ticks:7,settle:true})
    const check=await a.evaluate(()=>peer.sync())
    assert.equal(check.digest,late.server.digest)
    assert.equal(check.predicted,check.digest)
    assert.equal(check.reconciliation.restores,again[0].reconciliation.restores)
    assert.equal(check.reconciliation.forwardTicks-again[0].reconciliation.forwardTicks,7)
    assert.equal(check.reconciliation.commits,late.confirmedTick)
    // Overlap messages on one connection. A rejected input must leave its
    // sequence available, and a fresh input inside the prediction horizon
    // must update the visible state without waiting for the server to advance.
    const burst=await a.evaluate(async()=>{
      peer.predict(peer.tick+5)
      const before=peer.game.digest()
      const mixed=await Promise.allSettled([
        peer.send({fire:1}),peer.send({moveX:-.8}),peer.send({moveX:-.6}),peer.sync(),peer.sync()
      ])
      return {rejected:mixed[0].status==='rejected',sequences:mixed.slice(1,3).map(x=>x.value?.sequence),
        ticks:mixed.slice(1,3).map(x=>x.value?.requestedTick),heads:mixed.slice(3).map(x=>x.value?.tick),
        controls:JSON.parse(peer.game.ledger()).play.controls,changed:before!==peer.game.digest(),
        pending:peer.pending,head:peer.game.tick()}
    })
    assert.deepEqual(burst.sequences,[2,3])
    assert.deepEqual(burst.ticks,[17,18])
    assert.deepEqual(burst.heads,[16,16])
    assert(burst.rejected&&burst.changed&&burst.pending===2&&burst.head===21)
    assert.equal(burst.controls.moveX,-600)
    assert.equal(await a.evaluate(()=>peer.retries),1,'ordinary validation failures must not retry')
    const commit=write('network.advance',{network,ticks:12,settle:true})
    const final=await Promise.all(clients.map(page=>page.evaluate(async()=>Promise.all([peer.sync(),peer.sync()]))))
    for(const [i,pair] of final.entries()){
      assert.equal(pair[0].events,pair[1].events)
      assert.equal(pair[0].digest,commit.server.digest)
      assert.equal(pair[0].predicted,pair[0].digest)
      assert.equal(pair[0].ack,i?1:3)
      assert.equal(pair[0].pending,0)
    }
    assert.equal(read('network.compare',{network}).mismatches,0)
    const clock=realtime?await clockCheck({write,read,network,listener,clients,from:commit.confirmedTick}):undefined
    const from=clock?.confirmed??commit.confirmedTick
    const catchup=write('network.advance',{network,ticks:186,settle:true})
    assert(catchup.confirmedTick>from+180&&catchup.converged)
    const authoritative=read('network.recording',{network,lossless:true})
    const {recording,recordingText}=authoritative
    assert.deepEqual(JSON.parse(recordingText),recording)
    const sequence={version:1,fps:[60,1],shots:[{id:'flight',camera:'game',range:[0,catchup.confirmedTick]}]}
    for(const take of [{recording},{recordingText}]){
      const replay=read('sequence.validate',{build,sequence,...take})
      assert.equal(replay.take,recording.integrity)
      assert.equal(replay.state,catchup.server.digest)
    }
    const restored=await Promise.all(clients.map(page=>page.evaluate(async text=>{
      const before=peer.events.length
      const head=await peer.sync()
      const next=await peer.sync()
      return {client:peer.client,previous:before,after:head.events,repeated:next.events,
        reconciliation:head.reconciliation,origin:peer.eventOrigin,gap:peer.eventGap,restored:peer.events.filter(e=>e.recovered).map(e=>e.id),
        digest:head.digest,integrity:peer.recording().integrity,exact:peer.recordingText()===text}
    },recordingText)))
    for(const replica of restored){
      assert(replica.exact)
      assert.equal(replica.digest,catchup.server.digest)
      assert.equal(replica.integrity,authoritative.recording.integrity)
      assert.equal(replica.gap,0)
      assert.equal(replica.reconciliation.baselines,2)
      assert.equal(replica.reconciliation.commits,from)
      assert(replica.reconciliation.forwardTicks>=7)
      assert.equal(replica.after,replica.repeated)
      assert.equal(replica.after+replica.origin,catchup.server.events)
      const events=read('network.history',{network,client:replica.client,kind:'event',from:from+1,limit:100})
      assert(events.total>0&&events.total<=100)
      assert.deepEqual(replica.restored,events.rows.map(row=>row.event))
    }
    for(const page of clients)assert(await page.evaluate(()=>{peer.close();peer.close();return peer.closed}))
    let film
    if(presentation){
      const samples=[9,from,catchup.confirmedTick-1]
      const view=write('film.preview',{build,recordingText,sequence,frames:samples,width:320,height:180,
        contactSheet:{columns:3,width:320,labels:['shot','frame','timecode']}})
      assert.equal(view.take,recording.integrity)
      assert.deepEqual(view.tiles.map(t=>t.frame),samples)
      film={plan:view.plan,take:view.take,measurements:view.measurements,frames:samples,contact:view.tiles.length}
    }
    return {transport:'loopback HTTP',browser:browser.version(),network,peers,views,burst,clock,restored,film,forwarded:check.reconciliation,
      confirmed:catchup.confirmedTick,digest:catchup.server.digest}
  }finally{
    if(browser)await browser.close()
    write('network.close',{network})
  }
}

async function clockCheck({write,read,network,listener,clients,from}){
  const [a,b]=clients
  const poll=(page,id,condition)=>page.evaluate(async({id,condition})=>{
    const t=performance.now(),rows=[]
    while(performance.now()-t<15000){
      const head=await peer.sync()
      const clock=head.clock
      if(!clock||clock.id!==id)throw Error('stale clock state')
      if(clock.state==='failed'||clock.state==='expired')throw Error(JSON.stringify(clock))
      const display=peer.predict(Math.min(clock.targetTick,head.serverTick+2))
      if(window.view)view.draw()
      rows.push({tick:head.tick,clock:clock.tick,display,status:clock.state})
      if(clock.state===condition)return {head,rows}
      await new Promise(resolve=>setTimeout(resolve,25))
    }
    throw Error('Local clock wait expired '+JSON.stringify(rows.at(-1)))
  },{id,condition})
  const play=(ticks=120)=>write('network.play',{network,listener,ticks}).clock
  write('network.play',{network,listener:'missing',ticks:2},/unknown listener/)
  write('network.play',{network,listener,ticks:0},/1 to 3600/)
  const started=performance.now()
  const clock=play()
  assert.equal(clock.startTick,from)
  assert.equal(clock.targetTick,from+120)
  assert.equal(clock.state,'queued')
  write('network.advance',{network,ticks:1},/clock is active/)
  write('network.play',{network,listener,ticks:10},/pause the current/)
  await poll(a,clock.id,'running')
  const proposals=await Promise.all([a.evaluate(()=>peer.send({moveX:.3,lift:.1})),b.evaluate(()=>peer.send({fire:1}))])
  const complete=await Promise.all(clients.map(page=>poll(page,clock.id,'finished')))
  const elapsedMs=performance.now()-started
  const state=read('network.inspect',{network})
  assert.equal(state.clock.state,'finished')
  assert.equal(state.tick,clock.targetTick)
  assert(state.converged)
  for(const [i,{head,rows}] of complete.entries()){
    assert.equal(head.digest,state.server.digest)
    assert.equal(head.tick,state.tick)
    assert.equal(head.ack,proposals[i].sequence)
    assert.equal(head.pending,0)
    assert(rows.length>1)
    assert(rows.every((row,k)=>!k||row.tick>=rows[k-1].tick))
  }
  const extra=play(180)
  await poll(a,extra.id,'running')
  write('network.pause',{network,clock:clock.id},/stale clock/)
  const stopped=write('network.pause',{network,clock:extra.id}).clock
  assert.equal(stopped.state,'paused')
  assert(stopped.tick>state.tick&&stopped.tick<extra.targetTick)
  const between=write('network.advance',{network,ticks:2,settle:true})
  assert.equal(between.tick,stopped.tick+2)
  const last=play(7)
  const final=await Promise.all(clients.map(page=>poll(page,last.id,'finished')))
  assert.equal(final[0].head.tick,between.tick+7)
  assert.equal(final[0].head.digest,final[1].head.digest)
  assert.equal(read('network.compare',{network}).mismatches,0)
  const server=read('network.recording',{network})
  for(const page of clients){
    const proof=await page.evaluate(()=>({visibleDigest:peer.game.digest(),
      events:peer.events.length,distinct:new Set(peer.events.map(e=>e.id)).size,confirmed:peer.tick}))
    assert.equal(proof.events,proof.distinct)
    assert.equal(proof.confirmed,server.sampleTick)
    assert.equal(proof.visibleDigest,final[0].head.digest)
  }
  return {interval:state.clock,elapsedMs,updates:complete.map(v=>v.rows.length),
    submitted:proposals.map(p=>p.requestedTick),pausedAt:stopped.tick,manual:between.tick,
    confirmed:final[0].head.tick,digest:final[0].head.digest,eventHash:server.eventHash}
}

function lifecycle({build,read,write,project}){
  const opened=write('network.open',{build,seats,snapshotTicks:2,maxPrediction:3,graceTicks:6,lagTicks:8})
  const {network,handshake}=opened
  const restricted=cli('session.open',{project,capabilities:['read'],requestKey:key+'/observer'}).session
  cli('network.inspect',{session:restricted,network},/capability_denied/)
  const other=cli('session.open',{project,requestKey:key+'/other'}).session
  cli('network.inspect',{session:other,network},/wrong session/)
  write('network.join',{network,client:'pilot',seat:0,handshake:{...handshake,build:'wrong'}},/incompatible/)
  write('network.join',{network,client:'pilot',seat:0,handshake})
  write('network.join',{network,client:'duplicate',seat:0},/seat_occupied/)
  write('network.input',{network,client:'pilot',input:{fire:1}},/does not own/)
  write('network.input',{network,client:'pilot',input:{moveX:2}},/invalid control/)
  write('network.input',{network,client:'pilot',sequence:8,input:{}},/expected sequence/)
  write('network.input',{network,client:'pilot',input:{moveX:.8},condition:{tick:0,observer:'flight',target:'foe0',meters:1000}})
  write('network.advance',{network,ticks:4,settle:true})
  assert.equal(read('network.history',{network,kind:'lag'}).rows[0].within,true)
  const lag=read('network.query',{network,tick:0,query:{type:'ray',origin:[0,0,0],direction:[0,0,1],distance:20}})
  assert.equal(lag.tick,4)
  assert.equal(lag.ageTicks,4)
  const late=write('network.join',{network,client:'systems',seat:1,link:{latency:1,loss:1,retry:2}})
  assert.equal(late.baseline.tick,4)
  const broken=write('network.advance',{network,ticks:8})
  assert.equal(broken.clients[1].status,'degraded')
  assert.equal(broken.clients[1].predictedTick,7)
  assert(broken.clients[1].wire.state.dropped>0)
  write('network.link',{network,client:'systems',link:{}})
  const ok=write('network.advance',{network,ticks:0,settle:true})
  assert(ok.converged)
  assert.equal(ok.tick,12)
  assert(ok.clients[1].wire.state.retried>0)
  const page=read('network.history',{network,kind:'traffic',limit:2})
  assert(page.cursor)
  const next=read('network.history',{network,kind:'traffic',limit:2,cursor:page.cursor})
  assert(next.rows[0].cursor>page.rows.at(-1).cursor)
  const gone=write('network.disconnect',{network,client:'pilot'})
  write('network.join',{network,client:'replacement',seat:0},/seat_occupied/)
  const back=write('network.reconnect',{network,client:'pilot'})
  assert.equal(back.generation,2)
  assert.equal(back.baseline.ack,gone.ack)
  write('network.input',{network,client:'pilot',generation:1,input:{}},/expired/)
  write('network.input',{network,client:'pilot',generation:2,sequence:2,input:{moveX:-.8}})
  write('network.advance',{network,ticks:3,settle:true})
  assert.equal(read('network.history',{network,kind:'decision',client:'pilot'}).total,2)
  write('network.disconnect',{network,client:'systems'})
  write('network.advance',{network,ticks:7,settle:true})
  write('network.reconnect',{network,client:'systems'},/elapsed/)
  write('network.join',{network,client:'replacement',seat:1})
  const closed=write('network.close',{network})
  assert(closed.closed)
  write('network.advance',{network,ticks:1},/closed/)
  return {network,lateJoin:4,loss:broken.clients[1].wire.state.dropped,lagSample:lag.sampleTick,
    recovery:ok.converged,renewed:back.generation,closed:closed.closed}
}

async function battlePeers({build,write,read}){
  const {network,handshake,ownership}=write('network.open',{build,snapshotTicks:4,maxPrediction:8})
  const ids=ownership.map((row,i)=>'army'+i)
  assert.equal(ids.length,4)
  let browser
  try{
    for(const [seat,client] of ids.entries())
      write('network.join',{network,client,seat,handshake,link:{seed:92+seat,latency:seat,jitter:1}})
    const hall=write('network.listen',{network,clients:ids,ttlSeconds:120,presentation})
    browser=await openGPU()
    const join=async (host,id)=>{
      const page=await browser.newPage()
      await page.goto(host.url)
      const started=await page.evaluate(async({key,handshake})=>{
        const {NetworkPeer}=await import(new URL('network.mjs',document.baseURI).href)
        window.peer=await NetworkPeer.connect(key,handshake)
        return {tick:peer.tick,client:peer.client,digest:peer.digest,actors:peer.replicated.length,
          owners:peer.ownership.map(r=>r.client)}
      },{key:host.invitations[id],handshake})
      assert.equal(started.client,id)
      assert.deepEqual(started.owners,ids)
      assert(started.actors>=200)
      return {page,started}
    }
    const pages=await Promise.all(ids.map(id=>join(hall,id).then(v=>v.page)))
    const actions=await Promise.all(pages.map(page=>page.evaluate(async()=>{
      const order=await peer.send({action:'advance',groups:[peer.seat*6]},1)
      const predicted=peer.predict(5)
      return {seat:peer.seat,accepted:order.sequence,predicted}
    })))
    assert(actions.every((v,i)=>v.seat===i&&v.accepted===1&&v.predicted===5))
    const battle=write('network.advance',{network,ticks:40,settle:true})
    assert(battle.converged)
    const clients=await Promise.all(pages.map(page=>page.evaluate(()=>peer.sync())))
    assert(clients.every(c=>c.digest===battle.server.digest&&c.ack===1&&c.pending===0))
    const view=presentation?await drawReplica(pages[0],'four-seats'):undefined
    const client=ids[2]
    write('network.disconnect',{network,client})
    const replacement=write('network.reconnect',{network,client,handshake})
    assert.equal(replacement.generation,2)
    const denied=await pages[2].evaluate(()=>peer.sync().then(()=>false,()=>true))
    assert(denied)
    await pages[2].close()
    const ticket=write('network.listen',{network,clients:[client],ttlSeconds:60})
    const rejoined=await join(ticket,client)
    pages[2]=rejoined.page
    assert.equal(rejoined.started.digest,battle.server.digest)
    assert.equal(rejoined.started.tick,40)
    const hold=await pages[2].evaluate(()=>peer.send({action:'hold',groups:[12]}))
    assert.equal(hold.sequence,2)
    const moved=write('network.advance',{network,ticks:8,settle:true})
    const final=await Promise.all(pages.map(page=>page.evaluate(()=>peer.sync())))
    assert(final.every((c,i)=>c.digest===moved.server.digest&&c.predicted===c.digest&&c.ack===(i===2?2:1)))
    const orders=read('network.history',{network,kind:'decision'})
    assert.equal(orders.total,5)
    assert(orders.rows.every(v=>v.accepted))
    const record=read('network.recording',{network})
    for(const page of pages){
      const local=await page.evaluate(()=>JSON.parse(peer.game.save()).integrity)
      assert.equal(local,record.recording.integrity)
    }
    return {build,network,clients,view,initial:40,reconnect:client,generation:2,confirmed:moved.confirmedTick,
      decisions:orders.total,digest:moved.server.digest,recording:record.recording.integrity}
  }finally{
    if(browser)await browser.close()
    write('network.close',{network})
  }
}

function armies({build,read,write}){
  const {network,ownership}=write('network.open',{build,snapshotTicks:4})
  assert.equal(ownership.length,4)
  for(let seat=0;seat<4;seat++){
    write('network.join',{network,seat,client:'army'+seat})
    write('network.input',{network,client:'army'+seat,command:{action:'advance',groups:[seat*6]}})
  }
  write('network.input',{network,client:'army0',tick:2,command:{action:'hold',groups:[6]}},/does not own/)
  write('network.input',{network,client:'army0',tick:2,command:{action:'take_seat'}},/unexpected army/)
  const result=write('network.advance',{network,ticks:40,settle:true})
  const decisions=read('network.history',{network,kind:'decision'})
  assert.deepEqual(decisions.rows.map(r=>r.accepted),[true,true,true,true])
  assert(result.converged)
  const controls=read('network.inspect',{network,fields:['/controlledSeats']})
  assert.deepEqual(controls.fields['/controlledSeats'].value,[0,1,2,3])
  const recording=read('network.recording',{network})
  const restored=read('sequence.validate',{build,recording:recording.recording,
    sequence:{version:1,fps:[24,1],shots:[{id:'proof',range:[0,4],
      tracks:{eye:[0,25,35],target:[0,0,0]}}]}})
  assert.equal(restored.state,result.server.digest)
  assert.equal(restored.take,recording.recording.integrity)
  write('network.close',{network})
  return {network,seats:ownership.length,build,tick:result.tick,digest:result.server.digest}
}

try{
  const ctx=open('periastron',process.env.NETWORK_BUILD)
  const check=program(ctx),repeat=program(ctx)
  assert.deepEqual(check.beforeInjection,repeat.beforeInjection)
  assert.deepEqual(check.afterRepair,repeat.afterRepair)
  assert.deepEqual(check.first,repeat.first)
  assert.equal(check.first.path,'/play/poses/flight/translation/0')
  assert(check.first.expectedPresent&&check.first.actualPresent)
  assert(Math.abs((check.first.actual-check.first.expected)-.125)<1e-6)
  mcp(ctx.session,check.network)
  const report={check,lifecycle:lifecycle(ctx),diagnostics:diagnosticCheck(ctx,seats)}
  if(presentation||realtime||process.argv.includes('--browser'))report.browser=await browserCheck(ctx)
  if(process.argv.includes('--armies')||process.argv.includes('--battle-peers')){
    const battle=open('four-banners',process.env.NETWORK_BATTLE_BUILD)
    report.armies=armies(battle)
    if(process.argv.includes('--battle-peers'))report.battlePeers=await battlePeers(battle)
  }
  if(process.argv.includes('--traffic'))report.traffic=await trafficCheck(ctx,seats)
  if(process.env.NETWORK_REPORT)fs.writeFileSync(process.env.NETWORK_REPORT,JSON.stringify(report,null,2))
  console.log(JSON.stringify({build:ctx.build,first:check.first.path,correction:check.rollback.tick,
    confirmed:check.afterRepair.tick,digest:check.afterRepair.digest,lifecycle:report.lifecycle,
    browser:report.browser,armies:report.armies,battlePeers:report.battlePeers,traffic:report.traffic}))
}finally{
  for(const session of sessions)cli('session.close',{session,requestKey:key+'/close/'+(++i)})
}
