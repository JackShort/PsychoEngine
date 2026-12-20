// Read-only audit of the portable game captures and local transport observations.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=fileURLToPath(new URL('../',import.meta.url))
const evidence=path.join(root,'tests/records/network-games')
const raw=fs.readFileSync(path.join(evidence,'network-games.json'),'utf8')
assert.doesNotMatch(raw,/\/(Users|home|private|tmp)\/|(?:loopback|peer|session|net|s)_[0-9a-f]{32}|127\.0\.0\.1:/)
const {tcp,hostSha256,packagedShell,profiles,errors,viewport}=JSON.parse(raw)
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const hex=digest=>assert.match(digest,/^[0-9a-f]{64}$/)
assert.deepEqual(errors,[])
assert.deepEqual(viewport,[800,496])
hex(hostSha256)
assert.equal(Object.keys(packagedShell).length,7)
for(const [file,digest] of Object.entries(packagedShell)){
  assert.match(file,/^web\/network(?:-render\.mjs|\.mjs|\/[a-z-]+\.(?:mjs|css|html))$/)
  hex(digest)
  if(process.argv.includes('--source'))assert.equal(sha(fs.readFileSync(path.join(root,file))),digest,file)
}
assert.equal(tcp.transport,'tcp-json')
assert.deepEqual([tcp.confirmed,tcp.ack,tcp.generation,tcp.duplicateReceipts,tcp.mismatches],[25,2,2,3,0])
assert(tcp.staleInvitationRejected&&tcp.clock==='finished')
assert(tcp.wire.requests>10&&tcp.wire.bytesSent>0&&tcp.wire.bytesReceived>0&&tcp.wire.p95Ms>=tcp.wire.p50Ms)
hex(tcp.digest)
const expected=[
  ['periastron',2,138],['after-hours',2,337],['four-banners',4,20],['witchlight',3,539],['low-signal',2,472]
]
assert.equal(profiles.length,expected.length)
const files=new Set()
for(const [i,profile] of profiles.entries()){
  const {id,build,clients,shots,transport}=profile
  const [game,n,tick]=expected[i]
  assert.equal(id,game)
  assert.match(build,/^[0-9a-f]{20}$/)
  for(const key of ['seal','buildManifestSha256','playerSha256','eventIdSha256'])hex(profile[key])
  assert(profile.files>15&&profile.bytes>0)
  assert(profile.offlineIndependent&&profile.changedFileRejected&&profile.mcpVerified)
  assert(profile.converged&&profile.mismatches===0&&transport==='http-reliable')
  assert.equal(clients.length,n)
  for(const [seat,peer] of clients.entries()){
    assert.equal(peer.seat,seat)
    assert.equal(peer.tick,tick)
    assert(peer.ack>0)
    hex(peer.digest)
    assert.equal(peer.digest,clients[0].digest)
    if(peer.effects){
      assert.equal(peer.effects.duplicates,0)
      assert.equal(peer.audio.duplicates,0)
      assert.equal(peer.audio.events,peer.effects.byKind.audio)
      assert.equal(peer.predicted,tick)
      assert(peer.audio.scheduled>0&&peer.audio.state==='running'&&peer.audio.output==='unmeasured')
    }else assert.equal(peer.duplicateAudio,0)
  }
  for(const shot of Object.values(shots)){
    assert.match(shot.file,/^network-[a-z-]+\.png$/)
    assert(!files.has(shot.file))
    files.add(shot.file)
    const bytes=fs.readFileSync(path.join(evidence,shot.file))
    assert.equal(sha(bytes),shot.sha256,shot.file)
    assert.equal(bytes.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
    assert.deepEqual([bytes.readUInt32BE(16),bytes.readUInt32BE(20)],viewport)
    assert.deepEqual([shot.width,shot.height],viewport)
    assert(shot.colors>128)
  }
}
const [flight,court,battle,quest,horror]=profiles
assert.equal(tcp.build,flight.build)
assert.deepEqual([flight.recovery.confirmed,flight.recovery.server,flight.recovery.restored],[118,134,138])
assert(flight.recovery.keptSeat&&flight.recovery.visibleLag&&flight.recovery.transportRetries>0)
assert(flight.clients.every(c=>c.effects.byKind['game.down']>0&&c.corrections>0))
assert.equal(court.clients[0].generation,2)
assert(court.clients[0].effects.recovered>0&&court.clients[0].effects.lateLabels>0)
for(const client of court.clients){
  assert.equal(client.effects.byKind['game.release'],1)
  assert.equal(client.effects.byKind['game.basket'],1)
  assert.equal(client.effects.labels,1)
  assert(client.audio.late>0)
}
assert.deepEqual(battle.clients.map(p=>p.selected),[[0],[6],[12],[18]])
assert.equal(battle.clients[2].generation,2)
assert.equal(battle.clients[2].orders,2)
assert(battle.clients[2].clearance.lift>0)
const {continuity:c}=battle
assert.equal(c.peers.length,4)
assert.equal(c.tick,980)
assert(c.firstMorale>0&&c.firstMorale<c.tick&&c.morale>0)
hex(c.idSha256)
hex(c.digest)
assert(c.peers.every(p=>p.morale===c.morale&&p.events===c.observed&&p.duplicateAudio===0&&p.scheduled>0))
assert(quest.clients.every(p=>p.level==='summit'&&p.switches===1))
assert.equal(quest.clients[1].device,'virtual gamepad')
assert.equal(quest.checks['events/game.kindled'],2)
assert.equal(quest.checks['events/level.loaded'],1)
assert.equal(horror.clients[1].device,'emulated touch')
assert(horror.clients[1].commands>=7)
assert.equal(horror.checks['events/game.breaker'],2)
assert.equal(horror.checks['events/game.drivenOff'],1)
assert.equal(horror.checks['events/game.escape'],1)
assert.equal(files.size,14)
console.log('Verified TCP, five local packages, 13 browser clients and',files.size,'capture digests.')
const ordinary=JSON.parse(fs.readFileSync(path.join(evidence,'network-single-caption.json'),'utf8'))
hex(ordinary.playerSha256)
hex(ordinary.interfaceSha256)
assert.equal(ordinary.captureSha256,sha(fs.readFileSync(path.join(evidence,'network-single-caption.png'))))
const {x,y,width,height}=ordinary.bounds
assert(width>50&&width<300&&height>20&&height<60)
assert(Math.abs(x+width/2-400)<2&&Math.abs(y+height-454*.86)<2)
console.log('Verified separate single-player caption regression',ordinary.build)
const service=JSON.parse(fs.readFileSync(path.join(evidence,'../network-services.json'),'utf8'))
assert.equal(service.build,ordinary.build)
hex(service.engineSha256)
hex(service.delivery.manifestSha256)
assert.equal(service.provider,'local-v1')
assert(Object.values(service.queue).every(v=>v===true))
assert.equal(service.lobby.seats,2)
assert(service.lobby.duplicateSeatRejected&&service.lobby.cancelled==='cancelled')
assert.deepEqual(service.board.map(entry=>entry.points),[9,6])
assert.deepEqual([service.save.devices,service.save.committed,service.save.conflicts,service.save.finalVersion],[2,1,1,4])
assert(service.save.staleResolutionRejected&&service.save.afterReplay===4&&service.save.unresolved===0)
assert(service.delivery.localHttp&&service.delivery.verified&&service.delivery.changedFileRejectedBeforeAndAfterCommit)
assert(service.delivery.stalePublicationRejected)
assert(service.status.localOnly&&service.status.mcp&&!service.status.recordingSharing&&!service.status.upload)
assert.deepEqual([service.status.operations,service.status.pending],[18,0])
console.log('Verified local service receipts and concurrent save conflict evidence.')
