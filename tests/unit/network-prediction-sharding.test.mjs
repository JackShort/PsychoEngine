import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {
  connectNetwork,
  splitFrame,
  Reassembly,
  NetworkPeer,
  ProjectedPredictor,
  canonicalJson,
  computeHotPatchDigest,
  decodeBinaryDelta,
  decodeProjectedPieces,
  handoffTargetOf,
  sha256Hex,
  verifyHotPatchDigest,
} from '../../web/network.mjs'
import * as player from '../../target/client/player.js'
import {readFileSync} from 'node:fs'

const module=new WebAssembly.Module(readFileSync(new URL('../../target/client/player_bg.wasm',import.meta.url)))
player.initSync({module})
connectNetwork(player,module)

// Helper: encode a 0xB1 binary delta frame matching Rust `network/codec.rs` byte-for-byte.
function writeUvarint(out, v) {
  let n = v >>> 0
  while (n >= 0x80) {
    out.push((n & 0x7f) | 0x80)
    n >>>= 7
  }
  out.push(n)
}
function writeIvarint(out, v) {
  const s = v | 0
  const zz = ((s << 1) ^ (s >> 31)) >>> 0
  writeUvarint(out, zz)
}
function writeStr(out, str) {
  const bytes = new TextEncoder().encode(str)
  writeUvarint(out, bytes.length)
  for (const b of bytes) out.push(b)
}
function encodeTestB1Frame({
  flags = 1 << 6, // FLAG_PROJECTED
  from = 0,
  to = 1,
  serverTick = 1,
  ack = 0,
  next = 1,
  seat = 0,
  generation = 1,
  digest = '',
  names = [],
  entities = [],
  removed = [],
  ackSeq = undefined,
  ackTick = undefined,
}) {
  const out = []
  let effFlags = flags
  if (ackSeq !== undefined) effFlags |= 1 << 7 // FLAG_ACK_SEQ
  out.push(0xb1, 1, effFlags)
  writeUvarint(out, from)
  writeUvarint(out, to)
  writeUvarint(out, serverTick)
  writeUvarint(out, ack)
  writeUvarint(out, next)
  out.push(seat === null ? 255 : seat)
  writeUvarint(out, generation)
  // Digest as ASCII bytes (non-64 hex path or 0 length).
  const digBytes = new TextEncoder().encode(digest)
  out.push(digBytes.length)
  for (const b of digBytes) out.push(b)
  // Names
  writeUvarint(out, names.length)
  for (const [netId, name] of names) {
    writeUvarint(out, netId)
    writeStr(out, name)
  }
  // Entities (position-only BIT_POS = 1)
  writeUvarint(out, entities.length)
  for (const ent of entities) {
    writeUvarint(out, ent.netId)
    writeUvarint(out, 1) // BIT_POS
    writeIvarint(out, Math.round(ent.at[0] * 1000))
    writeIvarint(out, Math.round(ent.at[1] * 1000))
    writeIvarint(out, Math.round(ent.at[2] * 1000))
  }
  // Removed
  writeUvarint(out, removed.length)
  for (const nid of removed) writeUvarint(out, nid)
  // Optional FLAG_ACK_SEQ tail
  if (ackSeq !== undefined) {
    writeUvarint(out, ackSeq)
    writeUvarint(out, ackTick ?? to)
  }
  return new Uint8Array(out)
}

function makeStubPlayer() {
  class StubGame {
    tick() { return 0 }
    digest() { return 'stub-digest' }
    ended() { return false }
    hud() { return '{}' }
    save() { return '{}' }
    status() { return '{"events":0}' }
    free() {}
  }
  return {default: async () => {}, Game: StubGame}
}

const STUB_WORLD = JSON.stringify({
  game: {id: 'test-world', name: 'Test World', description: '', play: {state: {}, controls: {}}},
  scene: {entities: [{id: 'hero', components: {Transform: {translation: [0, 0, 0]}}}]},
})
const STUB_HANDSHAKE = {
  protocol: 'engine-local-v1',
  version: 6,
  simulation: 'sim-1',
  build: 'build-1',
  manifestSha256: 'abc',
  tickRate: 60,
  mode: 'projected',
}

// ---------------------------------------------------------------------------
// 1. SHA-256 & Canonical JSON digest parity with Node crypto
// ---------------------------------------------------------------------------
{
  for (const sample of ['', 'abc', 'a'.repeat(1000), JSON.stringify({z: 1, a: [true, null, 'hello 🌍']})]) {
    const expected = createHash('sha256').update(sample).digest('hex')
    assert.equal(sha256Hex(sample), expected, `sha256Hex mismatch for length ${sample.length}`)
  }
  assert.equal(canonicalJson({b: 2, a: {d: 4, c: 3}}), '{"a":{"c":3,"d":4},"b":2}')

  const patch = {
    patchId: 'balance-1',
    version: 1,
    applyTick: 20,
    scriptSha256: sha256Hex('return {step(){return {}}}'),
    tuning: {moveSpeed: 7.5, scoreMult: 2},
    tables: {rewards: {bonus: 10}},
  }
  patch.digest = computeHotPatchDigest(patch)
  assert.equal(verifyHotPatchDigest(patch).ok, true)
  const tampered = {...patch, tuning: {moveSpeed: 99, scoreMult: 2}}
  assert.equal(verifyHotPatchDigest(tampered).ok, false)
  assert.equal(verifyHotPatchDigest(tampered).reason, 'digest_mismatch')
}

