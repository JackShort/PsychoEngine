// Compare both players on the same inputs, including field order and numeric
// spelling in the state used for the digest. Preserve the first mismatch.
import assert from 'node:assert/strict'
import {readFileSync, readdirSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const [rust, venom, variant] = process.argv.slice(2)
const json = path => JSON.parse(readFileSync(path, 'utf8'))

async function load(base, orders) {
  const project = join(base, variant)
  const web = join(project, 'dist/web')
  const apps = readdirSync(web).filter(file => file.startsWith('app-'))
  assert.equal(apps.length, 1)
  const app = join(web, apps[0])
  const player = await import(pathToFileURL(join(app, 'player.js')))
  player.initSync({module:readFileSync(join(app, 'player_bg.wasm'))})
  const world = readFileSync(join(app, 'world.json'), 'utf8')
  const code = readFileSync(join(app, orders))
  return {
    base,
    start: () => new player.Game(world, code),
    route: name => json(join(project, 'routes', name+'.json')),
    report: name => json(join(base, variant+'-'+name+'.json'))
  }
}

const players = [await load(rust, 'orders.psbc'), await load(venom, 'orders.venom')]
for (const name of ['miss', 'ring']) {
  const route = players[0].route(name)
  assert.deepEqual(players[1].route(name), route)
  assert.ok(route.ticks > 0 && route.commands.length > 0)
  const games = players.map(player => player.start())
  try {
    for (let tick = 0; tick <= route.ticks; ++tick) {
      if (tick) {
        for (const command of route.commands) {
          if (command.tick !== tick) continue
          assert.equal(command.action, 'input')
          for (const game of games) game.controls(JSON.stringify(command.input))
        }
        for (const game of games) game.advance(1)
      }
      for (const game of games) assert.equal(game.tick(), tick)
      const [a, b] = games.map(game => game.ledger())
      const digest = games[0].digest()
      if (a !== b || digest !== games[1].digest()) {
        const file = variant+'-'+name+'-'+tick+'.json'
        writeFileSync(join(rust, file), a)
        writeFileSync(join(venom, file), b)
        assert.fail('Different game state or digest at '+file+' (see both engine directories)')
      }
    }
    for (const [i, player] of players.entries()) {
      const report = player.report(name)
      assert.equal(report.verdict, 'pass')
      assert.equal(report.status.tick, route.ticks)
      assert.equal(report.status.digest, games[i].digest())
    }
    console.log(variant, name, route.ticks+1, 'matching states', games[0].digest())
  } finally {
    for (const game of games) game.free?.()
  }
}
