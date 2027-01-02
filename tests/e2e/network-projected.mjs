// End-to-end verification for Server-Projected Replication, 0xB1 binary delta
// parity with Rust codec, multi-room `pe host` with graceful drain, migration
// datagram continuity, and networked 3D spatial audio wiring.
//
// Run:
//   node tests/e2e/network-projected.mjs [projected] [multiroom] [migration] [spatial] [gameplay] [seats] [defaults] [package] [voting] [transports] [service]
import assert from 'node:assert/strict'
import {spawn, spawnSync} from 'node:child_process'
import {createHash, randomUUID} from 'node:crypto'
import dgram from 'node:dgram'
import fs from 'node:fs'
import http from 'node:http'
import net from 'node:net'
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
const only = new Set(process.argv.slice(2))
if (only.delete('all')) only.clear()
for (const group of only) {
  assert.ok(['projected', 'multiroom', 'migration', 'spatial', 'gameplay', 'seats', 'defaults', 'package', 'voting', 'transports', 'service', 'browsers'].includes(group),
    'unknown network test group ' + group)
}
const wanted = name => !only.size || only.has(name)

let seq = 0
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-proj-state-'))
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

function cli(op, args = {}, failure, flags = []) {
  const proc = spawnSync(engine, [...flags, op, '-'], {
    input: JSON.stringify({byHand: true, ...args}),
    encoding: 'utf8',
    maxBuffer: 64e6,
    cwd: root,
    env: {...process.env, ENGINE_HOME: root, ENGINE_STATE: stateDir},
  })
  if (proc.error) throw proc.error
  const data = JSON.parse(proc.stdout)
  if (op === 'session.open' && !proc.status) sessions.push(data.session)
  if (failure) {
    assert.notEqual(proc.status, 0, `${op} should have failed with ${failure}: ${proc.stdout.slice(0, 1200)}`)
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
    '@deterministic',
    'pub fn step(_state: str, input: str) -> Result<str, str> {',
    '    let ci = std.json.Cursor.new(input)',
    '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }',
    '    let x = tick.to_f64() * 0.25f64',
    '    let hx = x * 0.5f64',
    '    let score = tick * 10u64',
    '    let evs = if tick == 3u64 { "[{\\"kind\\":\\"ping\\",\\"detail\\":\\"tick3\\"}]" } else { "[]" }',
    '    .Ok("{\\"state\\":{\\"tick\\":${tick},\\"publicScore\\":${score},\\"serverOnly\\":{\\"secret\\":\\"top-secret-42\\"}},\\"actors\\":{\\"p0\\":{\\"translation\\":[${x},0,0]},\\"p1\\":{\\"translation\\":[1,0,${x}]},\\"turretBase\\":{\\"translation\\":[${hx},0,-4]},\\"turretBarrel\\":{\\"translation\\":[0,1,0]},\\"turretTip\\":{\\"translation\\":[0,0,-1]}},\\"events\\":${evs}}")',
    '}',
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

function createProjectedProject(label = 'proj', ops = projectedProjectOps()) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), `pe-proj-${label}-`))
  tempDirs.push(dir)
  const project = path.join(dir, 'game')
  cli('project.create', {path: project, template: 'blank', requestKey: `${key}/create-${label}`})
  const ctx = openSession(project, label)
  const patched = ctx.write('scene.patch', {base: ctx.revision, ops})
  const job = ctx.write('build.create', {revision: patched.revision})
  const end = ctx.read('job.wait', {job: job.id, timeoutMs: 180000})
  assert.equal(end.state, 'succeeded', JSON.stringify(end.error))
  // Copy the clean project (with sealed build, before any network.open) for standby tests.
  const standbyProject = path.join(dir, 'standby-game')
  fs.cpSync(project, standbyProject, {recursive: true})
  return {...ctx, build: end.build, playRevision: patched.revision, dir, standbyProject}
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

  // Each room serves the exact sealed public files over both transports.
  const world = fs.readFileSync(path.join(ctx.project, '.engine', 'builds', ctx.build, 'app-' + ctx.build, 'world.json'))
  for (const room of [r1, r2]) {
    const response = await fetch(new URL('world.json', room.url))
    assert.equal(response.status, 200)
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), world)
    assert.equal((await fetch(new URL('media/interface.pui', room.url))).status, 404)
    assert.equal((await fetch(new URL('scripts/game.venom', room.url))).status, 404)
  }
  assert.equal((await fetch(new URL('/world.json', r1.url))).status, 404)

  // Verify room isolation: room-1 accepts r1.joinCode and rejects r2.joinCode!
  const l1 = await sdk.LobbyClient.open(r1.joinCode, {wsUrl: r1.wsUrl})
  const l2 = await sdk.LobbyClient.open(r2.joinCode, {wsUrl: r2.wsUrl})
  assert.equal(l1.network, r1.network)
  assert.equal(l2.network, r2.network)
  await assert.rejects(() => sdk.LobbyClient.open(r2.joinCode, {wsUrl: r1.wsUrl}), /join code/i)
  const alice = await l1.claim({seat: 0, name: 'alice'})
  const transport = alice.transport
  const state = {names: new Map(), baselines: new Map()}
  const frames = []
  transport.onbinarypush = bytes => frames.push(sdk.decodeBinaryDelta(bytes, state))
  try {
    assert.deepEqual(Buffer.from(await transport.asset('world.json')), world)
    const sync = await transport.exchange({op: 'sync', handshake: alice.handshake, binaryDelta: true})
    assert.equal(sync.mode, 'projected')
    assert.ok(sync.entities.some(e => e.id === 'turretBarrel'))
    assert.ok(!JSON.stringify(sync).includes('top-secret-42'))
    const ready = await transport.exchange({op: 'ready', ready: true})
    assert.equal(ready.autoStarted, true)
    await until('room-1 projected authority ticks', () => frames.some(f => f.to >= 12))
    const doc = await (await fetch(summary.roomsUrl)).json()
    assert.ok(doc.rooms[0].tick >= 12)
    assert.equal(doc.rooms[1].tick, 0)
    const frame = frames.at(-1)
    const p0 = state.baselines.get([...state.names.entries()].find(([, name]) => name === 'p0')?.[0])
    assert.ok(p0 && Math.abs(p0.at[0] - frame.to*0.25) < 0.002, 'expected game script to move p0')
    assert.equal(doc.rooms[0].started, true)
    assert.equal(doc.rooms[1].started, false)

    // A page without a WebSocket is told what to use, and its messages are answered
    const plan = await (await fetch(new URL('transport.json', r1.url))).json()
    assert.equal(plan.transport, 'ws')
    const post = await fetch(new URL('messages', r1.url), {method: 'POST',
      headers: {'Content-Type': 'application/json', Authorization: 'Bearer ' + alice.invitation}, body: JSON.stringify({op: 'roster'})})
    assert.equal(post.status, 200)
    assert.equal((await post.json()).roster.seats[0].online, true)
    assert.equal(await upgradeStatus(r1.wsUrl, 'https://other.example'), 403)

    // Asked to stop, the server lets the match play on, but lets nobody in
    proc.stop()
    const health = new URL('/healthz', r1.url)
    await until('the drain to start', async () => (await fetch(health)).status === 503)
    const tick = frames.at(-1).to
    assert.equal(await upgradeStatus(r1.wsUrl), 503)
    await until('a second more of the match', () => frames.at(-1).to >= tick + 60)
    assert.ok(!lines.some(l => l.ended), 'the server waits for the match')
  } finally {
    transport.close()
    l1.close()
    l2.close()
  }

  // With the last player gone nothing is left to wait for
  const ended = await until('multi-room drained summary', () =>
    lines.find(l => l.ended === true && l.multiRoom === true && Array.isArray(l.rooms))
  )
  const status = await exit
  assert.equal(status.code, 0, `pe host stderr: ${stderr}`)
  assert.equal(ended.reason, 'drained')
  assert.equal(ended.rooms.length, 2)
  assert.ok(ended.rooms[0].tick >= 12)
  assert.equal(ended.rooms[1].tick, 0)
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
    lobby: true,
    datagram: true,
    ttlSeconds: 120,
  })
  const hostPid = workers().filter(pid => !beforeWorkers.has(pid))
  assert.equal(hostPid.length, 1, `expected 1 host worker, found ${JSON.stringify(hostPid)}`)
  assert.ok(host.datagram?.url?.startsWith('https://'), 'primary host advertises its port for datagrams')

  const standby = sCtx.write('network.standby', {
    host: host.wsUrl,
    token: host.standbyToken,
    transport: 'ws',
    bind: '127.0.0.1:0',
    datagram: true,
    takeoverSeconds: 2,
    ttlSeconds: 120,
  })
  assert.ok(standby.datagram?.url?.startsWith('https://'), 'standby advertises its port for datagrams')
  assert.notEqual(standby.datagram.url, host.datagram.url)

  // A page leaves a port alone whose protocol it does not know
  const page = new sdk.WebSocketTransport(host.invitations.alice, {url: host.wsUrl, datagram: {...host.datagram, protocol: 'other'}})
  assert.equal(page.datagramInfo, null)
  page.close()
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
    assert.equal(successor.datagram.protocol, standby.datagram.protocol)

    ctx.write('network.play', {network: opened.network, listener: host.listener, ticks: 3600})
    await sleep(1200)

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
    // The match goes on by itself, and the join code is still good
    const later = () => sCtx.read('network.inspect', {network: opened.network}).server.tick
    const taken = later()
    assert.ok(taken > 30, `the room had reached tick ${taken}`)
    await until('the clock of the new host', () => later() >= taken + 60)
    const lobby = await sdk.LobbyClient.open(host.joinCode, {wsUrl: standby.wsUrl})
    assert.equal(lobby.network, opened.network)
    lobby.close()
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


