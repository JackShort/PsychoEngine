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
//
// --game SITE --route ROUTE.json plays the commands of a route in an exported threaded game instead of
// the crowd, as `--route` does in the desktop player, and prints every turn. The same digest there
// means that the browser computed the same fight.
//
// --profile FOLDER keeps a CPU profile of every thread for the browser's own tools, and prints what the
// simulation spent its time on. Its names need a player from `scripts/wasm.sh web --verification`.
import assert from 'node:assert/strict'
import {copyFile, mkdir, mkdtemp, readFile, rm, writeFile} from 'node:fs/promises'
import {cpus, loadavg, tmpdir} from 'node:os'
import {join, resolve} from 'node:path'
import {serve, openGPU} from '../runtime/harness.mjs'
import {freePort, functionTimes, watchWorkers} from './worker-profile.mjs'

const args = process.argv.slice(2)
const given = name => { const i = args.indexOf('--' + name); return i < 0 ? undefined : args.splice(i, 2)[1] }
const draw = args.includes('--draw')
const plan = {
  people:+(given('people') ?? 100), turns:+(given('turns') ?? 12), ticks:+(given('ticks') ?? 32),
  threads:(given('threads') ?? '1,2,4,8').split(',').map(Number), draw,
  busy:Math.max(0, cpus().length - (given('cores') ?? cpus().length)),
}
const report = given('json'), played = given('route'), site = given('game'), kept = given('profile')
const client = resolve(site ?? args.find(a => !a.startsWith('--')) ?? 'target/client-threaded')
if (played) {
  const {ticks, seed, seat = 0, commands} = JSON.parse(await readFile(resolve(played), 'utf8'))
  plan.route = {seed, seat, commands:typeof commands === 'string' ? JSON.parse(commands) : commands}
  plan.turns = Math.ceil(ticks / plan.ticks)
}
const here = new URL('.', import.meta.url)
const dir = await mkdtemp(join(tmpdir(), 'pe-threaded-physics-'))
let host, browser
try {
  for (const file of ['player.js', 'player_bg.wasm', ...(played ? ['world.json', 'orders.venom'] : [])]) await copyFile(join(client, file), join(dir, file))
  await copyFile(new URL('threaded-physics-worker.mjs', here), join(dir, 'worker.mjs'))
  await copyFile(new URL('../fixtures/jointed-crowd.mjs', here), join(dir, 'jointed-crowd.mjs'))
  await writeFile(join(dir, 'index.html'), '<!doctype html><link rel="icon" href="data:,">')
  host = await serve(dir)
  const port = kept && await freePort()
  browser = await openGPU({args:port ? [port.flag] : []})
  const page = await browser.newPage()
  page.on('console', event => { if (event.type() === 'error') console.error(event.text().slice(0, 400)) })
  await page.goto(host.url)
  const watched = port && await watchWorkers(port)
  const result = await page.evaluate(plan => new Promise((accept, refuse) => {
    const worker = new Worker('./worker.mjs', {type:'module'})
    worker.onmessage = ({data}) => data.error ? refuse(Error(data.error)) : accept(data)
    worker.onerror = e => refuse(Error(e.message))
    worker.postMessage({plan})
  }), plan)
  const profiles = await watched?.stop()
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
  console.log(`${played ?? plan.people + ' people'}, ${told.bodies} bodies, ${plan.turns} turns of ${plan.ticks} ticks each, ${told.cores} cores, load ${told.load.toFixed(1)}`)
  console.table(told.rows)
  console.log('digest', told.digest)
  if (played) for (let turn = 1; turn < plan.turns; turn++) {
    const cells = result.rows.map(row => `${row.threads}: ${row.tick[turn - 1].toFixed(1)}`)
    console.log(`ticks ${turn * plan.ticks + 1} to ${(turn + 1) * plan.ticks}, ms on threads`, cells.join('  '))
  }
  if (profiles) {
    await mkdir(kept, {recursive:true})
    for (const [i, profile] of profiles.entries()) await writeFile(join(kept, `thread-${i}.cpuprofile`), JSON.stringify(profile))
    const spent = list => list.filter(row => /tick|step/i.test(row.name)).reduce((most, row) => Math.max(most, row.total), 0)
    const threads = profiles.map(functionTimes).sort((a, b) => spent(b) - spent(a))
    const ms = rows => rows.slice(0, 40).map(row => ({function:row.name.slice(0, 90), selfMs:+row.self.toFixed(1), totalMs:+row.total.toFixed(1)}))
    console.table(ms(threads[0].toSorted((a, b) => b.self - a.self)))
  }
  if (report) await writeFile(report, JSON.stringify(told, null, 1))
  assert.ok(told.rows.every(row => row.threads === 1 || row.jobsOfCrew > 0), 'the crew took part')
} finally {
  await browser?.close()
  await host?.close()
  await rm(dir, {recursive:true, force:true})
}
