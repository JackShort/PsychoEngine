import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {LevelStream as Stream, foundationFiles, readFoundation, CellFeed as Feed, extractBundleCellSlices, finishCellFrame} from '../../web/levels.mjs'

import {pathToFileURL} from 'node:url'

// Exercise the same compiled player used by web/runtime.mjs. The default
// release lives at target/client. A threaded build can be supplied by path.
const app=process.env.PE_LEVEL_PLAYER?pathToFileURL(process.env.PE_LEVEL_PLAYER+'/'):new URL('../../target/client/',import.meta.url)
const bindings=await import(new URL('player.js',app))
bindings.initSync({module:new WebAssembly.Module(readFileSync(new URL('player_bg.wasm',app)))})
const policy=bindings.levelPolicy()
assert.equal(typeof policy.pe_level_observe,'function','build the current player with scripts/wasm.sh release')
class LevelStream extends Stream {
  constructor(index,files,options){super(index,files,{...options,policy})}
}
class CellFeed extends Feed {
  constructor(files,asset,options){super(files,asset,{...options,policy})}
}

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

// Each large model has a file of its own. All are asked for before the first one is there, and lie in the
// order of their names, whichever comes first.
{
  const own='levels/0123456789abcdef0123/scenery/foundation'
  const listed={[own+'-bb.mesh']:{bytes:2},'scenery/foundation-cc.mesh':{bytes:9},[own+'-aa.mesh']:{bytes:3},...files,[own+'.mesh']:{bytes:1}}
  const prefix='levels/0123456789abcdef0123/',asked=[],waiting=[]
  assert.deepEqual(foundationFiles(listed,prefix),[own+'.mesh',own+'-aa.mesh',own+'-bb.mesh'])
  const whole=readFoundation(listed,prefix,key=>{asked.push(key);return new Promise(done=>waiting.push(()=>done(new Uint8Array(listed[key].bytes).fill(asked.indexOf(key)))))})
  assert.equal(asked.length,3)
  waiting.reverse().forEach(done=>done())
  assert.deepEqual([...await whole],[0,1,1,1,2,2])
  // A reader that uses the room it is given spares the page a second copy.
  const rooms=[],filled=await readFoundation(listed,prefix,async(key,into)=>{rooms.push(into.buffer);return into.fill(into.length)})
  assert.ok(rooms.every(room=>room===filled.buffer))
  assert.deepEqual([...filled],[1,3,3,3,2,2])
  const one=enc.encode('only')
  assert.equal(await readFoundation(files,prefix,async()=>one),one)
  await assert.rejects(readFoundation(listed,prefix,async key=>{if(key.includes('-bb'))throw Error('Could not load '+key);return new Uint8Array(1)}),/foundation-bb/)
}

// The network player has the list of the page alone. A file of another length would move all after it.
{
  const source=readFileSync(new URL('../../web/network-render.mjs',import.meta.url),'utf8')
  const code=source.slice(source.indexOf('async function foundation('),source.indexOf('async function bundle('))
  const foundation=new Function(code+';return foundation')(),one=new Uint8Array([5])
  const page={bytes:1,parts:[{name:'foundation-aa',bytes:3},{name:'foundation-bb',bytes:2}]}
  const lengths={foundation:1,'foundation-aa':3,'foundation-bb':2},of=name=>name.slice('scenery/'.length,-'.mesh'.length)
  const read=async name=>new Uint8Array(lengths[of(name)]).fill(lengths[of(name)])
  assert.deepEqual([...await foundation(read,[page])],[1,3,3,3,2,2])
  assert.equal(await foundation(async()=>one,[{bytes:1}]),one)
  lengths['foundation-aa']=2
  await assert.rejects(foundation(read,[page]),/Incomplete file • foundation-aa/)
}

