// End-to-end Lobby, Join Codes, Spectators, Ready-Up & Live Player Roster test.
// Verifies both direct WebSocket (autoStartTicks + ready-up + spectator camera
// cycling) and Room Relay (cross-origin SecureContext share links + spectator
// to player hot promotion + clean spectator exit) in real WebGPU Chromium.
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
const key = 'netlobby/' + randomUUID()
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-lobby-state-'))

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

function createLobbyArena() {
  const project = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'pe-lobby-arena-')), 'arena')
  tempDirs.push(path.dirname(project))
  cli('project.create', {path: project, template: 'blank', requestKey: `${key}/create`})
  const {session, revision} = cli('session.open', {project, requestKey: `${key}/open`})
  const read = (op, args) => cli(op, {session, ...args})
  const write = (op, args, err) => cli(op, {session, requestKey: `${key}/${++seq}`, ...args}, err)

  const patched = write('scene.patch', {
    base: revision,
    ops: [
      {op: 'game.set', field: 'name', value: 'Lobby Arena'},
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
          ui: {title: 'Lobby Arena', start: 'Play'},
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
        id: 'overhead',
        at: [0, 18, 2],
        components: {Camera: {target: [0, 0, 0], fov: 55}},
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
      res.writeHead(200, {'Content-Type': mimeFor(full), 'Cache-Control': 'no-store'})
      fs.createReadStream(full).pipe(res)
    })
    server.on('error', reject)
    server.listen(0, '127.0.0.1', () => {
      servers.push(server)
      resolve(`http://127.0.0.1:${server.address().port}/`)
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

async function openBrowserPage(browser, url) {
  const context = await browser.newContext({viewport: {width: 900, height: 560}})
  const page = await context.newPage()
  const pageErrors = []
  page.on('pageerror', err => pageErrors.push(err.message))
  await page.goto(url, {waitUntil: 'domcontentloaded'})
  return {context, page, pageErrors}
}

const seats = [
  {axes: ['moveX', 'moveY'], entities: ['pilot']},
  {axes: ['track', 'fire'], entities: ['systems']},
]

async function testDirectWsLobbyAndAutoStart(browser, ctx) {
  console.log('1) Direct WS Lobby: join codes, live seat roster, ready-up auto-start, and spectator camera cycling...')
  const {network} = ctx.write('network.open', {
    build: ctx.build,
    seed: 101,
    snapshotTicks: 2,
    maxPrediction: 12,
    graceTicks: 300,
    seats,
  })
  const relPkg = `dist/lobby-ws-${randomUUID().slice(0, 8)}`
  tempDirs.push(path.join(ctx.project, relPkg))
  ctx.write('network.export', {
    network,
    path: relPkg,
    effects: {'game.pulse': {label: 'Pulse!', durationMs: 800}},
  })

  // Note: zero pre-joined clients! All seats claimed dynamically through lobby.
  const host = ctx.write('network.listen', {
    network,
    transport: 'ws',
    bind: '127.0.0.1:0',
    package: relPkg,
    lobby: true,
    maxSpectators: 4,
    autoStartTicks: 120,
    ttlSeconds: 180,
  })
  assert.equal(host.lobby, true)
  assert.match(host.joinCode, /^[2-9A-HJ-NP-Z]{4}-[2-9A-HJ-NP-Z]{4}$/)
  assert.equal(host.shareUrl, `${host.url}?code=${host.joinCode}`)
  assert.equal(host.maxSpectators, 4)
  assert.equal(host.autoStartTicks, 120)
  assert.equal(host.minReady, 2)

  // transport.json advertises lobby=true without leaking joinCode.
  const tr = await (await fetch(`${host.url}transport.json`)).json()
  assert.equal(tr.lobby, true)
  assert.equal(tr.spectators, true)
  assert.equal(tr.joinCode, undefined)

  // A) Invalid join code is cleanly rejected without revealing roster.
  const bad = await openBrowserPage(browser, host.url)
  try {
    await waitForPhase(bad.page, 'join')
    await bad.page.fill('#joinCode', 'XXXX-9999')
    await bad.page.click('#enterLobby')
    await bad.page.waitForFunction(
      () => !document.getElementById('reason').hidden && /Invalid room join code/i.test(document.getElementById('reason').textContent),
      null,
      {timeout: 10000},
    )
    assert.equal((await inspectPage(bad.page)).phase, 'join')
  } finally {
    await bad.context.close()
  }

  // B) Alice & Bob open the shareable ?code= link -> both land directly in the live lobby.
  const alice = await openBrowserPage(browser, `${host.shareUrl}&name=Alice`)
  const bob = await openBrowserPage(browser, `${host.shareUrl}&name=Bob`)
  const carol = await openBrowserPage(browser, `${host.shareUrl}&name=Carol`)
  try {
    await Promise.all([
      waitForPhase(alice.page, 'lobby'),
      waitForPhase(bob.page, 'lobby'),
      waitForPhase(carol.page, 'lobby'),
    ])
    const bobBefore = await inspectPage(bob.page)
    assert.equal(bobBefore.roster.openCount, 2)
    assert.equal(bobBefore.roster.claimedCount, 0)

    // Alice claims Seat 0; Bob sitting in the lobby receives an instant WS roster push!
    await alice.page.click('button[data-seat="0"]')
    await waitForPhase(alice.page, 'playing', 35000)
    await waitForInspect(alice.page, s => s.frames >= 2, 'alice frames >= 2')

    const bobAfterAlice = await waitForInspect(
      bob.page,
      s => s.roster?.claimedCount === 1 && s.roster?.seats?.[0]?.name === 'Alice',
      'bob live lobby push after alice claimed seat 0',
      10000,
    )
    assert(bobAfterAlice.traffic.rosterPushes >= 1, 'expected live WS roster push in lobby')

    // Carol joins as a read-only Spectator!
    await carol.page.click('#watchBtn')
    await waitForPhase(carol.page, 'playing', 35000)
    const carolState = await waitForInspect(carol.page, s => s.frames >= 2 && s.spectator === true, 'carol spectating')
    assert.equal(carolState.role, 'spectator')
    assert.equal(carolState.seat, null)
    assert.equal(carolState.name, 'Carol')
    assert.equal(carolState.receipts, 0)

    // Carol can switch cameras across the scene's authored cameras!
    const camBefore = carolState.cameraId
    assert(camBefore.length > 0, 'expected initial cameraId')
    await carol.page.click('#cameraQuick')
    const camAfter = await waitForInspect(carol.page, s => s.cameraId !== camBefore, 'spectator camera switch')
    assert.notEqual(camAfter.cameraId, camBefore)
    await carol.page.keyboard.press('BracketRight')
    const camThird = await waitForInspect(carol.page, s => s.cameraId !== camAfter.cameraId, 'spectator camera cycle')
    assert.notEqual(camThird.cameraId, camAfter.cameraId)

    // Bob claims Seat 1!
    await bob.page.click('button[data-seat="1"]')
    await waitForPhase(bob.page, 'playing', 35000)
    await waitForInspect(bob.page, s => s.frames >= 2, 'bob frames >= 2')

    // Verify all 3 see 2 claimed seats + 1 spectator in live roster.
    await waitForInspect(
      alice.page,
      s => s.roster?.claimedCount === 2 && s.roster?.spectators?.length === 1,
      'alice sees bob + carol in roster',
    )
    await waitForInspect(
      carol.page,
      s => s.roster?.claimedCount === 2 && s.roster?.spectators?.length === 1,
      'carol sees alice + bob in roster',
    )

    // Alice clicks Ready in footer -> clock must still wait for Bob (minReady = 2).
    await alice.page.click('#readyQuick')
    const aliceReady = await waitForInspect(alice.page, s => s.ready === true && s.roster?.readyCount === 1, 'alice ready')
    assert.equal(aliceReady.clock, null, 'clock should not auto-start before all seats ready')

    // Bob opens Session dialog (F2), inspects live roster, and clicks Ready -> triggers autoStartTicks=120!
    await bob.page.click('#session')
    await bob.page.waitForFunction(() => document.querySelector('dialog').open)
    await bob.page.click('#readyDialog')
    await bob.page.click('#resume')

    // Confirm auto-start clock is running with ZERO manual CLI network.play call!
    await Promise.all([
      waitForInspect(alice.page, s => s.clock?.targetTick === 120 && s.tick >= 6, 'alice auto-start running'),
      waitForInspect(bob.page, s => s.clock?.targetTick === 120 && s.tick >= 6, 'bob auto-start running'),
      waitForInspect(carol.page, s => s.clock?.targetTick === 120 && s.tick >= 6, 'carol spectator receiving ticks'),
    ])

    // Live gameplay input from Alice (KeyD) & Bob (Space); Carol presses KeyD/Space and must produce 0 receipts!
    await alice.page.keyboard.down('KeyD')
    await bob.page.keyboard.down('Space')
    await carol.page.keyboard.down('KeyD')
    await carol.page.keyboard.down('Space')
    await new Promise(r => setTimeout(r, 750))
    await alice.page.keyboard.up('KeyD')
    await bob.page.keyboard.up('Space')
    await carol.page.keyboard.up('KeyD')
    await carol.page.keyboard.up('Space')

    const [aEnd, bEnd, cEnd] = await Promise.all([
      waitForInspect(alice.page, s => s.tick === 120 && s.clock?.state === 'finished', 'alice tick 120'),
      waitForInspect(bob.page, s => s.tick === 120 && s.clock?.state === 'finished', 'bob tick 120'),
      waitForInspect(carol.page, s => s.tick === 120 && s.clock?.state === 'finished', 'carol tick 120'),
    ])
    const server = ctx.read('network.inspect', {network, fields: ['/play/state/px', '/play/state/pulses']})

    // Byte-identical digests across authority + both players + read-only spectator!
    assert.equal(server.server.tick, 120)
    assert.equal(aEnd.digest, server.server.digest)
    assert.equal(bEnd.digest, server.server.digest)
    assert.equal(cEnd.digest, server.server.digest)
    assert(aEnd.receipts >= 1 && bEnd.receipts >= 1)
    assert.equal(cEnd.receipts, 0, 'spectator must never submit inputs')
    assert(cEnd.traffic.pushes > 0, 'spectator must receive server-pushed tick deltas')
    assert(server.fields['/play/state/px'].value > -1.0, `expected Alice to move pilot right, got ${server.fields['/play/state/px'].value}`)
    assert(server.fields['/play/state/pulses'].value > 0, 'expected Bob to trigger pulses')
    assert.deepEqual([...alice.pageErrors, ...bob.pageErrors, ...carol.pageErrors], [])
    console.log(
      `   PASS Direct WS Lobby: code=${host.joinCode}, autoStart=120, digest=${server.server.digest.slice(0, 12)}, ` +
      `pushes(A/B/Spec)=${aEnd.traffic.pushes}/${bEnd.traffic.pushes}/${cEnd.traffic.pushes}, px=${server.fields['/play/state/px'].value.toFixed(2)}, pulses=${server.fields['/play/state/pulses'].value}`,
    )
  } finally {
    await alice.context.close()
    await bob.context.close()
    await carol.context.close()
    ctx.write('network.close', {network})
  }
}

async function testRelayLobbyAndSpectatorPromotion(browser, ctx) {
  console.log('2) Relay Lobby: cross-origin SecureContext share link, spectator -> player hot promotion, and spectator exit...')
  const token = 'lobby-secret-' + randomUUID().slice(0, 8)
  const relay = await startRelay(['--token', token])

  const {network} = ctx.write('network.open', {
    build: ctx.build,
    seed: 202,
    snapshotTicks: 2,
    maxPrediction: 12,
    graceTicks: 300,
    seats,
  })
  const relPkg = `dist/lobby-relay-${randomUUID().slice(0, 8)}`
  const absPkg = path.join(ctx.project, relPkg)
  tempDirs.push(absPkg)
  ctx.write('network.export', {network, path: relPkg})

  const host = ctx.write('network.listen', {
    network,
    transport: 'relay',
    relay: relay.info.wsUrl,
    relayToken: token,
    package: relPkg,
    lobby: true,
    joinCode: 'TEAM-2026',
    maxSpectators: 4,
    ttlSeconds: 180,
  })
  assert.equal(host.lobby, true)
  assert.equal(host.joinCode, 'TEAM-2026')

  // Verify relay serves lobby=true in /r/<room>/transport.json.
  const rtr = await (await fetch(`${host.url}transport.json`)).json()
  assert.equal(rtr.lobby, true)
  assert.equal(rtr.spectators, true)
  assert.equal(rtr.relayed, true)

  // Serve dist/ locally on 127.0.0.1 to simulate remote cross-origin SecureContext LAN peers!
  const localDistUrl = await serveStaticLocal(absPkg)
  const makeRemoteLink = name =>
    `${localDistUrl}?ws=${encodeURIComponent(host.wsUrl)}&code=${encodeURIComponent(host.joinCode)}&name=${encodeURIComponent(name)}`

  const dana = await openBrowserPage(browser, makeRemoteLink('Dana'))
  const evan = await openBrowserPage(browser, makeRemoteLink('Evan'))
  const fay = await openBrowserPage(browser, makeRemoteLink('Fay'))
  try {
    await Promise.all([
      waitForPhase(dana.page, 'lobby'),
      waitForPhase(evan.page, 'lobby'),
      waitForPhase(fay.page, 'lobby'),
    ])

    // Dana claims Seat 0; Evan and Fay start as Spectators!
    await dana.page.click('button[data-seat="0"]')
    await waitForPhase(dana.page, 'playing', 35000)
    await waitForInspect(dana.page, s => s.frames >= 2, 'dana frames >= 2')

    await evan.page.click('#watchBtn')
    await fay.page.click('#watchBtn')
    await Promise.all([
      waitForPhase(evan.page, 'playing', 35000),
      waitForPhase(fay.page, 'playing', 35000),
    ])
    const evanSpec = await waitForInspect(evan.page, s => s.frames >= 2 && s.spectator === true, 'evan spectating')
    await waitForInspect(fay.page, s => s.frames >= 2 && s.spectator === true, 'fay spectating')
    assert(evanSpec.traffic.mediaBytes > 0, 'cross-origin spectator must stream binary WS media through relay')

    // Host starts a 60-tick interval while Dana plays and Evan+Fay watch.
    ctx.write('network.play', {network, listener: host.listener, ticks: 60})
    await dana.page.keyboard.down('KeyA')
    await new Promise(r => setTimeout(r, 450))
    await dana.page.keyboard.up('KeyA')
    await Promise.all([
      waitForInspect(dana.page, s => s.tick === 60, 'dana tick 60'),
      waitForInspect(evan.page, s => s.tick === 60, 'evan tick 60'),
      waitForInspect(fay.page, s => s.tick === 60, 'fay tick 60'),
    ])

    // Mid-match Spectator -> Player promotion! Evan opens F2 dialog and claims open Seat 1!
    await evan.page.click('#session')
    await evan.page.waitForFunction(() => document.querySelector('dialog').open)
    await evan.page.click('#rosterList button.primary')
    const evanPromoted = await waitForInspect(
      evan.page,
      s => s.spectator === false && s.role === 'player' && s.seat === 1,
      'evan promoted to seat 1',
      15000,
    )
    assert.equal(evanPromoted.name, 'Evan')

    // Fay cleanly exits spectator mode via F2 -> "Leave spectator" -> returns to lobby!
    await fay.page.click('#session')
    await fay.page.waitForFunction(() => document.querySelector('dialog').open)
    await fay.page.click('#disconnect')
    await waitForPhase(fay.page, 'lobby', 15000)

    // Dana & Evan now see 2 players and 0 spectators!
    await waitForInspect(
      dana.page,
      s => s.roster?.claimedCount === 2 && s.roster?.spectators?.length === 0,
      'dana sees evan seated and fay exited',
      10000,
    )

    // Host plays 60 more ticks (to tick 120); promoted Evan holds KeyF (Seat 1 boost) to prove live input authority!
    ctx.write('network.play', {network, listener: host.listener, ticks: 60})
    await evan.page.keyboard.down('KeyF')
    await new Promise(r => setTimeout(r, 550))
    await evan.page.keyboard.up('KeyF')

    const [dEnd, eEnd] = await Promise.all([
      waitForInspect(dana.page, s => s.tick === 120, 'dana tick 120'),
      waitForInspect(evan.page, s => s.tick === 120, 'evan tick 120'),
    ])
    const server = ctx.read('network.inspect', {network, fields: ['/play/state/px', '/play/state/sx']})
    assert.equal(server.server.tick, 120)
    assert.equal(dEnd.digest, server.server.digest)
    assert.equal(eEnd.digest, server.server.digest)
    assert(eEnd.receipts >= 1, 'promoted spectator must have live input receipts')
    assert(server.fields['/play/state/px'].value < -2.5, 'expected Dana to move pilot left')
    assert(server.fields['/play/state/sx'].value > 2.5, `expected promoted Evan to move systems right, got ${server.fields['/play/state/sx'].value}`)
    assert.deepEqual([...dana.pageErrors, ...evan.pageErrors, ...fay.pageErrors], [])
    console.log(
      `   PASS Relay Lobby + Promotion: room=${host.room}, code=${host.joinCode}, tick=120, ` +
      `digest=${server.server.digest.slice(0, 12)}, evanMedia=${evanSpec.traffic.mediaBytes} B, ` +
      `px=${server.fields['/play/state/px'].value.toFixed(2)}, sx=${server.fields['/play/state/sx'].value.toFixed(2)}`,
    )
  } finally {
    await dana.context.close()
    await evan.context.close()
    await fay.context.close()
    ctx.write('network.close', {network})
    await new Promise(r => setTimeout(r, 350))
    const health = await (await fetch(`${relay.info.url}/health`)).json()
    assert.equal(health.rooms, 0, 'relay room should clean up after host close')
    relay.proc.kill('SIGTERM')
  }
}

let browser
try {
  assert(fs.existsSync(engine), `Missing release binary at ${engine}. Build with cargo build --release -p engine --bin engine.`)
  const ctx = createLobbyArena()
  browser = await openGPU()
  await testDirectWsLobbyAndAutoStart(browser, ctx)
  await testRelayLobbyAndSpectatorPromotion(browser, ctx)
  console.log('ALL LOBBY, JOIN-CODE, SPECTATOR & ROSTER TESTS PASSED.')
} finally {
  await browser?.close().catch(() => {})
  for (const s of servers) s.close()
  for (const p of children) {
    try { p.kill('SIGTERM') } catch {}
  }
  for (const s of sessions) {
    try { cli('session.close', {session: s, requestKey: `${key}/close-${++seq}`}) } catch {}
  }
  for (const dir of tempDirs) {
    try { fs.rmSync(dir, {recursive: true, force: true}) } catch {}
  }
}
