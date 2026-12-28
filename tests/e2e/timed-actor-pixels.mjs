// A single thin box must lie along each authored axis in a fixed camera.
// Track its actual object-ID pixels, including held frames and expiry.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [base, proof] = process.argv.slice(2)
const {frames} = JSON.parse(readFileSync(proof))
const app = path.basename(base)
const width = 480, height = 270

// Rust world::Flicker::at("shell", (tick+1)/60) and art::scene::light.
// Each row gives radiant intensity and the world-space offset at alpha=1.
const flicker = new Map([
  [1, [12.3779335, -0.026214384, -0.012773972, 0.07482129]],
  [10, [12.123946, 0.04351049, 0.004214014, -0.021121845]],
  [11, [11.766991, 0.07888975, 0.0036379453, -0.04552093]],
  [20, [14.916779, -0.06166047, -0.04141455, 0.050130673]],
])

await fixture(async (page, errors) => {
  const samples = await page.evaluate(async ({app, frames, width, height}) => {
    const {instantiateGameWasm} = await import('./'+app+'/player.js')
    const read = async name => {
      const response = await fetch(app+'/'+name)
      if (!response.ok) throw Error('Missing '+name)
      return response
    }
    const {gameWasm} = await (await read('manifest.json')).json()
    g.attachGameWasm(await instantiateGameWasm(new Uint8Array(await (await read(gameWasm)).arrayBuffer())))
    g.reset(7, 0)
    for (const p of meta.pages.slice(1)) await load(p.id)
    const views = []
    let id, held
    for (const {tick, digest} of [{tick:0}, ...frames]) {
      if (tick) g.advance(tick-g.tick())
      const draw = {eye:[0,5,10], target:[0,5,0], fov:45, seconds:tick/60, scale:1,
        alpha:1, cut:true, clearGi:true, jitter:false, debug:4}
      if (!r.draw(g, JSON.stringify(draw))) throw Error('Actor draw failed')
      const tags = await r.objectIds()
      if (digest && g.digest() !== digest) throw Error('Simulation diverged at '+tick)
      if (!tick) id = tags[(height/2)*width+width/2]
      if (!id) throw Error('No shell ID in center pixel')
      let left = width, right = -1, top = height, bottom = -1, pixels = 0
      for (let i=0; i<tags.length; i++) {
        if (tags[i]!==id) continue
        const x=i%width, y=Math.floor(i/width)
        left=Math.min(x,left); right=Math.max(x,right)
        top=Math.min(y,top); bottom=Math.max(y,bottom)
        pixels++
      }
      if (tick===21) held = tags.slice()
      if (21<tick && tick<=41 && tags.some((tag,i)=>(tag===id)!==(held[i]===id)))
        throw Error('A held projectile moved at '+tick)
      const lamp = JSON.parse(r.report()).localLights.find(row=>row.id==='shell')
      views.push({tick,pixels,w:pixels?right-left+1:0,h:pixels?bottom-top+1:0,
        position:lamp?.position, intensity:lamp?.intensity??0})
    }
    return views
  }, {app, frames, width, height})
  console.log(JSON.stringify(samples))
  assert.deepEqual(errors, [])
  for (const {tick,pixels,w,h,position,intensity} of samples) {
    const origin = tick ? frames.find(f=>f.tick===tick).actor.translation : [0,5,0]
    const [watts,...sway] = flicker.get(tick) ?? [tick>=82?0:14.31,0,0,0]
    assert.ok(Math.abs(watts-intensity)<.00001,'Intensity at '+tick)
    for (let axis=0; axis<3; ++axis) {
      assert.ok(Math.abs(origin[axis]+sway[axis]-position[axis])<.00001,'Lamp position at '+tick)
    }
    if (tick>=82) assert.equal(pixels,0,'Expired actor still drawn')
    else assert.ok(pixels>30,'Shell missing at '+tick)
    if (tick===1 || tick===10) assert.ok(w>1.45*h,'First projected axis')
    if (tick>=11 && tick<51) assert.ok(h>2*w,'Turned projected axis')
  }
}, {root:path.dirname(base), client:app, content:app, width, height})
