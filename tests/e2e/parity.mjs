// The headless runner and the exported WebAssembly player must end a route in the same state,
// and the browser player must rewind, seek and restore to it. Needs a built engine and web client.
// The desktop player and the browser player with threads, if they are named, play every recording on
// 1, 2, 4 and 8 threads.
//   node tests/e2e/parity.mjs [ENGINE] [DESKTOP_PLAYER] [THREADED_CLIENT]
import {execFileSync} from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL,fileURLToPath} from 'node:url'
import assert from 'node:assert/strict'
import {jointedCrowd} from '../fixtures/jointed-crowd.mjs'
import {startThreaded} from '../runtime/threaded.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const engine = path.resolve(process.argv[2] || path.join(root, 'target/release/engine'))
const player = process.argv[3] && path.resolve(process.argv[3])
const threaded = process.argv[4] && await startThreaded(path.resolve(process.argv[4]), {crew:7})
const THREADS = [1, 2, 4, 8]

/** Plays a recording with the simulation on its own worker and a crew beside it. */
async function playThreaded(world, orders, recording, threads) {
  const {player, word, until} = threaded
  player.pe_crew_limit(threads)
  const game = new player.Game(world, orders)
  const pending = new player.PendingTick()
  try {
    game.reset(recording.seed, recording.seat)
    for (const command of recording.inputs) game.command(JSON.stringify(command))
    while (game.tick() < recording.ticks) {
      const count = Math.min(4, recording.ticks - game.tick())
      assert.equal(pending.start(game, count), true)
      await until(() => word('read') === word('write'), 'the ticks')
      pending.advance_live(game, count)
    }
    return game.digest()
  } finally {
    pending.free()
    game.free()
  }
}

/** The small game with a crowd of jointed bodies beside it, which has more than one thread to do. */
function addCrowd(project) {
  const change = (name, edit) => {
    const file = path.join(project, name), value = JSON.parse(fs.readFileSync(file))
    edit(value)
    fs.writeFileSync(file, JSON.stringify(value))
  }
  // One of its two recordings is enough here
  fs.rmSync(path.join(project, 'routes/miss.json'))
  const crowd = jointedCrowd(60)
  change('game.json', game => {
    game.terrain = crowd.game.terrain
    game.play.physics = {...game.play.physics, joints:crowd.game.play.physics.joints}
  })
  change('scenes/main.scene.json', scene => {
    for (const entity of crowd.scene.entities.slice(1)) {
      entity.components.Transform.translation[2] -= 40
      scene.entities.push(entity)
    }
  })
}

fs.mkdirSync(path.join(root, 'target'), {recursive:true})
const temp = fs.mkdtempSync(path.join(root, 'target/parity-'))
const env = {...process.env, ENGINE_HOME:root, ENGINE_STATE:path.join(temp, 'sessions')}
delete env.ENGINE_SOCKET
const run = (...args) => JSON.parse(execFileSync(engine, args, {cwd:root, env, encoding:'utf8', maxBuffer:1<<28}))

