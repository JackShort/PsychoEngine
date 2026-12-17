// Replay the files from export.web in a browser. Use the public Game API
// so the test controls exact tick boundaries independently of display time.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
import {observe, openGPU, serve} from './harness.mjs'

const [root, path, dist] = process.argv.slice(2)
const evidence = JSON.parse(readFileSync(path, 'utf8'))

// Also run the untouched export, with the normal UI, worker, and input
// bindings. This second path intentionally has no fixed wall-clock cadence.
async function standalone(browser) {
  const host = await serve(dist)
  const page = await browser.newPage({viewport:{width:720,height:450}})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()) })
  try {
    await page.goto(host.url)
    await page.evaluate(async () => {
      const main = document.querySelector('script[type=module]').src
      window.inspectGame = (await import(main)).inspect
    })
    const wait = async (phase, generation, earliest = 10) => {
      const handle = await page.waitForFunction(([phase, generation, earliest]) => {
        const s = window.inspectGame()
        if (s.failure || s.errors.length) throw Error(JSON.stringify([s.failure, s.errors]))
        if (s.phase !== phase || !s.metrics.presented) return false
        if (phase === 'playing' && (s.tick < earliest || s.hud.play.generation !== generation)) return false
        return {tick:s.tick, frame:s.metrics.presented.frame, build:s.build,
          generation:s.hud?.play?.generation, backend:s.ui.backend}
      }, [phase, generation, earliest], {timeout:45000})
      return handle.jsonValue()
    }
    await wait('menu', 0)
    await page.keyboard.press('Enter')
    const before = await wait('playing', 0)
    await page.keyboard.press('r')
    const recycled = await wait('playing', 2)
    const after = await wait('playing', 2, recycled.tick + 8)
    assert.equal(after.backend, 'wgpu')
    assert.ok(after.tick > before.tick && after.frame > before.frame)
    assert.deepEqual(errors, [])
    return {build:after.build, backend:after.backend, key:'KeyR', generation:after.generation,
      ticks:[before.tick, after.tick], frames:[before.frame, after.frame]}
  } finally {
    await page.close()
    await host.close()
  }
}

const server = await serve(root, {fixture:true})
let browser
try {
  browser = await openGPU({args:['--mute-audio']})
  const page = await browser.newPage()
  const errors = observe(page)
  await page.goto(server.url)
  const report = await page.evaluate(async ({recording, marks, events}) => {
    const [{Game, default:init}, world, code] = await Promise.all([
      import('./player.js'),
      fetch('./world.json').then(r => r.text()),
      fetch('./orders.psbc').then(r => r.arrayBuffer())
    ])
    await init()
    const game = new Game(world, new Uint8Array(code))
    const ticks = Object.keys(marks).map(Number)
    const last = recording.ticks
    const verify = tick => {
      if (game.tick() !== tick || game.digest() !== marks[tick])
        throw Error('Browser state differs at tick ' + tick)
      const expected = events.filter(e => e.tick <= tick)
      if (JSON.stringify(JSON.parse(game.events(0))) !== JSON.stringify(expected))
        throw Error('Browser event journal differs at tick ' + tick)
    }
    try {
      game.reset(recording.seed, recording.seat)
      for (const input of recording.inputs) game.command(JSON.stringify(input))
      const saves = []
      for (const tick of ticks) {
        game.advance(tick - game.tick())
        verify(tick)
        if (tick < last) saves.push({tick, save:game.save(), ledger:game.ledger()})
      }
      const final = game.ledger()
      for (const {tick,save,ledger} of saves) {
        game.restore(save)
        verify(tick)
        if (game.ledger() !== ledger) throw Error('Ledger changed after restore at ' + tick)
        game.advance(last - tick)
        verify(last)
        if (game.ledger() !== final) throw Error('Continuation changed from ' + tick)
      }
      game.restore(JSON.stringify(recording))
      verify(last)
      if (game.ledger() !== final) throw Error('Importing native recording changed the final state')
      for (const tick of [...ticks].reverse()) {
        game.seek(tick)
        verify(tick)
      }
      const rejected = []
      for (const [id, reason] of [['duplicate','duplicate retirement'],['foreign','no control over beta']]) {
        game.reset(recording.seed, recording.seat)
        game.command(JSON.stringify({...recording.inputs[0], id, tick:1, input:{[id]:1}}))
        let message = ''
        try { game.advance(1) } catch (error) { message = String(error) }
        if (!message.includes(reason)) throw Error('Unexpected failure for ' + id + ': ' + message)
        verify(0)
        rejected.push(id)
      }
      game.restore(JSON.stringify(recording))
      verify(last)
      return {ticks, restored:saves.map(v => v.tick), seek:ticks.length, importedNative:true,
              digest:game.digest(), events:events.length, rejected}
    } finally {
      game.free()
    }
  }, evidence)
  assert.deepEqual(errors, [])
  assert.equal(report.digest, evidence.recording.digest)
  await page.close()
  report.standalone = await standalone(browser)
  console.log(JSON.stringify({...report, browser:browser.version()}))
} finally {
  await browser?.close()
  await server.close()
}
