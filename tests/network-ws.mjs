// End-to-end WebSocket (direct LAN) and Room Relay multiplayer integration test.
// Verifies server-pushed ticks, binary WebSocket media, RTT pings, reconnect
// key rotation, token enforcement, and cross-origin SecureContext WebGPU play.
import assert from 'node:assert/strict'
import {spawn, spawnSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import fs from 'node:fs'
import http from 'node:http'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import {fileURLToPath} from 'node:url'
import {openGPU} from './harness.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const engine = path.resolve(process.env.ENGINE_BIN || path.join(root, 'target/release/engine'))
const key = 'netws/' + randomUUID()
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-ws-state-'))

let seq = 0
const sessions = []
const tempDirs = [stateDir]
const servers = []
const children = []

function cli(op, args = {}, failure) {
  const proc = spawnSync(engine, [op, '-'], {
    input: JSON.stringify(args),
    encoding: 'utf8',
    maxBuffer: 16e6,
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

function createMultiplayerArena() {
  const project = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'pe-ws-arena-')), 'arena')
  tempDirs.push(path.dirname(project))
  cli('project.create', {path: project, template: 'blank', requestKey: `${key}/create`})
  const {session, revision} = cli('session.open', {project, requestKey: `${key}/open`})
  const read = (op, args) => cli(op, {session, ...args})
  const write = (op, args, err) => cli(op, {session, requestKey: `${key}/${++seq}`, ...args}, err)

  const patched = write('scene.patch', {
    base: revision,
    ops: [
      {op: 'game.set', field: 'name', value: 'Cross-Machine Relay Arena'},
      {op: 'game.set', field: 'rules', value: 'game'},
      {op: 'terrain.configure', value: {form: 'flat', elevation: 0, water: 'dry'}},
      {
        op: 'game.set',
        field: 'play',
        value: {
          state: {px: -2, pz: 0, sx: 2, sz: 0, pulses: 0, score: 0},
          controls: {
            move: true,
            actions: [
              {id: 'fire', label: 'Pulse', key: 'Space'},
              {id: 'track', label: 'Boost', key: 'KeyF'},
            ],
          },
          ui: {title: 'Relay Arena', start: 'Play'},
        },
      },
      {
        op: 'create',
        id: 'cam',
        at: [0, 8, 12],
        components: {Camera: {target: [0, 0.8, 0], fov: 50}},
      },
      {
        op: 'create',
        id: 'pilot',
        at: [-2, 0.75, 0],
        components: {
          Body: {kind: 'kinematic', shape: {type: 'box', halfExtents: [0.6, 0.75, 0.6]}},
          Visual: {kind: 'box', size: [1.2, 1.5, 1.2], color: '#38bdf8'},
        },
      },
      {
        op: 'create',
        id: 'systems',
        at: [2, 0.75, 0],
        components: {
          Body: {kind: 'kinematic', shape: {type: 'sphere', radius: 0.65}},
          Visual: {kind: 'sphere', size: [1.3, 1.3, 1.3], color: '#fb923c', segments: 24},
        },
      },
      {
        op: 'create',
        id: 'beacon',
        at: [0, 1.2, -3],
        components: {Visual: {kind: 'box', size: [1.0, 2.4, 1.0], color: '#a3e635'}},
      },
      {
        op: 'script.set',
        id: 'game',
        source: [
          'function step(f) {',
          '  const c = f.input || {}',
          '  const s = f.state',
          '  s.px = Math.max(-8, Math.min(8, s.px + (c.moveX || 0) * 0.12))',
          '  s.pz = Math.max(-8, Math.min(8, s.pz + (c.moveY || 0) * 0.12))',
          '  const events = []',
          '  if (c.fire > 0.5) {',
          '    s.pulses += 1',
          '    s.score += 10',
          '    s.sz = Math.max(-6, s.sz - 0.08)',
          '    events.push({kind: "pulse", detail: {score: s.score}})',
          '  }',
          '  if (c.track > 0.5) {',
          '    s.sx = Math.min(8, s.sx + 0.09)',
          '  }',
          '  return {',
          '    state: s,',
          '    actors: {',
          '      pilot: {translation: [s.px, 0.75, s.pz]},',
          '      systems: {translation: [s.sx, 0.75, s.sz]}',
          '    },',
          '    events',
          '  }',
          '}',
          'return {step}',
        ].join('\n'),
      },
    ],
  })
  const job = write('build.create', {revision: patched.revision})
  const end = read('job.wait', {job: job.id, timeoutMs: 180000})
  assert.equal(end.state, 'succeeded', JSON.stringify(end.error))
  return {session, build: end.build, read, write, project}
}

function mimeFor(file) {
  if (file.endsWith('.html')) return 'text/html; charset=utf-8'
  if (file.endsWith('.js') || file.endsWith('.mjs')) return 'text/javascript; charset=utf-8'
  if (file.endsWith('.css')) return 'text/css; charset=utf-8'
  if (file.endsWith('.json')) return 'application/json'
  if (file.endsWith('.wasm')) return 'application/wasm'
  if (file.endsWith('.wav')) return 'audio/wav'
  return 'application/octet-stream'
}

function serveStaticLocal(dir) {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      const clean = (req.url || '/').split('?')[0]
      const rel = clean === '/' ? 'index.html' : clean.replace(/^\/+/, '')
      const full = path.resolve(dir, rel)
      if (!full.startsWith(path.resolve(dir))) {
        res.writeHead(403).end()
        return
      }
      if (!fs.existsSync(full) || !fs.statSync(full).isFile()) {
        res.writeHead(404).end()
        return
      }
      res.writeHead(200, {
        'Content-Type': mimeFor(full),
        'Cache-Control': 'no-store',
      })
      fs.createReadStream(full).pipe(res)
    })
    server.on('error', reject)
    server.listen(0, '127.0.0.1', () => {
      servers.push(server)
      const addr = server.address()
      resolve(`http://127.0.0.1:${addr.port}/`)
    })
  })
}