async function testGameplayAuthority(sdk) {
  console.log('5) Compiled authoritative gameplay, two independent lockstep replicas and a persistent input tape...')
  const ops = projectedProjectOps()
  ops.find(x => x.field === 'play').value.state = {x: 0, z: 0}
  ops.find(x => x.op === 'script.set').source = [
    '@derive(std.Json)',
    'pub struct State { pub x: f32 = 0.0f32, pub z: f32 = 0.0f32 }',
    'pub fn step(mut s: State, mut f: pe.Frame) {',
    '    s.x += f.input("moveX")',
    '    s.z += f.input("moveY")',
    '    f.set_translation("p0", [s.x, 0.0f32, s.z])',
    '}',
  ].join('\n')
  ops.push({op: 'create', id: 'ball', at: [3, 4, 0], components: {
    Driver: {visibility: 'all'},
    Body: {kind: 'dynamic', shape: {type: 'sphere', radius: 0.45}},
  }})
  const ctx = createProjectedProject('gameplay', ops)
  const opened = ctx.write('network.open', {
    build: ctx.build, mode: 'lockstep', diagnostics: 'all', seed: 177,
    seats: [{axes: ['moveX'], entities: ['p0']}, {axes: ['moveY'], entities: ['p1']}],
  })
  const {network, handshake} = opened
  const put = (op, args, error) => ctx.write('network.' + op, {network, ...args}, error)
  const get = (op, args) => ctx.read('network.' + op, {network, ...args})
  const actor = id => get('actors', {entity: id}).rows.find(e => e.entity === id).translation
  try {
    put('join', {client: 'alice', seat: 0, handshake, interest: {ids: ['ball']}})
    put('join', {client: 'bob', seat: 1, handshake})
    put('input', {client: 'alice', tick: 1, input: {moveY: 1}}, /own/)
    put('input', {client: 'bob', tick: 3, input: {moveY: -0.5}})
    put('input', {client: 'alice', tick: 1, input: {moveX: 1}})
    const first = put('advance', {ticks: 2, settle: true})
    assert.equal(first.tick, 2)
    assert.equal(first.converged, true)
    assert.deepEqual(actor('p0'), [2, 0, 0])
    put('input', {client: 'bob', tick: 10, input: {}})
    put('input', {client: 'alice', tick: 7, input: {}})
    assert.equal(put('advance', {ticks: 3}).tick, 5)
    assert.deepEqual(actor('p0'), [5, 0, -1.5])
    const done = put('advance', {ticks: 7, settle: true})
    assert.equal(done.tick, 12)
    assert.equal(done.converged, true)
    assert.equal(done.simSteps.authority, 12)
    assert.ok(done.simSteps.replicas >= 12 * 2 * 2)
    assert.deepEqual(actor('p0'), [6, 0, -3.5])
    const fallen = actor('ball')[1]
    assert.ok(fallen > 3.7 && fallen < 3.9, 'gravity must move the ball during each real physics step')
    const player = get('inspect', {client: 'alice', fields: ['/play/state/x', '/play/state/z', '/play/missing']})
    assert.equal(player.view, 'confirmed')
    assert.equal(player.world.tick, 12)
    assert.deepEqual(player.world.play.state, {x: 6, z: -3.5})
    assert.equal(player.world.play.bodies, 1)
    assert.equal(player.fields['/play/state/x'].value, 6)
    assert.equal(player.fields['/play/state/z'].value, -3.5)
    assert.equal(player.fields['/play/missing'].status, 'missing')
    const candidate = get('inspect', {client: 'bob', view: 'predicted'})
    assert.equal(candidate.world.digest, player.world.digest)
    const query = {type: 'ray', origin: [3, 6, 0], direction: [0, -1, 0], distance: 3}
    const old = get('query', {tick: 2, query})
    assert.equal(old.sampleTick, 2)
    assert.equal(old.ageTicks, 10)
    assert.equal(old.source, 'authoritative history')
    assert.equal(old.hits[0].id, 'ball')
    const omitted = cli('network.query', {session: ctx.session, network, query}, /missing_argument/)
    assert.equal(omitted.code, 'missing_argument')
    assert.deepEqual(omitted.missing, {tick: 'integer'})
    const current = get('query', {tick: done.tick, query})
    assert.equal(current.sampleTick, done.tick)
    assert.equal(current.ageTicks, 0)
    assert.equal(current.sampleDigest, player.world.digest)
    assert.ok(current.hits[0].distance > old.hits[0].distance + 0.15, 'sample the original body, not its current position')
    assert.ok(Math.abs(current.hits[0].point[1] - (fallen + 0.45)) < 0.00001)
    const poses = alpha => get('actors', {client: 'alice', view: 'replicated', alpha})
    const see = poses(0)
    assert.deepEqual(see.rows.map(r => r.entity).sort(), ['ball', 'p0'])
    assert.equal(see.sampleTick, 12)
    assert.ok(see.fromTick < see.sampleTick)
    const prior = get('query', {tick: see.fromTick, query}).hits[0].point[1] - 0.45
    const y = reply => reply.rows.find(r => r.entity === 'ball').translation[1]
    assert.ok(Math.abs(y(see) - prior) < 0.00001)
    assert.ok(Math.abs(y(poses(0.5)) - (prior + fallen) * 0.5) < 0.00001)
    assert.ok(Math.abs(y(poses(1)) - fallen) < 0.00001)
    const reject = (op, args, message) => cli('network.' + op, {session: ctx.session, network, ...args}, message)
    reject('inspect', {client: 'nobody'}, /unknown client/)
    reject('inspect', {fields: ['bad']}, /pointer/)
    reject('actors', {client: 'alice', alpha: 2}, /alpha/)
    reject('query', {tick: 13, query}, /lag/)
    // Only committed recordings are public. Inspect supports predicted views,
    // while the command validator rejects any view on a recording request.
    const predicted = reject('recording', {client: 'bob', view: 'predicted'}, /unknown_argument/)
    assert.equal(predicted.code, 'unknown_argument')
    assert.equal(predicted.field, 'view')
    assert.deepEqual(predicted.unknown, ['view'])
    assert.deepEqual(predicted.accepted, ['network', 'client', 'lossless', 'session'])
    assert.equal(get('recording', {client: 'bob'}).recording.digest, current.sampleDigest)
    const firstPage = get('actors', {limit: 1})
    const nextPage = get('actors', {limit: 1, cursor: firstPage.cursor})
    assert.equal(firstPage.rows.length, 1)
    assert.notEqual(firstPage.rows[0].entity, nextPage.rows[0].entity)
    assert.equal(get('recording', {client: 'alice'}).recording.digest, current.sampleDigest)
    const {recording, recordingText} = get('recording', {lossless: true})
    assert.deepEqual(recording, JSON.parse(recordingText))
    assert.deepEqual(recording.inputs.map(c => [c.tick, c.input]), [
      [1, {moveX: 1}], [3, {moveX: 1, moveY: -0.5}], [7, {moveY: -0.5}], [10, {}],
    ])
    const {run} = ctx.write('run.start', {revision: ctx.playRevision, seed: 177, seat: 0})
    for (const command of recording.inputs) ctx.write('run.input', {run, expectedTick: 0, command})
    ctx.write('run.step', {run, expectedTick: 0, ticks: 12})
    const direct = ctx.read('run.recording', {run}).recording
    assert.equal(recording.digest, direct.digest, 'pe.Frame/physics digest compared with a direct run')
    assert.equal(recording.integrity, direct.integrity, 'the exact same replay tape is exported')
    console.log('   OK: lockstep and direct gameplay digest', recording.digest, 'ball y', fallen)
  } finally {
    put('close', {})
  }
}

