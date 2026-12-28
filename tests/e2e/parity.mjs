// The headless runner and the exported WebAssembly player must end a route in the same state,
// and the browser player must rewind, seek and restore to it. Needs a built engine and web client.
//   node tests/e2e/parity.mjs [ENGINE] [DESKTOP_PLAYER]
import {execFileSync} from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL,fileURLToPath} from 'node:url'
import assert from 'node:assert/strict'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const engine = path.resolve(process.argv[2] || path.join(root, 'target/release/engine'))
const player = process.argv[3] && path.resolve(process.argv[3])
fs.mkdirSync(path.join(root, 'target'), {recursive:true})
const temp = fs.mkdtempSync(path.join(root, 'target/parity-'))
try {
  // A small game that is complete in this repository.
  const project = path.join(temp, 'bell-yard')
  fs.cpSync(path.join(root, 'tests/fixtures/bell-yard'), project, {recursive:true, filter:f=>!['dist','.engine'].includes(path.basename(f))})
  const env = {...process.env, ENGINE_HOME:root, ENGINE_STATE:path.join(temp, 'sessions')}
  delete env.ENGINE_SOCKET
  const run = (...args) => JSON.parse(execFileSync(engine, args, {cwd:root, env, encoding:'utf8', maxBuffer:1<<28}))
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
      for (const file of [path.join(project,'routes',route + '.json'), replay]) {
        const report = path.join(temp, path.basename(file) + '.report')
        execFileSync(player, [project, '--route', file, '--report', report, '--data', path.join(temp, 'data')],
                     {cwd:root, env, maxBuffer:1<<28})
        const desktop = JSON.parse(fs.readFileSync(report, 'utf8'))
        assert.equal(desktop.verdict, 'pass', file)
        assert.deepEqual(desktop.status, status, file)
        assert.deepEqual(desktop.recording, recording, file)
      }
    }
    console.log(`${route}: tick ${status.tick}, simulation ${status.simulation}, digest ${status.digest}`)
  }
  console.log('Authoring and WebAssembly matched through rewind, seek and restore.')
  if (player) console.log('Desktop matched authoring status and recording for each route and WebAssembly replay.')
} finally {
  fs.rmSync(temp, {recursive:true, force:true})
}
