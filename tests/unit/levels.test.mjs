import assert from 'node:assert/strict'
import {LevelStream} from '../../web/levels.mjs'

const index = {
  version: 1,
  initial: 'crossing',
  scenes: {
    crossing: '',
    w1_a: 'levels/0123456789abcdef0123/',
  },
  cancelInput: 'cancel',
}
const files = {
  'levels/0123456789abcdef0123/scenery.json': {bytes: 16},
  'levels/0123456789abcdef0123/scenery/foundation.mesh': {bytes: 32},
}
const enc = new TextEncoder()

function makeGame({pendingAt = null, pendingTriggerTick = null, leadTicks = 3, endAt = null} = {}) {
  let tick = 0
  let serial = 1
  let id = 'crossing'
  let pending = pendingAt ? {to: 'w1_a', at: pendingAt, requested: 0} : null
  let ended = false
  const calls = {
    levelStatus: 0,
    levelFlags: 0,
    advanceProfiled: [],
    advanceLevelsProfiled: [],
    controls: [],
    prepareLevel: 0,
  }
  const stepOne = () => {
    tick += 1
    if (pendingTriggerTick !== null && tick === pendingTriggerTick) {
      pending = {to: 'w1_a', at: tick + leadTicks, requested: tick}
    } else if (pending && tick === pending.at) {
      id = pending.to
      serial += 1
      pending = null
    }
    if (endAt !== null && tick >= endAt) ended = true
  }
  return {
    calls,
    tick: () => tick,
    ended: () => ended,
    controls: s => calls.controls.push({tick, s}),
    prepareLevel: () => { calls.prepareLevel++ },
    levelFlags: () => {
      calls.levelFlags++
      return (pending ? 1 : 0) | (ended ? 4 : 0)
    },
    levelStatus: () => {
      calls.levelStatus++
      return JSON.stringify({id, serial, entered: 0, pending, last: null, cancelling: false})
    },
    advance_profiled: n => {
      calls.advanceProfiled.push(n)
      for (let i = 0; i < n && !ended; i++) stepOne()
      return tick
    },
    advanceLevelsProfiled: n => {
      calls.advanceLevelsProfiled.push(n)
      const beforeSerial = serial
      const beforePending = pending ? `${pending.to}@${pending.at}` : null
      let advanced = 0
      for (let i = 0; i < n && !ended; i++) {
        if (pending && pending.at === tick + 1) break
        stepOne()
        advanced++
        const afterPending = pending ? `${pending.to}@${pending.at}` : null
        if (serial !== beforeSerial || afterPending !== beforePending) break
      }
      return advanced
    },
  }
}

function makeStream() {
  const reports = []
  let published = 0
  const stream = new LevelStream(index, files, {
    asset: async key => enc.encode(key.endsWith('.json') ? '{"nodes":[]}' : 'mesh'),
    send: (op, data) => { if (op === 'level') reports.push(data) },
    publish: () => { published++ },
    now: () => 100,
  })
  return {stream, reports, getPublished: () => published}
}

// 1. Steady-state 6-tick catch-up batches in one WASM call with zero JSON.parse(levelStatus())
{
  const {stream} = makeStream()
  const game = makeGame()
  let controlKey = null
  const baseInput = {moveX: 1}
  const baseKey = JSON.stringify(baseInput)
  const res = await stream.step(game, null, 6, baseInput, null, pulse => {
    const key = pulse ? JSON.stringify({...baseInput, ...pulse}) : baseKey
    if (pulse || key !== controlKey) game.controls(key)
    controlKey = pulse ? null : key
  })
  assert.deepEqual(res, {advanced: 6, held: false, resetCarry: false})
  assert.equal(game.tick(), 6)
  assert.deepEqual(game.calls.advanceLevelsProfiled, [6])
  assert.deepEqual(game.calls.advanceProfiled, [])
  assert.equal(game.calls.levelStatus, 0, 'steady-state batch should never serialize levelStatus JSON')
  assert.equal(game.calls.controls.length, 1, 'steady input should only cross WASM once')
}