async function testSeatAuthority() {
  console.log('6) Compact seat ownership, edge detection and one-tick UI events...')
  const ops = projectedProjectOps()
  ops.find(x => x.field === 'play').value.state = {left: 0, right: 0, ui: 0, down: 0, up: 0}
  ops.find(x => x.op === 'script.set').source = [
    '@derive(std.Json)',
    'pub struct State { pub left: f32 = 0.0f32, pub right: f32 = 0.0f32, pub ui: u32 = 0u32, pub down: u32 = 0u32, pub up: u32 = 0u32 }',
    '@derive(std.Json)',
    'pub struct Click { pub seat: u32, pub code: u32 }',
    'pub fn step(mut s: State, mut f: pe.Frame) {',
    '    s.left += f.input_of(0u32, "moveX")',
    '    s.right += f.input_of(1u32, "moveX")',
    '    if f.pressed_of(1u32, "moveX") { s.down += 1u32 }',
    '    if f.released_of(1u32, "moveX") { s.up += 1u32 }',
    '    let clicks = f.ui_events<Click>()',
    '    for i in 0u64..clicks.len() { s.ui = s.ui * 100u32 + 10u32 * clicks[i].seat + clicks[i].code }',
    '}',
  ].join('\n')
  const ctx = createProjectedProject('seats', ops)
  const {network, handshake} = ctx.write('network.open', {
    build: ctx.build, mode: 'lockstep', compactInputs: true, diagnostics: 'all', seed: 90,
    seats: [{axes: ['moveX'], entities: ['p0'], ui: true}, {axes: ['moveX'], entities: ['p1'], ui: true}],
  })
  const put = (op, args, error) => ctx.write('network.' + op, {network, ...args}, error)
  try {
    for (const [seat, client] of ['left', 'right'].entries()) put('join', {client, seat, handshake})
    const rejected = (args, reason) => put('input', {client: 'left', tick: 1, ...args}, reason)
    rejected({input: {moveX: 2}}, /range/)
    rejected({input: {moveX: 'x'}}, /number/)
    rejected({input: {uiEvents: Array(33).fill({code: 2})}}, /budget/)
    rejected({input: {uiEvents: [null]}}, /object/)
    rejected({input: {}, sequence: 2}, /sequence/)
    rejected({input: {}, command: {}}, /exactly one/)
    rejected({command: {action: 'input', seat: 1, input: {}}}, /assigns seat/)
    put('input', {client: 'right', tick: 1, sequence: 1, input: {moveX: 0.5, uiEvents: [{seat: 0, code: 2}]}})
    put('input', {client: 'left', tick: 1, sequence: 1, command: {action: 'input', input: {moveX: -1, uiEvents: [{seat: 1, code: 7}]}}})
    put('input', {client: 'right', tick: 3, sequence: 2, input: {}})
    put('input', {client: 'left', tick: 5, sequence: 2, input: {}})
    assert.equal(put('advance', {ticks: 2, settle: true}).converged, true)
    assert.equal(put('advance', {ticks: 4, settle: true}).converged, true)
    const report = ctx.read('network.inspect', {network})
    assert.deepEqual(report.world.play.state, {left: -4, right: 1, ui: 712, down: 1, up: 1})
    const {recording} = ctx.read('network.recording', {network})
    assert.deepEqual(recording.inputs.map(c => c.input), [
      {v: 2, seats: {0: {moveX: -1}, 1: {moveX: 0.5}}, uiEvents: [{seat: 0, code: 7}, {seat: 1, code: 2}]},
      {v: 2, seats: {0: {moveX: -1}}},
      {v: 2, seats: {}},
    ])
    const {run} = ctx.write('run.start', {revision: ctx.playRevision, seed: 90, seat: 0})
    for (const command of recording.inputs) ctx.write('run.input', {run, expectedTick: 0, command})
    ctx.write('run.step', {run, expectedTick: 0, ticks: 6})
    assert.deepEqual(ctx.read('run.recording', {run}).recording, recording)
    console.log('   OK: authoritative UI tags, compact controls and direct replay', recording.digest)
  } finally {
    put('close', {})
  }
}

