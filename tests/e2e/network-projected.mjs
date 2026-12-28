// End-to-end verification for Server-Projected Replication, 0xB1 binary delta
// parity with Rust codec, multi-room `pe host` with graceful drain, migration
// datagram continuity, and networked 3D spatial audio wiring.
//
// Run:
//   node tests/e2e/network-projected.mjs [projected] [multiroom] [migration] [spatial]
import assert from 'node:assert/strict'
import {spawn, spawnSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import {fileURLToPath, pathToFileURL} from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const built = ['release', 'debug'].map(kind =>
  path.join(root, 'target', kind, process.platform === 'win32' ? 'engine.exe' : 'engine'))
const defaultEngine = built.find(file => fs.existsSync(file)) || built[1]
const engine = path.resolve(process.env.ENGINE_BIN || defaultEngine)
const key = 'netproj/' + randomUUID()
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-proj-state-'))
const only = new Set(process.argv.slice(2))
const wanted = name => !only.size || only.has(name)

let seq = 0
const sessions = []
const tempDirs = [stateDir]
const servers = []

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

async function until(label, probe, timeoutMs = 25000, everyMs = 40) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const val = await probe()
    if (val) return val
    await sleep(everyMs)
  }
  throw Error(`Timed out waiting for ${label}`)
}

function cli(op, args = {}, failure) {
  const proc = spawnSync(engine, [op, '-'], {
    input: JSON.stringify(args),
    encoding: 'utf8',
    maxBuffer: 64e6,
    cwd: root,
    env: {...process.env, ENGINE_HOME: root, ENGINE_STATE: stateDir},
  })
  if (proc.error) throw proc.error
  const data = JSON.parse(proc.stdout)
  if (op === 'session.open' && !proc.status) sessions.push(data.session)
  if (failure) {
    assert.notEqual(proc.status, 0, `${op} unexpectedly succeeded`)
    assert.match(`${data.message || ''} ${data.code || ''}`, failure)
  } else if (proc.status !== 0) {
    throw Error(`${op} failed: ${proc.stdout.slice(0, 1200)} ${proc.stderr}`)
  }
  return data
}

function openSession(project, label) {
  const {session, revision} = cli('session.open', {project, requestKey: `${key}/open-${label}`})
  const read = (op, args) => cli(op, {session, ...args})
  const write = (op, args, err) => cli(op, {session, requestKey: `${key}/${++seq}`, ...args}, err)
  return {session, revision, read, write, project}
}

function workers() {
  if (process.platform === 'darwin') {
    const listing = spawnSync('ps', ['-axEww', '-o', 'pid=,command='], {encoding: 'utf8', maxBuffer: 64e6}).stdout || ''
    return listing.split('\n')
      .filter(line => / __network( |$)/.test(line) && ` ${line} `.includes(` ENGINE_STATE=${stateDir} `))
      .map(line => Number(line.trim().split(/\s+/)[0]))
  }
  if (process.platform === 'win32') {
    // Another process's environment is not readable, so match this engine file.
    const query = "Get-CimInstance Win32_Process -Filter \"CommandLine LIKE '%__network%'\" | " +
      'ForEach-Object { "$($_.ProcessId) $($_.ExecutablePath)" }'
    const listing = spawnSync('powershell', ['-NoProfile', '-Command', query], {encoding: 'utf8'}).stdout || ''
    return listing.split(/\r?\n/).map(line => line.trim())
      .filter(line => line.toLowerCase().endsWith(` ${engine.toLowerCase()}`))
      .map(line => Number(line.split(' ')[0]))
  }
  if (process.platform !== 'linux') return []
  const found = []
  for (const pid of fs.readdirSync('/proc')) {
    if (!/^\d+$/.test(pid)) continue
    try {
      if (!fs.readFileSync(`/proc/${pid}/cmdline`, 'utf8').includes('__network')) continue
      const env = fs.readFileSync(`/proc/${pid}/environ`, 'utf8').split('\0')
      if (env.includes(`ENGINE_STATE=${stateDir}`)) found.push(Number(pid))
    } catch {}
  }
  return found
}