// ---------------------------------------------------------------------------
// 2. 0xB1 binary delta FLAG_ACK_SEQ round-trip + backward compatibility
// ---------------------------------------------------------------------------
{
  const state = {names: new Map(), baselines: new Map()}
  const legacyBytes = encodeTestB1Frame({
    flags: (1 << 0) | (1 << 6), // FLAG_BASELINE | FLAG_PROJECTED (NO FLAG_ACK_SEQ)
    from: 0,
    to: 1,
    serverTick: 1,
    ack: 0,
    next: 1,
    names: [[1, 'hero']],
    entities: [{netId: 1, at: [1.5, 0, -2.0]}],
  })
  const decodedLegacy = decodeBinaryDelta(legacyBytes, state)
  assert.equal(decodedLegacy.projected, true)
  assert.equal(decodedLegacy.ackSeq, undefined, 'legacy frame without FLAG_ACK_SEQ omits ackSeq')
  assert.equal(decodedLegacy.entities[0].id, 'hero')
  assert.ok(Math.abs(decodedLegacy.entities[0].at[0] - 1.5) < 1e-4)

  const ackBytes = encodeTestB1Frame({
    flags: 1 << 6, // FLAG_PROJECTED (+ FLAG_ACK_SEQ added automatically)
    from: 1,
    to: 8,
    serverTick: 8,
    ack: 4,
    next: 7,
    entities: [{netId: 1, at: [3.25, 0, -2.0]}],
    ackSeq: 5,
    ackTick: 8,
  })
  const decodedAck = decodeBinaryDelta(ackBytes, state)
  assert.equal(decodedAck.ackSeq, 5)
  assert.equal(decodedAck.lastAckSeq, 5)
  assert.equal(decodedAck.ackTick, 8)
  assert.ok(Math.abs(decodedAck.entities[0].at[0] - 3.25) < 1e-4)
}

// Full style, parent, skeletal pieces, control clocks and lockstep records.
// Corrupt tails must leave both diagnostic maps and live replay state intact.
{
  const full = [0xb1,1,0xff,0,1,1,0,1,255,3,0]
  writeUvarint(full, 2)
  writeUvarint(full, 1); writeStr(full, 'hull')
  writeUvarint(full, 2); writeStr(full, 'wing')
  writeUvarint(full, 1)
  writeUvarint(full, 2); writeUvarint(full, 255)
  for (const n of [1024,500,-2530]) writeIvarint(full,n)
  full.push(0,2,8,224)
  for (const n of [1500,900,250]) writeIvarint(full,n)
  full.push(1)
  writeStr(full,'glide'); writeUvarint(full,1234)
  full.push(14,250,30); writeUvarint(full,384); full.push(210)
  writeUvarint(full,1)
  const pieces = {v:4,n:4,z:[0],m:[[2,100,200,300,0xe0080200]],s:[[3,700,-400,100,0xe0080200,800,900,1000]]}
  writeStr(full,JSON.stringify({health:13,_pieces:pieces}))
  writeUvarint(full,0)
  writeStr(full,'{"phase":"move"}')
  writeUvarint(full,1); writeUvarint(full,1)
  writeStr(full,'evt'); writeStr(full,'hit'); writeStr(full,'wing')
  writeStr(full,'{"time":0.5}')
  writeUvarint(full,1); writeUvarint(full,1); writeStr(full,'a1')
  writeUvarint(full,1)
  const command={action:'input',seat:0,input:{jump:1},id:'c1',tick:1}
  writeStr(full,JSON.stringify(command))
  writeUvarint(full,1); writeStr(full,'evt')
  writeUvarint(full,9); writeUvarint(full,1)
  const packet=Uint8Array.from(full)
  const state={names:new Map(),baselines:new Map()}
  const frame=decodeBinaryDelta(packet,state)
  assert.equal(frame.seat,null)
  assert.equal(frame.rewound,true)
  assert.deepEqual(frame.clock,{time:0.5})
  assert.deepEqual(frame.state,{phase:'move'})
  assert.deepEqual(frame.events,[{tick:1,id:'evt',kind:'hit',detail:'wing'}])
  assert.deepEqual(JSON.parse(frame.commits[0].commands[0]),command)
  assert.deepEqual(frame.commits[0].events,['evt'])
  assert.equal(frame.ackSeq,9)
  const wing=frame.entities[0]
  assert.equal(wing.parent,'hull')
  assert.deepEqual(wing.scale,[1.5,0.9,0.25])
  assert.equal(wing.emission,1.5)
  assert.equal(wing.opacity,210/255)
  assert.equal(wing.clip,'glide')
  assert.equal(wing.seconds,1.234)
  assert.deepEqual(wing.pieces,decodeProjectedPieces(pieces))
  assert.equal(wing.pieces.count,4)
  assert.equal(wing.pieces.joints.length,64)
  assert.ok(wing.pieces.joints.subarray(0,16).every(n=>n===0))
  assert.equal(wing.pieces.joints[16],1)
  assert.ok(Math.abs(wing.pieces.joints[44]-0.1)<1e-6)
  assert.ok(Math.abs(wing.pieces.joints[61]+0.4)<1e-6)
  assert.equal(decodeProjectedPieces({v:1,n:4097}),null)

  const partial=[0xb1,1,64,1,2,2,0,2,0,3,0,0,1,2]
  writeUvarint(partial,257)
  for(const n of [12,-200,65]) writeIvarint(partial,n)
  partial.push(0)
  const sparse=Uint8Array.from(partial)
  assert.deepEqual(decodeBinaryDelta(sparse,state).entities[0].at,[1.036,0.3,-2.465])
  const before=structuredClone(state)
  for(let n=0;n<packet.length;n++) assert.throws(()=>decodeBinaryDelta(packet.subarray(0,n),state))
  assert.deepEqual(state,before)
  for(const source of [state,before]){
    const next=decodeBinaryDelta(sparse,source).entities[0]
    assert.deepEqual(next.at,[1.048,0.1,-2.4])
    assert.equal(next.parent,'hull')
    assert.deepEqual(next.pieces,wing.pieces)
    const gone=decodeBinaryDelta(encodeTestB1Frame({removed:[2]}),source)
    assert.deepEqual(gone.removed,['wing'])
    assert.equal(source.baselines.has(2),false)
  }
}