async function testDefaultOwnership(ctx) {
  console.log('7) Derive controls from a sealed build and pin them to its revision...')
  const build = ctx.build
  ctx.write('network.open', {build, seats: []}, /at least one seat|invalid_seats/)
  ctx.write('network.open', {build, seats: [{entities: ['never-built']}]}, /missing|unknown|entity|not in/)
  const next = ctx.write('scene.patch', {base: ctx.playRevision, ops: [
    {op: 'game.set', field: 'play', value: {controls: {actions: [{id: 'reload', key: 'KeyR'}]}}},
  ]})
  assert.notEqual(next.revision, ctx.playRevision)
  const opened = ctx.write('network.open', {build})
  const {network, handshake} = opened
  const put = (op, args, failure) => ctx.write('network.' + op, {network, ...args}, failure)
  try {
    const seat = {seat: 0, client: null, reservedUntil: null, axes: ['fire', 'moveX', 'moveY'], entities: [], ui: true}
    assert.deepEqual(opened.ownership, [seat])
    const joined = put('join', {client: 'solo', seat: 0, handshake})
    assert.deepEqual(joined.ownership, [{...seat, client: 'solo'}])
    put('input', {client: 'solo', tick: 1, sequence: 1, input: {reload: 1}}, /own|axis|control/)
    put('input', {client: 'solo', tick: 1, sequence: 1, input: {fire: 1, moveX: 0.5, uiEvents: [{code: 9}]}})
    put('advance', {ticks: 2, settle: true})
    const {recording} = ctx.read('network.recording', {network})
    assert.equal(recording.inputs[0].input.uiEvents[0].code, 9)
    assert.equal(recording.inputs[0].input.fire, 1)
    console.log('   OK: implicit ownership and older sealed build', recording.digest)
  } finally {
    put('close', {})
  }
}