// A server that `stop` asks to close. Windows has no SIGTERM: a parent in the
// same console sends Ctrl+Break to the server's process group instead.
const BREAK = `import signal, subprocess, sys
server = subprocess.Popen(sys.argv[1:], creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
if sys.stdin.read() == "stop":
    server.send_signal(signal.CTRL_BREAK_EVENT)
else:
    server.kill()
sys.exit(server.wait())`

function startServer(args) {
  const windows = process.platform === 'win32'
  const command = windows ? ['python', '-c', BREAK, engine, ...args] : [engine, ...args]
  const proc = spawn(command[0], command.slice(1), {
    cwd: root,
    env: {...process.env, ENGINE_HOME: root, ENGINE_STATE: stateDir},
    stdio: [windows ? 'pipe' : 'ignore', 'pipe', 'pipe'],
  })
  proc.stop = () => windows ? proc.stdin.end('stop') : proc.kill('SIGTERM')
  proc.end = () => windows ? proc.stdin.end() : proc.kill('SIGKILL')
  return proc
}

function projectedProjectOps() {
  const script = [
    'return {step(f){',
    '  const x = f.tick * 0.25;',
    '  return {',
    '    state: {tick: f.tick, publicScore: f.tick * 10, serverOnly: {secret: "top-secret-42"}},',
    '    actors: {',
    '      p0: {translation: [x, 0, 0]},',
    '      p1: {translation: [1, 0, x]},',
    '      turretBase: {translation: [x * 0.5, 0, -4]},',
    '      turretBarrel: {translation: [0, 1, 0]},',
    '      turretTip: {translation: [0, 0, -1]},',
    '    },',
    '    events: f.tick === 3 ? [{kind: "ping", detail: "tick3"}] : [],',
    '  };',
    '}}',
  ].join('\n')
  return [
    {op: 'game.set', field: 'name', value: 'Projected Test Arena'},
    {op: 'game.set', field: 'rules', value: 'game'},
    {op: 'terrain.configure', value: {form: 'flat', elevation: 0, water: 'dry'}},
    {
      op: 'game.set',
      field: 'play',
      value: {
        state: {tick: 0, publicScore: 0},
        controls: {move: true, actions: [{id: 'fire', label: 'Fire', key: 'Space'}]},
        ui: {title: 'Projected Test Arena', start: 'Play'},
        network: {
          relevancy: {cellSize: 16, radius: 40, dormancyTicks: 3, byteBudget: 4096},
          stateVisibility: {serverOnly: 'serverOnly'},
        },
      },
    },
    {op: 'create', id: 'cam', at: [0, 8, 12], components: {Camera: {target: [0, 0.8, 0], fov: 50}}},
    {op: 'create', id: 'p0', at: [0, 0, 0], components: {Driver: {visibility: 'all'}}},
    {op: 'create', id: 'p1', at: [1, 0, 0], components: {Driver: {visibility: 'all'}}},
    {op: 'create', id: 'p0Hand', at: [0, 0, 0], components: {Driver: {visibility: 'owner', data: {cards: 'royal-flush'}}}},
    {op: 'create', id: 'p1Hand', at: [1, 0, 0], components: {Driver: {visibility: 'owner', data: {cards: 'pair-of-twos'}}}},
    {op: 'create', id: 'blueIntel', at: [2, 0, 0], components: {Driver: {visibility: 'team', data: {plan: 'flank-left'}}}},
    {op: 'create', id: 'serverVault', at: [0, 0, 0], components: {Driver: {visibility: 'serverOnly', data: {secret: 'top-secret-42'}}}},
    {op: 'create', id: 'farActor', at: [200, 0, 0], components: {Driver: {visibility: 'all'}}},
    {op: 'create', id: 'turretBase', at: [0, 0, -4], components: {Driver: {visibility: 'all'}}},
    {op: 'create', id: 'turretBarrel', parent: 'turretBase', at: [0, 1, 0], components: {Driver: {visibility: 'all'}}},
    {op: 'create', id: 'turretTip', parent: 'turretBarrel', at: [0, 0, -1], components: {Driver: {visibility: 'all'}}},
    {op: 'script.set', id: 'game', source: script},
  ]
}

