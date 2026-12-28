// Object-ID coverage measures the cloth itself, independent of lighting and moving scenery.
import assert from 'node:assert/strict'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const base = process.argv[2]
const app = path.basename(base)
const width = 320, height = 180
await fixture(async (page, errors) => {
  const proof = await page.evaluate(async ({width, height}) => {
    for (const p of meta.pages.slice(1)) await load(p.id)
    let zero, actor
    const times = []
    for (let i = 0; i <= 80; i++) {
      if (i) g.advance(1)
      const digest = g.digest()
      const camera = {eye:[2,1.55,1.1], target:[1.25,1.55,0], fov:36, seconds:i / 60, debug:4,
        alpha:1, clearGi:true, cut:true, jitter:false, scale:1}
      if (!r.draw(g, JSON.stringify(camera))) throw Error('Draw failed at ' + i)
      if (g.digest() !== digest) throw Error('Display changed the simulation')
      if (![0, 1, 10, 20, 40, 80].includes(i)) continue
      const tags = await r.objectIds()
      if (!i) {
        zero = tags.slice()
        actor = tags[(height / 2) * width + width / 2]
      }
      let changed = 0, pixels = 0
      for (let j = 0; j < tags.length; j++) {
        if (tags[j] === actor) pixels++
        if ((tags[j] === actor) !== (zero[j] === actor)) changed++
      }
      const sim = JSON.parse(r.report()).geometry.visuals.presentationSim
      times.push({i, actor, changed, pixels, sim})
    }
    return times
  }, {width, height})
  console.log(JSON.stringify(proof))
  assert.deepEqual(errors, [])
  assert.equal(proof[0].actor, 2001)
  for (const {pixels, sim} of proof) {
    assert.ok(pixels > 10000)
    assert.equal(sim.activeCloth, 1)
    assert.equal(sim.vertices, 117)
    assert.equal(sim.skipped, 0)
  }
  assert.ok(proof.at(-1).changed > 250, 'Wind did not move the flag silhouette')
}, {root:path.dirname(base), client:app, content:app, width, height})

// A shutter draws from the saved tick before its exposure. Revisit it after
// a later draw, then discard all held moments and start this shot from rest.
await fixture(async (page, errors) => {
  const report = await page.evaluate(async () => {
    for (const p of meta.pages.slice(1)) await load(p.id)
    r.filmStart(512)
    if (!r.filmSimulates()) throw Error('No film simulation')
    const run = [1, 0]
    const lens = (tick, alpha = 1) => JSON.stringify({eye:[2,1.55,1.1], target:[1.25,1.55,0], fov:36,
      seconds:(tick - 1 + alpha) / 60, filmRun:run, debug:4, alpha, clearGi:true, cut:true, jitter:false, scale:1})
    const move = t => {
      if (t < g.tick()) g.seek(t)
      if (g.tick() < t) g.advance(t - g.tick())
      if (g.tick() !== t) throw Error('Seeking ' + t + ' reached ' + g.tick())
    }
    const starts = []
    const expose = async (at, alpha, fresh) => {
      const [start] = r.filmSimulationOpen(...run, Uint32Array.of(at - 1), fresh)
      starts.push(start)
      for (let t = start + 1; t < at; t++) {
        move(t)
        r.filmSimulationStep(g, lens(t), t === at - 1)
      }
      move(at)
      const digest = g.digest()
      if (!r.draw(g, lens(at, alpha))) throw Error('Lost film draw')
      if (g.digest() !== digest) throw Error('Modified gameplay at ' + at)
      return await r.objectIds()
    }
    const t20 = await expose(20, .5, true)
    const t80 = await expose(80, .5, false)
    const back = await expose(20, .5, false)
    const alone = await expose(80, .5, true)
    const compare = (a, b) => a.reduce((n, v, i) => n + Number((v === 2001) !== (b[i] === 2001)), 0)
    return {starts, progress:compare(t20, t80), seek:compare(t20, back), fresh:compare(t80, alone)}
  })
  console.log(JSON.stringify(report))
  assert.deepEqual(errors, [])
  assert.deepEqual(report.starts, [-1, 19, 19, -1])
  assert.ok(report.progress > 200)
  assert.equal(report.seek, 0)
  assert.equal(report.fresh, 0)
}, {root:path.dirname(base), client:app, content:app, width, height})