async function testNetworkPackage(sdk) {
  console.log('8) Verify the sealed multiplayer player, typed game and every installed file...')
  const ops = projectedProjectOps()
  ops.find(x => x.field === 'play').value.state = {steps: 0, travel: 0}
  ops.find(x => x.op === 'script.set').source = [
    '@derive(std.Json)',
    'pub struct State { pub steps: u32 = 0u32, pub travel: f32 = 0.0f32 }',
    'pub fn step(mut s: State, mut f: pe.Frame) {',
    '    s.steps += 1u32',
    '    s.travel += f.input("moveX")',
    '    f.set_translation("p0", [s.steps.to_f32(), 0.0f32, 0.0f32])',
    '}',
  ].join('\n')
  const ctx = createProjectedProject('package', ops)
  const {network, handshake} = ctx.write('network.open', {build: ctx.build, seed: 17, mode: 'lockstep'})
  const put = (op, args, err) => ctx.write('network.' + op, {network, ...args}, err)
  const get = (op, args) => ctx.read('network.' + op, {network, ...args})
  const folder = 'dist/presentation'
  const destination = path.join(ctx.project, folder)
  const read = name => fs.readFileSync(path.join(destination, name))
  const sha = value => createHash('sha256').update(value).digest('hex')
  const effects = {ping: {label: 'Point', durationMs: 600}}
  const seatMenus = [['start']]
  const options = {path: folder, effects, seatMenus}
  try {
    put('export', {path: 'dist/../outside'}, /unsafe|invalid|path/)
    put('export', {path: folder, effects: {audio: {label: 'bad'}}}, /non-audio|invalid/)
    put('export', {path: folder, effects: {ping: {label: 'bad', durationMs: 67}}}, /250|invalid/)
    put('export', {path: folder, seatMenus: []}, /seat|menu/)
    assert.ok(!fs.existsSync(destination))
    const report = put('export', options)
    assert.equal(report.verified, true)
    assert.equal(report.requiresHost, true)
    assert.equal(report.build, ctx.build)
    const text = read('manifest.json')
    const manifest = JSON.parse(text)
    assert.equal(report.manifestSha256, sha(text))
    assert.equal(manifest.kind, 'local-network-game')
    assert.deepEqual(manifest.handshake, handshake)
    assert.deepEqual(manifest.seatMenus, seatMenus)
    assert.deepEqual(manifest.effects, effects)
    assert.equal(manifest.gameWasm, 'scripts/game.wasm')
    const names = Object.keys(manifest.files)
    for (const required of ['world.json', 'orders.venom', 'player.js', 'player_bg.wasm', 'scripts/game.wasm', 'interface.pui',
      'audio.mjs', 'network.mjs', 'network-session.mjs', 'network-controls.mjs', 'network-effects.mjs', 'network.css',
      'network-render.mjs', 'index.html', 'pipelines.mjs', 'THIRD-PARTY-NOTICES.txt']) assert.ok(names.includes(required), required)
    assert.ok(!names.includes('scripts/game.venom'))
    assert.ok(!text.includes(ctx.project) && !text.includes(ctx.session))
    let bytes = 0
    for (const [name, entry] of Object.entries(manifest.files)) {
      const data = read(name)
      assert.equal(name, entry.path)
      assert.equal(data.length, entry.bytes)
      assert.equal(entry.sha256, sha(data))
      bytes += entry.bytes
    }
    assert.equal(report.bytes, bytes)
    assert.equal(report.files, names.length)
    const verified = get('verify', {path: folder})
    assert.equal(verified.verified, true)
    assert.equal(verified.manifestSha256, report.manifestSha256)
    assert.equal(verified.revision, ctx.playRevision)
    const player = await import(pathToFileURL(path.join(destination, 'player.js')).href)
    player.initSync({module:read('player_bg.wasm')})
    const game = new player.Game(read('world.json').toString(), read('orders.venom'))
    try {
      game.attachGameWasm(await player.instantiateGameWasm(read(manifest.gameWasm)))
      game.reset(17, 0)
      game.advance(9)
      assert.equal(JSON.parse(game.playState()).steps, 9)
      put('advance', {ticks: 9, settle: true})
      const {recording} = get('recording', {})
      assert.equal(recording.digest, game.digest())
    } finally {
      game.free()
    }
    put('export', {...options, effects: {ping: {label: 'Different'}}}, /different|differs|conflict/)
    assert.equal(sha(read('manifest.json')), report.manifestSha256)
    const payload = read(manifest.gameWasm)
    const configPayload = Buffer.from(payload)
    payload[33] ^= 1
    fs.writeFileSync(path.join(destination, manifest.gameWasm), payload)
    cli('network.verify', {session: ctx.session, network, path: folder}, /digest|changed/)
    put('export', options, /different|differs|conflict/)
    fs.writeFileSync(path.join(destination, manifest.gameWasm), configPayload)
    put('join', {client: 'guest', seat: 0, handshake})
    const host = put('listen', {clients: ['guest'], transport: 'ws', package: folder, bind: '127.0.0.1:0', ttlSeconds: 120})
    const socket = new sdk.WebSocketTransport(host.invitations.guest, {url: host.wsUrl})
    const {default: init, ...bindings} = player
    const base = new URL(host.url)
    const request = (name, active = false) => fetch(new URL(name, base), {
      headers: active ? {Authorization: 'Bearer ' + host.invitations.guest} : {},
      signal: AbortSignal.timeout(5000),
    })
    const page = await request('')
    assert.equal(page.status, 200)
    assert.equal(sha(new Uint8Array(await page.arrayBuffer())), manifest.files['index.html'].sha256)
    const served = await request('manifest.json')
    assert.equal(served.status, 200)
    assert.equal(sha(new Uint8Array(await served.arrayBuffer())), report.manifestSha256)
    assert.equal((await request('scripts/game.venom')).status, 404)
    assert.equal((await request('startup.json')).status, 404)
    assert.equal((await request('interface.pui')).status, 404)
    assert.equal((await request('media/interface.pui')).status, 404)
    const ui = await request('media/interface.pui', true)
    assert.equal(ui.status, 200)
    assert.equal(sha(new Uint8Array(await ui.arrayBuffer())), manifest.files['interface.pui'].sha256)
    assert.equal(sha(await socket.media('interface.pui')), manifest.files['interface.pui'].sha256)
    const visitor = new sdk.WebSocketTransport(null, {url: host.wsUrl})
    try {
      await assert.rejects(() => visitor.media('interface.pui'), /unavailable/)
    } finally {
      visitor.close()
    }
    const config = {player: bindings, manifest, remoteAssets: true}
    const replica = await sdk.NetworkPeer.connect(socket, handshake, config)
    try {
      assert.equal(replica.tick, 9)
      assert.equal(replica.mode, 'lockstep')
      assert.equal(JSON.parse(replica.game.playState()).steps, 9)
      const atJoin = replica.digest
      const command = await replica.send({moveX: 0.5}, 10)
      assert.equal(command.requestedTick, 10)
      put('play', {listener: host.listener, ticks: 18})
      await until('committed script commands over the lockstep socket', () => replica.tick >= 15)
      await replica.sync()
      assert.ok(replica.reconciliation.commits >= 6)
      const change = await socket.exchange({op: 'sync', handshake, after: 9, digest: atJoin})
      assert.equal(change.commandEncoding, 'json-text')
      assert.equal(change.from, 9)
      assert.equal(change.commits[0].tick, 10)
      assert.ok(change.commits[0].commands.every(value => typeof value === 'string'))
      assert.ok(change.commits[0].commands.some(value => JSON.parse(value).id === 'net-10'))
      const recovery = await socket.exchange({op: 'sync', handshake, after: 9, digest: 'different'})
      assert.equal(recovery.rewound, true)
      assert.equal(JSON.parse(recovery.recording).digest, recovery.digest)
      const state = JSON.parse(replica.game.playState())
      assert.ok(state.steps >= 15 && state.travel === (state.steps - 9) * 0.5)
      assert.equal(replica.digest, replica.game.digest())
      assert.equal(replica.eventGap, 0)
      assert.ok(socket.counters.mediaBytes >= read('world.json').length + read('orders.venom').length + read(manifest.gameWasm).length)
      const uiPath = path.join(destination, 'interface.pui')
      const original = read('interface.pui')
      fs.writeFileSync(uiPath, Buffer.concat([original, Buffer.from([0])]))
      assert.equal((await request('media/interface.pui', true)).status, 409)
      await assert.rejects(() => socket.media('interface.pui'), /unavailable/)
      fs.writeFileSync(uiPath, original)
      assert.equal(sha(await socket.media('interface.pui')), manifest.files['interface.pui'].sha256)
    } finally {
      replica.close()
    }
    console.log('   OK: verified', names.length, 'files,', bytes, 'bytes, typed Wasm digest and tamper rejection')
  } finally {
    put('close', {})
  }
}