function createProjectedProject(label = 'proj') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), `pe-proj-${label}-`))
  tempDirs.push(dir)
  const project = path.join(dir, 'game')
  cli('project.create', {path: project, template: 'blank', requestKey: `${key}/create-${label}`})
  const ctx = openSession(project, label)
  const patched = ctx.write('scene.patch', {base: ctx.revision, ops: projectedProjectOps()})
  const job = ctx.write('build.create', {revision: patched.revision})
  const end = ctx.read('job.wait', {job: job.id, timeoutMs: 180000})
  assert.equal(end.state, 'succeeded', JSON.stringify(end.error))
  // Copy the clean project (with sealed build, before any network.open) for standby tests.
  const standbyProject = path.join(dir, 'standby-game')
  fs.cpSync(project, standbyProject, {recursive: true})
  return {...ctx, build: end.build, dir, standbyProject}
}

// Drive the same compiled player and codec as the packaged network client.
async function loadNetworkModule() {
  const player=await import('../../target/client/player.js')
  const module=new WebAssembly.Module(fs.readFileSync(path.join(root,'target/client/player_bg.wasm')))
  player.initSync({module})
  const network=await import('../../web/network.mjs')
  network.connectNetwork(player,module)
  if(!globalThis.location)globalThis.location={href:'http://127.0.0.1/'}
  return network
}

