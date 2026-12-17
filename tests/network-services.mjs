// Exercise public host operations across processes, independent sessions and
// two concurrent writers. No diagnostics or recording is sent off-device.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {fileURLToPath} from 'node:url'
import {createHash,randomUUID} from 'node:crypto'
import {spawn,spawnSync} from 'node:child_process'

const root=fileURLToPath(new URL('../',import.meta.url))
const engine=path.resolve(process.env.ENGINE_BIN||path.join(root,'target/release/engine'))
const project=path.resolve(process.env.NETWORK_SERVICE_PROJECT||path.join(root,'examples/after-hours'))
const space='local-'+randomUUID()
const key=()=>randomUUID()
const sessions=new Set()
const digest=bytes=>createHash('sha256').update(bytes).digest('hex')
function decode(status,stdout,stderr,expected){
  if(!stdout)throw Error(stderr.slice(0,500))
  const out=JSON.parse(stdout)
  if(expected){
    assert.notEqual(status,0)
    assert.match(out.message+' '+out.code,expected)
  }else if(status)throw Error((out.message||out.code||'Operation failed').slice(0,500))
  return out
}
function call(command,args,expected){
  const result=spawnSync(engine,[command,'-'],{input:JSON.stringify(args),encoding:'utf8',cwd:root,maxBuffer:16e6})
  return decode(result.status,result.stdout,result.stderr,expected)
}
function concurrent(command,args){
  return new Promise((resolve,reject)=>{
    const proc=spawn(engine,[command,'-'],{cwd:root})
    let out='',err=''
    proc.stdout.setEncoding('utf8').on('data',v=>out+=v)
    proc.stderr.setEncoding('utf8').on('data',v=>err+=v)
    proc.on('error',reject)
    proc.on('close',code=>{
      try{resolve(decode(code,out,err))}catch(e){reject(e)}
    })
    proc.stdin.end(JSON.stringify(args))
  })
}
function open(capabilities){
  const {session}=call('session.open',{project,requestKey:key(),...(capabilities?{capabilities}:{})})
  sessions.add(session)
  return session
}
function close(session){
  call('session.close',{session,requestKey:key()})
  sessions.delete(session)
}
function checkMcp(session){
  const requests=[
    {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',clientInfo:{name:'services-check',version:'1'},capabilities:{}}},
    {method:'notifications/initialized'},
    {id:2,method:'tools/list'},
    {id:3,method:'tools/call',params:{name:'network_services',arguments:{space,session}}}
  ]
  const p=spawnSync(engine,['mcp','--session',session,'--tools','network'],{
    input:requests.map(req=>JSON.stringify({jsonrpc:'2.0',...req})).join('\n')+'\n',
    cwd:root,encoding:'utf8',maxBuffer:16e6})
  assert.equal(p.status,0)
  const replies=p.stdout.trim().split('\n').map(JSON.parse)
  const tools=replies.find(x=>x.id===2).result.tools
  for(const name of ['network_services','network_enqueue','network_flush','network_cancel'])assert(tools.some(t=>t.name===name))
  return replies.find(x=>x.id===3).result.structuredContent
}
const proof={test:'tests/network-services.mjs',engineSha256:digest(fs.readFileSync(engine))}
let session,network,scratch
const write=(op,args,expected)=>call(op,{session,requestKey:key(),...args},expected)
const status=(query,expected)=>call('network.services',{session,space,...query&&{query}},expected)
const inspect=query=>status(query).result
const enqueue=(operation,change,expected)=>write('network.enqueue',{space,operation,change},expected)
const flush=(operation,expected)=>write('network.flush',{space,operation},expected)
const cancel=operation=>write('network.cancel',{space,operation})
const commit=(operation,change)=>{
  assert.equal(enqueue(operation,change).status,'pending')
  const check=flush(operation)
  assert.equal(check.status,'committed')
  return check.result
}
try{
  session=open()
  let build=process.env.NETWORK_SERVICE_BUILD
  if(!build){
    const job=write('build.create',{})
    const done=call('job.wait',{session,job:job.id,timeoutMs:150000})
    assert.equal(done.state,'succeeded')
    build=done.build
  }
  proof.build=build
  const initial=status()
  assert.equal(initial.configured,false)
  assert.equal(initial.pending,0)
  assert(initial.result.localOnly&&!initial.result.automaticUpload&&!initial.result.recordingSharing)
  const change={kind:'identity',profile:'host',display:'North'}
  const first={session,space,operation:'register',requestKey:key(),change}
  const queued=call('network.enqueue',first)
  assert.deepEqual(call('network.enqueue',first),queued)
  assert.equal(queued.status,'pending')
  close(session)
  session=open()
  assert.deepEqual(inspect({kind:'pending'}).writes.map(row=>row.operation),['register'])
  assert.equal(status().result.profiles,0)
  assert.equal(flush('register').status,'committed')
  assert.equal(enqueue('register',change).status,'committed')
  assert.equal(flush('register').status,'committed')
  enqueue('register',{...change,display:'Unrelated'},/already used/)
  enqueue('credential',{...change,credential:'not-accepted'},/unknown field/)
  assert.equal(inspect({kind:'identity',profile:'host'}).display,'North')
  commit('other',{kind:'identity',profile:'guest',display:'South'})
  assert.equal(status().total,2)
  const restricted=open(['read'])
  call('network.services',{session:restricted,space},/grant|capability|permi/i)
  close(restricted)
  proof.queue={survivedSessionRenewal:true,replaySafe:true,operationReuseRejected:true,readOnlyDenied:true}
  assert.equal(call('network.services',{session,space:space+'-other'}).configured,false)
  const lobby='match'
  commit('create',{kind:'lobby',lobby,host:'host',seats:2,build})
  assert.deepEqual(inspect({kind:'lobbies'}).rooms[0].available,[1])
  enqueue('occupied',{kind:'join',lobby,seat:0,profile:'guest'})
  flush('occupied',/seat already taken/)
  assert.equal(status().pending,1)
  assert.equal(cancel('occupied').status,'cancelled')
  assert.equal(flush('occupied').status,'cancelled')
  commit('sit',{kind:'join',lobby,seat:1,profile:'guest'})
  const room=inspect({kind:'lobby',lobby})
  assert.deepEqual(room.players,['host','guest'])
  proof.lobby={seats:room.players.length,duplicateSeatRejected:true,cancelled:inspect({kind:'operation',operation:'occupied'}).status}
  for(const [profile,points,operation] of [['host',6,'early'],['guest',9,'best'],['guest',2,'lower']]){
    commit(operation,{kind:'score',profile,board:'points',points})
  }
  const scores=inspect({kind:'leaders',board:'points'})
  assert.deepEqual(scores.leaders.map(row=>row.points),[9,6])
  proof.board=scores.leaders.map(({rank,points})=>({rank,points}))

  const save={kind:'save',profile:'guest',slot:'main'}
  assert.equal(inspect(save).version,0)
  assert.equal(commit('initial',{...save,device:'desk',base:0,data:{gates:1}}).version,1)
  const other=open()
  const changes=[{device:'desk',data:{gates:2}},{device:'mobile',data:{gates:8}}]
  for(const row of changes)enqueue(row.device,{...save,...row,base:1})
  const outcomes=await Promise.all(changes.map((row,index)=>concurrent('network.flush',{
    session:index?other:session,space,operation:row.device,requestKey:key()
  })))
  assert.deepEqual(outcomes.map(r=>r.status).sort(),['committed','conflict'])
  const failed=outcomes.find(r=>r.status==='conflict')
  const conflict=failed.operation
  assert.equal(failed.result.conflict,conflict)
  const branch=inspect({kind:'conflict',conflict})
  assert.equal(branch.current.version,2)
  assert.equal(branch.proposal.base,1)
  assert.deepEqual([branch.current.data.gates,branch.proposal.incoming.gates].sort(),[2,8])
  assert.deepEqual(inspect(save),branch.current)
  const resolve={kind:'resolve',keep:'incoming',conflict,version:2}
  enqueue('stale',resolve)
  commit('third',{...save,device:'desk',base:2,data:{gates:10}})
  flush('stale',/advanced/)
  assert.equal(cancel('stale').status,'cancelled')
  assert.equal(inspect({kind:'conflict',conflict}).current.version,3)
  commit('choose',{...resolve,version:3})
  const saved=inspect(save)
  assert.equal(saved.version,4)
  assert.deepEqual(saved.data,branch.proposal.incoming)
  assert.equal(inspect({kind:'conflict',conflict}).proposal.resolvedBy,'choose')
  assert.equal(flush(conflict).status,'conflict')
  assert.deepEqual(inspect(save),saved)
  proof.save={devices:2,base:1,committed:1,conflicts:1,detectedAtVersion:2,staleResolutionRejected:true,
    resolution:'incoming',finalVersion:saved.version,afterReplay:saved.version,unresolved:status().result.conflicts.length}
  close(other)

  // Resolve the channel to a sealed package and use the local delivery path.
  const opened=write('network.open',{build:room.build,seats:[{axes:['moveX','moveY']},{axes:['shoot']}]})
  network=opened.network
  for(const [seat,client] of room.players.entries()){
    write('network.join',{network,client,seat,handshake:opened.handshake})
  }
  fs.mkdirSync(path.join(project,'dist'),{recursive:true})
  scratch=fs.mkdtempSync(path.join(project,'dist','service-proof-'))
  const target=path.relative(project,path.join(scratch,'game'))
  const game=write('network.export',{network,path:target})
  const publish={kind:'publish',build,path:target,channel:'preview',base:0}
  enqueue('delivery',publish)
  const css=path.join(scratch,'game','network.css')
  const before=fs.readFileSync(css)
  fs.appendFileSync(css,'\n')
  flush('delivery',/digest mismatch/)
  fs.writeFileSync(css,before)
  assert.equal(flush('delivery').status,'committed')
  const request={kind:'channel',channel:'preview'}
  const release=inspect(request)
  assert.equal(release.version,1)
  assert.equal(release.manifestSha256,game.manifestSha256)
  assert.equal(release.verified,true)
  fs.appendFileSync(css,'\n')
  status(request,/digest mismatch/)
  fs.writeFileSync(css,before)
  enqueue('stale-delivery',publish)
  flush('stale-delivery',/channel advanced/)
  cancel('stale-delivery')
  const listener=write('network.listen',{network,clients:room.players,package:release.path,ttlSeconds:30})
  assert.equal(new URL(listener.url).hostname,'127.0.0.1')
  const get=await fetch(new URL('manifest.json',listener.url))
  const body=Buffer.from(await get.arrayBuffer())
  assert.equal(get.status,200)
  assert.equal(digest(body),release.manifestSha256)
  proof.delivery={manifestSha256:release.manifestSha256,localHttp:true,verified:true,
    changedFileRejectedBeforeAndAfterCommit:true,stalePublicationRejected:true}
  write('network.close',{network})
  network=null
  commit('exit',{kind:'leave',profile:'guest',lobby})
  commit('end',{kind:'close',lobby,host:'host'})
  assert.equal(inspect({kind:'lobbies'}).rooms.length,0)
  const final=status()
  assert.equal(final.pending,0)
  assert.deepEqual(checkMcp(session),final)
  assert.equal(final.result.conflicts.length,0)
  proof.provider=final.provider
  proof.status={mcp:true,localOnly:final.result.localOnly,operations:final.total,pending:final.pending,
    upload:final.result.automaticUpload,recordingSharing:final.result.recordingSharing}
  if(process.env.NETWORK_SERVICE_REPORT)fs.writeFileSync(process.env.NETWORK_SERVICE_REPORT,JSON.stringify(proof,null,2)+'\n')
  console.log(JSON.stringify(proof))
}finally{
  if(network)write('network.close',{network})
  if(scratch)fs.rmSync(scratch,{recursive:true,force:true})
  for(const session of sessions)close(session)
}