async function testVoterAuthority() {
  console.log('9) Multiplayer skip votes commit once per roster and replay across input formats...')
  const ops = projectedProjectOps()
  const play = ops.find(op => op.field === 'play').value
  play.controls.players = 2
  play.state = {steps: 0}
  play.sequences = {post: {version: 1, fps: [60, 1], shots: [
    {id: 'post', range: [0, 3600], tracks: {eye: [3, 2, 0], target: [0, 1, -4], fov: 40}},
  ]}}
  ops.find(op => op.op === 'script.set').source = [
    '@derive(std.Json)',
    'pub struct State { pub steps: u32 = 0u32 }',
    '@derive(std.Json)',
    'pub struct Options { pub skip: str, pub skipBy: str, pub holdInput: bool }',
    'pub fn step(mut s: State, mut f: pe.Frame) {',
    '    s.steps += 1u32',
    '    if s.steps == 1u32 { f.play_sequence("post", Options { skip: "fire", skipBy: "all", holdInput: true }) }',
    '}',
  ].join('\n')
  const ctx = createProjectedProject('voting', ops)
  for (const compactInputs of [false, true]) {
    const {network, handshake} = ctx.write('network.open', {
      build: ctx.build, mode: 'lockstep', compactInputs, diagnostics: 'all', seed: 193,
      seats: [{axes: ['fire']}, {axes: [compactInputs ? 'fire' : 'fireP2']}],
    })
    const put = (op, args) => ctx.write('network.' + op, {network, ...args})
    try {
      put('join', {client: 'right', seat: 1, handshake})
      put('join', {client: 'left', seat: 0, handshake})
      assert.equal(put('advance', {ticks: 3, settle: true}).converged, true)
      put('input', {client: 'left', tick: 4, sequence: 1, input: {fire: 1}})
      assert.equal(put('advance', {ticks: 2, settle: true}).converged, true)
      const before = ctx.read('network.recording', {network}).recording
      const votes = tape => tape.inputs.filter(row => row.id.startsWith('voters-')).map(row => [row.tick, row.input.voters])
      assert.deepEqual(votes(before), [[2, [0, 1]]])
      put('disconnect', {client: 'right'})
      const done = put('advance', {ticks: 2, settle: true})
      assert.equal(done.tick, 7)
      const {recording} = ctx.read('network.recording', {network})
      assert.deepEqual(votes(recording), [[2, [0, 1]], [6, [0]]])
      const {run} = ctx.write('run.start', {revision: ctx.playRevision, seed: 193, seat: 0})
      for (const command of recording.inputs) ctx.write('run.input', {run, expectedTick: 0, command})
      ctx.write('run.step', {run, expectedTick: 0, ticks: 7})
      const direct = ctx.read('run.recording', {run}).recording
      assert.equal(direct.digest, recording.digest)
      assert.equal(direct.integrity, recording.integrity)
    } finally {
      put('close', {})
    }
  }
  console.log('   OK: ordered voter roster, disconnect pruning and replay match in flat and compact rooms')
}

// What a server answers to a WebSocket request from a page of this origin.
function upgradeStatus(wsUrl, origin) {
  const url = new URL(wsUrl.replace(/^ws/, 'http'))
  return new Promise((resolve, reject) => {
    const request = http.get(url, {headers: {
      Connection: 'Upgrade', Upgrade: 'websocket', 'Sec-WebSocket-Version': '13',
      'Sec-WebSocket-Key': Buffer.from(randomUUID().slice(0, 16)).toString('base64'), ...(origin && {Origin: origin}),
    }})
    request.on('upgrade', (reply, socket) => { socket.destroy(); resolve(reply.statusCode) })
    request.on('response', reply => { reply.resume(); resolve(reply.statusCode) })
    request.on('error', reject)
  })
}

function askLine(port, message) {
  return new Promise((resolve, reject) => {
    const socket = net.connect(port, '127.0.0.1', () => {
      const line = JSON.stringify(message) + '\n'
      // In two parts, as a network may deliver it
      socket.write(line.slice(0, 20))
      setTimeout(() => socket.write(line.slice(20)), 60)
    })
    let text = ''
    socket.on('data', part => { text += part })
    socket.on('end', () => { try { resolve(JSON.parse(text)) } catch (error) { reject(error) } })
    socket.on('error', reject)
  })
}

// Says something to a UDP port, and gives back what it answers, or null.
function sayPlain(socket, port, bytes) {
  return new Promise(resolve => {
    const wait = setTimeout(() => { socket.off('message', heard); resolve(null) }, 700)
    const heard = part => { clearTimeout(wait); resolve(part) }
    socket.once('message', heard)
    socket.send(bytes, port, '127.0.0.1')
  })
}