async function testProjectedAndBinaryDeltas(ctx, sdk) {
  console.log('1) Server-projected replication, redaction, hierarchy ordering & 0xB1 binary deltas...')
  const opened = ctx.write('network.open', {
    build: ctx.build,
    mode: 'projected',
    diagnostics: 'off',
    snapshotTicks: 1,
    relevancy: {cellSize: 16, radius: 40, dormancyTicks: 3, byteBudget: 4096},
    seats: [
      {axes: ['moveX'], entities: ['p0', 'p0Hand', 'blueIntel'], team: 'blue'},
      {axes: ['moveY'], entities: ['p1', 'p1Hand'], team: 'red'},
    ],
  })
  assert.equal(opened.handshake.mode, 'projected')
  ctx.write('network.join', {network: opened.network, client: 'alice', seat: 0, handshake: opened.handshake})
  ctx.write('network.join', {network: opened.network, client: 'bob', seat: 1, handshake: opened.handshake})
  const host = ctx.write('network.listen', {
    network: opened.network,
    clients: ['alice', 'bob'],
    transport: 'ws',
    bind: '127.0.0.1:0',
    ttlSeconds: 120,
  })

  // Alice negotiates 0xB1 binary pushes; Bob stays on JSON fallback.
  const aliceWs = new sdk.WebSocketTransport(host.invitations.alice, {url: host.wsUrl})
  const bobWs = new sdk.WebSocketTransport(host.invitations.bob, {url: host.wsUrl})
  const aliceState = {names: new Map(), baselines: new Map()}
  const aliceBinFrames = []
  const bobJsonFrames = []
  aliceWs.onbinarypush = bytes => aliceBinFrames.push({bytes: bytes.byteLength, frame: sdk.decodeBinaryDelta(bytes, aliceState)})
  bobWs.onpush = body => bobJsonFrames.push(body)

  try {
    const syncA = await aliceWs.exchange({op: 'sync', handshake: opened.handshake, binaryDelta: true})
    const syncB = await bobWs.exchange({op: 'sync', handshake: opened.handshake})

    const wireA = JSON.stringify(syncA)
    const wireB = JSON.stringify(syncB)

    // Strict wire-level redaction checks
    assert.ok(!wireA.includes('serverVault') && !wireA.includes('top-secret-42'), 'alice must never receive serverOnly')
    assert.ok(!wireA.includes('p1Hand') && !wireA.includes('pair-of-twos'), 'alice must never receive bob owner state')
    assert.ok(!wireA.includes('farActor'), 'alice must never receive out-of-range actor')
    assert.ok(wireA.includes('p0Hand') && wireA.includes('royal-flush'), 'alice receives own owner state')
    assert.ok(wireA.includes('blueIntel'), 'alice receives own team state')

    assert.ok(!wireB.includes('serverVault') && !wireB.includes('top-secret-42'), 'bob must never receive serverOnly')
    assert.ok(!wireB.includes('p0Hand') && !wireB.includes('royal-flush') && !wireB.includes('blueIntel'), 'bob must never receive alice owner/team state')
    assert.ok(!wireB.includes('farActor'), 'bob must never receive out-of-range actor')
    assert.ok(wireB.includes('p1Hand') && wireB.includes('pair-of-twos'), 'bob receives own owner state')

    // Parent-before-child ordering in JSON baseline
    const idsA = (syncA.entities || []).map(e => e.id)
    assert.ok(idsA.indexOf('turretBase') >= 0 && idsA.indexOf('turretBase') < idsA.indexOf('turretBarrel'))
    assert.ok(idsA.indexOf('turretBarrel') < idsA.indexOf('turretTip'))

    // Run real-time host ticks and verify 0xB1 binary pushes reach Alice & JSON fallback reaches Bob!
    ctx.write('network.play', {network: opened.network, listener: host.listener, ticks: 24})
    await until('alice binary 0xB1 pushes and bob JSON pushes at tick 24', () =>
      aliceBinFrames.some(f => f.frame.to >= 24) && bobJsonFrames.some(f => f.to >= 24)
    )

    assert.ok(aliceWs.counters.binaryPushes > 0, 'alice must receive 0xB1 binary pushes')
    assert.equal(bobWs.counters.binaryPushes, 0, 'bob without binaryDelta stays on JSON fallback')
    assert.ok(bobWs.counters.pushes > 0, 'bob receives JSON pushes')

    // Verify decoded 0xB1 binary frames have exact Rust-to-JS parity, redaction, and parent-before-child order!
    const allBinJson = JSON.stringify(aliceBinFrames.map(f => f.frame))
    assert.ok(!allBinJson.includes('serverVault') && !allBinJson.includes('p1Hand') && !allBinJson.includes('farActor'))
    const lastBin = aliceBinFrames.at(-1).frame
    assert.equal(lastBin.mode, 'projected')
    assert.equal(lastBin.to, 24)
    const p0Bin = aliceState.baselines.get([...aliceState.names.entries()].find(([, n]) => n === 'p0')?.[0])
    assert.ok(p0Bin, 'decoded binary baseline contains p0')
    assert.ok(Math.abs(p0Bin.at[0] - 24 * 0.25) <= 0.002, `expected p0.x ~ 6.0, got ${p0Bin.at[0]}`)

    // Verify binary pushes are significantly smaller than equivalent JSON pushes!
    const avgBinBytes = aliceWs.counters.binaryBytes / aliceWs.counters.binaryPushes
    const avgJsonBytes = bobJsonFrames.reduce((s, b) => s + JSON.stringify(b).length, 0) / bobJsonFrames.length
    assert.ok(avgBinBytes < avgJsonBytes * 0.5, `expected binary (${avgBinBytes.toFixed(1)} B) << JSON (${avgJsonBytes.toFixed(1)} B)`)

    // Confirm 1 sim/tick stepping (diagnostics: off -> 0 host replica steps!)
    const overview = ctx.read('network.inspect', {network: opened.network})
    assert.equal(overview.mode, 'projected')
    assert.equal(overview.diagnostics, 'off')
    assert.equal(overview.simSteps.replicas, 0, 'diagnostics:off must execute 0 host replica steps')
    assert.ok(overview.simSteps.authority >= 24)
    // Patch the room from outside while its clock runs: Bob hears of it and
    // checks its digest, and the one that is cancelled never applies.
    ctx.write('network.play', {network: opened.network, listener: host.listener, ticks: 3600})
    const patch = {patchId: 'balance', tuning: {scoreMult: 2}, tables: {rewards: {bonus: 25}}}
    const {hotpatch} = ctx.write('network.hotpatch', {network: opened.network, patch, delayTicks: 60})
    assert.equal(hotpatch.version, 1)
    ctx.write('network.hotpatch', {network: opened.network, patch: {...patch, patchId: 'mistake'}, delayTicks: 3000})
    ctx.write('network.hotpatch.rollback', {network: opened.network, patchId: 'mistake', reason: 'wrong table'})
    ctx.write('network.hotpatch', {network: opened.network, patch}, /delayTicks/)
    const heard = await until('bob to hear of the patches', () => {
      const news = bobJsonFrames.filter(f => /^hotpatch/.test(f.kind))
      return news.some(f => f.kind === 'hotpatch_rollback' && f.patchId === 'mistake') && news
    })
    const scheduled = heard.find(f => f.patchId === 'balance')
    assert.equal(scheduled.applyTick, hotpatch.applyTick)
    assert.ok(sdk.verifyHotPatchDigest(scheduled).ok, 'the browser agrees with the digest')
    const {hotpatches} = await until('the patch to apply', () => {
      const room = ctx.read('network.inspect', {network: opened.network})
      return room.server.tick >= hotpatch.applyTick && room
    })
    assert.deepEqual(hotpatches.applied.map(p => p.patchId), ['balance'])
    assert.deepEqual(hotpatches.scheduled, [])

    console.log(`   OK: 0xB1 avg ${avgBinBytes.toFixed(0)} B vs JSON avg ${avgJsonBytes.toFixed(0)} B (${(avgJsonBytes / avgBinBytes).toFixed(1)}x smaller), 0 replica steps`)
  } finally {
    aliceWs.close()
    bobWs.close()
    ctx.write('network.close', {network: opened.network})
  }
}