// ---------------------------------------------------------------------------
// 3. ProjectedPredictor: zero-latency input, misprediction replay & smooth damping under RTT
// ---------------------------------------------------------------------------
{
  const predictor = new ProjectedPredictor({
    entityId: 'hero',
    moveSpeed: 6.0,
    tickRate: 60,
    epsilon: 0.01,
    snapThreshold: 2.5,
    smoothingHalfLifeMs: 50,
    maxPending: 64,
  })
  predictor.reset({at: [0, 0, 0], rotation: [0, 0, 0, 1]}, 0)

  // Simulate 100 ms RTT (6 ticks @ 60 Hz) of unacknowledged local movement (+0.1m/tick along +X).
  for (let seq = 1; seq <= 6; seq++) {
    predictor.recordInput(seq, seq, {moveX: 1.0})
  }
  // Visual pose immediately leads server by +0.6m at zero latency!
  assert.ok(Math.abs(predictor.visualPose().at[0] - 0.6) < 1e-5)
  assert.equal(predictor.telemetry.pendingInputs, 6)
  assert.equal(predictor.telemetry.lastAckSeq, 0)

  // Exact-match server delta arrives acknowledging seq 3 at x = 0.30m.
  const exact = predictor.reconcile({at: [0.3, 0, 0], rotation: [0, 0, 0, 1]}, 3)
  assert.equal(exact.reconciled, true)
  assert.equal(exact.mispredicted, false)
  assert.equal(predictor.telemetry.pendingInputs, 3)
  assert.equal(predictor.telemetry.lastAckSeq, 3)
  assert.equal(predictor.telemetry.reconciliations, 1)
  assert.equal(predictor.telemetry.mispredictions, 0)
  assert.equal(predictor.telemetry.smoothingOffsetM, 0)
  assert.ok(Math.abs(predictor.visualPose().at[0] - 0.6) < 1e-5)

  // Misprediction: server applies knockback / collision so at ackSeq = 4, auth x = 0.20m (predicted 0.40m).
  const miss = predictor.reconcile({at: [0.2, 0, 0], rotation: [0, 0, 0, 1]}, 4)
  assert.equal(miss.mispredicted, true)
  assert.ok(Math.abs(miss.errorM - 0.2) < 1e-4)
  assert.equal(predictor.telemetry.pendingInputs, 2, 'inputs 5 and 6 remain unacked and replayed')
  assert.equal(predictor.telemetry.mispredictions, 1)
  assert.ok(predictor.telemetry.maxErrorM >= 0.199)
  // Replayed predictedPose = 0.20 + 2 * 0.10 = 0.40m.
  assert.ok(Math.abs(predictor.predictedPose.at[0] - 0.4) < 1e-5)
  // Visual pose does NOT hard-teleport: smoothing offset starts at +0.20m -> visual stays at 0.60m!
  assert.ok(Math.abs(predictor.telemetry.smoothingOffsetM - 0.2) < 1e-4)
  assert.ok(Math.abs(predictor.visualPose().at[0] - 0.6) < 1e-4)

  // Step exponential smoothing decay across 12 frames (200ms) -> monotonically converges to 0.40m!
  let prevOffset = predictor.telemetry.smoothingOffsetM
  for (let i = 0; i < 12; i++) {
    predictor.stepSmoothing(1 / 60)
    const curOffset = predictor.telemetry.smoothingOffsetM
    assert.ok(curOffset < prevOffset, `smoothing offset must decay monotonically (${curOffset} < ${prevOffset})`)
    prevOffset = curOffset
  }
  assert.ok(prevOffset < 0.02, `expected offset to decay near 0, got ${prevOffset}`)
  assert.ok(Math.abs(predictor.visualPose().at[0] - 0.4) < 0.02)

  // Large teleport (> snapThreshold=2.5m) hard-snaps immediately without lagging offset.
  predictor.reconcile({at: [50.0, 0, 0], rotation: [0, 0, 0, 1]}, 6)
  assert.equal(predictor.telemetry.smoothingOffsetM, 0)
  assert.ok(Math.abs(predictor.visualPose().at[0] - 50.0) < 1e-4)

  // Ring buffer stays bounded at maxPending.
  const tiny = new ProjectedPredictor({maxPending: 4})
  tiny.reset({at: [0, 0, 0], rotation: [0, 0, 0, 1]}, 0)
  for (let i = 1; i <= 10; i++) tiny.recordInput(i, i, {moveX: 0.5})
  assert.equal(tiny.telemetry.pendingInputs, 4)

  // Vertical jump + gravity kinematics work cleanly.
  const jumper = new ProjectedPredictor({jumpSpeed: 6.0, gravity: -18.0, groundY: 0})
  jumper.reset({at: [0, 0, 0], rotation: [0, 0, 0, 1]}, 0)
  jumper.recordInput(1, 1, {jump: 1})
  assert.ok(jumper.predictedPose.at[1] > 0.05, 'jump must lift actor above groundY')
  for (let i = 2; i <= 60; i++) jumper.recordInput(i, i, {jump: 0})
  assert.equal(jumper.predictedPose.at[1], 0, 'gravity must return actor cleanly to groundY')
}

