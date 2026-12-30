import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {
  connectNetwork,
  WebSocketTransport,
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
  if (seat === null) out.push(255)
  else if (seat < 254) out.push(seat)
  else out.push(254, seat & 255, seat >> 8)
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

// Every seat of a room arrives, also those above one byte, and a spectator has none.
for (const seat of [0, 253, 254, 255, 256, 1023, null]) {
  const frame = decodeBinaryDelta(encodeTestB1Frame({flags: (1 << 0) | (1 << 6), seat}), {names: new Map(), baselines: new Map()})
  assert.equal(frame.seat, seat)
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

  // The same compiled client validates the package and chooses each draw.
  const render=(op,details={})=>{
    const result=JSON.parse(player.pe_net_query('scene',JSON.stringify({op,...details})))
    if(result?.error)throw Error(result.error)
    return result
  }
  assert.deepEqual(render('size',{width:16384,height:64,scale:2}),{width:16384,height:64,scale:2})
  assert.throws(()=>render('size',{width:16385,height:64,scale:2}),/16384/)
  assert.throws(()=>render('size',{width:16384,height:64,scale:2.1}),/scale/)
  const scenes={s0:''}
  for(let i=1;i<64;i++)scenes['s'+i]='levels/'+i.toString(16).padStart(20,'0')+'/'
  const index={version:1,initial:'s0',scenes}
  assert.equal(Object.keys(render('index',{index}).scenes).length,64)
  assert.throws(()=>render('index',{index:{...index,scenes:{...scenes,s64:scenes.s3}}}),/level index/)
  // The network player has the list of the page alone. A wrong length
  // would shift every later file.
  const {readRemoteFoundation}=await import('../../web/network-render.mjs')
  const foundation=(read,[page])=>readRemoteFoundation(read,render('foundation',{page}))
  const one=new Uint8Array([5])
  const page={id:0,bytes:1,parts:[{name:'foundation-aa',bytes:3},{name:'foundation-bb',bytes:2}]}
  const lengths={foundation:1,'foundation-aa':3,'foundation-bb':2},of=name=>name.slice('scenery/'.length,-'.mesh'.length)
  const read=async name=>new Uint8Array(lengths[of(name)]).fill(lengths[of(name)])
  assert.deepEqual([...await foundation(read,[page])],[1,3,3,3,2,2])
  assert.equal(await foundation(async()=>one,[{bytes:1}]),one)
  lengths['foundation-aa']=2
  await assert.rejects(foundation(read,[page]),/Incomplete file • foundation-aa/)
  const graph={pages:[page,{id:3,name:'hills'}],materials:[{slot:2,detailEdge:1024}],backgroundWidth:2048}
  const request=render('bundle',{graph,folder:scenes.s1,compact:false,sky:true})
  assert.deepEqual(request.fine,['materials/2-512.mat'])
  assert.deepEqual(request.chunks,[{id:3,path:'scenery/hills.mesh'}])
  assert.deepEqual(request.detail,[{slot:2,edge:1024,path:scenes.s1+'materials/2-1024.mat'},
    {background:true,path:scenes.s1+'background.sky'}])
  const item=request.detail[0]
  assert.equal(render('detail',{item,tracked:true,wanted:false,resident:256}).action,'defer')
  assert.equal(render('detail',{item,tracked:true,wanted:true,resident:1024}).action,'skip')
  assert.equal(render('detail',{item,tracked:true,wanted:true,resident:256}).repeat,true)
  const draw={camera:null,scripted:{fov:50},fallback:{fov:75},alpha:.5,scale:1,tick:31,last:30,revision:5,previous:5}
  assert.deepEqual(render('draw',draw).options,{fov:50,alpha:.5,scale:1,seconds:30.5/60,cut:false,clearGi:false,live:true})
  assert.equal(render('draw',{...draw,missed:true}).options.cut,true)
  assert.equal(render('draw',{...draw,missed:true,camera:{fov:20}}).options.cut,false)
  assert.equal(render('draw',{...draw,revision:6}).options.clearGi,true)
  assert.throws(()=>render('draw',{...draw,alpha:-1}),/Interpolation/)

}
{
  // Multiplayer policy runs in the same player as the peer and scene.
  const page=(op,fields={})=>JSON.parse(player.pe_net_query('page',JSON.stringify({op,...fields})))
  assert.deepEqual(page('size',{width:1920,height:1080,ratio:2}).size,
    {width:3840,height:2160,resolveWidth:3840,resolveHeight:2160,scale:1})
  assert.equal(page('size',{width:12000,height:12000,ratio:4}).size.width,16384)
  const context={phase:'playing',mode:'projected',serverTick:24,tick:24,push:true,clock:'running'}
  const pace=(overrides={},time={})=>page('cadence',{context:{...context,...overrides},now:4110,last:4106,...time})
  assert.deepEqual(pace(),{frame:true,sample:true,sync:true,ping:true,initial:300,interval:300,result:false,smoothing:.004,predict:26})
  assert.equal(pace({spectator:true}).predict,undefined)
  assert.equal(pace({spectator:true}).sample,false)
  assert.equal(pace({push:false}).interval,28)
  assert.equal(pace({push:false,clock:'paused'}).align,true)
  assert.equal(pace({push:false,clock:'paused'}).interval,76)
  assert.equal(pace({clock:'paused',pending:1}).predict,26)
  assert.equal(pace({},{syncing:true,last:300}).sync,false)
  assert.equal(pace({},{last:300}).smoothing,.1)
  assert.equal(pace({},{ping:4090}).ping,false)
  assert.equal(pace({phase:'lobby'}).frame,false)
  const phase=(phase,flags={},extras={})=>page('phase',{context:{phase,...flags},peer:true,view:true,...extras})
  assert.equal(phase('reserved',{disconnected:true}).recover,'reconnect')
  assert.equal(phase('error',{},{failed:'leaving'}).recover,'leave')
  assert.equal(phase('error',{},{peer:false}).recover,'reload')
  assert.equal(phase('playing',{spectator:true}).ready,false)
  assert.equal(phase('playing',{spectator:true}).claim,true)
  const status=page('status',{context:{tick:43,phase:'lobby',spectator:true,clock:'queued'},
    roster:{dedicated:true,maxSpectators:1,spectators:[{}]},code:'R',ids:['a','b']})
  assert.equal(status.lobby,'In progress · Tick 43 · R · Dedicated server')
  assert.equal(status.clock,'Spectating · Playing')
  assert.ok(status.poll&&status.watch&&status.full&&status.camera)
  assert.equal(page('clock',{context:{loading:true,status:'degraded'}}),'Loading scene')
  assert.equal(page('camera',{method:'cycle',ids:['a','b'],current:'b'}).id,'a')
  assert.equal(page('camera',{method:'select',ids:['a','b'],id:'c'}),null)
  const command=(name,data,extras={})=>page('command',{name,data,...extras})
  const lens={eye:[0,0,0],target:[0,0,1],fov:40}
  assert.deepEqual(command('camera',{id:'a',cut:true},{cameras:{a:lens}}),{action:'camera',id:'a',cut:true,lens})
  assert.equal(command('camera',{lens:{...lens,fov:165}}).action,'invalid')
  assert.equal(command('camera',{lens:{...lens,target:[0,0,.000001]}}).action,'invalid')
  assert.deepEqual(command('settings',{scale:3,reducedMotion:1,other:true},{settings:page('settings')}).fields,{scale:3})
  assert.equal(command('save',{}).action,'unavailable')
  assert.equal(page('keyboard',{context,code:'F2'}),'menu')
  assert.equal(page('keyboard',{context,code:'F2',dialog:true}),'resume')
  assert.equal(page('keyboard',{context,code:'BracketRight'}),null)
  assert.equal(page('keyboard',{context:{...context,spectator:true},code:'BracketLeft'}),'cycle')
  assert.equal(page('menu',{node:'start',item:{interactive:true}}).events[0].source,'accessibility')
  assert.ok(page('menu',{node:'start',item:{disabled:true},now:500,until:1000}).wait)
  assert.match(page('menu',{node:'start',now:1001,until:1000}).error,/activate start/)
  assert.deepEqual(page('menu',{packet:{commands:[{kind:'platform',name:'save'}]}}).cameras,[])
  assert.equal(page('message',{text:'Oops peer_'+'f'.repeat(32)+' – spec_'+'0'.repeat(32)}),'Oops [invitation] – [invitation]')
  assert.equal(page('message',{text:'😀'.repeat(300)}).length,360)
  assert.equal(page('transport',{info:{transport:'ws'}}).wsUrl,'./ws')
  assert.equal(page('transport',{override:' ws://room/ ',active:'ws://other'}).wsUrl,'ws://room/')
  assert.deepEqual(page('boot',{supported:true,kind:'local-network-game',schema:1,code:' x ',saved:' A ',relay:'ws://A'}),
    {code:'x',name:'A',address:'ws://A',remote:true,open:'join'})
  assert.match(page('boot',{supported:true}).error,/Unsupported/)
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
  const files = {'world.json': JSON.stringify(world), 'orders.venom': new Uint8Array(), ...(served ? {'navigation.tiles': new Uint8Array([7])} : {})}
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

// The committed log, summaries and label clock belong to the real player.
// A rolling duplicate window covers baseline recovery and replays.
{
  const model=new player.NetEvents(JSON.stringify({ping:{label:{en:'Ping',fr:'Écho'},durationMs:250}}))
  const call=(op,payload=null)=>JSON.parse(model.command(op,JSON.stringify(payload)))
  const event=i=>({id:'ev'+i,recovered:i===12,event:{kind:'ping',id:'local',tick:i,detail:'box'}})
  assert.equal(call('begin',100),0)
  const rows=Array.from({length:100},(_,i)=>event(i))
  const first=call('consume',{tick:100,rows})
  assert.equal(first.batch.length,100)
  assert.deepEqual(first.batch[0],{id:'ev0',kind:'ping',tick:0,detail:'box'})
  assert.equal(first.plan[12].recovered,true)
  assert.equal(first.plan[87].label,undefined)
  assert.equal(first.plan[88].duration,250)
  assert.equal(first.plan[88].label.fr,'Écho')
  assert.equal(call('recent').length,32)
  const report=call('report')
  assert.equal(report.recent.length,96)
  assert.equal(report.recent[0].id,'ev4')
  assert.equal(report.summaryOverflow,68)
  assert.equal(report.byKind.ping,100)
  assert.equal(report.labels,12)
  assert.equal(report.lateLabels,88)
  assert.throws(()=>call('begin',99),/host replaced the committed event log/)
  assert.equal(call('begin',101),100)
  assert.deepEqual(call('recent'),[])
  assert.deepEqual(call('consume',{tick:101,rows:[event(3)]}).batch,[])
  assert.equal(call('report').duplicates,1)
  call('caption',{text:'ü'.repeat(251),now:100})
  assert.equal(call('text',1899),'ü'.repeat(240))
  assert.equal(call('text',1900),'')
  call('caption',{text:'new',ms:30,now:1950})
  assert.equal(call('text',1979),'new')
  assert.equal(call('text',1980),'')
  for(let start=100;start<8193;start+=128){
    const length=Math.min(128,8193-start)
    call('begin',start+length+1)
    call('consume',{tick:start,rows:Array.from({length},(_,i)=>event(i+start))})
  }
  assert.equal(call('consume',{tick:9000,rows:[event(1),event(0)]}).batch.length,1)
  assert.equal(call('report').duplicates,2)
  model.free()
}
// The same ABI drives both hosts. A stale push cannot rewind a newer seat,
// and a baseline may retain unsent input while discarding acknowledged work.
{
  const session=new player.NetSession()
  const run=(op,value=null)=>JSON.parse(session.command(op,JSON.stringify(value)))
  try{
    const context={client:'g',network:'a',seat:1,generation:4,mode:'projected',
      tick:80,serverTick:90,ack:5,sequence:7,local:10,requested:105,pending:[3,6,7,null]}
    const snapshot={seat:1,generation:4,ackSeq:6,from:79,to:81,next:6,serverTick:82,
      state:{play:{camera:'inner',name:'station'},camera:'wide'},
      entities:[{id:'z',at:[0,1,2],rotation:[0,0,0,1],components:['t']},{id:'a',at:[1,1,1],rotation:[0,0,0,1]}],
      events:[{id:'e',tick:80,kind:'rain',detail:'wet'}]}
    const send=(op,change={},extra={})=>run(op,{context,snapshot:{...snapshot,...change},...extra})
    assert.equal(send('push',{to:72}).action,'ignore')
    assert.equal(send('push',{generation:3}).action,'ignore')
    assert.equal(send('push',{to:73,baseline:true}).action,'apply')
    assert.deepEqual(send('push',{to:80,status:2}),{action:'refresh',fields:{serverTick:90,status:2}})
    const first=send('project',{baseline:true},{predictor:{id:'z',ready:false}})
    assert.equal(first.motion.reset,true)
    assert.deepEqual(first.pending,[2,3])
    assert.deepEqual(run('replicated'),['z','a'])
    assert.equal(first.fields.sequence,7)
    assert.equal(first.events.length,1)
    const second=send('project',{to:82,entities:[{id:'z',at:[2,5,8],rotation:[0,0,0,-1],components:null}],removed:['a']})
    assert.equal(second.events.length,0)
    assert.deepEqual(run('entities')[0].components,['t'])
    assert.deepEqual(run('replicated'),['z'])
    assert.deepEqual(run('actor',{id:'z',alpha:.5}),{translation:[1,3,5],rotation:[0,0,0,1]})
    assert.deepEqual(run('hud',{mode:'projected',hud:{cap:10,play:{camera:'original',hint:'x'}}}),
      {cap:10,play:{camera:'wide',hint:'x',name:'station'}})
    assert.equal(send('project',{to:79}),null)
    const rewind=send('project',{to:77,rewound:true,ackSeq:1,next:2},{context:{...context,rebase:true}})
    assert.equal(rewind.fields.ack,1)
    assert.equal(rewind.fields.sequence,2)
    const ids=['e','late'], events=[{}, {kind:'wave'}]
    assert.deepEqual(run('events',{ids,events,start:8,recovered:true}),
      {next:10,rows:[{id:'late',event:{kind:'wave'},recovered:true}]})
    assert.throws(()=>run('events',{ids,events:[],start:8}),/Committed event count mismatch/)
    const lock={...context,mode:'lockstep'}
    assert.equal(send('push',{from:82,to:85},{context:lock}).action,'sync')
    assert.deepEqual(send('push',{to:80,clock:{tick:80},status:'live'},{context:lock}),
      {action:'refresh',fields:{serverTick:90,clock:{tick:80},status:'live'}})
    const make=(version,applyTick)=>{
      const patch={patchId:'patch-'+version,version,applyTick,tuning:{speed:version},tables:{team:{[version]:version}}}
      return {...patch,digest:computeHotPatchDigest(patch)}
    }
    const p1=make(1,30),p2=make(2,30),p3=make(3,40)
    for(const patch of [p3,p2,p1,p2])assert.equal(run('patch',{patch,tick:7,ack:true}).send.ok,true)
    assert.deepEqual(run('patches').pending.map(p=>p.version),[1,2,3])
    assert.equal(run('rollback',{patchId:p3.patchId}).status,'rolled_back')
    assert.deepEqual(run('due',29),[])
    assert.deepEqual(run('due',31).map(p=>p.version),[1,2])
    assert.deepEqual(run('patches').activeTables,{team:{1:1,2:2}})
    assert.equal(run('patches').activeTuning.speed,2)
    assert.equal(run('patch',{patch:{...p2,tuning:{}},tick:31,ack:true}).send.ok,false)
    assert.equal(run('patches').rejected,1)
  }finally{session.free()}
}

// A small instrumented Game ABI. Digests and events are provided by fixtures,
// so this only exercises the client's invocation order and repair choices.
{
  const handshake={...STUB_HANDSHAKE,mode:'lockstep'}
  const base={protocol:'engine-local-v1',handshake,client:'p',network:'arena',seat:1,generation:1,
    slot:{axes:['x']},mode:'lockstep',role:'player',maxPrediction:4,status:'running'}
  const opened=[]
  class Playback {
    at=0; end=0; commands=[]; eventsAt=[]; restores=0; seeks=[]; trims=[]; copied=false; stopped=null
    constructor(){opened.push(this)}
    tick(){return this.at}
    digest(){return this.at===this.stopped?'local-drift':'c'+this.at}
    ended(){return false}
    horizon(){return this.end}
    seek(tick){this.seeks.push(tick);this.at=tick;this.stopped=null;return this.at}
    ledger(){return '{"play":{"controls":{"x":800,"carry":1000,"y":-300}}}'}
    controls(text){this.trims.push(JSON.parse(text));this.end=this.at;return this.at}
    command(text){this.commands.push(JSON.parse(text))}
    advance(n){this.at+=n;this.end=Math.max(this.at,this.end);return this.at}
    save(){return JSON.stringify({at:this.at})}
    restore(text){this.at=this.end=JSON.parse(text).at;this.restores++;this.stopped=null}
    status(){return '{"events":0}'}
    events(start){this.eventsAt.push(start);return this.at===1?'[{"kind":"step"}]':'[]'}
    levelStatus(){return '{"pending":{"at":5}}'}
    free(){}
  }
  const snapshot=(from,to,ack=0)=>({...base,from,to,serverTick:to,next:ack+1,ack,digest:'c'+to,
    commits:Array.from({length:to-from},(_,i)=>{const tick=i+from+1;return {
      tick,digest:'c'+tick,commands:[{id:'script-'+tick,tick}],events:tick===1?['step.1']:[]}})})
  const link={frame:{...snapshot(0,0),recording:{at:0}},async exchange(msg){
    return msg.op==='input'?{sequence:msg.sequence,requestedTick:msg.tick,tick:0}:structuredClone(this.frame)
  }}
  const world=JSON.parse(STUB_WORLD)
  world.game.play.levels={}
  const peer=await NetworkPeer.connect(link,handshake,{player:{Game:Playback},world,code:new Uint8Array()})
  const [verified,visible]=opened
  try{
    await peer.send({x:.6,uiEvents:[{target:'ready',seat:0}]},1)
    visible.stopped=2
    assert.equal(peer.predict(10),4)
    assert.equal(peer.pending,1)
    assert.deepEqual(visible.commands[0],{action:'input',id:'net-1',seat:0,tick:1,
      input:{x:.6,y:-.3,carry:1,uiEvents:[{target:'ready',seat:1}]}})
    link.frame=snapshot(0,2,1)
    await peer.sync()
    assert.equal(peer.pending,0)
    assert.deepEqual(peer.corrections,[{firstTick:2,restoreTick:2,from:4,ack:1}])
    assert.deepEqual(visible.seeks,[0])
    assert.deepEqual(visible.trims,[{x:.8,y:-.3,carry:1}])
    assert.equal(peer.reconciliation.branches,1)
    assert.equal(peer.reconciliation.correctionTicks,2)
    assert.equal(peer.reconciliation.rewindTicks,4)
    assert.equal(peer.tick,2)
    assert.equal(visible.tick(),4)
    assert.deepEqual(verified.eventsAt,[0,1])
    assert.equal(peer.events.length,1)
    assert.equal(peer.align(),2)
    link.frame=snapshot(1,4,1)
    await peer.sync()
    assert.equal(peer.reconciliation.forwardTicks,2)
    assert.equal(peer.reconciliation.commits,4)
    assert.equal(peer.predict(9),4)
    assert.equal(visible.restores,1)
    link.frame=snapshot(7,9,1)
    await assert.rejects(peer.sync(),/Missing snapshot interval/)
    link.frame={...snapshot(4,5,1),commits:[{tick:8,digest:'c8',commands:[],events:[]}]}
    await assert.rejects(peer.sync(),/Commit sequence gap/)
    assert.equal(peer.tick,4)
    link.frame={...snapshot(4,7,1),recording:{at:7}}
    await peer.sync()
    assert.equal(peer.tick,7)
    assert.equal(visible.restores,2)
    visible.seek=()=>{throw Error('seek unavailable')}
    peer.predict(9)
    assert.equal(peer.align(),7)
    assert.equal(peer.reconciliation.branchFallbacks,1)
    assert.equal(visible.restores,3)
  }finally{peer.close()}
}

// Fixed path, packet and timing policy is compiled with the player. The socket
// mock checks that binary media and push callbacks share that exact policy.
{
  const link=(op,options={})=>JSON.parse(player.pe_net_query('link',JSON.stringify({op,...options})))
  assert.equal(link('path',{name:'orders.venom'}).path,'orders.venom')
  assert.match(link('path',{name:'orders.psbc'}).error,/Unknown sealed simulation file/)
  const key='peer_'+'5'.repeat(32)
  const prefix='levels/'+'a'.repeat(20)+'/'
  assert.equal(link('invitation',{key}).key,key)
  assert.equal(link('invitation',{key,last:'other',ready:true}).rebind,true)
  assert.match(link('invitation',{key:key+'x'}).error,/private invitation/)
  for(const name of ['actors/test.act','materials/skin_0.mat','world.sky','scenery/house.0.mesh']){
    assert.equal(link('path',{media:true,name:prefix+name}).path,'media/'+prefix+name)
    assert.equal(link('path',{media:true,name}).path,'media/'+name)
  }
  for(const name of ['actors/.act','materials/body.bmp','levels/short/world.sky',prefix+'interface.pui','scenery/x/y.mesh']){
    assert.equal(link('path',{media:true,name}).error,'Unknown renderer asset')
  }
  const url='https://example.invalid/room'
  const value=Array(32).fill(5)
  const certificate=Buffer.from(value).toString('base64')
  assert.deepEqual(link('pins',{url,certificateHashes:[certificate]}),[{algorithm:'sha-256',value}])
  assert.deepEqual(link('pins',{url,certificateHashes:[certificate.slice(0,-1)]}),[{algorithm:'sha-256',value}])
  assert.equal(link('pins',{url,certificateHashes:['bad']}),null)
  assert.equal(link('pins',{url,certificateHashes:Array(5).fill(certificate)}),null)
  assert.equal(link('frame',{size:8,prefix:[0,0,0,1,0,200,0,1]}),null)
  assert.equal(link('frame',{size:9,prefix:[0,0,0,1,0,200,0,1]}).offset,9)
  const handoff={wsUrl:'https://example.invalid/play',handoffToken:'shd1_sample',shard:'lobby'}
  assert.equal(handoffTargetOf(handoff).wsUrl,'wss://example.invalid/play')
  assert.equal(handoffTargetOf({...handoff,wsUrl:'https://u:p@example.invalid/play'}),null)
  const retry={home:'a',url:'b',target:'b',now:10,until:15,datagram:null,primary:null,alternate:null}
  assert.equal(link('reach',{...retry,turn:1}).next,false)
  assert.equal(link('reach',{...retry,turn:1,pinned:true}).next,true)
  assert.deepEqual(link('reach',{...retry,now:15}),{stop:true,restore:true})
  assert.deepEqual(link('reach',{...retry,now:16,pinned:true}),{stop:true,restore:false})
  for(const [fast,fallback] of [[4,80],[40,120],[210,400]]){
    const request=link('packet',{kind:'request',message:{op:'input'},id:7,invitation:key,ready:true,fast})
    assert.equal(request.fallback,fallback)
    assert.deepEqual(JSON.parse(request.wire),{type:'req',message:{op:'input'},id:7,invitation:key})
  }
  assert.equal(link('packet',{kind:'request',message:{op:'sync'},ready:true}).fallback,undefined)
  assert.equal(link('packet',{kind:'heartbeat',now:4050,heard:549}).drop,true)
  assert.deepEqual(JSON.parse(link('packet',{kind:'heartbeat',now:4050,heard:550}).wire),{type:'ping',t:4050})
  const original=globalThis.WebSocket
  let socket
  class Wire {
    static OPEN=1
    readyState=1
    listeners={}
    constructor(){socket=this;queueMicrotask(()=>this.listeners.open())}
    addEventListener(type,handler){this.listeners[type]=handler}
    close(){}
    reply(frame){this.listeners.message({data:typeof frame==='object'&&!(frame instanceof ArrayBuffer)?JSON.stringify(frame):frame})}
    send(raw){
      const {type,id,t,message}=JSON.parse(raw)
      if(type==='ping')return this.reply({type:'pong',t})
      if(type==='media'){
        const bytes=new Uint8Array(11)
        new DataView(bytes.buffer).setUint32(0,id,false)
        bytes.set([0,200,0,1,120,7,8],4)
        return this.reply(bytes.buffer)
      }
      if(message?.reject)return this.reply({type:'res',id,status:503})
      this.reply({type:'res',id,status:200,body:{ok:true}})
    }
  }
  globalThis.WebSocket=Wire
  try{
    const wire=new WebSocketTransport(key,{url:'https://example.invalid/play'})
    assert.equal(wire.url,'wss://example.invalid/play')
    assert.deepEqual(await wire.exchange({op:'sync'}),{ok:true})
    await assert.rejects(wire.exchange({op:'sync',reject:true}),error=>error.retryable===true)
    assert.deepEqual(await wire.media('world.sky'),Uint8Array.of(7,8))
    await assert.rejects(wire.asset('not-a-game'),/Unknown sealed simulation file/)
    const seen=[]
    wire.onpush=v=>seen.push(v)
    wire.onbinarypush=b=>seen.push([...b])
    wire.onroster=v=>seen.push(v)
    socket.reply({type:'push',body:{kind:'roster'}})
    socket.reply({type:'push',body:{kind:'update'}})
    socket.reply(Uint8Array.of(0xb1,1,0).buffer)
    assert.deepEqual(seen,[{kind:'roster'},{kind:'update'},[0xb1,1,0]])
    assert.ok(await wire.ping()>=0)
    assert.equal(wire.counters.mediaBytes,2)
    assert.equal(wire.counters.binaryBytes,3)
    assert.equal(wire.counters.pushes,2)
    assert.equal(wire.counters.rosterPushes,1)
    wire.close()
  }finally{
    if(original)globalThis.WebSocket=original
    else delete globalThis.WebSocket
  }
}

// Lobby and authority changes use the same compiled seat policy as gameplay.
{
  const run=(op,values)=>JSON.parse(player.pe_net_query('room',JSON.stringify({op,...values})))
  const context={network:'red',client:'J',seat:1,generation:4,handshake:STUB_HANDSHAKE,authorize:true,
    disconnected:true,redirect:true,serverTick:15,ack:4,sequence:6,local:12,requested:55,controller:true}
  assert.deepEqual(run('lobby',{code:'  spot ',method:'info'}),{op:'lobby_info',code:'spot'})
  assert.deepEqual(run('lobby',{code:'  spot ',method:'claim',current:STUB_HANDSHAKE,seat:0,name:'j'}),
    {op:'lobby_claim',code:'spot',handshake:STUB_HANDSHAKE,seat:0,name:'j'})
  assert.match(run('intent',{context,method:'ready'}).error,/Reconnect/)
  assert.equal(run('intent',{context,method:'rejoin'}).op,'rejoin')
  assert.match(run('renew',{context,info:{client:'J',seat:0,generation:5}}).error,/original seat/)
  assert.deepEqual(run('renew',{context,info:{client:'J',seat:1,generation:5,invitation:'next'}}),
    {generation:5,invitation:'next'})
  const roster={seats:[{client:'A',ready:false},{client:'J',ready:true}],successor:null}
  assert.deepEqual(run('roster',{context,info:{roster,tick:3}}),{serverTick:15,roster,successor:null,ready:true})
  assert.equal(run('push',{context,info:{network:'other',kind:'migrate'}}),'ignore')
  assert.equal(run('push',{context,info:{network:'red',kind:'migrate'}}),'migrate')
  assert.equal(run('retry',{retryable:true,turn:0}),'retry')
  assert.equal(run('retry',{retryable:true,turn:1,successor:true,redirect:true}),'migrate')
  assert.equal(run('retry',{retryable:true,turn:1,successor:true,redirect:true,migrating:true}),'fail')
  const pending=[{sequence:5,input:{a:1}},{sequence:6,input:{b:1}},{input:{c:1}}]
  const target={shard:'blue',nextSeq:6,handoffToken:'shd1_test'}
  assert.deepEqual(run('pending',{pending,next:6}),[1])
  assert.deepEqual(run('handoff',{context,target,pending,attempt:'a'}).replay,[{op:'input',input:{b:1}}])
  assert.deepEqual(run('moved',{context,target,accepted:{accepted:true,nextSeq:5,ackSeq:2,invitation:'other'}}),
    {fields:{shard:'blue',sequence:6,ack:4},local:12,invitation:'other'})
  assert.match(run('resent',{context,sequence:5,strict:true,accepted:{sequence:4,requestedTick:60}}).error,/receipt/)
  const entities=['z','a','x'].map(id=>({id,components:{Camera:{fov:40},Transform:{translation:[0,1,2]}}}))
  const projected=run('description',{game:{name:'Game'},entities,ids:['a','z']})
  assert.deepEqual(projected.cameras.map(([id])=>id),['z','a'])
}

// Device events share InputRules with local play. Ownership, modal capture
// and backpressure are specific to a multiplayer seat.
{
  const seat=new player.NetSession()
  const context={active:true,focused:true,controller:true,clock:'running',seat:1,pending:0}
  const ask=(op,fields={})=>JSON.parse(seat.command('seat_'+op,JSON.stringify({context,...fields})))
  try{
    const map={look:true,sensitivity:1,cursor:'captured',bindings:[{id:'x'},{id:'foreign'}]}
    const config=ask('configure',{map,slot:{axes:['x'],ui:true}})
    assert.deepEqual(config.map.bindings,[{id:'x'}])
    assert.equal(config.cursor,'visible')
    const route=event=>ask('queue',{event,active:true})
    for(let i=0;i<97;i++)route({type:'pointermove',id:4,dx:i})
    assert.deepEqual(ask('drain'),[{source:'device',type:'pointermove',id:4,dx:96}])
    for(let i=0;i<96;i++)route({type:'key',key:'Space'})
    assert.equal(route({type:'pointermove',id:4}),null)
    assert.equal(route({type:'key',key:'Enter'}).reset,true)
    assert.deepEqual(ask('drain').map(e=>e.type),['cancel','key'])
    assert.equal(ask('haptic',{cue:{seat:0,strength:1}}),null)
    assert.deepEqual(ask('haptic',{cue:{seat:1,strong:.5},recovered:true}),{cue:{strong:.5},live:false})
    const commands=[{kind:'input',name:'x',value:.25},{kind:'input',name:'unknown',value:1},
      {kind:'platform',name:'cursor',data:{mode:'default'}},{kind:'platform',name:'axis',data:{name:'x',value:3}},
      ...Array.from({length:17},(_,i)=>({kind:'event',event:{i}}))]
    const events=[{type:'pointermove',device:'touch',dx:1,dy:-2},{type:'pointerdown',device:'touch'},
      {type:'pointerup',device:'mouse'}]
    const feedback=ask('feedback',{packet:{commands,input:[false,true,true]},events})
    assert.deepEqual(feedback.actions,[{action:'button',index:2,pointer:false,down:false},
      {action:'cursor',mode:'visible'},{action:'axis',level:1,name:'x'}])
    assert.equal(feedback.withheld,2)
    assert.equal(feedback.commands,21)
    assert.equal(ask('poll',{context:{...context,pending:6}}).sample,false)
    assert.deepEqual(ask('poll').aim,{lookX:.059,lookY:.118})
    assert.equal(ask('poll').aim,undefined)
    const submit=()=>ask('submit',{active:true,levels:{x:1,foreign:2}})
    const first=submit()
    assert.deepEqual(first.levels,{x:1})
    assert.equal(first.input.x,.25)
    assert.equal(first.input.uiEvents.length,16)
    assert.deepEqual(submit().input,{x:1})
    assert.equal(submit(),null)
    assert.equal(ask('feedback',{packet:{modal:true}}).reset,true)
    assert.equal(ask('poll').live,false)
    assert.equal(ask('drain')[0].type,'cancel')
    assert.equal(ask('poll',{context:{...context,spectator:true}}).sample,false)
  }finally{seat.free()}
}