async function testMultiRoomPeHost(ctx, sdk) {
  console.log('2) Multi-room `pe host` routing, isolation, /rooms.json and graceful drain...')
  const proc = startServer([
    'host',
    '--project', ctx.project,
    '--build', ctx.build,
    '--rooms', '2',
    '--mode', 'projected',
    '--bind', '127.0.0.1:0',
    '--no-page',
    '--empty-seconds', '60',
    '--drain-seconds', '10',
  ])
  servers.push(proc)
  const lines = []
  let stderr = ''
  proc.stderr.on('data', chunk => { stderr += chunk.toString() })
  const rl = readline.createInterface({input: proc.stdout})
  rl.on('line', line => {
    try { lines.push(JSON.parse(line)) } catch {}
  })
  const exit = new Promise(resolve => proc.on('exit', (code, signal) => resolve({code, signal})))

  const summary = await until('multi-room summary ready line', () =>
    lines.find(l => l.ready === true && l.multiRoom === true && Array.isArray(l.rooms))
  )
  assert.equal(summary.rooms.length, 2)
  const [r1, r2] = summary.rooms
  assert.equal(r1.slug, 'room-1')
  assert.equal(r2.slug, 'room-2')
  // Both rooms share the EXACT same host:port!
  assert.equal(new URL(r1.url).host, new URL(r2.url).host)
  assert.notEqual(r1.joinCode, r2.joinCode)

  // Verify GET /rooms.json and GET /healthz
  const roomsRes = await fetch(summary.roomsUrl)
  assert.equal(roomsRes.status, 200)
  const roomsDoc = await roomsRes.json()
  assert.equal(roomsDoc.active, 2)
  assert.deepEqual(roomsDoc.rooms.map(r => r.slug), ['room-1', 'room-2'])

  // Verify room isolation: room-1 accepts r1.joinCode and rejects r2.joinCode!
  const l1 = await sdk.LobbyClient.open(r1.joinCode, {wsUrl: r1.wsUrl})
  const l2 = await sdk.LobbyClient.open(r2.joinCode, {wsUrl: r2.wsUrl})
  assert.equal(l1.network, r1.network)
  assert.equal(l2.network, r2.network)
  await assert.rejects(() => sdk.LobbyClient.open(r2.joinCode, {wsUrl: r1.wsUrl}), /join code/i)
  l1.close()
  l2.close()

  // A request to stop drains the rooms
  proc.stop()
  const ended = await until('multi-room drained summary', () =>
    lines.find(l => l.ended === true && l.multiRoom === true && Array.isArray(l.rooms))
  )
  const status = await exit
  assert.equal(status.code, 0, `pe host stderr: ${stderr}`)
  assert.equal(ended.reason, 'drained')
  assert.equal(ended.rooms.length, 2)
  console.log(`   OK: 2 isolated rooms on ${new URL(summary.url).host}, drained cleanly with exit 0`)
}