// ---------------------------------------------------------------------------
// 4. Full NetworkPeer integration: projected prediction, cross-shard handoff & live hot-patching
// ---------------------------------------------------------------------------
{
  const log = {redirects: [], authorizations: [], sentInputs: [], hotpatchAcks: [], handoffAccepts: []}
  let currentUrl = 'ws://127.0.0.1:7101/west/ws'
  let currentShard = 'shard-west'
  let currentNetwork = 'net_west'
  let nextExpectedSeq = 1
  let currentTick = 0

  const appliedBaselinePatch = {
    patchId: 'init-tune',
    version: 1,
    applyTick: 0,
    status: 'applied',
    scriptSha256: null,
    tuning: {baseMoveSpeed: 6},
    tables: {},
  }
  appliedBaselinePatch.digest = computeHotPatchDigest(appliedBaselinePatch)

  const mockTransport = {
    counters: {transport: 'ws', redirects: 0, datagramRebinds: 0},
    onpush: null,
    onbinarypush: null,
    onroster: null,
    ondown: null,
    get url() { return currentUrl },
    redirect(url, datagram) {
      currentUrl = url
      this.counters.redirects++
      if (datagram) this.counters.datagramRebinds++
      log.redirects.push({url, datagram})
    },
    authorize(key) {
      log.authorizations.push(key)
    },
    async exchange(msg, opts = {}) {
      if (msg.op === 'sync') {
        return {
          protocol: 'engine-local-v1',
          mode: 'projected',
          baseline: true,
          role: 'player',
          client: 'alice',
          seat: 0,
          generation: 1,
          network: currentNetwork,
          shard: currentShard,
          handshake: STUB_HANDSHAKE,
          slot: {axes: ['moveX'], entities: ['hero'], ui: false},
          serverTick: currentTick,
          from: 0,
          to: currentTick,
          ack: nextExpectedSeq - 1,
          ackSeq: nextExpectedSeq - 1,
          lastAckSeq: nextExpectedSeq - 1,
          next: nextExpectedSeq,
          maxPrediction: 12,
          lastRequested: currentTick,
          status: 'connected',
          digest: 'proj-digest-' + currentShard,
          entities: [{id: 'hero', netId: 1, at: [currentShard === 'shard-east' ? 86.0 : 50.0, 0, 0], rotation: [0, 0, 0, 1]}],
          removed: [],
          hotpatches: currentShard === 'shard-west' ? [appliedBaselinePatch] : [],
        }
      }
      if (msg.op === 'input') {
        // Simulate 100ms RTT delay before server receipt arrives!
        await new Promise(r => setTimeout(r, 15))
        log.sentInputs.push({shard: currentShard, seq: msg.sequence, input: msg.input})
        currentTick++
        nextExpectedSeq = Math.max(nextExpectedSeq, msg.sequence + 1)
        return {sequence: msg.sequence, requestedTick: currentTick, tick: currentTick}
      }
      if (msg.op === 'handoff_accept') {
        assert.equal(opts.invitation, 'handoff')
        log.handoffAccepts.push(msg)
        currentShard = 'shard-east'
        currentNetwork = 'net_east'
        currentTick = 6
        nextExpectedSeq = 7
        return {
          accepted: true,
          idempotent: false,
          invitation: 'peer_11112222333344445555666677778888',
          client: 'alice',
          seat: 0,
          generation: 1,
          nextSeq: 7,
          ackSeq: 6,
          handoffTick: 6,
          importedTick: 6,
          shard: 'shard-east',
          network: 'net_east',
          handshake: STUB_HANDSHAKE,
        }
      }
      if (msg.op === 'hotpatch_ack') {
        log.hotpatchAcks.push(msg)
        return {recorded: true}
      }
      throw Error('unexpected mock op ' + msg.op)
    },
    close() {},
  }

  const peer = await NetworkPeer.connect(mockTransport, STUB_HANDSHAKE, {
    player: makeStubPlayer(),
    world: STUB_WORLD,
    code: new Uint8Array(),
    prediction: {moveSpeed: 6.0, tickRate: 60, epsilon: 0.01, snapThreshold: 5.0},
  })

  // Late-joiner baseline hotpatch is active immediately on connect!
  assert.equal(peer.mode, 'projected')
  assert.equal(peer.shard, 'shard-west')
  assert.equal(peer.hotpatches.applied.length, 1)
  assert.equal(peer.hotpatches.activeTuning.baseMoveSpeed, 6)

  // Local input advances predicted visual pose immediately BEFORE RTT receipt returns!
  const p1 = peer.send({moveX: 1.0})
  const p2 = peer.send({moveX: 1.0})
  assert.ok(
    Math.abs(peer.actor('hero').translation[0] - 50.2) < 1e-4,
    'local projected prediction must respond at zero latency before server receipt'
  )
  assert.equal(peer.prediction.pendingInputs, 2)
  await Promise.all([p1, p2])

  // Deliver a 0xB1 binary projected delta with FLAG_ACK_SEQ = 1 (slight misprediction: server says 50.05m).
  const binDelta = encodeTestB1Frame({
    flags: 1 << 6,
    from: 0,
    to: 2,
    serverTick: 2,
    ack: 1,
    next: 3,
    names: [[1, 'hero']],
    entities: [{netId: 1, at: [50.05, 0, 0]}],
    ackSeq: 1,
    ackTick: 2,
  })
  mockTransport.onbinarypush(binDelta)
  await new Promise(r => setTimeout(r, 10))
  assert.equal(peer.prediction.lastAckSeq, 1)
  assert.equal(peer.prediction.pendingInputs, 1)
  assert.equal(peer.prediction.mispredictions, 1)
  assert.ok(peer.prediction.smoothingOffsetM > 0.04, 'small misprediction must engage smooth damping')
  peer.stepPrediction(0.1)
  assert.ok(peer.prediction.smoothingOffsetM < 0.03)

  // Live Hot-Patch push: valid scheduled patch at applyTick = 5 + tampered patch rejection + rollback!
  const hotpatchEvents = []
  const hotpatchRejects = []
  peer.onhotpatch = ev => hotpatchEvents.push(ev)
  peer.onhotpatchreject = ev => hotpatchRejects.push(ev)

  const livePatch = {
    kind: 'hotpatch',
    patchId: 'live-balance-2',
    version: 2,
    applyTick: 5,
    status: 'scheduled',
    hasScript: true,
    scriptSha256: sha256Hex('return {step(){return {}}}'),
    tuning: {scoreMult: 4},
    tables: {rewards: {bonus: 25}},
  }
  livePatch.digest = computeHotPatchDigest(livePatch)
  mockTransport.onpush(livePatch)
  assert.equal(peer.hotpatches.pending.length, 1)
  assert.equal(peer.hotpatches.activeTuning.scoreMult, undefined, 'patch must wait until applyTick')

  // Tampered patch must be rejected cleanly with zero mutation and report ack ok=false!
  const tamperedLive = {
    ...livePatch,
    patchId: 'tampered-3',
    version: 3,
    tuning: {scoreMult: 9999},
    // intentionally stale digest!
  }
  mockTransport.onpush(tamperedLive)
  assert.equal(peer.hotpatches.rejected, 1)
  assert.equal(hotpatchRejects.length, 1)
  assert.equal(hotpatchRejects[0].reason, 'digest_mismatch')
  assert.equal(peer.hotpatches.activeTuning.scoreMult, undefined)

  // Rollback a separate pending patch before its applyTick.
  const cancelPatch = {
    kind: 'hotpatch',
    patchId: 'temp-event',
    version: 4,
    applyTick: 50,
    status: 'scheduled',
    scriptSha256: null,
    tuning: {tempFlag: true},
    tables: {},
  }
  cancelPatch.digest = computeHotPatchDigest(cancelPatch)
  mockTransport.onpush(cancelPatch)
  assert.equal(peer.hotpatches.pending.length, 2)
  mockTransport.onpush({kind: 'hotpatch_rollback', patchId: 'temp-event', reason: 'operator_cancel'})
  assert.equal(peer.hotpatches.pending.length, 1)
  assert.equal(peer.hotpatches.rollbacks, 1)

  // Advance server tick to 5 -> `live-balance-2` activates atomically!
  mockTransport.onbinarypush(
    encodeTestB1Frame({
      flags: 1 << 6,
      from: 2,
      to: 5,
      serverTick: 5,
      ack: 2,
      next: 3,
      entities: [{netId: 1, at: [50.2, 0, 0]}],
      ackSeq: 2,
      ackTick: 5,
    })
  )
  await new Promise(r => setTimeout(r, 15))
  assert.equal(peer.hotpatches.pending.length, 0)
  assert.equal(peer.hotpatches.activeTuning.scoreMult, 4)
  assert.equal(peer.hotpatches.activeTables.rewards.bonus, 25)
  assert.ok(log.hotpatchAcks.some(a => a.patchId === 'live-balance-2' && a.ok === true))
  assert.ok(log.hotpatchAcks.some(a => a.patchId === 'tampered-3' && a.ok === false && a.reason === 'digest_mismatch'))

  // Cross-shard handoff push: peer transitions seamlessly from shard-west -> shard-east,
  // rebinds WebTransport datagrams, presents handoffToken, and replays unacked inputs >= nextSeq!
  const handoffReports = []
  peer.onhandoff = r => handoffReports.push(r)

  // Queue two fresh unacked inputs (will get seq 7 and 8 after aligning sequence for handoff test).
  // First advance sequence to 7 via normal inputs or verify handoff replay starting from nextSeq=3!
  // Let's queue two inputs right before handoff so they are in-flight unacknowledged!
  const inFlightA = peer.send({moveX: 1.0}) // seq 3
  const inFlightB = peer.send({moveX: 0.5}) // seq 4
  await Promise.all([inFlightA, inFlightB])

  const validTarget = handoffTargetOf({
    kind: 'handoff',
    sourceShard: 'shard-west',
    shard: 'shard-east',
    url: 'http://127.0.0.1:7102/east/',
    wsUrl: 'ws://127.0.0.1:7102/east/ws',
    datagram: {
      url: 'https://127.0.0.1:7102/east/wt',
      certificateHashes: ['AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='],
      maxFrameBytes: 8800,
    },
    handoffToken: 'shd1_eyJidW5kbGUiOnt9fQ==',
    handoffTick: 6,
    nextSeq: 3,
    ackSeq: 2,
    entity: 'hero',
  })
  assert.ok(validTarget)

  mockTransport.onpush({
    kind: 'handoff',
    sourceShard: 'shard-west',
    shard: 'shard-east',
    url: 'http://127.0.0.1:7102/east/',
    wsUrl: 'ws://127.0.0.1:7102/east/ws',
    datagram: {
      url: 'https://127.0.0.1:7102/east/wt',
      certificateHashes: ['AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='],
      maxFrameBytes: 8800,
    },
    handoffToken: 'shd1_eyJidW5kbGUiOnt9fQ==',
    handoffTick: 6,
    nextSeq: 3,
    ackSeq: 2,
    entity: 'hero',
  })
  await new Promise(r => setTimeout(r, 80))

  assert.equal(peer.handoffs, 1, 'peer.handoffs telemetry must increment on shard handoff')
  assert.equal(peer.shard, 'shard-east')
  assert.equal(log.redirects.length, 1)
  assert.equal(log.redirects[0].url, 'ws://127.0.0.1:7102/east/ws')
  assert.ok(log.redirects[0].datagram?.url.includes('/east/wt'), 'WebTransport datagram must be rebound')
  assert.equal(mockTransport.counters.datagramRebinds, 1)
  assert.equal(log.handoffAccepts.length, 1)
  assert.equal(log.handoffAccepts[0].handoffToken, 'shd1_eyJidW5kbGUiOnt9fQ==')
  assert.equal(log.authorizations[0], 'peer_11112222333344445555666677778888')
  assert.equal(handoffReports.length, 1)
  assert.equal(handoffReports[0].shard, 'shard-east')
  assert.equal(handoffReports[0].datagramRebound, true)
  assert.equal(handoffReports[0].replayed, 2, 'unacknowledged inputs from nextSeq must replay on target shard')
  const eastInputs = log.sentInputs.filter(x => x.shard === 'shard-east')
  assert.equal(eastInputs.length, 2)
  assert.deepEqual(eastInputs.map(x => x.input), [{moveX: 1.0}, {moveX: 0.5}])

  peer.close()
}