async function startRelay(extraArgs = []) {
  const proc = spawn(engine, ['relay', '--bind', '127.0.0.1:0', ...extraArgs], {
    cwd: root,
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  children.push(proc)
  const rl = readline.createInterface({input: proc.stdout})
  const line = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error('relay startup timed out')), 10000)
    rl.once('line', text => {
      clearTimeout(timer)
      resolve(text)
    })
    proc.once('exit', code => {
      clearTimeout(timer)
      reject(Error(`relay exited early with code ${code}`))
    })
  })
  rl.close()
  const info = JSON.parse(line)
  assert.equal(info.ready, true)
  return {proc, info}
}

const inspectPage = page => page.evaluate(async () => (await import('./network-session.mjs')).inspect())

async function waitForInspect(page, predicate, label, timeoutMs = 25000) {
  const deadline = Date.now() + timeoutMs
  let last = null
  while (Date.now() < deadline) {
    last = await inspectPage(page)
    if (predicate(last)) return last
    await new Promise(r => setTimeout(r, 40))
  }
  throw Error(`Timed out waiting for ${label}: ${JSON.stringify(last)}`)
}

async function waitForPhase(page, phase, timeoutMs = 25000) {
  await page.waitForFunction(
    expected => document.body.dataset.phase === expected,
    phase,
    {timeout: timeoutMs},
  )
}

async function joinPackagedPage(browser, url, invitation) {
  const context = await browser.newContext({viewport: {width: 800, height: 496}})
  const page = await context.newPage()
  const pageErrors = []
  page.on('pageerror', err => pageErrors.push(err.message))
  await page.goto(url, {waitUntil: 'domcontentloaded'})
  await waitForPhase(page, 'join')
  await page.fill('#invitation', invitation)
  await page.click('#join')
  await waitForPhase(page, 'playing', 35000)
  await waitForInspect(page, s => s.frames >= 2, 'frames >= 2', 25000)
  return {context, page, pageErrors}
}