// A changed model in a running game brings only its own file. The others come out of what is loaded.
{
  const source=readFileSync(new URL('../../tools/live/swap.mjs',import.meta.url),'utf8')
  const from=source.indexOf('  const same='),code=source.slice(from,source.indexOf('\n  asset=',from))
  const asked=[],read=async(candidate,name)=>{asked.push(name);return new Uint8Array(candidate.files[name].bytes).fill(9)}
  const seal=bytes=>({bytes:bytes.length,sha256:createHash('sha256').update(Uint8Array.from(bytes)).digest('hex')})
  const manifest={files:{'scenery/foundation.mesh':seal([0]),'scenery/foundation-cc.mesh':seal([2,2]),'scenery/foundation-aa.mesh':seal([1,1,1])}}
  const readBase=new Function('active','manifest','base','read',code+';return readBase')(null,manifest,new Uint8Array([0,1,1,1,2,2]),read)
  const files={...manifest.files,'scenery/foundation.mesh':seal([9]),'scenery/foundation-bb.mesh':seal([9,9])}
  assert.deepEqual([...await readBase({files})],[9,1,1,1,9,9,2,2])
  assert.deepEqual(asked,['scenery/foundation.mesh','scenery/foundation-bb.mesh'])
}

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

// A level whose own pipelines still compile begins once they are ready, and
// at the latest after a minute. The game is held, and its frames go on.
for(const stuck of [false,true]){
  let clock=100,compiling=true
  const asked=[],reports=[],prepared=[]
  const stream=new LevelStream(index,files,{asset:async key=>enc.encode(key.endsWith('.json')?'{"nodes":[]}':'mesh'),
    send:(op,data)=>{if(op==='level')reports.push(data)},publish(){},now:()=>clock})
  const game=makeGame({pendingAt:2})
  const renderer={levelPipelines:(_,id,raw)=>{asked.push([id,raw]);return 5},compiling:kinds=>{assert.equal(kinds,5);return compiling},
    prepareLevel:async()=>{prepared.push(clock);return {free(){}}},commitLevel(){}}
  const step=()=>stream.step(game,renderer,1,{},null,()=>{})
  await step()
  await new Promise(done=>setTimeout(done))
  for(let i=0;i<3;i++)assert.deepEqual(await step(),{advanced:0,held:true,resetCarry:true})
  assert.equal(prepared.length,0)
  assert.deepEqual(asked,[['w1_a','{"nodes":[]}']],'the level is asked about once')
  assert.equal(reports.filter(r=>r.phase==='waiting').length,1)
  if(stuck)clock+=60000
  else compiling=false
  await step()
  assert.equal(JSON.parse(game.levelStatus()).id,'w1_a')
  assert.equal(prepared.length,1)
}