console.log('network-prediction-sharding.test.mjs: all assertions passed')

// ---------------------------------------------------------------------------
// Lifted web/network.mjs datagram fragmentation (64) & Reassembly (64),
// web/network-render.mjs (16384 extent, 4096 scenes), and web/network/session.mjs
// (no 30ms/33fps throttle, full ratio, scale 1.0).
// ---------------------------------------------------------------------------
{
  const fs = await import('node:fs')
  const vm = await import('node:vm')
  const netSrc = fs.readFileSync(new URL('../../web/network.mjs', import.meta.url), 'utf8')
  // Exercise the actual game codec, including both sides of its bound.
  assert.equal(splitFrame(1,new Uint8Array(64000)).length,64)
  assert.equal(splitFrame(1,new Uint8Array(64001)),null)
  // 20 KB payload -> 20 fragments (previously rejected past 8 fragments / 8 KB).
  const payload = new Uint8Array(20000)
  for (let i = 0; i < payload.length; i++) payload[i] = i & 0xff
  const parts = splitFrame(42, payload)
  assert.equal(parts.length, 20)
  const inbox = new Reassembly()
  let out = null
  for (let i = parts.length - 1; i >= 0; i--) out = inbox.accept(parts[i])
  assert.deepEqual(out, payload)
  // 40 concurrent partial frames do not evict earlier frames (previously evicted past 16).
  const multi = new Reassembly()
  const batches = []
  for (let id = 1; id <= 40; id++) {
    const buf = new Uint8Array(1500).fill(id)
    const p = splitFrame(id, buf)
    batches.push({id, buf, p})
    assert.equal(multi.accept(p[0]), null)
  }
  for (const {buf, p} of batches) {
    assert.deepEqual(multi.accept(p[1]), buf)
  }

  // network-render.mjs: 16384 extent and >32 scenes up to 4096.
  const nrSrc = fs.readFileSync(new URL('../../web/network-render.mjs', import.meta.url), 'utf8')
  const nrStart = nrSrc.indexOf('const extent=')
  const nrEnd = nrSrc.indexOf('async function bundle(', nrStart)
  assert.ok(nrStart >= 0 && nrEnd > nrStart)
  const {extent, indexOf} = vm.runInNewContext(
    nrSrc.slice(nrStart, nrEnd) + ';({extent, indexOf})', {TextDecoder, Uint8Array}
  )
  assert.equal(extent(16384), 16384)
  assert.throws(() => extent(16385), /16384/)
  const scenes = {s0: ''}
  for (let i = 1; i < 64; i++) scenes['s' + i] = `levels/${i.toString(16).padStart(20, '0')}/`
  const encoded = new TextEncoder().encode(JSON.stringify({version: 1, initial: 's0', scenes}))
  assert.equal(Object.keys(indexOf(encoded)).length, 64)

  // web/network/session.mjs: no 30ms 33fps throttle, no 1280x960 cap, scale 1.0.
  const sessSrc = fs.readFileSync(new URL('../../web/network/session.mjs', import.meta.url), 'utf8')
  assert.ok(!sessSrc.includes('now-lastFrame<30'), 'hardcoded 30ms / 33fps throttle must be removed')
  const sStart = sessSrc.indexOf('function size(){')
  const sEnd = sessSrc.indexOf('function clockLabel(){', sStart)
  assert.ok(sStart >= 0 && sEnd > sStart)
  const sizeFn = vm.runInNewContext(sessSrc.slice(sStart, sEnd) + ';size', {
    el: () => ({clientWidth: 1920, clientHeight: 1080}),
    devicePixelRatio: 2,
    getComputedStyle: () => ({}),
    settings: {scale: 1},
    viewport: null,
    resize: true,
  })
  const sz = sizeFn()
  assert.deepEqual({...sz}, {width: 3840, height: 2160, resolveWidth: 3840, resolveHeight: 2160, scale: 1})
}
console.log('PASS lifted datagram fragments/reassembly, network-render extent/scenes, and session uncapped sizing/FPS')

