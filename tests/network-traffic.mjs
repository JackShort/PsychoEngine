// Optional longer public-API test. Keep sustained full-duplex transport,
// prediction and correction separate from the quick deterministic checks.
import assert from 'node:assert/strict'
import {openGPU} from './harness.mjs'

export async function trafficCheck({build,write,read},seats){
  const clients=['pilot','systems']
  const ticks=600
  const {network,handshake}=write('network.open',{build,seats,seed:41,snapshotTicks:3,maxPrediction:14})
  let browser
  try{
    for(const [seat,client] of clients.entries()){
      write('network.join',{network,client,seat,handshake,
        link:{seed:119+seat,latency:3,jitter:2,loss:.15,retry:3},
        interest:{entity:'flight',radius:30}})
    }
    const {url,invitations,listener}=write('network.listen',{network,clients,ttlSeconds:120})
    browser=await openGPU()
    const pages=await Promise.all(clients.map(async client=>{
      const page=await browser.newPage()
      await page.goto(url)
      await page.evaluate(async({key,handshake})=>{
        const {NetworkPeer}=await import(new URL('network.mjs',document.baseURI).href)
        window.peer=await NetworkPeer.connect(key,handshake)
      },{key:invitations[client],handshake})
      return page
    }))
    const start=performance.now()
    const {clock}=write('network.play',{network,listener,ticks})
    const results=await Promise.all(pages.map((page,seat)=>page.evaluate(async({seat,id,ticks})=>{
      const start=performance.now()
      let next=0,actions=0,updates=0,maxLag=0,degraded=0,first,lagSamples=[]
      while(performance.now()-start<60000){
        const begin=performance.now()
        const update=await peer.sync()
        if(!update.clock||update.clock.id!==id)throw Error('No active clock for this room')
        if(['failed','expired'].includes(update.clock.state))throw Error(JSON.stringify(update.clock))
        if(first===undefined)first=update.tick
        maxLag=Math.max(maxLag,update.serverTick-update.tick)
        degraded+=Number(update.status==='degraded')
        updates++
        if(update.clock.state==='finished'){
          lagSamples.sort((a,b)=>a-b)
          return {first,actions,updates,maxLag,degraded,final:update,
            simulator:{digest:peer.game.digest(),tick:peer.game.tick()},history:peer.recording().integrity,
            unique:new Set(peer.events.map(e=>e.id)).size,events:peer.events.length,
            medianMs:lagSamples[Math.floor(lagSamples.length/2)],p95Ms:lagSamples[Math.floor(lagSamples.length*.95)]}
        }
        // Alternating ordinary controls force continuous replays. Leave
        // room at the end to drain the two ordered channels.
        if(update.serverTick>=next&&update.serverTick<ticks-90){
          const axis=actions%2?-.5:.5
          const input=seat===0?{moveX:axis,lift:axis/2}:{track:actions%2}
          const sent=await peer.send(input)
          actions++
          if(sent.sequence!==actions)throw Error('Sequence mismatch in traffic')
          next=update.serverTick+(seat?19:13)
        }
        if(peer.predict(Math.min(ticks,peer.serverTick+3))>peer.tick+peer.maxPrediction)
          throw Error('Speculation limit exceeded')
        lagSamples.push(performance.now()-begin)
        await new Promise(resolve=>setTimeout(resolve,30))
      }
      throw Error('Traffic test timed out')
    },{seat,id:clock.id,ticks})))
    const elapsedMs=performance.now()-start
    const state=read('network.inspect',{network})
    const verified=read('network.recording',{network})
    const comparison=read('network.compare',{network})
    assert(state.converged&&comparison.converged)
    assert.equal(comparison.mismatches,0)
    assert.equal(state.tick,ticks)
    assert.equal(state.clock.state,'finished')
    for(const [seat,r] of results.entries()){
      const client=clients[seat]
      const replica=state.clients.find(v=>v.client===client)
      const wire=replica.wire
      const verdicts=read('network.history',{network,client,kind:'decision',limit:100})
      assert(r.actions>=8)
      assert.equal(verdicts.total,r.actions)
      assert.equal(r.final.ack,r.actions)
      assert.equal(r.final.pending,0)
      assert.equal(r.final.tick,ticks)
      assert.equal(r.simulator.tick,ticks)
      assert.equal(r.simulator.digest,state.server.digest)
      assert.equal(r.final.digest,state.server.digest)
      assert.equal(r.history,verified.recording.integrity)
      assert.equal(r.unique,r.events)
      assert.equal(r.events+r.final.eventOrigin,state.server.events)
      assert.equal(r.final.eventGap,0)
      assert(r.final.corrections>0)
      assert(r.final.reconciliation.branches>0)
      assert.equal(r.final.reconciliation.branchFallbacks,0)
      assert.equal(r.final.reconciliation.restores,r.final.reconciliation.baselines)
      assert(wire.state.dropped>0&&wire.state.retried>0)
      r.wire=wire
    }
    return {network,ticks,interval:state.clock,elapsedMs,peers:results,eventHash:verified.eventHash,
      integrity:verified.recording.integrity,converged:comparison.converged}
  }finally{
    if(browser)await browser.close()
    write('network.close',{network})
  }
}
