// Render a live held collapse in Chromium. Use a fixed inspection view for
// the silhouette comparison and the scripted camera for the moving views.
import assert from 'node:assert/strict'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [base, directory] = process.argv.slice(2)
const app = path.basename(base)
const width = 480, height = 270
await fixture(async(page, errors) => {
  await page.evaluate(async({app, width, height}) => {
    const {instantiateGameWasm} = await import('./'+app+'/player.js')
    const read = async name => {
      const response = await fetch(app+'/'+name)
      if (!response.ok) throw Error(name+' failed to load')
      return response
    }
    const manifest = await (await read('manifest.json')).json()
    const bytes = new Uint8Array(await (await read(manifest.gameWasm)).arrayBuffer())
    g.attachGameWasm(await instantiateGameWasm(bytes))
    g.reset(7, 0)
    for (const p of meta.pages.slice(1)) await load(p.id)
    const fixed = {eye: [0,15,36], target: [0,10,0], fov: 52}
    let subject, full, frozen
    const mask = ids => ids.map(id => id === subject ? 1 : 0)
    const changed = (a,b) => a.reduce((n, id, i) => n + (id !== b[i]), 0)
    window.measure = async tick => {
      if (tick > g.tick()) g.advance(tick-g.tick())
      const camera = tick ? JSON.parse(g.game_camera(1)) : fixed
      const draw = (cam, alpha, debug) => {
        const frame = {...cam, alpha, seconds: tick/60, scale: 1, debug, cut: true, clearGi: true, jitter: false}
        if (!r.draw(g, JSON.stringify(frame))) throw Error('Failed to render frame')
      }
      draw(fixed, tick === 143 ? 0.1 : 1, 4)
      const tags = await r.objectIds()
      if (!tick) subject = tags[(height/2)*width+width/2]
      const current = mask(tags)
      full ??= current
      if (tick === 30) frozen = current
      draw(camera, 1, 0)
      await r.viewPixels(0, true)
      return {
        tick, eye: camera.eye, state: JSON.parse(g.playState()), subject,
        visible: current.reduce((total, v) => total + v, 0),
        intactDelta: changed(current, full), heldDelta: frozen && changed(current, frozen),
      }
    }
  }, {app, width, height})
  const views = []
  for (const tick of [0, 30, 143, 263, 341]) {
    const frame = await page.evaluate(n => window.measure(n), tick)
    views.push(frame)
    console.log(JSON.stringify(frame))
    if (directory) await page.screenshot({path: path.join(directory, 'screen-'+tick+'.png')})
  }
  const [opening, first, middle, last, resumed] = views
  assert(opening.subject)
  assert(opening.visible > width*height/20)
  for (const sample of [first, middle, last]) {
    assert(sample.state.paused && sample.state.moving > 0)
    assert(sample.visible > width*height/20)
    assert(sample.intactDelta > width*height/500, 'the building remained intact')
    assert.equal(sample.heldDelta, 0, 'a held pose moved in the fixed view')
  }
  assert(first.eye[0] < middle.eye[0] && middle.eye[0] < last.eye[0])
  assert(!resumed.state.paused)
  assert(resumed.heldDelta > width*height/200, 'the collapse remained held')
  assert.deepEqual(errors, [])
}, {root: path.dirname(base), content: app, client: app, width, height})