// ---------------------------------------------------------------------------
// 7. Collision-aware ProjectedPredictor (static wall slide, stairs, ceiling,
//    and automatic Game.predictMove wiring in NetworkPeer)
// ---------------------------------------------------------------------------
{
  // Mock static-world controller collider: wall at x = 1.0, stair at z <= -1.0 (height 0.25), ceiling at y = 1.5.
  const mockWorld = {
    calls: 0,
    predictMove(reqJson) {
      this.calls++
      const req = typeof reqJson === 'string' ? JSON.parse(reqJson) : reqJson
      const [x, y, z] = req.translation
      const [dx, dy, dz] = req.displacement
      let nx = x + dx
      let ny = y + dy
      let nz = z + dz
      let blocked = false
      let stepped = false
      const hits = []
      if (nx > 1.0) {
        nx = 1.0
        blocked = true
        hits.push({id: 'wall', normal: [-1, 0, 0]})
      }
      if (ny > 1.5) {
        ny = 1.5
        blocked = true
        hits.push({id: 'ceiling', normal: [0, -1, 0]})
      }
      const floorY = nz <= -1.0 ? 0.25 : 0.0
      let grounded = false
      if (ny <= floorY + 1e-4) {
        if (floorY > y + 1e-4 && floorY - y <= (req.stepHeight ?? 0.3)) stepped = true
        ny = floorY
        grounded = true
      }
      return JSON.stringify({
        translation: [nx, ny, nz],
        displacement: [nx - x, ny - y, nz - z],
        grounded,
        support: grounded ? (nz <= -1.0 ? 'stair' : 'floor') : null,
        normal: [0, 1, 0],
        stepped,
        blocked,
        hits,
      })
    },
  }

  const pred = new ProjectedPredictor({
    game: mockWorld,
    entityId: 'hero',
    moveSpeed: 6.0,
    jumpSpeed: 6.5,
    tickRate: 60,
    epsilon: 0.01,
  })
  assert.equal(pred.telemetry.collisionEnabled, true)
  pred.reset({at: [0.95, 0, 0], vel: [0, 0, 0], grounded: true}, 0)

  // Move diagonally into wall at x = 1.0 and toward stair at -Z: must block X at 1.0 while sliding along Z!
  const v1 = pred.recordInput(1, 1, {moveX: 1.0, moveZ: -1.0})
  assert.ok(Math.abs(v1.at[0] - 1.0) < 1e-6, `blocked at wall x=1.0, got ${v1.at[0]}`)
  assert.ok(Math.abs(v1.at[2] - (-0.1)) < 1e-6, `slid along -Z, got ${v1.at[2]}`)
  assert.equal(pred.telemetry.collisionSteps, 1)

  // Server confirms the exact wall-blocked pose -> zero misprediction (no rubber-banding!).
  const rec = pred.reconcile({at: [1.0, 0, -0.1], vel: [0, 0, -6.0], grounded: true}, 1)
  assert.equal(rec.mispredicted, false)
  assert.equal(pred.telemetry.mispredictions, 0)

  // Step onto raised stair at z = -1.0 -> elevation steps up to y = 0.25 and stays grounded.
  pred.reset({at: [0, 0, -0.95], vel: [0, 0, 0], grounded: true}, 10)
  const vStair = pred.recordInput(11, 11, {moveZ: -1.0})
  assert.ok(Math.abs(vStair.at[1] - 0.25) < 1e-6, `stepped onto stair y=0.25, got ${vStair.at[1]}`)
  assert.equal(pred.predictedPose.grounded, true)

  // Jump into ceiling at y = 1.5 cancels upward velocity.
  pred.reset({at: [0, 1.48, 0], vel: [0, 0, 0], grounded: true}, 20)
  pred.recordInput(21, 21, {jump: 1})
  assert.ok(Math.abs(pred.predictedPose.at[1] - 1.5) < 1e-6)
  assert.ok(pred.predictedPose.vel[1] <= 0, `ceiling must cancel upward vel, got ${pred.predictedPose.vel[1]}`)

  // Opt-out (`collision: false`) falls back cleanly to flat defaultKinematicStep.
  const flatPred = new ProjectedPredictor({game: mockWorld, collision: false, moveSpeed: 6.0, tickRate: 60})
  assert.equal(flatPred.telemetry.collisionEnabled, false)
  flatPred.reset({at: [0.95, 0, 0]}, 0)
  const vFlat = flatPred.recordInput(1, 1, {moveX: 1.0})
  assert.ok(Math.abs(vFlat.at[0] - 1.05) < 1e-6, 'collision:false must not block at wall')
}
console.log('PASS collision-aware ProjectedPredictor (wall slide, stair step-up, ceiling cancel, fallback)')