async function testMigrationDatagramContinuity(ctx, sdk) {
  console.log('3) Migration datagram continuity (standby datagram metadata in roster + rebind on failover)...')
  const sCtx = openSession(ctx.standbyProject, 'standby')

  const opened = ctx.write('network.open', {
    build: ctx.build,
    seats: [{axes: ['moveX'], entities: ['p0']}],
  })
  ctx.write('network.join', {network: opened.network, client: 'alice', seat: 0, handshake: opened.handshake})

  const beforeWorkers = new Set(workers())
  const host = ctx.write('network.listen', {
    network: opened.network,
    clients: ['alice'],
    transport: 'ws',
    bind: '127.0.0.1:0',
    standby: true,
    datagram: true,
    ttlSeconds: 120,
  })
  const hostPid = workers().filter(pid => !beforeWorkers.has(pid))
  assert.equal(hostPid.length, 1, `expected 1 host worker, found ${JSON.stringify(hostPid)}`)
  assert.ok(host.datagram?.url?.startsWith('https://'), 'primary host advertises WebTransport datagram URL')

  const standby = sCtx.write('network.standby', {
    host: host.wsUrl,
    token: host.standbyToken,
    transport: 'ws',
    bind: '127.0.0.1:0',
    datagram: true,
    takeoverSeconds: 2,
    ttlSeconds: 120,
  })
  assert.ok(standby.datagram?.url?.startsWith('https://'), 'standby advertises WebTransport datagram URL')
  assert.notEqual(standby.datagram.url, host.datagram.url)

  const ws = new sdk.WebSocketTransport(host.invitations.alice, {url: host.wsUrl, datagram: host.datagram})
  let successor = null
  ws.onroster = msg => {
    if (msg?.roster?.successor) successor = msg.roster.successor
  }
  try {
    const first = await ws.exchange({op: 'sync', handshake: opened.handshake})
    assert.equal(ws.counters.datagramUrl, host.datagram.url)
    if (first.roster?.successor) successor = first.roster.successor
    await until('roster advertises standby datagram metadata', async () => {
      if (successor?.datagram?.url) return true
      const r = await ws.exchange({op: 'roster'})
      if (r?.roster?.successor) successor = r.roster.successor
      return Boolean(successor?.datagram?.url)
    })
    assert.equal(successor.wsUrl, standby.wsUrl)
    assert.equal(successor.datagram.url, standby.datagram.url)
    assert.deepEqual(successor.datagram.certificateHashes, standby.datagram.certificateHashes)

    // Kill primary host without warning and rebind transport to standby with its datagram descriptor!
    process.kill(hostPid[0], 'SIGKILL')
    ws.redirect(successor.wsUrl, successor.datagram)
    assert.equal(ws.counters.datagramRebinds, 1)
    assert.equal(ws.counters.datagramUrl, standby.datagram.url)

    const resumed = await until('standby takeover accepts original invitation', async () => {
      try {
        return await ws.exchange({op: 'sync', after: first.to, digest: first.digest, handshake: opened.handshake})
      } catch (err) {
        if (err?.retryable) return null
        throw err
      }
    }, 15000, 150)
    assert.equal(resumed.client, 'alice')
    assert.equal(resumed.network, opened.network)
    console.log(`   OK: migrated to ${standby.wsUrl} and rebound datagram target to ${ws.counters.datagramUrl}`)
  } finally {
    ws.close()
    try { sCtx.write('network.close', {network: opened.network}) } catch {}
  }
}

