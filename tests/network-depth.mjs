// End-to-end room depth test. It runs real engine processes and needs no
// browser: players are the exported network client loaded in Node, or plain
// WebSocket connections that speak the peer protocol.
//
//   1) sixteen seats in one room over the WebSocket host
//   2) host migration: the host process is killed and a standby engine
//      process in a second copy of the project continues the room
//   3) closing a room ends its standby instead of triggering a takeover
//   4) the datagram transport: two players in headless Chromium play over
//      WebTransport, once on a clean path and once with 30% of all datagrams
//      dropped. This part needs Playwright and a Chromium (see README).
//   5) `engine host`, the dedicated server: it seals a build, serves a lobby
//      and plays a match to its end with no operator; it continues a room
//      unattended after a host migration and closes it once everyone left;
//      and it closes its room on SIGTERM.
import assert from 'node:assert/strict'
import {spawn, spawnSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import {fileURLToPath, pathToFileURL} from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const engine = path.resolve(process.env.ENGINE_BIN || path.join(root, 'target/release/engine'))
const key = 'netdepth/' + randomUUID()
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-depth-state-'))
const only = new Set(process.argv.slice(2))
const wanted = name => !only.size || only.has(name)

let seq = 0
const sessions = []
const tempDirs = [stateDir]
const closers = []
const servers = []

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

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
async function until(label, probe, timeoutMs = 20000, everyMs = 40) {
  const deadline = Date.now() + timeoutMs
  let last
  while (Date.now() < deadline) {
    last = await probe()
    if (last) return last
    await sleep(everyMs)
  }
  throw Error(`Timed out waiting for ${label}`)
}

// One axis per seat: sixteen seats need sixteen control fields.
const AXES = ['moveX', 'moveY', ...Array.from({length: 14}, (_, i) => `a${i}`)]

function openSession(project, label) {
  const {session, revision} = cli('session.open', {project, requestKey: `${key}/open-${label}`})
  const read = (op, args) => cli(op, {session, ...args})
  const write = (op, args, err) => cli(op, {session, requestKey: `${key}/${++seq}`, ...args}, err)
  return {session, revision, read, write, project}
}

// A scripted game whose state is the running sum of every seat's axis. Any
// input applied twice, dropped or reordered changes the sums and the digest.
function createArena() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-depth-arena-'))
  tempDirs.push(dir)
  const project = path.join(dir, 'arena')
  cli('project.create', {path: project, template: 'blank', requestKey: `${key}/create`})
  const ctx = openSession(project, 'host')
  const patched = ctx.write('scene.patch', {base: ctx.revision, ops: arenaOps()})
  const job = ctx.write('build.create', {revision: patched.revision})
  const end = ctx.read('job.wait', {job: job.id, timeoutMs: 180000})
  assert.equal(end.state, 'succeeded', JSON.stringify(end.error))
  return {...ctx, build: end.build, dir}
}

// `finishAt` ends the game at that tick.
function arenaOps(finishAt) {
  return [
    {op: 'game.set', field: 'name', value: 'Depth Arena'},
    {op: 'game.set', field: 'rules', value: 'game'},
    {op: 'terrain.configure', value: {form: 'flat', elevation: 0, water: 'dry'}},
    {
      op: 'game.set',
      field: 'play',
      value: {
        state: {sums: AXES.map(() => 0), ticks: 0},
        controls: {
          move: true,
          actions: AXES.slice(2).map((id, i) => ({id, label: `Action ${i}`, key: `Key${'FGHJKLZXCVBNMQ'[i]}`})),
        },
        ui: {title: 'Depth Arena', start: 'Play'},
      },
    },
    {op: 'create', id: 'cam', at: [0, 8, 12], components: {Camera: {target: [0, 0.8, 0], fov: 50}}},
    {
      op: 'script.set',
      id: 'game',
      source: arenaScript(finishAt),
    },
  ]
}

