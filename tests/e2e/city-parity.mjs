// One fresh Chromium process per sample. The Python driver alternates the
// order and compares output across both engines and within each engine.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readdirSync, writeFileSync } from 'node:fs'
import { initFixture, observe, openGPU, serve } from '../runtime/harness.mjs'

const [root, tag, orders, clock, count, warm, replayMode, movement = 'static'] = process.argv.slice(2)
const width = 960, height = 540, frames = Number(count), warmup = Number(warm)
const apps = readdirSync(root).filter(name => name.startsWith('app-'))
assert.equal(apps.length, 1)
assert.ok(['tick', 'omitted', 'fixed'].includes(clock))
assert.ok(['static', 'orbit'].includes(movement))
assert.ok(['orders.psbc', 'orders.venom'].includes(orders))
assert.ok(Number.isInteger(frames) && frames > 0 && Number.isInteger(warmup) && warmup > 0)

function stats(rows, column) {
  const values = rows.map(row => row[column]).filter(Number.isFinite).sort((a, b) => a - b)
  const n = values.length
  return { n, p50: values[n >> 1] ?? null, p95: values[Math.ceil(n * .95) - 1] ?? null }
}

const server = await serve(root, { fixture: true })
let browser
try {
  browser = await openGPU()
  const page = await browser.newPage({ viewport: { width, height } })
  const errors = observe(page)
  await page.goto(server.url)
  const info = await initFixture(page, {
    width, height, scale: 1, compact: false, fixedProducts: false,
    client: apps[0], content: apps[0], orders,
  })
  const result = await page.evaluate(async ({ frames, warmup, clock, movement }) => {
    for (const p of meta.pages.slice(1)) await load(p.id)
    const camera = world.scene.entities.find(e => e.components.Camera).components
    const lens = {
      eye: camera.Transform.translation, target: camera.Camera.target, fov: camera.Camera.fov,
      scale: 1, jitter: true, cut: false, clearGi: false, alpha: 1,
    }
    function draw() {
      if (movement === 'orbit') {
        const angle = g.tick() * Math.PI / 720
        const [x, y, z] = camera.Transform.translation
        lens.eye = [x * Math.cos(angle) + z * Math.sin(angle), y, z * Math.cos(angle) - x * Math.sin(angle)]
      }
      if (clock !== 'omitted') lens.seconds = clock === 'fixed' ? 0 : g.tick() / 60
      if (!r.draw(g, JSON.stringify(lens))) throw Error('No picture at tick ' + g.tick())
    }
    const frame = () => new Promise(requestAnimationFrame)
    const memory = () => wasm.memory.buffer.byteLength
    const samples = [], gpu = [], growth = []
    const opened = memory()
    for (let i = 0; i < warmup; i++) {
      await frame()
      g.advance(1)
      draw()
    }
    const ready = memory()
    r.timings()
    let previous = performance.now()
    for (let i = 0; i < frames; i++) {
      await frame()
      const start = performance.now()
      g.advance(1)
      const middle = performance.now()
      draw()
      const end = performance.now()
      samples.push([middle - start, end - middle, end - start, start - previous])
      previous = start
      const rows = r.timings()
      for (let j = 0; j + 11 < rows.length; j += 12) {
        // Timestamp queries may arrive several frames after submission.
        if (rows[j] >= warmup) gpu.push(Array.from(rows.slice(j, j + 12)))
      }
      if (memory() !== (growth.at(-1)?.[1] ?? ready)) growth.push([g.tick(), memory()])
    }
    const after = memory()
    const report = JSON.parse(r.report())
    // Capture one extra draw without advancing the simulation. Reporting
    // and reading pixels are outside the measured interval.
    draw()
    await frame()
    await frame()
    return { samples, gpu, growth, report, tick: g.tick(), memory: [opened, ready, after],
      actors: world.scene.entities.length }
  }, { frames, warmup, clock, movement })
  const pixels = await page.locator('canvas').screenshot({ path: tag + '.png' })
  // Keep CPU-only replay out of the frame sample and the image. Test the
  // full retention window, including eviction and crossing tick 120.
  if (replayMode === 'replay') {
    result.replay = await page.evaluate(() => {
      const checks = [2400, 1441, 122, 119, 0, 764, 2001, 3000]
      const bytes = () => wasm.memory.buffer.byteLength
      const targets = new Set([...checks, 120, 2880, 3106])
      const checkpoints = [], seeks = [], forward = {}, growth = [], steps = []
      g.seek(0)
      if (g.tick() !== 0) throw Error('Could not return to the opening')
      forward[0] = g.digest()
      const startBytes = bytes()
      for (let at = 1; at <= 3106; ++at) {
        const begin = performance.now()
        g.advance(1)
        const ms = performance.now() - begin
        if (g.tick() !== at) throw Error('Unexpected stop at tick ' + g.tick())
        steps.push([at, ms])
        if (at % 120 === 0) checkpoints.push([at, ms, bytes()])
        if (targets.has(at)) forward[at] = g.digest()
        if (bytes() !== (growth.at(-1)?.[1] ?? startBytes)) growth.push([at, bytes()])
      }
      const endBytes = bytes()
      for (const at of checks) {
        const begin = performance.now()
        g.seek(at)
        const ms = performance.now() - begin
        if (g.tick() !== at || g.digest() !== forward[at]) throw Error('Seek divergence at ' + at)
        seeks.push([at, ms, bytes()])
      }
      return { startBytes, endBytes, checkpoints, steps, forward, seeks, growth }
    })
    for (const digest of Object.values(result.replay.forward)) assert.match(digest, /^[0-9a-f]{64}$/)
  }
  assert.deepEqual(errors, [])
  assert.equal(result.actors, 24265)
  assert.equal(result.tick, warmup + frames)
  const { samples, report } = result
  const summary = {
    width, height, clock, movement, warmup, frames, adapter: info.adapter,
    tick: result.tick, memory: result.memory, internal: report.internal,
    gpuMemoryEstimate: report.memoryEstimate, step: stats(samples, 0), draw: stats(samples, 1),
    frame: stats(samples, 2), interval: stats(samples.slice(1), 3), gpu: stats(result.gpu, 1),
    hash: createHash('sha256').update(pixels).digest('hex'),
  }
  if (result.replay) {
    const { checkpoints, steps, seeks, startBytes, endBytes } = result.replay
    summary.replay = { startBytes, endBytes, growth: endBytes - startBytes,
      checkpoint: stats(checkpoints, 1), step: stats(steps, 1), seek: stats(seeks, 1) }
  }
  writeFileSync(tag + '.json', JSON.stringify({ summary, info, ...result }))
  console.log(JSON.stringify(summary))
} finally {
  await browser?.close()
  await server.close()
}