// 2. Pulse on tick 0 followed by 5 batched steady ticks still avoids levelStatus JSON
{
  const {stream} = makeStream()
  const game = makeGame()
  let controlKey = null
  const baseInput = {moveX: 0}
  const baseKey = JSON.stringify(baseInput)
  const res = await stream.step(game, null, 6, baseInput, {lookX: 0.5}, pulse => {
    const key = pulse ? JSON.stringify({...baseInput, ...pulse}) : baseKey
    if (pulse || key !== controlKey) game.controls(key)
    controlKey = pulse ? null : key
  })
  assert.deepEqual(res, {advanced: 6, held: false, resetCarry: false})
  assert.equal(game.tick(), 6)
  assert.deepEqual(game.calls.advanceLevelsProfiled, [1, 5])
  assert.equal(game.calls.levelStatus, 0)
  assert.equal(game.calls.controls.length, 2)
  assert.equal(JSON.parse(game.calls.controls[0].s).lookX, 0.5)
  assert.equal(JSON.parse(game.calls.controls[1].s).lookX, undefined)
}

// 3. Level transition triggered mid-batch breaks early, observes pending, and holds on due tick
{
  const {stream, reports} = makeStream()
  const game = makeGame({pendingTriggerTick: 3, leadTicks: 1})
  const renderer = {
    prepareLevel: async () => ({free() {}}),
    commitLevel: () => {},
  }
  const res = await stream.step(game, renderer, 6, {}, null, () => {})
  assert.equal(game.tick(), 3, 'must stop before due activation tick 4 while asset is still fetching')
  assert.deepEqual(res, {advanced: 3, held: true, resetCarry: true})
  assert.deepEqual(game.calls.advanceLevelsProfiled, [6])
  assert.equal(game.calls.prepareLevel, 1)
  assert.ok(reports.some(r => r.phase === 'loading' && r.to === 'w1_a'))
  assert.ok(reports.some(r => r.phase === 'waiting' && r.to === 'w1_a'))
}

// 4. Level transition triggered on the final tick of a batch still observes immediately
{
  const {stream, reports} = makeStream()
  const game = makeGame({pendingTriggerTick: 6, leadTicks: 4})
  const res = await stream.step(game, null, 6, {}, null, () => {})
  assert.deepEqual(res, {advanced: 6, held: false, resetCarry: false})
  assert.equal(game.tick(), 6)
  assert.equal(game.calls.levelStatus, 1)
  assert.ok(stream.job && stream.job.to === 'w1_a' && stream.job.at === 10)
  assert.ok(reports.some(r => r.phase === 'loading' && r.to === 'w1_a'))
}

// 5. Fallback when game lacks advanceLevelsProfiled/levelFlags (mock compatibility)
{
  const {stream} = makeStream()
  const game = makeGame()
  delete game.advanceLevelsProfiled
  delete game.levelFlags
  const res = await stream.step(game, null, 4, {}, null, () => {})
  assert.deepEqual(res, {advanced: 4, held: false, resetCarry: false})
  assert.equal(game.tick(), 4)
  assert.deepEqual(game.calls.advanceProfiled, [1, 1, 1, 1])
}

// 6. Discarding/cancelling while prepareLevel() is awaiting must free the prepared handle and never commit stale work
{
  const {stream} = makeStream()
  const game = makeGame({pendingAt: 1})
  let releasePrepare
  let freed = 0
  let committed = 0
  const renderer = {
    prepareLevel: () => new Promise(resolve => {
      releasePrepare = () => resolve({free() { freed++ }})
    }),
    commitLevel: () => { committed++ },
  }
  stream.observe(game, JSON.parse(game.levelStatus()))
  await new Promise(r => setTimeout(r, 10))
  const inFlight = stream.tick(game, renderer, {}, () => game.advance_profiled(1))
  stream.discard()
  releasePrepare()
  const res = await inFlight
  assert.equal(res, 'held')
  assert.equal(freed, 1, 'prepared handle from discarded job must be freed immediately')
  assert.equal(committed, 0, 'discarded job must never commit')
}

console.log('PASS LevelStream batched stepping, pulse split, early pending break, hold and mock fallback')
