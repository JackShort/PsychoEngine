// Use an actual scene and compare the Studio survey's GPU reduction to every
// pixel in the same camera's debug-ID view, including equal-depth ties.
// scripts/with-env node tests/e2e/studio-survey.mjs --content=bench-courtyard
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'

const opts = Object.fromEntries(process.argv.slice(2).map(s => s.replace(/^--/, '').split('=')))
if ('compact' in opts) opts.compact = opts.compact === 'true'
const width = 320, height = 192
await fixture(async (page, errors) => {
  const result = await page.evaluate(async ({width, height}) => {
    for (const p of meta.pages.slice(1)) await load(p.id)
    const camera = {eye:[0,2.4,5.5], target:[0,.5,-.5], fov:50, scale:1, debug:4,
      alpha:1, seconds:g.tick()/60, cut:true, clearGi:true, jitter:false}
    const paint = overrides => {
      if (!r.draw(g, JSON.stringify({...camera, ...overrides}))) throw Error('no frame')
    }
    const surveyBytes = () => JSON.parse(r.report()).allocations
      .filter(item => item.id === 'visibilitySurvey').reduce((total, item) => total+item.bytes,0)
    const state = g.digest()
    paint({})
    const errors = []
    for (const bad of [[], [[0,[0,0,0]]], [[16777216,[0,0,0]]], [[10,[1,2]]],
      Array.from({length:257}, () => [1,[0,0,0]])]) {
      try { await r.survey(JSON.stringify(bad)) } catch (e) { errors.push(String(e?.message??e)) }
    }
    const pixels = await r.objectIds()
    const reference = new Map()
    for (let i = 0; i < pixels.length; i++) {
      const id = pixels[i]
      if (!id) continue
      const x = i % width, y = Math.floor(i / width)
      const f = reference.get(id) ?? {pixels:0, bounds:[width,height,0,0]}
      f.pixels++
      f.bounds = [Math.min(x,f.bounds[0]),Math.min(y,f.bounds[1]),
        Math.max(x+1,f.bounds[2]),Math.max(y+1,f.bounds[3])]
      reference.set(id,f)
    }
    if (!reference.size) throw Error('empty object coverage')
    const subjects = [...reference.keys()].slice(0,64)
    let missing = 0xffffff
    while (reference.has(missing)) missing--
    const request = JSON.stringify([...subjects.map(tag => [tag,camera.target]), [missing,[0,0,100]]])
    const graph = r.frame_graph()
    const one = r.survey(request)
    const two = r.survey(request)
    const first = JSON.parse(await one)
    if (surveyBytes() < width*height*20) throw Error('survey targets missing from allocation report')
    const pixelsAfter = await r.objectIds()
    if (pixels.some((id,i) => pixelsAfter[i] !== id)) throw Error('survey replaced visible geometry')
    if (graph !== r.frame_graph()) throw Error('survey replaced the frame journal')
    // Two world points along the same covered camera ray straddle the
    // actual scene surface. Only the farther point is obstructed.
    const normalize = p => p.map(v => v / Math.hypot(...p))
    const forward = normalize(camera.target.map((v,i) => v-camera.eye[i]))
    const scale = 2 * Math.tan(camera.fov*Math.PI/360) / height
    const rayAt = i => {
      const x = (i%width+.5-width/2)*scale
      const y = (height/2-Math.floor(i/width)-.5)*scale
      return normalize([x, forward[1]-y*forward[2], forward[2]+y*forward[1]])
    }
    const hit = pixels.findIndex(tag => tag !== 0)
    const ray = rayAt(hit)
    const point = metres => [missing, camera.eye.map((v,i) => v+ray[i]*metres)]
    const probe = async (...points) => JSON.parse(await r.survey(JSON.stringify(points))).rows
    const [wall] = await probe(point(1))
    if (wall.centerTag !== pixels[hit] || !(wall.surfaceMetres > 0)) {
      throw Error('missing surface '+JSON.stringify({hit,expected:pixels[hit],wall}))
    }
    const [near,far] = await probe(point(wall.surfaceMetres*.75),point(wall.surfaceMetres*1.25))
    if (near.obstructed !== false || far.obstructed !== true || near.centerTag !== wall.centerTag ||
        far.centerTag !== wall.centerTag || !(near.normalizedDepth > far.normalizedDepth)) {
      throw Error('invalid Reverse-Z obstruction '+JSON.stringify({wall,near,far}))
    }
    const pending = r.survey(request)
    r.release_survey()
    if (surveyBytes() !== 0) throw Error('retained released coverage targets')
    paint({debug:0})
    const next = JSON.parse(await r.survey(request))
    const second = JSON.parse(await two), third = JSON.parse(await pending)
    if (JSON.stringify(first) !== JSON.stringify(second) || JSON.stringify(first) !== JSON.stringify(third)) {
      throw Error('an in-flight readback used a later camera or buffer')
    }
    for (const report of [first,next]) {
      if (report.rows.length !== subjects.length+1) throw Error('missing survey response')
      for (let i = 0; i < subjects.length; i++) {
        const tag = subjects[i], sample = report.rows[i], expected = reference.get(tag)
        if (sample.tag !== tag || sample.pixels !== expected.pixels ||
            JSON.stringify(sample.bounds) !== JSON.stringify(expected.bounds)) {
          throw Error('wrong survey area '+JSON.stringify({tag, sample, expected}))
        }
        if (!sample.projected || sample.normalizedDepth == null || !Number.isFinite(sample.distance)) {
          throw Error('missing camera projection')
        }
        const [x,y] = sample.projected.map(Math.floor)
        if (sample.centerTag !== pixels[y*width+x] || typeof sample.obstructed !== 'boolean') {
          throw Error('bad blocker at projected point '+JSON.stringify(sample))
        }
        if (sample.centerTag && !(sample.surfaceMetres > 0)) throw Error('missing depth sample')
      }
      const absent = report.rows.at(-1)
      if (absent.pixels || absent.bounds || absent.projected || 'centerTag' in absent) {
        throw Error('offscreen sample has coverage')
      }
    }
    r.release_survey()
    return {same:state === g.digest(), errors, subjects:subjects.length, pixels:pixels.length,
      before:first.frame, after:next.frame, width:first.width, height:first.height}
  }, {width,height})
  assert.deepEqual(errors, [])
  assert.equal(result.errors.length, 5)
  result.errors.forEach((message, i) => assert.match(message,
    i === 3 ? /invalid length|expected an array of length 3/ : /positive 24-bit tags/))
  assert.equal(result.pixels, width * height)
  assert.equal(result.width, width)
  assert.equal(result.height, height)
  assert.equal(result.after, result.before + 1)
  assert.ok(result.same && result.subjects)
  console.log('Studio subject surveys passed', result.subjects, 'subjects and', result.pixels, 'pixels')
}, {content:'bench-courtyard', ...opts, width, height})