// ---------------------------------------------------------------------------
// 8. A streamed world takes the finished path tiles of its host, if there are any
// ---------------------------------------------------------------------------
for (const [kib, served] of [[1024, true], [1024, false], [0, true], [undefined, true]]) {
  const asked = [], opened = []
  const {default: init, Game: StubGame} = makeStubPlayer()
  class Game extends StubGame {
    constructor(world, code, tiles = null) { super(); opened.push(tiles) }
    static with_navigation(world, code, tiles) { return new Game(world, code, tiles) }
  }
  const world = JSON.parse(STUB_WORLD)
  world.game.play.levels = {cells: {stream: {budget: {navigationCacheKib: kib}}}}
  const files = {'world.json': JSON.stringify(world), 'orders.psbc': new Uint8Array(), ...(served ? {'navigation.tiles': new Uint8Array([7])} : {})}
  await NetworkPeer.connect({
    async exchange() {
      return {
        protocol: 'engine-local-v1', mode: 'lockstep', role: 'spectator', client: 'eve', seat: null, network: 'n', handshake: STUB_HANDSHAKE,
        from: 0, to: 0, serverTick: 0, frames: [], status: 'connected', digest: 'stub-digest', maxPrediction: 0,
      }
    },
    async asset(name) {
      asked.push(name)
      if (!files[name]) throw Error('Missing ' + name)
      return files[name]
    },
    close() {},
  }, STUB_HANDSHAKE, {player: {default: init, Game}, remoteAssets: true})
  assert.equal(asked.includes('navigation.tiles'), kib > 0, 'only a world with a budget for tiles asks for them')
  assert.deepEqual(opened, Array(2).fill(kib > 0 && served ? files['navigation.tiles'] : null))
}
console.log('PASS a peer opens its worlds with the finished path tiles of the host')