const seats = [
  {axes: ['moveX', 'moveY'], entities: ['pilot']},
  {axes: ['track', 'fire'], entities: ['systems']},
]

async function testDirectWebSocket(browser, ctx) {
  console.log('1) Direct WebSocket transport (transport: "ws") with server-pushed ticks + reconnect...')
  const {network, handshake} = ctx.write('network.open', {
    build: ctx.build,
    seed: 55,
    snapshotTicks: 2,
    maxPrediction: 12,
    graceTicks: 300,
    seats,
  })
  ctx.write('network.join', {network, client: 'pilot', seat: 0, handshake})
  ctx.write('network.join', {network, client: 'systems', seat: 1, handshake})
  const relPkg = `dist/ws-direct-${randomUUID().slice(0, 8)}`
  tempDirs.push(path.join(ctx.project, relPkg))
  const exported = ctx.write('network.export', {network, path: relPkg})
  assert.equal(exported.verified, true)

  const hosted = ctx.write('network.listen', {
    network,
    clients: ['pilot', 'systems'],
    transport: 'ws',
    bind: '127.0.0.1:0',
    package: relPkg,
    ttlSeconds: 180,
  })
  assert.equal(hosted.transport, 'ws-reliable')
  assert.match(hosted.wsUrl, /^ws:\/\/127\.0\.0\.1:\d+\/loopback_[a-f0-9]+\/ws$/)

  // Verify transport.json advertises WebSocket + push without altering manifest.json.
  const tRes = await fetch(new URL('transport.json', hosted.url))
  assert.equal(tRes.status, 200)
  const tJson = await tRes.json()
  assert.equal(tJson.transport, 'ws')
  assert.equal(tJson.push, true)

  const p1 = await joinPackagedPage(browser, hosted.url, hosted.invitations.pilot)
  const p2 = await joinPackagedPage(browser, hosted.url, hosted.invitations.systems)

  const init1 = await inspectPage(p1.page)
  const init2 = await inspectPage(p2.page)
  assert.equal(init1.pushEnabled, true)
  assert.equal(init2.pushEnabled, true)
  assert.equal(init1.transport, 'ws')
  assert.equal(init2.transport, 'ws')

  // Start real-time 60 Hz paced play; send live inputs from both browser peers!
  ctx.write('network.play', {network, listener: hosted.listener, ticks: 90})
  await p1.page.keyboard.down('KeyD')
  await p2.page.keyboard.down('Space')
  await new Promise(r => setTimeout(r, 450))
  await p1.page.keyboard.up('KeyD')
  await p2.page.keyboard.up('Space')

  // Wait for server clock to finish and server pushes to converge both peers!
  for (const peer of [p1, p2]) {
    await waitForInspect(
      peer.page,
      s => s.tick >= 90 && s.clock?.state === 'finished',
      'tick >= 90 and clock finished',
      15000,
    )
  }
  const mid1 = await inspectPage(p1.page)
  const mid2 = await inspectPage(p2.page)
  if (mid1.phase !== 'playing' || mid2.phase !== 'playing') {
    throw Error(`Unexpected phase before disconnect: p1=${JSON.stringify({phase: mid1.phase, failure: mid1.failure, errors: mid1.errors})} p2=${JSON.stringify({phase: mid2.phase, failure: mid2.failure, errors: mid2.errors})}`)
  }

  // Exercise disconnect & reconnect (credential rotation + resumed pushes!) on peer 2.
  await p2.page.click('#session')
  await p2.page.click('#disconnect')
  await waitForPhase(p2.page, 'reserved')
  ctx.write('network.advance', {network, ticks: 18, settle: true})
  await p2.page.click('#reconnect')
  await waitForPhase(p2.page, 'playing')

  // Advance another batch via real-time play to prove pushes resumed after key rotation!
  ctx.write('network.play', {network, listener: hosted.listener, ticks: 30})
  for (const peer of [p1, p2]) {
    await waitForInspect(
      peer.page,
      s => s.tick >= 138 && s.clock?.state === 'finished',
      'tick >= 138 after reconnect',
      15000,
    )
  }

  const final1 = await inspectPage(p1.page)
  const final2 = await inspectPage(p2.page)
  const server = ctx.read('network.inspect', {network})

  assert.equal(final1.tick, 138)
  assert.equal(final2.tick, 138)
  assert.equal(server.tick, 138)
  assert.equal(final1.digest, server.server.digest)
  assert.equal(final2.digest, server.server.digest)
  assert.equal(final2.generation, 2)
  assert(final1.traffic.pushes > 0, `expected server pushes on p1, got ${JSON.stringify(final1.traffic)}`)
  assert(final2.traffic.pushes > 0, `expected server pushes on p2, got ${JSON.stringify(final2.traffic)}`)
  assert(final1.traffic.rttMs !== null && final1.traffic.rttMs >= 0, 'expected live RTT measurement')
  assert(final1.receipts > 0 && final2.receipts > 0, 'expected real keyboard inputs submitted')
  assert(server.world.play.state.px > -1.0, `expected pilot moved by KeyD, got px=${server.world.play.state.px}`)
  assert(server.world.play.state.pulses > 0, `expected systems fired pulses via Space, got ${server.world.play.state.pulses}`)
  assert.deepEqual(p1.pageErrors, [])
  assert.deepEqual(p2.pageErrors, [])

  console.log(
    `   OK direct ws: tick=${server.tick} digest=${server.server.digest.slice(0, 12)} ` +
      `p1.pushes=${final1.traffic.pushes} p2.pushes=${final2.traffic.pushes} rtt=${final1.traffic.rttMs}ms p2.gen=${final2.generation}`,
  )

  await p1.context.close()
  await p2.context.close()
  ctx.write('network.close', {network})
}

