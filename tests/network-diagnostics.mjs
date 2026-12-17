// Out-of-order divergence reports and rejection at the authority boundary.
// Uses only public session operations. Requires the Periastron fixture.
import assert from 'node:assert/strict'

export function diagnosticCheck({build,read,write},seats){
  const {network,handshake}=write('network.open',{build,seed:41,seats,snapshotTicks:1,maxPrediction:5,lagTicks:4})
  const command=(op,args={},err)=>write('network.'+op,{network,...args},err)
  const get=(op,args={})=>read('network.'+op,{network,...args})
  const history=(kind,client)=>get('history',{client,kind}).rows
  const inputs={client:'pilot',input:{moveX:1}}
  const distance={observer:'flight',target:'foe0',meters:1000}
  try{
    const rejectedHandshake=[]
    for(const field of ['manifestSha256','simulation','protocol']){
      command('join',{client:'pilot',seat:0,handshake:{...handshake,[field]:'wrong'}},/incompatible/)
      rejectedHandshake.push(field)
    }
    command('join',{client:'pilot',seat:0,handshake,
      link:{latency:8},interest:{entity:'flight',radius:5}})
    command('join',{client:'systems',seat:1,handshake,interest:{ids:['flight']}})
    const owners=['pilot','systems'].map(client=>get('inspect',{client}).ownership)
    assert.deepEqual(owners[0],owners[1])
    assert.deepEqual(owners[0].map(x=>x.client),['pilot','systems'])

    // The later fault arrives first. Compare by committed tick, even after
    // each corrected replica has overtaken the point of divergence.
    command('inject',{client:'pilot',tick:3,entity:'flight',field:'translation.x',add:.125})
    command('inject',{client:'systems',tick:5,entity:'flight',field:'translation.y',add:-.25})
    // Reject a valid-looking command when its historical sample is stale.
    command('input',{...inputs,tick:1,condition:{...distance,tick:0}})
    command('input',{...inputs,tick:1},/one input per seat/)
    command('advance',{ticks:6})
    const early=get('compare')
    assert.deepEqual([early.mismatches,early.first.client,early.first.tick],[1,'systems',5])
    const active=get('inspect',{client:'pilot'})
    const delayed=active.clients.find(p=>p.client==='pilot')
    assert.equal(delayed.tick,0)
    assert.equal(delayed.status,'degraded')
    assert.equal(delayed.predictedTick,active.maxPrediction)
    const caught=command('advance',{ticks:8,settle:true})
    assert(caught.converged)
    const report=get('compare')
    const order=history('divergence')
    assert.deepEqual(order.map(d=>d.tick),[5,3])
    assert.deepEqual([report.mismatches,report.first.client,report.first.tick],[2,'pilot',3])
    assert.equal(report.first.path,'/play/poses/flight/translation/0')
    assert.equal(get('compare',{from:4}).first.path,'/play/poses/flight/translation/1')
    assert.equal(get('compare',{client:'systems',to:5}).mismatches,0)
    assert.equal(history('repair').length,2)
    assert.equal(history('decision','pilot')[0].accepted,false)
    assert.match(history('lag','pilot')[0].reason,/outside lag/)
    assert.equal(caught.clients.find(x=>x.client==='pilot').ack,1)

    // Continue on the same corrected room. Include one out-of-range target,
    // one unowned observer, and one in-range action referencing tick 14.
    command('link',{client:'pilot',link:{}})
    for(const override of [{meters:0},{observer:'foe0'},{}])
      command('input',{...inputs,condition:{...distance,tick:14,...override}})
    const end=command('advance',{ticks:6,settle:true})
    assert(end.converged&&end.confirmedTick===20)
    const decisions=history('decision','pilot')
    assert.deepEqual(decisions.map(v=>v.accepted),[false,false,false,true])
    const ranges=history('lag','pilot')
    assert.equal(ranges[1].within,false)
    assert(ranges[1].meters>0)
    assert.match(ranges[2].reason,/not owned/)
    assert(ranges[3].within&&ranges[3].age>0)
    const actor=alpha=>{
      const rows=get('actors',{view:'replicated',client:'systems',alpha})
      assert.equal(rows.total,1)
      assert.equal(rows.rows[0].entity,'flight')
      assert.equal(rows.rows[0].owner,0)
      return rows.rows[0].translation
    }
    const start=actor(0),mid=actor(.5),finish=actor(1)
    assert.notDeepEqual(start,finish)
    const interpolationError=Math.max(...mid.map((v,i)=>Math.abs(v-(start[i]+finish[i])/2)))
    assert(interpolationError<1e-5)
    const historyHash=get('recording').recording.integrity
    for(const client of ['pilot','systems']){
      assert.equal(get('recording',{client}).recording.integrity,historyHash)
      assert.equal(get('inspect',{client}).world.tick,20)
    }
    return {build,handshake,rejectedHandshake,ownership:owners[0],predicted:delayed.predictedTick,
      delayedStatus:delayed.status,observationOrder:order.map(({client,tick,observedTick})=>({client,tick,observedTick})),
      first:report.first,repairs:history('repair'),rangeChecks:ranges,decisions,interpolation:{start,mid,finish,interpolationError},
      confirmed:end.confirmedTick,converged:end.converged,digest:end.server.digest,historyHash}
  }finally{command('close')}
}