async function testSpatialAudioWiring(ctx) {
  console.log('4) Networked 3D spatial audio worklet + occlusion wiring check...')
  const netSrc = fs.readFileSync(path.join(root, 'web/network.mjs'), 'utf8')
  const effSrc = fs.readFileSync(path.join(root, 'web/network/effects.mjs'), 'utf8')
  // Confirm compiled WebAssembly.Module flows from NetworkPeer -> Mixer -> AudioWorklet + Occlusion
  assert.match(netSrc, /peer\.module\s*=\s*playerModule/)
  assert.match(effSrc, /new Mixer\([\s\S]*?peer\.module/)
  assert.match(effSrc, /new Occlusion\(SoundProbe,\s*config\)/)
  assert.match(effSrc, /this\.occlusion\.measure\(peer\.game/)
  assert.match(effSrc, /this\.mixer\.state\(peer\.tick,\s*play,\s*batch,\s*false,\s*measured\)/)

  // Confirm NetworkEffects runs cleanly with a projected peer (events + confirmedHUD + occlusion probe)
  const stage = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-proj-audio-'))
  tempDirs.push(stage)
  fs.copyFileSync(path.join(root, 'web/network/effects.mjs'), path.join(stage, 'effects.mjs'))
  const acousticsCalls = []
  fs.writeFileSync(path.join(stage, 'audio.mjs'), `
    export const audioConfig = a => a || {};
    export const words = text => text;
    export class Mixer {
      constructor(cfg, settings, build, caption, mod, plugins) {
        globalThis.__projMixerArgs = {cfg, mod};
        this.occlusion = {enabled: true, rays: 8};
        this.graphLoad = Promise.resolve();
      }
      install(){} preload(){return Promise.resolve()} scene(){} update(){}
      state(tick, play, batch, once, rows){ globalThis.__projAcoustics.push(rows); globalThis.__projBatch=batch }
      inspect(){ return {errors: [], worklet: Boolean(globalThis.__projMixerArgs?.mod)} }
      stop(){}
    }
  `)
  const playerUrl=pathToFileURL(path.join(root,'target/client/player.js')).href
  fs.writeFileSync(path.join(stage, 'player.js'), 'export {NetEvents} from '+JSON.stringify(playerUrl)+';export class SoundProbe{}\n')
  fs.appendFileSync(path.join(stage, 'audio.mjs'), `
    export class Occlusion {
      constructor(probe, cfg){ this.voices = 1; this.error = null }
      measure(game, eye, batch, tick){
        globalThis.__projMeasureCalls++
        return [{voice: 'v0', obstruction: [0.2, 1000, 1, 20000]}]
      }
      free(){}
    }
  `)
  globalThis.__projAcoustics = acousticsCalls
  globalThis.__projMeasureCalls = 0
  const {NetworkEffects} = await import(pathToFileURL(path.join(stage, 'effects.mjs')).href)
  const fakeModule = {__brand: 'WebAssembly.Module'}
  const fakePeer = {
    module: fakeModule,
    tick: 5,
    game: {},
    confirmedHUD: {play: {camera: {eye: [0, 1.6, 0]}}},
    events: [{id: 'e1', event: {kind: 'ping', tick: 5, detail: 'boxed'}, recovered: false}],
  }
  const seenEvents=[]
  const fakeTarget = {dispatchEvent(e){
    assert.equal(e.type,'network-event')
    seenEvents.push(structuredClone(e.detail))
    e.detail.detail='listener modified copy'
  }}
  if (typeof globalThis.CustomEvent !== 'function') {
    globalThis.CustomEvent = class { constructor(t, o){ this.type = t; this.detail = o?.detail } }
  }
  const effects = new NetworkEffects(fakePeer, {build: ctx.build, effects: {}}, {audio: {}}, null, fakeTarget)
  await effects.prepared
  await sleep(10)
  effects.consume(fakePeer)
  const rep = effects.report()
  assert.strictEqual(globalThis.__projMixerArgs.mod, fakeModule, 'Mixer receives compiled player WebAssembly.Module')
  assert.ok(rep.occlusion && rep.occlusion.error === null, 'Occlusion initialized in network session')
  assert.equal(globalThis.__projMeasureCalls, 1, 'Occlusion.measure ran on consume()')
  assert.equal(acousticsCalls.length, 1)
  assert.equal(acousticsCalls[0][0].obstruction[0], 0.2)
  assert.equal(seenEvents.length,1)
  assert.equal(seenEvents[0].recovered,false)
  assert.equal(globalThis.__projBatch[0].detail,'boxed')
  effects.consume(fakePeer)
  assert.equal(seenEvents.length,1)
  assert.equal(effects.report().cursor,1)
  effects.close()
  console.log('   OK: AudioWorklet module + Occlusion.measure -> mixer.state verified')
}

async function main() {
  const sdk = await loadNetworkModule()
  const ctx = createProjectedProject('main')
  if (wanted('projected')) await testProjectedAndBinaryDeltas(ctx, sdk)
  if (wanted('multiroom')) await testMultiRoomPeHost(ctx, sdk)
  if (wanted('migration')) await testMigrationDatagramContinuity(ctx, sdk)
  if (wanted('spatial')) await testSpatialAudioWiring(ctx)
  console.log('ALL PROJECTED NETWORK CHECKS PASSED')
}

try {
  await main()
} finally {
  for (const proc of servers) {
    try { proc.end() } catch {}
  }
  for (const session of sessions) {
    try { cli('session.close', {session, requestKey: `${key}/close-${++seq}`}) } catch {}
  }
  for (const dir of tempDirs) {
    try { fs.rmSync(dir, {recursive: true, force: true}) } catch {}
  }
}
