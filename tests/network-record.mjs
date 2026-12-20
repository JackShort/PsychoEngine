// Read-only audit of the archived P0-07 observations and captures.
// Run tests/network.mjs to repeat the experiment on a live engine.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fileURLToPath} from 'node:url'

const root=fs.realpathSync(fileURLToPath(new URL('../',import.meta.url)))
const report=JSON.parse(fs.readFileSync(path.join(root,'tests/records/network.json'),'utf8'))
const {check,diagnostics:d,browser,traffic,battlePeers:armies,exhibits}=report
const {first,beforeInjection:before,afterRepair:after}=check
assert.equal(check.speculative['/play/controls/moveX'].value,900)
assert.equal(check.authoritative['/play/controls/moveX'].status,'missing')
for(const state of [before,after]){
  assert.equal(state.clients.length,2)
  for(const peer of state.clients){
    assert.equal(peer.tick,state.tick)
    assert.equal(peer.digest,state.digest)
    assert.equal(peer.predicted,state.digest)
  }
}
assert.deepEqual([before.tick,first.tick,after.tick],[16,18,28])
assert.equal(before.clients[0].wire.input.maxLatency,9)
assert(before.clients[0].prediction.corrections>0)
assert.deepEqual([first.system,first.entity,first.component,first.field],['presentation','flight','Transform','translation.x'])
assert.equal(first.path,'/play/poses/flight/translation/0')
assert.equal(first.stage,'committedBeforeRepair')
assert.equal(first.actual-first.expected,.125)
assert(after.converged&&report.alternateBuild.matchesRecord)
assert.equal(after.digest,report.alternateBuild.playDigest)
assert.deepEqual(d.observationOrder.map(v=>[v.tick,v.observedTick]),[[5,5],[3,11]])
assert.equal(d.first.tick,3)
assert.equal(d.repairs.length,2)
assert(d.converged&&d.interpolation.interpolationError<1e-5)
assert.deepEqual(d.decisions.map(v=>v.accepted),[false,false,false,true])
assert.deepEqual(d.rangeChecks.map(v=>v.within),[false,false,false,true])
assert.equal(browser.confirmed,346)
assert.equal(browser.restored.length,2)
assert.deepEqual(browser.peers.map(p=>p.retries),[1,0])
for(const r of browser.restored){
  assert.equal(r.after,r.repeated)
  assert.equal(r.gap,0)
  assert.equal(r.digest,browser.digest)
  assert(r.exact)
}
assert(traffic.converged&&traffic.peers.length===2)
assert.equal(traffic.ticks,600)
for(const peer of traffic.peers){
  assert.equal(peer.simulator.digest,traffic.peers[0].simulator.digest)
  assert.equal(peer.simulator.tick,traffic.ticks)
  assert.equal(peer.history,traffic.integrity)
  assert.equal(peer.events,peer.unique)
  assert.equal(peer.final.reconciliation.branchFallbacks,0)
  assert(peer.wire.state.dropped>0&&peer.wire.state.retried>0&&peer.final.corrections>0)
}
assert.deepEqual([armies.clients.length,armies.generation,armies.decisions,armies.confirmed],[4,2,5,48])
const views=[...Object.values(browser.views),armies.view]
assert.equal(exhibits.length,4)
for(const entry of exhibits){
  const file=path.resolve(root,entry.path)
  assert(file.startsWith(root+path.sep)&&file===fs.realpathSync(file))
  const view=views.find(v=>v.path===entry.path)
  assert.equal(view.before,view.after)
  const png=fs.readFileSync(file)
  assert.equal(png.length,entry.bytes)
  assert.equal(createHash('sha256').update(png).digest('hex'),entry.sha256)
  assert.equal(view.sha256,entry.sha256)
}
console.log(JSON.stringify({record:'P0-07',exhibits:exhibits.length,first:first.path,converged:after.tick,browserTick:browser.confirmed,trafficTicks:traffic.ticks,armies:armies.clients.length}))