async function testTransports(ctx, sdk) {
  console.log('9) A room on a relay, and the options of the other transports...')
  const seats = [{axes: ['moveX'], entities: ['p0']}, {axes: ['moveY'], entities: ['p1']}]
  const open = () => ctx.write('network.open', {build: ctx.build, mode: 'projected', snapshotTicks: 1, seats})

  const proc = startServer(['relay', '--bind', '127.0.0.1:0', '--token', 'relay-secret'])
  servers.push(proc)
  const lines = []
  readline.createInterface({input: proc.stdout}).on('line', line => { try { lines.push(JSON.parse(line)) } catch {} })
  const relay = await until('the relay', () => lines.find(l => l.ready))
  // By name, so that the host has to look it up
  const address = `ws://localhost:${new URL(relay.url).port}`

  const far = open()
  const onRelay = {network: far.network, transport: 'relay', relay: address, relayToken: 'relay-secret', lobby: true,
    maxSpectators: 1, minReady: 1, autoStartTicks: 90, publicUrl: 'https://game.example/arena/', ttlSeconds: 600}
  ctx.write('network.listen', {...onRelay, relayToken: 'wrong'}, /relay refused/)
  ctx.write('network.listen', {...onRelay, relay: 'ws://no-such-host.invalid:1'}, /cannot find the host/)
  ctx.write('network.listen', {...onRelay, bind: '0.0.0.0:0'}, /bind/)
  const host = ctx.write('network.listen', onRelay)
  assert.equal(new URL(host.wsUrl).port, new URL(relay.url).port, 'players reach the relay, not the host')
  assert.equal(host.shareUrl, `https://game.example/arena/?ws=${host.wsUrl}&code=${host.joinCode}`)
  // A relay is shared, so it says how many rooms it has, and not which
  const roomCount = async () => (await (await fetch(relay.roomsUrl)).json()).active
  assert.equal(await roomCount(), 1)

  const lobby = await sdk.LobbyClient.open(host.joinCode, {wsUrl: host.wsUrl})
  const second = await sdk.LobbyClient.open(host.joinCode, {wsUrl: host.wsUrl})
  const third = await sdk.LobbyClient.open(host.joinCode, {wsUrl: host.wsUrl})
  await assert.rejects(() => sdk.LobbyClient.open('WRONG-CODE', {wsUrl: host.wsUrl}), /join code/i)
  const watching = await second.spectate({name: 'watcher'})
  await assert.rejects(() => third.spectate({name: 'one too many'}), /[Ss]pectator/)
  const alice = await lobby.claim({seat: 0, name: 'alice'})
  const state = {names: new Map(), baselines: new Map()}
  const frames = []
  alice.transport.onbinarypush = bytes => frames.push(sdk.decodeBinaryDelta(bytes, state))
  try {
    assert.ok((await alice.transport.asset('world.json')).length > 100, 'files come through the relay')
    const sync = await alice.transport.exchange({op: 'sync', handshake: alice.handshake, binaryDelta: true})
    assert.equal(sync.mode, 'projected')
    const ready = await alice.transport.exchange({op: 'ready', ready: true})
    assert.equal(ready.autoStarted, true)
    await until('90 ticks through the relay', () => frames.some(f => f.to >= 90))
    await sleep(300)
    assert.equal(ctx.read('network.inspect', {network: far.network}).server.tick, 90, 'the clock stops at autoStartTicks')
    const p0 = state.baselines.get([...state.names.entries()].find(([, name]) => name === 'p0')?.[0])
    assert.ok(p0 && Math.abs(p0.at[0] - frames.at(-1).to * 0.25) < 0.002, 'the game moves p0')
  } finally {
    alice.transport.close()
    watching.transport.close()
    third.close()
  }
  ctx.write('network.close', {network: far.network})
  await until('the relay to forget the room', async () => await roomCount() === 0)
  proc.stop()

  const near = open()
  const direct = ctx.write('network.listen', {network: near.network, transport: 'ws', bind: '0.0.0.0:0', datagram: true,
    allowOrigins: ['https://game.example'], lobby: true})
  const {hostname, port} = new URL(direct.url)
  assert.notEqual(hostname, '0.0.0.0')
  assert.equal(new URL(direct.datagram.url).hostname, hostname)
  assert.equal(new URL(direct.datagram.url).port, port, 'datagrams come in on the number of the TCP port')
  const local = direct.wsUrl.replace(hostname, '127.0.0.1')
  assert.equal(await upgradeStatus(local), 101)
  assert.equal(await upgradeStatus(local, 'https://game.example'), 101)
  assert.equal(await upgradeStatus(local, 'https://other.example'), 403)
  ctx.write('network.close', {network: near.network})

  // Anybody can reach a UDP port, but it answers only who knows the offer, and never in plain text
  const played = open()
  ctx.write('network.join', {network: played.network, client: 'alice', seat: 0, handshake: played.handshake})
  const udp = ctx.write('network.listen', {network: played.network, transport: 'ws', datagram: true, clients: ['alice']})
  assert.equal(udp.datagram.protocol, 'pe-dtls')
  assert.equal(udp.datagram.udpFallbackPort, undefined)
  const [place, pin] = udp.datagram.player.split('#')
  assert.equal(place, new URL(udp.datagram.url).host, 'what the desktop player takes')
  assert.deepEqual(Buffer.from(pin, 'base64url'), Buffer.from(udp.datagram.certificateHashes[0], 'base64'))
  const socket = dgram.createSocket('udp4')
  try {
    const hello = Buffer.from(JSON.stringify({type: 'hello', invitation: udp.invitations.alice}))
    assert.equal(await sayPlain(socket, udp.datagram.port, hello), null)
    assert.equal(await sayPlain(socket, udp.datagram.port, Buffer.concat([Buffer.from([0xd1, 0, 0, 0, 1, 0, 1]), hello])), null)
    // A STUN check without the password of the offer
    const check = Buffer.concat([Buffer.from([0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]), Buffer.alloc(12, 7)])
    assert.equal(await sayPlain(socket, udp.datagram.port, check), null)
  } finally {
    socket.close()
  }
  ctx.write('network.close', {network: played.network})

  const quiet = open()
  ctx.write('network.join', {network: quiet.network, client: 'alice', seat: 0, handshake: quiet.handshake})
  const wrong = (options, message) => ctx.write('network.listen', {network: quiet.network, ...options}, message)
  wrong({transport: 'http', bind: '0.0.0.0:0'}, /this computer only/)
  wrong({transport: 'ws', relay: address}, /only for transport relay/)
  wrong({transport: 'ws', datagramLoss: 5}, /needs datagram/)
  wrong({transport: 'ws', lobby: true, minReady: 9, autoStartTicks: 5}, /1 to 2/)
  wrong({transport: 'ws', autoStartTicks: 5}, /lobby/)
  const message = {op: 'sync', handshake: quiet.handshake}
  const page = ctx.write('network.listen', {network: quiet.network, transport: 'http', clients: ['alice']})
  const plan = await (await fetch(new URL('transport.json', page.url))).json()
  assert.equal(plan.transport, 'http')
  const post = (key, type = 'application/json') => fetch(new URL('messages', page.url), {
    method: 'POST', headers: {'Content-Type': type, ...(key && {Authorization: 'Bearer ' + key})}, body: JSON.stringify(message)})
  const answer = await post(page.invitations.alice)
  assert.equal(answer.status, 200)
  assert.equal((await answer.json()).client, 'alice')
  assert.equal((await post('')).status, 401)
  assert.equal((await post(page.invitations.alice, 'text/plain')).status, 415)
  assert.notEqual((await post('peer_wrong')).status, 200)

  const native = ctx.write('network.listen', {network: quiet.network, transport: 'tcp-json', clients: ['alice']})
  const lineReply = await askLine(Number(new URL(native.url).port), {invitation: native.invitations.alice, message})
  assert.equal(lineReply.status, 200)
  assert.equal(lineReply.body.client, 'alice')
  ctx.write('network.close', {network: quiet.network})
  console.log(`   OK: ${frames.length} pushes through the relay, HTTP and TCP answers, and unusable options refused`)
}

