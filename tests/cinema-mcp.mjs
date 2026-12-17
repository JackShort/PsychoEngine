// Re-submit the exact same intent over a second protocol. A renderer that
// queues an extra job on transport retry would violate replay delivery.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'

export function mcpProof({engine,session,arch,sheet,plan,job,cwd=process.cwd()}){
  const tool=(id,name,args)=>({id,method:'tools/call',params:{name,arguments:{session,...args}}})
  const list=[
    {id:1,method:'initialize',params:{protocolVersion:'2025-11-25',capabilities:{},
      clientInfo:{name:'offline-delivery-check',version:'1'}}},
    {method:'notifications/initialized'},
    {id:2,method:'tools/list'},
    tool(3,'sequence_sample',{...arch.source,frames:[364,143,364],width:640,height:360}),
    tool(4,'film_render',{plan:plan.id,requestKey:job.receipt.key}),
    tool(5,'film_schedule',{plan:plan.id,frame:144,limit:3}),
    tool(6,'film_compare',{left:sheet.plan,right:plan.id,mode:'pose',frames:[143,144]}),
    tool(7,'film_metrics',{plan:plan.id,frames:[143,144],fields:['samples','lightChangeStops']}),
    tool(8,'film_replay',{plan:plan.id,offset:1439,limit:2}),
    tool(9,'film_audio',{plan:plan.id,shot:'rail',view:'cues',cue:'hoof',limit:2})
  ]
  const input=list.map(v=>JSON.stringify({jsonrpc:'2.0',...v})).join('\n')+'\n'
  const proc=spawnSync(engine,['mcp','--session',session,'--tools','sequence,film'],{cwd,input,encoding:'utf8',maxBuffer:18e6})
  assert.equal(proc.status,0,proc.stderr)
  const rows=proc.stdout.trim().split('\n').map(JSON.parse)
  const result=id=>{
    const item=rows.find(r=>r.id===id)
    if(!item?.result||item.result.isError)throw Error('MCP '+id+' '+JSON.stringify(item)?.slice(0,1200))
    return item.result
  }
  const tools=result(2).tools.map(t=>t.name)
  for(const name of ['sequence_sample','film_plan','film_preview','film_render','film_schedule',
    'film_compare','film_audio','film_metrics','film_replay','film_inspect','film_resume','film_verify','film_encode'])assert(tools.includes(name),name)
  const sample=result(3).structuredContent
  const duplicate=result(4).structuredContent
  const timing=result(5).structuredContent
  const cut=result(6).structuredContent
  assert.deepEqual(sample.rows[0],sample.rows[2])
  assert.equal(sample.stateHash,plan.stateHash)
  assert.equal(sample.take,plan.take)
  assert.equal(duplicate.id,job.id)
  assert.equal(duplicate.receipt.id,job.receipt.id)
  assert.equal(duplicate.plan,plan.id)
  assert(timing.matchesReceipt)
  assert.equal(timing.total,32)
  assert.equal(timing.rows.length,3)
  assert(cut.match&&cut.sameTake)
  const measured=result(7).structuredContent
  assert.equal(measured.committed,2)
  assert.equal(measured.summary.samples.mean,32)
  assert.equal(measured.summary.lightChangeStops.samples,0)
  assert.deepEqual(measured.rows.map(r=>r.cut),[false,true])
  const replay=result(8).structuredContent
  assert(replay.valid&&replay.compared===1441&&replay.firstMismatch===null)
  assert.equal(replay.stateHash,plan.stateHash)
  assert.equal(replay.events,plan.eventHash)
  assert.deepEqual(replay.rows.map(row=>row.tick),[1439,1440])
  assert(replay.rows.every(row=>row.match))
  const audio=result(9).structuredContent
  assert.equal(audio.samples,1152000)
  assert.equal(audio.selection.pcm.samples,192*2000)
  assert.equal(audio.rows.length,2)
  assert(audio.rows.every(c=>c.cue==='hoof'&&c.sample===c.sourceTick*800&&c.frame*2000+c.inFrame===c.sample))
  return {audio,replay,client:'MCP',api:result(1).protocolVersion,job:duplicate.id,receipt:duplicate.receipt.id,
    sameIntent:true,plan:plan.id,repeat:sample.rows.map(r=>r.frame),stateHash:sample.stateHash,
    firstCut:[143,144],samplesPerFrame:measured.summary.samples.mean,samePose:cut.match,frame:timing.frame,samples:timing.total,schedule:timing.schedule}
}