function arenaScript(finishAt) {
  const finish = finishAt ? `s.ticks >= ${finishAt} ? {win: true, reason: 'done'} : null` : 'null'
  return [
    `const AXES = ${JSON.stringify(AXES)}`,
    'function step(f) {',
    '  const c = f.input || {}',
    '  const s = f.state',
    '  s.ticks += 1',
    '  for (let i = 0; i < AXES.length; i++) s.sums[i] += Math.round((c[AXES[i]] || 0) * 1000)',
    `  return {state: s, actors: {}, events: [], finish: ${finish}}`,
    '}',
    'return {step}',
  ].join('\n')
}

// The peer protocol over a plain WebSocket, for clients that hold no world.
class Wire {
  #socket
  #next = 1
  #waiting = new Map()
  pushes = []
  static async open(url, invitation) {
    const wire = new Wire()
    wire.invitation = invitation
    wire.#socket = new WebSocket(url)
    await new Promise((resolve, reject) => {
      wire.#socket.addEventListener('open', resolve, {once: true})
      wire.#socket.addEventListener('error', () => reject(Error(`cannot connect to ${url}`)), {once: true})
    })
    wire.#socket.addEventListener('message', event => {
      if (typeof event.data !== 'string') return
      const frame = JSON.parse(event.data)
      if (frame.type === 'push') wire.pushes.push(frame.body)
      if (frame.type !== 'res') return
      wire.#waiting.get(frame.id)?.(frame)
      wire.#waiting.delete(frame.id)
    })
    wire.#socket.addEventListener('close', () => {
      for (const done of wire.#waiting.values()) done({status: 0, body: {message: 'connection closed'}})
      wire.#waiting.clear()
    })
    closers.push(() => wire.close())
    return wire
  }
  call(message) {
    const id = this.#next++
    if (this.#socket.readyState !== WebSocket.OPEN) return Promise.resolve({status: 0, body: {message: 'connection closed'}})
    return new Promise(resolve => {
      this.#waiting.set(id, resolve)
      this.#socket.send(JSON.stringify({type: 'req', id, invitation: this.invitation, message}))
    })
  }
  async ok(message) {
    const {status, body} = await this.call(message)
    assert.equal(status, 200, `${message.op}: ${JSON.stringify(body).slice(0, 300)}`)
    return body
  }
  close() {
    try { this.#socket.close() } catch {}
  }
}

// Engine listener processes started under this test's state directory.
function workers() {
  if (process.platform === 'darwin') {
    // ps -E appends the environment of each process this user owns.
    const listing = spawnSync('ps', ['-axEww', '-o', 'pid=,command='], {encoding: 'utf8'}).stdout || ''
    return listing.split('\n')
      .filter(line => / __network( |$)/.test(line) && ` ${line} `.includes(` ENGINE_STATE=${stateDir} `))
      .map(line => Number(line.trim().split(/\s+/)[0]))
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

async function sixteenSeats(ctx) {
  console.log('1) Sixteen seats in one room over WebSocket...')
  const seats = AXES.map(axis => ({axes: [axis]}))
  ctx.write('network.open', {build: ctx.build, seats: [...seats, {axes: ['extra']}]}, /one to 16 seats/)
  const room = ctx.write('network.open', {build: ctx.build, seed: 16, snapshotTicks: 1, seats})
  assert.equal(room.handshake.protocol, 'engine-local-v1')
  const clients = AXES.map((_, seat) => `player-${seat}`)
  for (const [seat, client] of clients.entries())
    ctx.write('network.join', {network: room.network, client, seat, handshake: room.handshake})
  const host = ctx.write('network.listen', {
    network: room.network, clients, transport: 'ws', bind: '127.0.0.1:0', ttlSeconds: 120,
  })
  assert.equal(Object.keys(host.invitations).length, 16)
  const wires = await Promise.all(clients.map(client => Wire.open(host.wsUrl, host.invitations[client])))
  const first = await Promise.all(wires.map(wire => wire.ok({op: 'sync', handshake: room.handshake})))
  assert.deepEqual(first.map(s => s.seat), AXES.map((_, seat) => seat))

  // Every seat proposes its own value for the same tick, at the same time.
  const receipts = await Promise.all(wires.map((wire, seat) =>
    wire.ok({op: 'input', sequence: 1, tick: 1, input: {[AXES[seat]]: (seat + 1) / 100}})))
  assert.ok(receipts.every(r => r.requestedTick === 1 && r.sequence === 1))
  ctx.write('network.play', {network: room.network, listener: host.listener, ticks: 30})
  const last = await until('sixteen seats at tick 30', async () => {
    const all = await Promise.all(wires.map(wire => wire.ok({op: 'sync', after: 0, handshake: room.handshake})))
    return all.every(s => s.to === 30) && all
  })
  assert.equal(new Set(last.map(s => s.digest)).size, 1, 'all sixteen replicas agree')
  assert.ok(last.every(s => s.ack === 1))
  const {fields} = ctx.read('network.inspect', {network: room.network, fields: ['/play/state/sums']})
  // Each value is held from tick 1, so thirty ticks add it thirty times.
  assert.deepEqual(fields['/play/state/sums'].value, AXES.map((_, seat) => (seat + 1) * 10 * 30))
  // Each seat received pushed ticks without asking.
  assert.ok(wires.every(wire => wire.pushes.some(p => p.to > 0)))
  ctx.write('network.close', {network: room.network})
  for (const wire of wires) wire.close()
  console.log('   sixteen replicas converged at tick 30 with one digest')
}

async function loadClient(ctx, network) {
  const rel = `dist/depth-${randomUUID().slice(0, 8)}`
  ctx.write('network.export', {network, path: rel})
  // The exported client expects a page. Node has everything else it uses.
  globalThis.location ??= {href: 'http://127.0.0.1/'}
  const module = await import(pathToFileURL(path.join(ctx.project, rel, 'network.mjs')).href)
  return {rel, ...module}
}

async function hostMigration(ctx, standby) {
  console.log('2) Host migration to a standby engine process...')
  const seats = [{axes: ['moveX']}, {axes: ['moveY']}]
  const room = ctx.write('network.open', {
    build: ctx.build, seed: 7, snapshotTicks: 1, maxPrediction: 12, graceTicks: 600, seats,
  })
  const {rel, NetworkPeer} = await loadClient(ctx, room.network)
  fs.cpSync(path.join(ctx.project, rel), path.join(standby.project, rel), {recursive: true})
  for (const [seat, client] of ['alice', 'bob'].entries())
    ctx.write('network.join', {network: room.network, client, seat, handshake: room.handshake})

  const before = workers()
  const host = ctx.write('network.listen', {
    network: room.network, clients: ['alice', 'bob'], transport: 'ws', bind: '127.0.0.1:0',
    package: rel, lobby: true, joinCode: 'DEPTH-2345', standby: true, ttlSeconds: 300,
  })
  assert.match(host.standbyToken, /^stby_[a-f0-9]{32}$/)
  const hostPid = workers().filter(pid => !before.includes(pid))

  // A standby needs the room's token and a project of its own.
  standby.write('network.standby', {host: host.wsUrl, token: 'stby_' + '0'.repeat(32), transport: 'ws', bind: '127.0.0.1:0'},
    /refused|token|invitation/i)
  ctx.write('network.standby', {host: host.wsUrl, token: host.standbyToken, transport: 'ws', bind: '127.0.0.1:0'},
    /already holds room/)
  const next = standby.write('network.standby', {
    host: host.wsUrl, token: host.standbyToken, transport: 'ws', bind: '127.0.0.1:0',
    package: rel, takeoverSeconds: 2, ttlSeconds: 300,
  })
  assert.equal(next.standby, true)
  assert.equal(next.network, room.network)
  assert.notEqual(next.wsUrl, host.wsUrl)
  assert.deepEqual(next.handshake, host.handshake)

  const connect = client => NetworkPeer.connect(host.invitations[client], host.handshake,
    {wsUrl: host.wsUrl, remoteAssets: true, migrationTimeoutMs: 30000})
  const [alice, bob] = await Promise.all([connect('alice'), connect('bob')])
  closers.push(() => alice.close(), () => bob.close())
  const moved = []
  alice.onmigrate = report => moved.push(report)

  // Players learn where the standby is from the roster, while the host lives.
  await until('the roster names the standby', async () => {
    await alice.fetchRoster()
    await bob.fetchRoster()
    return alice.successor?.wsUrl === next.wsUrl && bob.successor?.wsUrl === next.wsUrl
  })
  // A standby answers players only after it has taken over.
  const early = await Wire.open(next.wsUrl, host.invitations.alice)
  const refused = await early.call({op: 'sync', handshake: host.handshake})
  assert.equal(refused.status, 503)
  assert.equal(refused.body.standby, true)
  early.close()

  ctx.write('network.play', {network: room.network, listener: host.listener, ticks: 900})
  await alice.send({moveX: 0.5})
  await bob.send({moveY: -0.25})
  await until('play before the host leaves', () => alice.tick >= 40 && bob.tick >= 40)
  assert.equal(alice.migrations, 0)

  // The host leaves without warning.
  const lastTick = alice.tick
  // Closing the session instead would end the room on purpose, which players
  // are told with a 410 and which no standby takes over.
  assert.equal(hostPid.length, 1, `expected one listener process to kill, found ${JSON.stringify(hostPid)}`)
  process.kill(hostPid[0], 'SIGKILL')
  const left = Date.now()
  // Input given during the outage waits for the new authority.
  const during = alice.send({moveX: -1})

  await until('both players on the standby', () => alice.migrations === 1 && bob.migrations === 1, 30000)
  const receipt = await during
  console.log(`   players moved ${Date.now() - left} ms after the host died, at tick ${alice.tick} (host reached ${lastTick})`)
  assert.equal(moved.length, 1)
  assert.equal(moved[0].host, next.wsUrl)
  assert.ok(Number.isSafeInteger(receipt.requestedTick))
  assert.equal(alice.lostInputs, 0)

  // The clock interval the old host was running continues to its target.
  await until('the room keeps ticking', () => alice.tick > lastTick + 30 && bob.tick > lastTick + 30)
  await bob.send({moveY: 1})
  const final = await until('the interval ends on the standby', async () => {
    const [a, b] = [await alice.sync(), await bob.sync()]
    return a.tick === 900 && b.tick === 900 && a.pending === 0 && b.pending === 0 && [a, b]
  }, 30000)
  assert.equal(final[0].digest, final[1].digest)
  assert.equal(final[0].corrections, 0, 'no replica had to be corrected across the takeover')

  // The standby's project now owns the room, with the whole journal.
  const adopted = standby.read('network.inspect', {network: room.network, fields: ['/play/state/ticks', '/play/state/sums']})
  assert.equal(adopted.tick, 900)
  assert.equal(adopted.fields['/play/state/ticks'].value, 900)
  const state = adopted.fields['/play/state/sums'].value
  assert.equal(standby.read('network.compare', {network: room.network}).converged, true)

  // It is a full host: its own clock, the same join code, a new standby token.
  assert.match(next.standbyToken, /^stby_[a-f0-9]{32}$/)
  standby.write('network.play', {network: room.network, listener: next.listener, ticks: 60})
  await until('play under the new host', () => alice.tick === 960 && bob.tick === 960)
  assert.equal(alice.digest, bob.digest)
  const lobby = await Wire.open(next.wsUrl, '')
  const info = await lobby.ok({op: 'lobby_info', code: 'DEPTH-2345'})
  assert.equal(info.network, room.network)
  assert.deepEqual(info.roster.seats.map(s => s.client), ['alice', 'bob'])
  lobby.close()
  // An invitation the old host never issued is still worthless here.
  const stranger = await Wire.open(next.wsUrl, 'peer_' + '0'.repeat(32))
  assert.notEqual((await stranger.call({op: 'sync', handshake: host.handshake})).status, 200)
  stranger.close()

  standby.write('network.close', {network: room.network})
  alice.close()
  bob.close()
  return state
}

async function closingEndsTheStandby(ctx, standby) {
  console.log('3) Closing a room ends its standby...')
  const room = ctx.write('network.open', {build: ctx.build, seats: [{axes: ['moveX']}]})
  ctx.write('network.join', {network: room.network, client: 'solo', seat: 0, handshake: room.handshake})
  const host = ctx.write('network.listen', {
    network: room.network, clients: ['solo'], transport: 'ws', bind: '127.0.0.1:0', standby: true, ttlSeconds: 120,
  })
  const next = standby.write('network.standby', {
    host: host.wsUrl, token: host.standbyToken, transport: 'ws', bind: '127.0.0.1:0', takeoverSeconds: 2,
  })
  const probe = await Wire.open(next.wsUrl, host.invitations.solo)
  assert.equal((await probe.call({op: 'sync', handshake: host.handshake})).status, 503)
  ctx.write('network.close', {network: room.network})
  // Well past the takeover window the standby has gone and holds no room.
  await sleep(4000)
  await assert.rejects(Wire.open(next.wsUrl, host.invitations.solo), /cannot connect/)
  cli('network.inspect', {session: standby.session, network: room.network}, /unknown network|open a local multiplayer room first/)
  probe.close()
}

async function datagrams(ctx, browser, loss) {
  const seats = [{axes: ['moveX']}, {axes: ['moveY']}]
  const room = ctx.write('network.open', {build: ctx.build, seed: 9, snapshotTicks: 1, maxPrediction: 12, seats})
  const rel = `dist/depth-${randomUUID().slice(0, 8)}`
  ctx.write('network.export', {network: room.network, path: rel})
  for (const [seat, client] of ['alice', 'bob'].entries())
    ctx.write('network.join', {network: room.network, client, seat, handshake: room.handshake})
  ctx.write('network.listen', {network: room.network, clients: ['alice', 'bob'], transport: 'relay',
    relay: 'ws://127.0.0.1:9/', datagram: true}, /datagram needs the ws transport/)
  const host = ctx.write('network.listen', {
    network: room.network, clients: ['alice', 'bob'], transport: 'ws', bind: '127.0.0.1:0',
    package: rel, datagram: true, ...(loss ? {datagramLoss: loss} : {}), ttlSeconds: 120,
  })
  assert.match(host.datagram.url, /^https:\/\/127\.0\.0\.1:\d+\/.+\/wt$/)
  assert.equal(host.datagram.certificateHashes.length, 1)

  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  try {
    // Any same-origin document will do: the page only imports the client.
    await page.goto(host.url + 'transport.json')
    const opened = await page.evaluate(async ({invitations, handshake}) => {
      const info = await (await fetch('./transport.json')).json()
      const {NetworkPeer} = await import('./network.mjs')
      const connect = key => NetworkPeer.connect(key, handshake,
        {transport: 'ws', wsUrl: './ws', datagram: info.datagram, remoteAssets: true})
      const [alice, bob] = await Promise.all([connect(invitations.alice), connect(invitations.bob)])
      globalThis.peers = {alice, bob}
      const end = performance.now() + 10000
      while (performance.now() < end && !(alice.traffic.datagram && bob.traffic.datagram))
        await new Promise(resolve => setTimeout(resolve, 25))
      return {offered: info.datagram, alice: alice.traffic, bob: bob.traffic}
    }, {invitations: host.invitations, handshake: host.handshake})
    assert.deepEqual(opened.offered, host.datagram)
    assert.ok(opened.alice.datagram && opened.bob.datagram,
      `both players hold a datagram session: ${JSON.stringify(opened.alice)}`)

    ctx.write('network.play', {network: room.network, listener: host.listener, ticks: 480})
    const played = await page.evaluate(async () => {
      const {alice, bob} = globalThis.peers
      const end = performance.now() + 30000
      let sent = 0
      while ((alice.tick < 480 || bob.tick < 480 || sent < 40) && performance.now() < end) {
        if (sent < 40) {
          await Promise.all([alice.send({moveX: (sent % 5) / 10}), bob.send({moveY: -(sent % 3) / 10})])
          sent++
        }
        await new Promise(resolve => setTimeout(resolve, 20))
      }
      const [a, b] = [await alice.sync(), await bob.sync()]
      return {sent, a, b}
    })
    const {sent, a, b} = played
    assert.equal(sent, 40)
    assert.deepEqual([a.tick, b.tick], [480, 480])
    assert.equal(a.digest, b.digest)
    // Every input was applied exactly once, whichever path carried it and
    // however many copies arrived.
    assert.deepEqual([a.ack, b.ack, a.pending, b.pending], [40, 40, 0, 0])
    for (const traffic of [a.traffic, b.traffic]) {
      assert.ok(traffic.datagramsSent >= 40, JSON.stringify(traffic))
      assert.ok(traffic.datagramPushes > 0, JSON.stringify(traffic))
    }
    const fallbacks = a.traffic.datagramFallbacks + b.traffic.datagramFallbacks
    if (loss) assert.ok(fallbacks > 0, 'lost input datagrams were sent again on the socket')
    else assert.ok(fallbacks < 40, `a clean path answers most input by datagram (${fallbacks} of 80 fell back)`)
    assert.deepEqual(errors, [])

    // The journal replays to the same world: this command reloads the room
    // from it and checks the digest. Its sums hold every input once.
    const server = ctx.read('network.inspect', {network: room.network, fields: ['/play/state/ticks']})
    assert.equal(server.tick, 480)
    assert.equal(server.fields['/play/state/ticks'].value, 480)
    assert.equal(ctx.read('network.compare', {network: room.network}).converged, true)
    console.log(`   ${loss}% loss: tick 480, one digest, ${a.traffic.datagramPushes + b.traffic.datagramPushes} pushes by datagram, ` +
      `${fallbacks} of 80 inputs repeated on the socket, ${a.corrections + b.corrections} corrections`)
  } finally {
    await page.close().catch(() => {})
    ctx.write('network.close', {network: room.network})
  }
}

async function datagramTransport(ctx) {
  console.log('4) Datagram transport over WebTransport in Chromium...')
  const {openGPU} = await import('./harness.mjs')
  const browser = await openGPU()
  try {
    await datagrams(ctx, browser, 0)
    await datagrams(ctx, browser, 30)
  } finally {
    await browser.close().catch(() => {})
  }
}

// `engine host` as a child process. Its first stdout line says where the
// room is and its last how it ended.
function startServer(project, args) {
  const child = spawn(engine, ['host', '--project', project, '--bind', '127.0.0.1:0', ...args], {
    cwd: root,
    env: {...process.env, ENGINE_HOME: root, ENGINE_STATE: stateDir},
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  servers.push(child)
  const lines = []
  let stderr = ''
  readline.createInterface({input: child.stdout}).on('line', line => lines.push(JSON.parse(line)))
  child.stderr.on('data', chunk => { stderr += chunk })
  const exited = new Promise(resolve => child.on('exit', (code, signal) => resolve({code, signal})))
  const ready = () => until('the dedicated server is ready', () => {
    // A failure is one JSON line too, with a message.
    if (lines.length && lines[0].ready !== true) throw Error(`engine host failed: ${JSON.stringify(lines[0])} ${stderr}`)
    if (lines.length) return lines[0]
    if (child.exitCode !== null) throw Error(`engine host exited ${child.exitCode}: ${stderr}`)
  }, 300000)
  const ended = async (timeoutMs = 30000) => {
    const timer = sleep(timeoutMs).then(() => { throw Error(`engine host did not end: ${stderr}`) })
    const {code, signal} = await Promise.race([exited, timer])
    assert.equal(code, 0, `engine host exited ${code ?? signal}: ${stderr}`)
    assert.equal(lines.length, 2, stderr)
    return lines[1]
  }
  return {child, ready, ended}
}

function writeRoom(dir, room) {
  const file = path.join(dir, `room-${randomUUID().slice(0, 8)}.json`)
  fs.writeFileSync(file, JSON.stringify(room))
  return file
}

// Claim a seat with the join code on a plain socket and mark it ready. The
// returned socket holds the seat's push subscription, so the seat counts as
// online until it is closed.
async function claimReady(wsUrl, code, handshake, seat) {
  const lobby = await Wire.open(wsUrl, 'lobby')
  const claimed = await lobby.ok({op: 'lobby_claim', code, handshake, seat, name: `Seat ${seat}`})
  lobby.close()
  const player = await Wire.open(wsUrl, claimed.invitation)
  await player.ok({op: 'sync', handshake})
  const ready = await player.ok({op: 'ready', ready: true})
  return {player, invitation: claimed.invitation, ready}
}

async function dedicatedServer(ctx, standby, project) {
  console.log('5) A dedicated server with no window and no operator...')
  // A copy of the arena whose game ends by itself at tick 240. The server
  // seals the project's checked-out revision, so the change goes to main.
  const edit = cli('session.open', {project, branch: 'main', requestKey: `${key}/open-dedicated`})
  cli('scene.patch', {session: edit.session, base: edit.revision, requestKey: `${key}/finish`, ops: arenaOps(240)})
  cli('session.close', {session: edit.session, requestKey: `${key}/close-dedicated`})
  const seats = [{axes: ['moveX']}, {axes: ['moveY']}]

  // a) It seals a build, exports the page, serves the lobby, and starts the
  //    match when both players are ready. Short clock intervals show that
  //    the server grants the next one by itself until the game is over.
  const roomFile = writeRoom(ctx.dir, {seed: 5, snapshotTicks: 1, maxPrediction: 12, seats})
  const first = startServer(project, [
    '--room', roomFile, '--join-code', 'DEDI-2345', '--interval-ticks', '60',
    '--empty-seconds', '5', '--linger-seconds', '3', '--ttl-seconds', '300',
  ])
  const ready = await first.ready()
  assert.equal(ready.dedicated, true)
  assert.equal(ready.lobby, true)
  assert.equal(ready.joinCode, 'DEDI-2345')
  assert.equal(ready.invitations, undefined, 'a dedicated server holds no seat')
  assert.equal(ready.playable, true)
  assert.match(ready.package, /^dist\/host-/)
  assert.equal(ready.autoStartTicks, 60)
  assert.ok(fs.existsSync(path.join(project, ready.package, 'network.mjs')))
  // The server answers the page and its transport description over HTTP.
  const described = await (await fetch(new URL('transport.json', ready.url))).json()
  assert.equal(described.lobby, true)
  assert.equal(JSON.stringify(described).includes('DEDI-2345'), false, 'transport.json never shows the join code')

  globalThis.location ??= {href: 'http://127.0.0.1/'}
  const {LobbyClient, NetworkPeer} =
    await import(pathToFileURL(path.join(project, ready.package, 'network.mjs')).href)
  const lobbies = await Promise.all([0, 1].map(() => LobbyClient.open('dedi-2345', {wsUrl: ready.wsUrl})))
  assert.deepEqual(lobbies[0].roster.dedicated, {emptySeconds: 5, lingerSeconds: 3})
  const claims = await Promise.all(lobbies.map((lobby, seat) => lobby.claim({seat, name: ['Ann', 'Ben'][seat]})))
  const peers = await Promise.all(claims.map(claim =>
    NetworkPeer.connect(claim.transport, ready.handshake, {remoteAssets: true})))
  closers.push(...peers.map(peer => () => peer.close()))
  await Promise.all(peers.map(peer => peer.setReady(true)))
  await peers[0].send({moveX: 0.5})
  await peers[1].send({moveY: -0.25})
  const last = await until('the match plays to its end', async () => {
    const all = await Promise.all(peers.map(peer => peer.sync()))
    return all.every(s => s.tick === 240 && s.pending === 0) && all
  }, 60000)
  assert.equal(last[0].digest, last[1].digest)
  assert.ok(peers.every(peer => peer.confirmedEnded))
  const end = await first.ended()
  assert.deepEqual([end.ended, end.reason, end.tick, end.network], [true, 'ended', 240, ready.network])
  assert.equal(end.result.reason, 'done')
  assert.equal(fs.existsSync(path.join(project, ready.package)), false, 'the page is removed again')
  for (const peer of peers) peer.close()
  console.log(`   four 60-tick intervals in a row, game over at tick ${end.tick}, room closed as "${end.reason}"`)

  // b) With a standby, the room stays unattended after a host migration: the
  //    standby grants the next intervals and closes the room once it is empty.
  //    This server uses the arena build the standby's project also holds.
  const shared = writeRoom(ctx.dir, {seed: 6, snapshotTicks: 1, seats})
  const second = startServer(ctx.project, [
    '--build', ctx.build, '--room', shared, '--join-code', 'MOVE-2345', '--no-page', '--standby',
    '--min-ready', '1', '--interval-ticks', '60', '--empty-seconds', '10', '--ttl-seconds', '300',
  ])
  const host = await second.ready()
  assert.equal(host.playable, false)
  assert.match(host.standbyToken, /^stby_[a-f0-9]{32}$/)
  const next = standby.write('network.standby', {
    host: host.wsUrl, token: host.standbyToken, transport: 'ws', bind: '127.0.0.1:0', takeoverSeconds: 2, ttlSeconds: 300,
  })
  const solo = await claimReady(host.wsUrl, 'MOVE-2345', host.handshake, 0)
  assert.ok(['queued', 'running'].includes(solo.ready.clock.state), 'one ready player of the --min-ready 1 starts the match')
  await until('the room passes its first interval', async () => (await solo.player.ok({op: 'sync', after: 0, handshake: host.handshake})).to > 70)
  second.child.kill('SIGKILL')
  const {invitation} = solo
  solo.player.close()
  const moved = await until('the player is back on the standby', async () => {
    const wire = await Wire.open(next.wsUrl, invitation)
    const reply = await wire.call({op: 'sync', handshake: host.handshake})
    if (reply.status === 200) return wire
    wire.close()
  }, 30000, 250)
  const tickAt = () => standby.read('network.inspect', {network: host.network}).tick
  const promoted = tickAt()
  // Past the interval that was running when the host died: the standby
  // granted the next ones by itself.
  await until('the standby keeps the clock running', () => tickAt() >= Math.ceil((promoted + 1) / 60) * 60 + 60, 30000, 200)
  moved.close()
  const left = Date.now()
  await until('the standby closes the empty room',
    () => standby.read('network.inspect', {network: host.network}).closed === true, 40000, 500)
  const waited = Date.now() - left
  assert.ok(waited >= 9000, `the room closed ${waited} ms after the last player left`)
  console.log(`   the standby took over at tick ${promoted}, kept granting intervals and closed the room ${waited} ms after the last player left`)

  // c) SIGTERM closes the room, so players are told, and the process ends.
  const third = startServer(ctx.project, ['--build', ctx.build, '--room', shared, '--no-page'])
  const stopping = await third.ready()
  const watcher = await Wire.open(stopping.wsUrl, 'lobby')
  assert.equal((await watcher.ok({op: 'lobby_info', code: stopping.joinCode})).ended, false)
  third.child.kill('SIGTERM')
  const stopped = await third.ended()
  assert.deepEqual([stopped.reason, stopped.tick], ['closed', 0])
  assert.notEqual((await watcher.call({op: 'lobby_info', code: stopping.joinCode})).status, 200)
  watcher.close()
  console.log('   SIGTERM closed the room and ended the process')
}

try {
  const ctx = createArena()
  // A second machine holds the same project and so the same sealed build.
  // Copy it before any room exists: a room lives in one project at a time.
  const twin = path.join(ctx.dir, 'standby')
  fs.cpSync(ctx.project, twin, {recursive: true})
  const standby = openSession(twin, 'standby')
  // A third copy for the dedicated server, which changes its game.
  const server = path.join(ctx.dir, 'server')
  fs.cpSync(ctx.project, server, {recursive: true})
  if (wanted('seats')) await sixteenSeats(ctx)
  if (wanted('migration')) await hostMigration(ctx, standby)
  if (wanted('close')) await closingEndsTheStandby(ctx, standby)
  if (wanted('datagram')) await datagramTransport(ctx)
  if (wanted('dedicated')) await dedicatedServer(ctx, standby, server)
  console.log('ALL ROOM DEPTH TESTS PASSED.')
} finally {
  for (const close of closers) {
    try { close() } catch {}
  }
  for (const child of servers) {
    try { child.kill('SIGKILL') } catch {}
  }
  for (const s of sessions) {
    try { cli('session.close', {session: s, requestKey: `${key}/close-${++seq}`}) } catch {}
  }
  for (const pid of workers()) {
    try { process.kill(pid, 'SIGTERM') } catch {}
  }
  for (const dir of tempDirs) {
    try { fs.rmSync(dir, {recursive: true, force: true}) } catch {}
  }
}