async function compare(project) {
  const app = path.join(project, 'dist/web', 'app-'+run('export', project, '--output', 'dist/web').build)
  const read = name => fs.readFileSync(path.join(app, name))
  const {initSync, Game, FrameClock} = await import(pathToFileURL(path.join(app, 'player.js')).href)
  initSync({module:read('player_bg.wasm')})
  const routes = fs.readdirSync(path.join(project, 'routes')).map(f=>path.basename(f, '.json')).sort()
  assert(routes.length)
  for (const route of routes) {
    const native = run('dev.route', project, '--route', route)
    assert.equal(native.verdict, 'pass', route)
    const {recording, status} = native
    const orders = read('orders.venom')
    const open = () => new Game(read('world.json').toString(), orders)
    const game = open()
    game.reset(recording.seed, recording.seat)
    for (const command of recording.inputs) game.command(JSON.stringify(command))
    game.advance(recording.ticks)
    const seen = JSON.parse(game.status())
    assert.deepEqual([seen.simulation, seen.tick, seen.digest], [status.simulation, status.tick, status.digest], route)
    for (const tick of [recording.ticks-1, Math.floor(recording.ticks/2), 1]) {
      game.seek(tick)
      assert.equal(game.tick(), tick)
      game.seek(recording.ticks)
      assert.equal(game.digest(), status.digest, `${route} after a seek to ${tick}`)
    }
    // What the native run recorded opens in another WebAssembly run.
    const other = open()
    other.restore(JSON.stringify(recording))
    assert.equal(other.digest(), status.digest, `${route} restored`)
    assert.deepEqual(JSON.parse(other.save()), JSON.parse(game.save()))
    // The compiled clock must also work with a game restored from another
    // player. Explicit reads leave its event cursor untouched.
    const clock = new FrameClock()
    try {
      const events = JSON.parse(other.events(0))
      const hud = JSON.parse(other.hud(false))
      const complete = clock.feedback(other, false, true)
      assert.equal(complete.all, true)
      assert.deepEqual(complete.hud, hud)
      assert.deepEqual(complete.events, events)
      assert.equal(clock.feedback(other, false, false), undefined)
      clock.reset()
      const redraw = clock.feedback(other, true, false)
      assert.equal(redraw.all, false)
      assert.deepEqual(redraw.hud, hud)
      assert.deepEqual(redraw.events, [])
      assert.deepEqual(JSON.parse(other.events(0)), events)
      assert.equal(other.digest(), status.digest)
    } finally {
      clock.free()
    }
    if (player) {
      // Check the desktop player with the original project inputs and again
      // with a recording emitted by a rewound WebAssembly player.
      const replay = path.join(temp, route + '-replay.json')
      const web = JSON.parse(game.save())
      fs.writeFileSync(replay, JSON.stringify({id: route, seat:web.seat, seed:web.seed, recording:web}))
      const files = [path.join(project,'routes',route + '.json'), replay]
      for (const threads of THREADS) {
        files.push(path.join(temp, `${route}-${threads}.json`))
        fs.writeFileSync(files.at(-1), JSON.stringify({id: route, seat:web.seat, seed:web.seed, threads, recording:web}))
      }
      for (const file of files) {
        const report = path.join(temp, path.basename(file) + '.report')
        execFileSync(player, [project, '--route', file, '--report', report, '--data', path.join(temp, 'data')],
                     {cwd:root, env, maxBuffer:1<<28})
        const desktop = JSON.parse(fs.readFileSync(report, 'utf8'))
        assert.equal(desktop.verdict, 'pass', file)
        assert.deepEqual(desktop.status, status, file)
        assert.deepEqual(desktop.recording, recording, file)
      }
    }
    if (threaded) for (const threads of THREADS) {
      assert.equal(await playThreaded(read('world.json').toString(), orders, recording, threads), status.digest, `${route} on ${threads} threads`)
    }
    console.log(`${route}: tick ${status.tick}, simulation ${status.simulation}, digest ${status.digest}`)
  }
}

try {
  // A small game that is complete in this repository, and the same with much to compute.
  const yard = path.join(temp, 'bell-yard'), crowd = path.join(temp, 'crowded-yard')
  for (const project of [yard, crowd])
    fs.cpSync(path.join(root, 'tests/fixtures/bell-yard'), project, {recursive:true, filter:f=>!['dist','.engine'].includes(path.basename(f))})
  addCrowd(crowd)
  for (const project of [yard, crowd]) await compare(project)
  console.log('Authoring and WebAssembly matched through rewind, seek and restore.')
  if (player) console.log(`Desktop matched authoring status and recording for each route and WebAssembly replay, on ${THREADS} threads too.`)
  if (threaded) console.log(`WebAssembly with workers matched on ${THREADS} threads. The crew did ${threaded.word('crewed')} jobs.`)
} finally {
  await threaded?.close()
  fs.rmSync(temp, {recursive:true, force:true})
}