async function testRelayAndCrossOriginSecureContext(browser, ctx) {
  console.log('2) Room relay (`pe relay` + `transport: "relay"`) + cross-origin SecureContext binary media...')
  const secret = 'tok_' + randomUUID().slice(0, 12)
  const relay = await startRelay(['--token', secret])

  const {network, handshake} = ctx.write('network.open', {
    build: ctx.build,
    seed: 77,
    snapshotTicks: 2,
    maxPrediction: 12,
    seats,
  })
  ctx.write('network.join', {network, client: 'pilot', seat: 0, handshake})
  ctx.write('network.join', {network, client: 'systems', seat: 1, handshake})
  const relPkg = `dist/ws-relay-${randomUUID().slice(0, 8)}`
  const absPkg = path.join(ctx.project, relPkg)
  tempDirs.push(absPkg)
  ctx.write('network.export', {network, path: relPkg})

  // Wrong relay token must fail cleanly.
  ctx.write(
    'network.listen',
    {
      network,
      clients: ['pilot', 'systems'],
      transport: 'relay',
      relay: relay.info.wsUrl,
      relayToken: 'wrong-token',
      package: relPkg,
      ttlSeconds: 180,
    },
    /invalid relay token|unavailable/i,
  )

  // Valid outbound relay registration.
  const hosted = ctx.write('network.listen', {
    network,
    clients: ['pilot', 'systems'],
    transport: 'relay',
    relay: relay.info.wsUrl,
    relayToken: secret,
    package: relPkg,
    ttlSeconds: 180,
  })
  assert.equal(hosted.transport, 'relay-ws')
  assert.match(hosted.room, /^rm_[0-9a-f]{24}$/)
  assert.match(hosted.wsUrl, /^ws:\/\/127\.0\.0\.1:\d+\/r\/rm_[0-9a-f]{24}\/ws$/)

  // Peer 1 loads directly through the relay's HTTP + WebSocket room URL.
  // Peer 2 loads from a SEPARATE local loopback HTTP origin (`?ws=<relay-wsUrl>`),
  // simulating a remote LAN machine loading a local SecureContext WebGPU bundle
  // and streaming all messages + binary media over the WebSocket relay!
  const localOriginUrl = await serveStaticLocal(absPkg)
  const remoteClientUrl = `${localOriginUrl}?ws=${encodeURIComponent(hosted.wsUrl)}`

  const [p1, p2] = await Promise.all([
    joinPackagedPage(browser, hosted.url, hosted.invitations.pilot),
    joinPackagedPage(browser, remoteClientUrl, hosted.invitations.systems),
  ])

  ctx.write('network.play', {network, listener: hosted.listener, ticks: 90})
  await p1.page.keyboard.down('KeyA')
  await p2.page.keyboard.down('KeyF')
  await new Promise(r => setTimeout(r, 400))
  await p1.page.keyboard.up('KeyA')
  await p2.page.keyboard.up('KeyF')

  for (const peer of [p1, p2]) {
    await waitForInspect(
      peer.page,
      s => s.tick >= 90 && s.clock?.state === 'finished',
      'relay tick >= 90 and clock finished',
      15000,
    )
  }

  const final1 = await inspectPage(p1.page)
  const final2 = await inspectPage(p2.page)
  const server = ctx.read('network.inspect', {network})

  assert.equal(final1.tick, 90)
  assert.equal(final2.tick, 90)
  assert.equal(server.tick, 90)
  assert.equal(final1.digest, server.server.digest)
  assert.equal(final2.digest, server.server.digest)
  assert(final1.traffic.pushes > 0 && final2.traffic.pushes > 0)
  assert(final2.traffic.mediaBytes > 0, 'cross-origin peer should stream binary media over WS')
  assert(final1.traffic.rttMs !== null && final2.traffic.rttMs !== null)
  assert(server.world.play.state.px < -3.0, `expected pilot moved left by KeyA, got px=${server.world.play.state.px}`)
  assert(server.world.play.state.sx > 3.0, `expected systems moved right by KeyF, got sx=${server.world.play.state.sx}`)
  assert.deepEqual(p1.pageErrors, [])
  assert.deepEqual(p2.pageErrors, [])

  console.log(
    `   OK relay: room=${hosted.room} tick=${server.tick} digest=${server.server.digest.slice(0, 12)} ` +
      `p1.pushes=${final1.traffic.pushes} p2.pushes=${final2.traffic.pushes} p2.mediaBytes=${final2.traffic.mediaBytes} ` +
      `rtt=${final1.traffic.rttMs}/${final2.traffic.rttMs}ms`,
  )

  await p1.context.close()
  await p2.context.close()
  ctx.write('network.close', {network})

  // Confirm relay pruned the room once host closed.
  await new Promise(r => setTimeout(r, 200))
  const health = await (await fetch(`${relay.info.url}/health`)).json()
  assert.equal(health.rooms, 0, 'relay room should clean up after host closes')
  relay.proc.kill('SIGTERM')
}

let browser
try {
  const ctx = createMultiplayerArena()
  browser = await openGPU()
  await testDirectWebSocket(browser, ctx)
  await testRelayAndCrossOriginSecureContext(browser, ctx)
  console.log('ALL WEBSOCKET & RELAY MULTIPLAYER CHECKS PASSED')
} finally {
  if (browser) await browser.close().catch(() => {})
  for (const s of sessions) {
    try {
      cli('session.close', {session: s, requestKey: `${key}/close/${s}`})
    } catch {}
  }
  for (const s of servers) s.close()
  for (const c of children) {
    try {
      c.kill('SIGTERM')
    } catch {}
  }
  for (const d of tempDirs) {
    try {
      fs.rmSync(d, {recursive: true, force: true})
    } catch {}
  }
}
