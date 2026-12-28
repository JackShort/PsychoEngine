// Compare real controls, receipts and branching in the blank city export.
// Pass Rust app-*, Venom app-* or client, then optionally --bench report.json.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { performance } from 'node:perf_hooks'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [rust, venom, option, target] = process.argv.slice(2)
const read = (root, path) => readFileSync(resolve(root, path))
const hash = bytes => createHash('sha256').update(bytes).digest('hex')
const scene = JSON.parse(read(rust, 'world.json'))
assert.equal(scene.scripts[scene.game.rules], '')
scene.scene.entities = scene.scene.entities.slice(0, 2)
scene.scene.entities[1].components.Driver = {}
delete scene.files
const world = JSON.stringify(scene)

async function exercise(mode, count) {
  const root = mode === 'rust' ? rust : venom
  const mod = await import(pathToFileURL(resolve(root, 'player.js')))
  const binary = read(root, 'player_bg.wasm')
  const wasm = mod.initSync({ module: binary })
  const e = wasm.exports ?? wasm
  const game = new mod.Game(world, mode === 'rust' ? read(rust, 'orders.psbc') : new Uint8Array())
  const worker = mode === 'worker'
  let job
  function step(tick) {
    if (!worker) return game.advance(1)
    const row = e.pe_tick_record(game._handle, tick)
    assert.ok(row)
    assert.equal(e.pe_tick_calculate(job, row), 1)
    assert.equal(e.pe_tick_publish(game._handle, row), 1)
  }
  const saves = []
  const checks = []
  const times = []
  const controls = ['{"moveX":1}', '{"moveX":-1}']
  const check = () => {
    const receipt = JSON.parse(game.hud(false)).receipt
    const save = game.save()
    const { simulation, integrity } = JSON.parse(save)
    // The Rust export runs orders.psbc and Venom has an empty script slot.
    // The program ID and the seal that covers it must stay program-specific.
    // Compare every other byte, including seen and key order, across programs.
    assert.match(simulation, /^[a-f0-9]{64}$/)
    assert.match(integrity, /^[a-f0-9]{64}$/)
    const payload = save.replace('"simulation":"' + simulation + '"', '"simulation":""')
      .replace('"integrity":"' + integrity + '"}', '"integrity":""}')
    saves.push(hash(save))
    checks.push({ tick: game.tick(), digest: game.digest(), ledger: hash(game.ledger()), receipt, payload: hash(payload) })
  }
  try {
    if (worker) {
      job = e.pe_tick_begin(game._handle)
      assert.ok(job)
    }
    const interval = count / 10
    for (let i = 0; i < count; i += interval) {
      const start = performance.now()
      for (let j = i; j < i + interval; j++) {
        assert.equal(game.controls(controls[j % 2]), j + 1)
        step(j + 1)
      }
      const ms = performance.now() - start
      const saves = []
      let text
      for (let attempt = 0; attempt < 3; attempt++) {
        const mark = performance.now()
        const current = game.save()
        saves.push(performance.now() - mark)
        if (text !== undefined) assert.equal(current, text)
        text = current
      }
      assert.equal(JSON.parse(text).inputs.length, i + interval)
      times.push({ tick: i + interval, usPerTick: ms * 1000 / interval, bytes: e.memory.buffer.byteLength,
        saveMs: saves.sort((a, b) => a - b)[1], saveBytes: Buffer.byteLength(text) })
      check()
    }
    if (job) {
      e.pe_tick_close(job)
      job = null
    }
    const final = JSON.parse(game.save())
    assert.equal(final.inputs.length, count)
    game.seek(count / 2)
    check()
    const then = game.tick()
    // A request at a later tick may arrive before a nearer one.
    for (const [id, offset] of [['later', 3], ['near', 1], ['same', 1], ['middle', 2]]) {
      const text = JSON.stringify({ action: 'input', id, tick: then + offset, seat: 0, input: { right: 1 } })
      assert.equal(game.command(text), then + offset)
      assert.equal(game.command(text), then + offset)
    }
    game.advance(3)
    check()
    const branch = JSON.parse(game.save())
    assert.equal(branch.inputs.length, then + 4)
    const tail = branch.inputs.slice(-4)
    return { mode, player: hash(binary), times, checks, saves, inputs: hash(JSON.stringify(final.inputs)), tail }
  } finally {
    if (job) e.pe_tick_close(job)
    game.free()
  }
}

if (option === '--sample') {
  console.log(JSON.stringify(await exercise(target, 12000)))
} else {
  const bench = option === '--bench'
  const runs = []
  const modes = ['rust', 'serial', 'worker']
  for (const mode of bench ? [...modes, ...modes.toReversed()] : modes) {
    let sample
    if (bench) {
      const result = spawnSync(process.execPath, [process.argv[1], rust, venom, '--sample', mode],
        { encoding: 'utf8', timeout: 180000 })
      if (result.status !== 0) throw new Error(result.error?.message ?? result.stderr)
      sample = JSON.parse(result.stdout)
    } else sample = await exercise(mode, 1000)
    if (runs.length) {
      assert.deepEqual(sample.checks, runs[0].checks, mode + ' states, receipts and replay')
      assert.deepEqual(sample.tail, runs[0].tail, mode + ' command ordering after branching')
      assert.equal(sample.inputs, runs[0].inputs, mode + ' saved inputs')
      const sameProgram = runs.find(run => run.player === sample.player)
      if (sameProgram) assert.deepEqual(sample.saves, sameProgram.saves, mode + ' complete recordings')
    }
    runs.push(sample)
  }
  if (bench) writeFileSync(target, JSON.stringify({ node: process.version, arch: process.arch, world: hash(world), runs }) + '\n', { flag: 'wx' })
  console.log(JSON.stringify({ cases: runs.length, inputs: runs[0].times.at(-1).tick, checks: runs[0].checks.length }))
}
