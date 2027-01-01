// Times a crowd of jointed figures in the threaded browser player, in a real browser, with one and
// more threads for the simulation. Every thread count computes the same ticks in turn, so other work
// on the computer hits all of them, and their digests are compared after every turn.
//
//   PE_WEB_THREADS=1 scripts/wasm.sh web
//   ./scripts/with-env node tests/bench/threaded-physics.mjs [target/client-threaded]
//     [--people 100] [--threads 1,2,4,8] [--turns 12] [--ticks 32] [--draw] [--cores 8] [--json report.json]
//
// --draw also draws all the while and reports how long the drawing thread took for a picture. Only
// the ground is in it, because the shapes of the figures come from an export. To time pictures of a
// real game, seal it and use `profile.measure` with `threads`. --cores keeps all cores but that many
// busy with other work, which comes close to a computer with fewer of them.
import assert from 'node:assert/strict'
import {copyFile, mkdtemp, rm, writeFile} from 'node:fs/promises'
import {cpus, loadavg, tmpdir} from 'node:os'
import {join, resolve} from 'node:path'
import {serve, openGPU} from '../runtime/harness.mjs'

const args = process.argv.slice(2)
const given = name => { const i = args.indexOf('--' + name); return i < 0 ? undefined : args.splice(i, 2)[1] }
const draw = args.includes('--draw')
const plan = {
  people:+(given('people') ?? 100), turns:+(given('turns') ?? 12), ticks:+(given('ticks') ?? 32),
  threads:(given('threads') ?? '1,2,4,8').split(',').map(Number), draw,
  busy:Math.max(0, cpus().length - (given('cores') ?? cpus().length)),
}
const report = given('json')
const client = resolve(args.find(a => !a.startsWith('--')) ?? 'target/client-threaded')
const here = new URL('.', import.meta.url)
const dir = await mkdtemp(join(tmpdir(), 'pe-threaded-physics-'))
let host, browser
try {
  for (const file of ['player.js', 'player_bg.wasm']) await copyFile(join(client, file), join(dir, file))
  await copyFile(new URL('threaded-physics-worker.mjs', here), join(dir, 'worker.mjs'))
  await copyFile(new URL('../fixtures/jointed-crowd.mjs', here), join(dir, 'jointed-crowd.mjs'))
  await writeFile(join(dir, 'index.html'), '<!doctype html><link rel="icon" href="data:,">')
  host = await serve(dir)
  browser = await openGPU()
  const page = await browser.newPage()
  page.on('console', event => { if (event.type() === 'error') console.error(event.text().slice(0, 400)) })
  await page.goto(host.url)
  const result = await page.evaluate(plan => new Promise((accept, refuse) => {
    const worker = new Worker('./worker.mjs', {type:'module'})
    worker.onmessage = ({data}) => data.error ? refuse(Error(data.error)) : accept(data)
    worker.onerror = e => refuse(Error(e.message))
    worker.postMessage({plan})
  }), plan)
  const middle = (list, at) => list.toSorted((a, b) => a - b)[Math.min(list.length - 1, Math.floor(list.length * at))]
  const told = {bodies:result.bodies, cores:cpus().length - plan.busy, load:loadavg()[0], digest:result.digest, rows:result.rows.map(row => ({
    threads:row.threads,
    tickMs:+middle(row.tick, .5).toFixed(3),
    bestMs:+Math.min(...row.tick).toFixed(3),
    physicsMs:+middle(row.physics, .5).toFixed(3),
    restMs:+middle(row.rest, .5).toFixed(3),
    ...(draw && {drawMs:+middle(row.draw, .5).toFixed(3), draw95Ms:+middle(row.draw, .95).toFixed(3), pictures:row.draw.length}),
    jobsOfCrew:row.crewed,
  }))}
  for (const row of told.rows) row.faster = +(told.rows[0].tickMs / row.tickMs).toFixed(2)
  console.log(`${plan.people} people, ${told.bodies} bodies, ${plan.turns} turns of ${plan.ticks} ticks each, ${told.cores} cores, load ${told.load.toFixed(1)}`)
  console.table(told.rows)
  console.log('digest', told.digest)
  if (report) await writeFile(report, JSON.stringify(told, null, 1))
  assert.ok(told.rows.every(row => row.threads === 1 || row.jobsOfCrew > 0), 'the crew took part')
} finally {
  await browser?.close()
  await host?.close()
  await rm(dir, {recursive:true, force:true})
}