// A new streamed region and the opening scene share a package, even on
// restore. Reuse must never skip the transactional prepare/commit path.
{
  const reports = [], requests = []
  const resident = {prefix:'', scenery:{pages:[1]}, base:enc.encode('base'), materials:enc.encode('rgb'), sky:enc.encode('sky')}
  const make = (catalog, current=resident) => new LevelStream(catalog, files, {
    asset: async key => {
      requests.push(key)
      return enc.encode(key.endsWith('.json') ? '{"pages":[2]}' : 'other')
    },
    resident: () => current,
    now: () => 10,
    send: (_, report) => reports.push(report),
    publish: bundle => assert.equal(bundle.base, resident.base),
  })
  const shared = {...index, scenes:{crossing:''}, stream:{size:40}}
  const stream = make(shared)
  const game = makeGame({pendingAt:1})
  const events = []
  const renderer = {
    prepareLevel: async (g, id, raw, base, materials, sky) => {
      assert.equal(raw, JSON.stringify(resident.scenery))
      assert.equal(base, resident.base)
      assert.equal(materials, resident.materials)
      assert.equal(sky, resident.sky)
      events.push(['prepare',id,g.tick()])
      return {id}
    },
    commitLevel: (g, value) => events.push(['commit',value.id,g.tick()]),
  }
  const advance = () => game.advance_profiled(1)
  assert.equal(await stream.tick(game, renderer, {}, advance),'held')
  assert.equal(await stream.tick(game, renderer, {}, advance),'loaded')
  const decoded = enc.encode(JSON.stringify(resident.scenery)).length +
    resident.base.length + resident.materials.length + resident.sky.length
  assert.ok(reports.some(r=>r.phase==='loaded' && r.reused && r.fetchMs===0 && r.bytes===decoded))
  const origin = makeGame()
  game.navigationCopy = () => origin
  game.free = () => {}
  assert.equal(await stream.navigate(game, renderer, ()=>{}), origin)
  assert.deepEqual(events, [
    ['prepare','w1_a',0], ['commit','w1_a',1],
    ['prepare','crossing',0], ['commit','crossing',0],
  ])
  assert.deepEqual(requests,[])
  const control = new AbortController()
  await assert.rejects(stream.fetch('bad name',control), /Unknown level/)
  control.abort()
  await assert.rejects(stream.fetch('w1_a',control), /cancelled/)
  // Different package, no streamed world, or a stale active folder.
  for(const [s,id] of [
    [make({...index,stream:{size:40}}),'w1_a'],
    [make(index),'crossing'],
    [make(shared,{...resident,prefix:index.scenes.w1_a}),'w1_a'],
  ]){
    const bundle=await s.fetch(id,new AbortController())
    assert.equal(new TextDecoder().decode(bundle.base),'other')
  }
  assert.equal(requests.length,6)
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
  const baseInput = {moveX: 0, lookY: -0.25}
  const baseKey = JSON.stringify(baseInput)
  const res = await stream.step(game, null, 6, baseInput, {lookX: 0.5, lookDY: 0.8}, pulse => {
    const key = pulse ? JSON.stringify({...baseInput, ...pulse}) : baseKey
    if (pulse || key !== controlKey) game.controls(key)
    controlKey = pulse ? null : key
  })
  assert.deepEqual(res, {advanced: 6, held: false, resetCarry: false})
  assert.equal(game.tick(), 6)
  assert.deepEqual(game.calls.advanceLevelsProfiled, [1, 5])
  assert.equal(game.calls.levelStatus, 0)
  assert.equal(game.calls.controls.length, 2)
  assert.deepEqual(JSON.parse(game.calls.controls[0].s), {...baseInput, lookX: 0.5, lookDY: 0.8})
  assert.deepEqual(JSON.parse(game.calls.controls[1].s), baseInput)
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

// ---------------------------------------------------------------------------
// CellFeed unit tests: inline mode, paged manifest + bundle mode, SHA-256
// verification, tamper detection and graceful empty-cell fallback.
// ---------------------------------------------------------------------------
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex')
const drainMicrotasks = async () => {
  for (let i = 0; i < 8; i++) await new Promise(r => setTimeout(r, 2))
}

function makePack(cell, extra = {}) {
  return {
    cell,
    name: `c${cell[0]}_${cell[1]}_${cell[2]}`,
    size: 32,
    segments: 2,
    heights: Array(9).fill(0),
    proxies: [],
    actors: [],
    roots: {},
    entities: 1,
    ...extra,
  }
}

function makePage(page, y) {
  return {
    page,
    y,
    size: 32,
    segments: 4,
    stride: 4,
    side: 17,
    origin: [page[0] * 16, page[1] * 16],
    heights: Array(17 * 17).fill(0),
    colors: Array(17 * 17).fill(0x6a7f4a),
    cells: [],
  }
}

// 7. Paged manifest & per-page bundle fetching: verifies manifest first, fetches bundle once,
//    reuses cached bundle for sibling cells, and installs both cells + far page.
{
  const c0Text = JSON.stringify(makePack([0, 0, 0]))
  const c1Text = JSON.stringify(makePack([1, 0, 0]))
  const c0Bytes = enc.encode(c0Text)
  const c1Bytes = enc.encode(c1Text)
  const pageBytes = enc.encode(JSON.stringify(makePage([0, 0], 0)))
  const bundleText = `{"version":1,"page":[0,0],"y":0,"name":"p0_0_0","cells":{"c0_0_0":${c0Text},"c1_0_0":${c1Text}}}`
  const bundleBytes = enc.encode(bundleText)

  // Verify raw slice extractor reproduces exact canonical cell bytes.
  const slices = extractBundleCellSlices(bundleBytes)
  assert.equal(slices.size, 2)
  assert.equal(sha256(slices.get('c0_0_0')), sha256(c0Bytes))
  assert.equal(sha256(slices.get('c1_0_0')), sha256(c1Bytes))

  const manifestObj = {
    version: 1,
    mode: 'paged',
    page: [0, 0],
    y: 0,
    name: 'p0_0_0',
    pageFile: {path: 'stream/pages/p0_0_0.json', bytes: pageBytes.byteLength, sha256: sha256(pageBytes)},
    bundle: {path: 'stream/bundles/p0_0_0.json', bytes: bundleBytes.byteLength, sha256: sha256(bundleBytes)},
    cellCount: 2,
    cells: {
      c0_0_0: {cell: [0, 0, 0], name: 'c0_0_0', bytes: c0Bytes.byteLength, sha256: sha256(c0Bytes)},
      c1_0_0: {cell: [1, 0, 0], name: 'c1_0_0', bytes: c1Bytes.byteLength, sha256: sha256(c1Bytes)},
    },
  }
  const manifestBytes = enc.encode(JSON.stringify(manifestObj))

  const store = {
    'stream/manifests/p0_0_0.json': manifestBytes,
    'stream/bundles/p0_0_0.json': bundleBytes,
    'stream/pages/p0_0_0.json': pageBytes,
  }
  const pagedFiles = Object.fromEntries(Object.entries(store).map(([k, v]) => [k, {bytes: v.byteLength}]))
  const fetched = []
  const installedPayloads = []
  const residentCells = new Set()
  let residentPage = false

  const renderer = {
    cellWants: () => JSON.stringify({
      mode: 'paged',
      pages: residentPage ? [] : ['stream/pages/p0_0_0.json'],
      cells: ['stream/cells/c0_0_0.json', 'stream/cells/c1_0_0.json'].filter(k => !residentCells.has(k)),
      manifests: [],
      bundles: [],
      stats: {pages: residentPage ? 1 : 0, packs: residentCells.size},
      instances: [0, 0, 0],
    }),
    cellData: payload => {
      const obj = JSON.parse(payload)
      installedPayloads.push(obj)
      if (obj.page && obj.heights) residentPage = true
      else if (obj.page && obj.cells && !obj.pageFile) {
        for (const ck of Object.keys(obj.cells)) residentCells.add(`stream/cells/${ck}.json`)
      }
    },
  }

  const feed = new CellFeed(pagedFiles, async key => {
    fetched.push(key)
    return store[key]
  }, {every: 1, limit: 4, index: {stream: {manifest: {mode: 'paged'}}}})

  for (let step = 0; step < 6; step++) {
    feed.tick(renderer, {})
    await drainMicrotasks()
  }

  assert.equal(residentPage, true, 'catalogue page should install')
  assert.deepEqual([...residentCells].sort(), ['stream/cells/c0_0_0.json', 'stream/cells/c1_0_0.json'])
  assert.equal(fetched.filter(k => k === 'stream/manifests/p0_0_0.json').length, 1, 'manifest fetched once')
  assert.equal(fetched.filter(k => k === 'stream/bundles/p0_0_0.json').length, 1, 'bundle fetched once for both cells')
  const rep = feed.report()
  assert.equal(rep.failed, 0)
  assert.equal(rep.manifestsLoaded, 1)
  assert.equal(rep.bundlesLoaded, 1)
  assert.equal(rep.installed, 3, '2 cells + 1 page installed')

  // A film seek has no spare frames for the live feedback loop. A shared
  // bundle is fetched once per demand, with all requested cells installed.
  residentPage=false
  residentCells.clear()
  fetched.length=0
  renderer.cellWantsAt=(game,...eye)=>{
    assert.deepEqual(eye,[-33,12,7])
    const req=JSON.parse(renderer.cellWants())
    if(!residentPage)req.manifests=['stream/manifests/p0_0_0.json']
    return JSON.stringify(req)
  }
  const read=async key=>{fetched.push(key);return store[key]}
  await finishCellFrame(renderer,{},[-33,12,7],read)
  assert.equal(fetched.length,3)
  assert.equal(residentCells.size,2)
  await finishCellFrame(renderer,{},[-33,12,7],read)
  assert.equal(fetched.length,3)
  residentCells.clear()
  await assert.rejects(finishCellFrame(renderer,{},[-33,12,7],async ()=>enc.encode('{"cells":{}}')),/missing film cell/)
  assert.ok(installedPayloads.some(p => p.pageFile && p.mode === 'paged'), 'manifest forwarded to renderer')
}

// 8. Tampered page bundle and tampered bundled cell fail SHA-256 verification cleanly without crashing/stalling.
{
  const c0Text = JSON.stringify(makePack([0, 0, 0]))
  const c1GoodText = JSON.stringify(makePack([1, 0, 0]))
  const c1BadText = JSON.stringify(makePack([1, 0, 0], {entities: 999}))
  const c0Bytes = enc.encode(c0Text)
  const c1GoodBytes = enc.encode(c1GoodText)
  const pageBytes = enc.encode(JSON.stringify(makePage([0, 0], 0)))

  // Bundle outer hash matches manifest.bundle, BUT c1_0_0 inside the bundle does not match manifest.cells.c1_0_0!
  const bundleBytes = enc.encode(
    `{"version":1,"page":[0,0],"y":0,"name":"p0_0_0","cells":{"c0_0_0":${c0Text},"c1_0_0":${c1BadText}}}`
  )
  const manifestObj = {
    version: 1,
    mode: 'paged',
    page: [0, 0],
    y: 0,
    name: 'p0_0_0',
    pageFile: {path: 'stream/pages/p0_0_0.json', bytes: pageBytes.byteLength, sha256: sha256(pageBytes)},
    bundle: {path: 'stream/bundles/p0_0_0.json', bytes: bundleBytes.byteLength, sha256: sha256(bundleBytes)},
    cellCount: 2,
    cells: {
      c0_0_0: {cell: [0, 0, 0], name: 'c0_0_0', bytes: c0Bytes.byteLength, sha256: sha256(c0Bytes)},
      c1_0_0: {cell: [1, 0, 0], name: 'c1_0_0', bytes: c1GoodBytes.byteLength, sha256: sha256(c1GoodBytes)},
    },
  }
  const store = {
    'stream/manifests/p0_0_0.json': enc.encode(JSON.stringify(manifestObj)),
    'stream/bundles/p0_0_0.json': bundleBytes,
    'stream/pages/p0_0_0.json': pageBytes,
  }
  const pagedFiles = Object.fromEntries(Object.entries(store).map(([k, v]) => [k, {bytes: v.byteLength}]))
  const residentCells = new Set()
  const renderer = {
    cellWants: () => JSON.stringify({
      pages: [],
      cells: ['stream/cells/c0_0_0.json', 'stream/cells/c1_0_0.json'].filter(k => !residentCells.has(k)),
      stats: {packs: residentCells.size},
      instances: [0, 0, 0],
    }),
    cellData: payload => {
      const obj = JSON.parse(payload)
      if (obj.page && obj.cells && !obj.pageFile) {
        for (const ck of Object.keys(obj.cells)) residentCells.add(`stream/cells/${ck}.json`)
      }
    },
  }
  // Notice: auto-detects paged mode even WITHOUT passing index (matching web/runtime.mjs 2-arg call!).
  const feed = new CellFeed(pagedFiles, async key => store[key], {every: 1})
  for (let step = 0; step < 8; step++) {
    feed.tick(renderer, {})
    await drainMicrotasks()
  }
  assert.equal(residentCells.has('stream/cells/c0_0_0.json'), true, 'untampered sibling cell installs cleanly')
  assert.equal(residentCells.has('stream/cells/c1_0_0.json'), false, 'tampered bundled cell stays empty')
  assert.ok(feed.report().failed >= 1, 'tampered bundled cell increments failed counter')
  assert.equal(feed.failed.get('stream/cells/c1_0_0.json'), 3, 'tampered cell stops retrying after 3 attempts')
}

// 9. Tampered outer bundle bytes fail bundle SHA-256 verification and stop retrying after 3 attempts.
{
  const c0Text = JSON.stringify(makePack([0, 0, 0]))
  const c0Bytes = enc.encode(c0Text)
  const goodBundle = enc.encode(`{"version":1,"page":[0,0],"y":0,"name":"p0_0_0","cells":{"c0_0_0":${c0Text}}}`)
  const tamperedBundle = new Uint8Array(goodBundle)
  tamperedBundle[tamperedBundle.length - 2] ^= 1
  const pageBytes = enc.encode(JSON.stringify(makePage([0, 0], 0)))
  const manifestObj = {
    version: 1,
    mode: 'paged',
    page: [0, 0],
    y: 0,
    name: 'p0_0_0',
    pageFile: {path: 'stream/pages/p0_0_0.json', bytes: pageBytes.byteLength, sha256: sha256(pageBytes)},
    bundle: {path: 'stream/bundles/p0_0_0.json', bytes: goodBundle.byteLength, sha256: sha256(goodBundle)},
    cellCount: 1,
    cells: {c0_0_0: {cell: [0, 0, 0], name: 'c0_0_0', bytes: c0Bytes.byteLength, sha256: sha256(c0Bytes)}},
  }
  const store = {
    'stream/manifests/p0_0_0.json': enc.encode(JSON.stringify(manifestObj)),
    'stream/bundles/p0_0_0.json': tamperedBundle,
  }
  const pagedFiles = Object.fromEntries(Object.entries(store).map(([k, v]) => [k, {bytes: v.byteLength}]))
  let bundleAttempts = 0
  const renderer = {
    cellWants: () => JSON.stringify({mode: 'paged', pages: [], cells: ['stream/cells/c0_0_0.json'], stats: {}, instances: [0, 0, 0]}),
    cellData: () => {},
  }
  const feed = new CellFeed(pagedFiles, async key => {
    if (key === 'stream/bundles/p0_0_0.json') bundleAttempts++
    return store[key]
  }, {every: 1})
  for (let step = 0; step < 10; step++) {
    feed.tick(renderer, {})
    await drainMicrotasks()
  }
  assert.equal(bundleAttempts, 3, 'tampered bundle stops retrying after 3 attempts')
  assert.equal(feed.report().failed, 1)
  assert.equal(feed.report().installed, 0)
}

// 10. Inline mode (<= 4,096 cells) remains 100% backward compatible.
{
  const c0Bytes = enc.encode(JSON.stringify(makePack([0, 0, 0])))
  const pageBytes = enc.encode(JSON.stringify(makePage([0, 0], 0)))
  const store = {
    'stream/cells/c0_0_0.json': c0Bytes,
    'stream/pages/p0_0_0.json': pageBytes,
  }
  const inlineFiles = Object.fromEntries(Object.entries(store).map(([k, v]) => [k, {bytes: v.byteLength}]))
  const installed = new Set()
  const renderer = {
    cellWants: () => JSON.stringify({
      mode: 'inline',
      pages: installed.has('page') ? [] : ['stream/pages/p0_0_0.json'],
      cells: installed.has('cell') ? [] : ['stream/cells/c0_0_0.json'],
      stats: {},
      instances: [0, 0, 0],
    }),
    cellData: payload => {
      const obj = JSON.parse(payload)
      installed.add(obj.page ? 'page' : 'cell')
    },
  }
  const feed = new CellFeed(inlineFiles, async key => store[key], {every: 1})
  for (let step = 0; step < 4; step++) {
    feed.tick(renderer, {})
    await drainMicrotasks()
  }
  assert.deepEqual([...installed].sort(), ['cell', 'page'])
  assert.equal(feed.report().installed, 2)
  assert.equal(feed.report().failed, 0)
  installed.clear()
  renderer.cellWantsAt=renderer.cellWants
  const eye=[0,1,0]
  await finishCellFrame(renderer,{},eye,async key=>store[key])
  assert.deepEqual([...installed].sort(), ['cell','page'])
  installed.clear()
  await assert.rejects(finishCellFrame(renderer,{},eye,async ()=>{throw Error('hash mismatch')}),/hash mismatch/)
  await assert.rejects(finishCellFrame({...renderer,cellData(){}},{},eye,async key=>store[key]),/incomplete streamed film frame/)
  await assert.rejects(finishCellFrame(renderer,{},[NaN,1,2],async key=>store[key]),/missing streamed film camera/)
}

console.log('PASS CellFeed inline, paged manifest/bundle verification, tamper handling and retry caps')

// 11. Lifted scene count cap (>32 up to 4096) and CellFeed defaults (limit=16, bundleCacheLimit=32).
{
  const makeScenes = count => {
    const scenes = {s0: ''}
    for (let i = 1; i < count; i++) {
      scenes['s' + i] = `levels/${i.toString(16).padStart(20, '0')}/`
    }
    return {version: 1, initial: 's0', scenes}
  }
  const stream64 = new LevelStream(makeScenes(64), {}, {asset: async () => new Uint8Array(), send() {}, publish() {}, now: () => 0})
  assert.equal(Object.keys(stream64.index.scenes).length, 64)
  const stream4096 = new LevelStream(makeScenes(4096), {}, {asset: async () => new Uint8Array(), send() {}, publish() {}, now: () => 0})
  assert.equal(Object.keys(stream4096.index.scenes).length, 4096)
  assert.throws(() => new LevelStream(makeScenes(4097), {}, {asset: async () => new Uint8Array(), send() {}, publish() {}, now: () => 0}), /Invalid level index/)

  const defaultFeed = new CellFeed({}, async () => new Uint8Array())
  assert.equal(defaultFeed.limit, 16)
  assert.equal(defaultFeed.bundleCacheLimit, 32)
}
console.log('PASS LevelStream >32 scenes up to 4096 and CellFeed lifted defaults')

// A successful warm scene replacement keeps paths and coordinates but must
// discard queued rows, bundle slices, failed retries, and older in-flight reads.
{
  const key='stream/cells/c0_0_0.json'
  const requests=[], delivered=[]
  const feed=new CellFeed({[key]:{}},()=>new Promise((resolve,reject)=>requests.push({resolve,reject})),{every:1})
  let asking=true
  const renderer={
    cellGeneration:0,
    cellWants:()=>JSON.stringify({mode:'inline',cells:asking?[key]:[],pages:[]}),
    cellData:value=>delivered.push(value),
  }
  const turn=()=>new Promise(resolve=>setImmediate(resolve))
  feed.tick(renderer,{})
  assert.equal(requests.length,1)
  feed.manifests.set('p0_0_0',{old:true})
  feed.bundles.set('p0_0_0',{old:true})
  feed.failed.set('stream/pages/p0_0_0.json',3)
  feed.enqueue('stream/pages/p0_0_0.json','stale')
  renderer.cellGeneration++
  feed.tick(renderer,{})
  assert.equal(requests.length,2)
  assert.equal(feed.manifests.size+feed.bundles.size+feed.failed.size,0)
  requests[0].resolve(enc.encode('old'))
  await turn()
  feed.tick(renderer,{})
  assert.equal(requests.length,2)
  assert.deepEqual(delivered,[])
  assert.equal(feed.flight.size,1)
  renderer.cellGeneration++
  feed.tick(renderer,{})
  requests[1].reject(new Error('old read failed'))
  requests[2].resolve(enc.encode('fresh'))
  asking=false
  await turn()
  feed.tick(renderer,{})
  assert.deepEqual(delivered,['fresh'])
  assert.equal(feed.failed.size,0)
  assert.equal(feed.report().installed,1)
}
console.log('PASS CellFeed ignores old queued, cached and in-flight data after replacement')