// A room that is opened through the background service is the same server as any other, and outlives it.
async function testRoomOfTheService(ctx) {
  console.log('10) A room that the background service opens...')
  const address = process.platform === 'win32' ? `\\\\.\\pipe\\pe-room-${process.pid}` : path.join(ctx.dir, 'pe.sock')
  const service = startServer(['daemon', '--socket', address, '--root', ctx.dir])
  servers.push(service)
  const ended = new Promise(resolve => service.on('exit', resolve))
  let said = ''
  service.stdout.on('data', part => { said += part })
  await until('the service', () => said.includes('\n'))
  const ask = (op, args, failure) => cli(op, args, failure, ['--socket', address])
  const {session} = ask('session.open', {project: ctx.project, requestKey: `${key}/open-service`})
  const write = (op, args, failure) => ask(op, {session, requestKey: `${key}/${++seq}`, ...args}, failure)

  const opened = write('network.open', {build: ctx.build, seats: [{axes: ['moveX'], entities: ['p0']}]})
  const {network} = opened
  write('network.join', {network, client: 'alice', seat: 0, handshake: opened.handshake})
  write('network.listen', {network, clients: ['alice'], transport: 'http', bind: '0.0.0.0:0'}, /this computer only/)
  const before = new Set(workers())
  const host = write('network.listen', {network, clients: ['alice'], transport: 'ws', allowOrigins: ['https://game.example']})
  const room = workers().filter(pid => !before.has(pid))
  assert.equal(room.length, 1, 'the room has a process of its own')
  assert.equal(await upgradeStatus(host.wsUrl, 'https://game.example'), 101)
  assert.equal(await upgradeStatus(host.wsUrl, 'https://other.example'), 403)
  write('network.play', {network, listener: host.listener, ticks: 3600})
  const tick = () => ask('network.inspect', {session, network}).server.tick
  await until('the clock', () => tick() > 10)

  // A second room, closed while the service runs: nothing of it stays
  const brief = write('network.open', {build: ctx.build, seats: [{axes: ['moveX'], entities: ['p0']}]})
  write('network.listen', {network: brief.network, transport: 'ws', lobby: true})
  const [gone] = workers().filter(pid => !before.has(pid) && !room.includes(pid))
  write('network.close', {network: brief.network})
  if (process.platform !== 'win32') {
    await until('the closed room to be gone', () => spawnSync('ps', ['-o', 'stat=', '-p', String(gone)], {encoding: 'utf8'}).stdout.trim() === '')
  }

  service.stop()
  await ended
  const reached = ctx.read('network.inspect', {network}).server.tick
  await until('the room without the service', () => ctx.read('network.inspect', {network}).server.tick > reached)
  ctx.write('network.close', {network})
  console.log('   OK: its own process, its own rules about origins, and it goes on without the service')
}

// A page of the room in a real browser, which needs Playwright (docs/browser-runtime.md). PE_BROWSERS names others
// than Chromium, as in `PE_BROWSERS=chromium,firefox,webkit`.
async function testBrowsersOnThePort(ctx) {
  const {openGPU} = await import('../runtime/harness.mjs')
  for (const browserName of (process.env.PE_BROWSERS || 'chromium').split(',')) {
    console.log(`11) ${browserName} sends its inputs to the encrypted port...`)
    const browser = await openGPU({browserName})
    try {
      for (const loss of [0, 20]) {
        const opened = ctx.write('network.open', {build: ctx.build, mode: 'projected', snapshotTicks: 1,
          seats: [{axes: ['moveX'], entities: ['p0']}]})
        ctx.write('network.join', {network: opened.network, client: 'alice', seat: 0, handshake: opened.handshake})
        const host = ctx.write('network.listen', {network: opened.network, transport: 'ws', clients: ['alice'], datagram: true,
          ttlSeconds: 120, ...(loss ? {datagramLoss: loss} : {})})
        ctx.write('network.play', {network: opened.network, listener: host.listener, ticks: 3600})
        const page = await browser.newPage()
        try {
          await page.goto(new URL('transport.json', host.url).href)
          const seen = await page.evaluate(async ({host, handshake, sends}) => {
            const sdk = await import(new URL('network.mjs', host.url).href)
            const link = new sdk.WebSocketTransport(host.invitations.alice, {url: host.wsUrl, datagram: host.datagram})
            const peer = await sdk.NetworkPeer.connect(link, handshake)
            const began = performance.now()
            while (!link.counters.datagram && performance.now() - began < 8000) await new Promise(done => setTimeout(done, 10))
            const openMs = performance.now() - began
            const before = {...link.counters}
            let accepted = 0, last = 0
            for (let i = 0; i < sends; i++) {
              // Without a wish for a tick the host takes the next one, also for an input that was lost at first
              const {requestedTick} = await peer.send({moveX: 1})
              if (requestedTick <= last) throw Error(`tick ${requestedTick} after ${last}`)
              last = requestedTick
              accepted++
            }
            // The heartbeat comes once a second
            await new Promise(done => setTimeout(done, 1500))
            const counters = {...link.counters}
            peer.close()
            // The same player opens the page again, and goes on
            const again = await sdk.NetworkPeer.connect(host.invitations.alice, handshake, {wsUrl: host.wsUrl, datagram: host.datagram})
            last = (await again.send({moveX: 1})).requestedTick
            again.close()
            return {openMs, accepted, last, before, counters}
          }, {host, handshake: opened.handshake, sends: 60})
          const {counters, before} = seen
          const sent = counters.datagramsSent - before.datagramsSent
          assert.ok(counters.datagram, `the port opened: ${JSON.stringify(seen)}`)
          assert.ok(sent >= 60 && counters.datagramsReceived > before.datagramsReceived + 60 * (loss ? 0.4 : 1) - 1, JSON.stringify(seen))
          assert.ok(seen.accepted === 60 && seen.last > 60, 'every input arrives, a lost one over the socket')
          if (!loss) assert.equal(counters.datagramFallbacks, 0)
          else assert.ok(counters.datagramFallbacks > 0, 'some were lost')
          console.log(`   OK: open after ${seen.openMs.toFixed(0)} ms, ${sent} datagrams out, ${counters.datagramsReceived} back, ` +
            `${counters.datagramFallbacks} repeated on the socket, round trip ${counters.datagramRttMs?.toFixed(1)} ms (loss ${loss} %)`)
        } finally {
          await page.close()
          ctx.write('network.close', {network: opened.network})
        }
      }
    } finally {
      await browser.close()
    }
  }
}

async function main() {
  const sdk = await loadNetworkModule()
  const ctx = createProjectedProject('main')
  if (wanted('projected')) await testProjectedAndBinaryDeltas(ctx, sdk)
  if (wanted('multiroom')) await testMultiRoomPeHost(ctx, sdk)
  if (wanted('migration')) await testMigrationDatagramContinuity(ctx, sdk)
  if (wanted('spatial')) await testSpatialAudioWiring(ctx)
  if (wanted('gameplay')) await testGameplayAuthority(sdk)
  if (wanted('seats')) await testSeatAuthority()
  if (wanted('defaults')) await testDefaultOwnership(createProjectedProject('defaults'))
  if (wanted('package')) await testNetworkPackage(sdk)
  if (wanted('voting')) await testVoterAuthority()
  if (wanted('transports')) await testTransports(ctx, sdk)
  if (wanted('service')) await testRoomOfTheService(ctx)
  if (wanted('browsers')) await testBrowsersOnThePort(ctx)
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
