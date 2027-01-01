import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {LevelStream as Stream, foundationFiles, heldBytes, readFoundation, CellFeed as Feed, finishCellFrame as finish} from '../../web/levels.mjs'
import {Game, policy} from '../runtime/level-player.mjs'

// The real worker stages navigation in a copy. This stack crosses multiple
// session-open/restore frames that a mocked stream sink never exercises.
{
  const camera=(id,tags=[])=>({id,name:id,tags,components:{
    Transform:{translation:[0,3,8]},Camera:{target:[0,0,0],fov:50}
  }})
  const game=new Game(JSON.stringify({
    game:{schema:1,id:'navigation',name:'Navigation',scene:'main',seed:7,
      tickLimit:600,rules:'game',environment:{},terrain:{},play:{
        levels:{version:1,initial:'a',shared:['common'],
          scenes:{a:{},b:{tags:['other'],camera:'b_cam'}}}}},
    scene:{schema:1,scene:'main',entities:[camera('a_cam'),
      {id:'common',name:'Common',components:{}},camera('b_cam',['other'])]},
    scripts:{game:''},assets:{}
  }))
  try {
    assert.throws(()=>game.reset(11,0,'missing'))
    assert.equal(JSON.parse(game.levelStatus()).id,'a')
    game.reset(11,0,'b')
    game.reset()
    const published=[]
    const stream=new Stream({version:1,initial:'a',scenes:{a:'',b:'levels/0123456789abcdef0123/'}},{},{
      policy,publish:(bundle,g,kept)=>published.push([bundle,g===game,kept]),
      asset:()=>assert.fail('a resident retry requested a file')
    })
    game.advance(2)
    assert.equal(stream.canOverlap(game),true)
    assert.equal(stream.canOverlap({}),false)
    for(const flags of [1,2,4])assert.equal(stream.canOverlap({levelFlags:()=>flags}),false)
    stream.warm={}
    assert.equal(stream.canOverlap(game),false)
    stream.warm=null
    stream.job={}
    assert.equal(stream.canOverlap(game),false)
    stream.job=null
    stream.index.stream=true
    assert.equal(stream.canOverlap(game),false)
    delete stream.index.stream
    assert.equal(stream.resetResident(game,{seed:11,seat:0,level:'a'}),false)
    assert.equal(stream.resetResident(game,{seed:11,seat:0}),false)
    assert.throws(()=>stream.resetResident(game,{seed:11,seat:1,level:'b'}),/invalid seat/)
    assert.equal(game.tick(),2)
    assert.equal(published.length,0)
    assert.equal(stream.resetResident(game,{seed:11,seat:0,level:'b'}),true)
    assert.equal(game.tick(),0)
    assert.equal(JSON.parse(game.levelStatus()).id,'b')
    assert.deepEqual(published,[[undefined,true,false]])
    const copy=game.navigationCopy()
    try {
      copy.reset()
      assert.equal(JSON.parse(copy.levelStatus()).id,'b')
      assert.deepEqual(JSON.parse(copy.levelHeader()).ids,['b_cam','common'])
      copy.reset(11,0,'a')
      assert.equal(JSON.parse(copy.levelStatus()).id,'a')
      assert.equal(JSON.parse(game.levelStatus()).id,'b')
    } finally {copy.free()}
  } finally {game.free()}
  console.log('PASS compiled level navigation, independent restart and copy')
}

class LevelStream extends Stream {
  constructor(index,files,options){super(index,files,{...options,policy})}
}
// The same compiled archive verifies each arrival. Only the GPU sink
// is replaced with the fixture recording the names of accepted cells.
function cellSink(renderer){
  return {...renderer,
    cellArchive:()=>new policy.StreamArchive(),
    cellReceive(archive,path,bytes){
      if(!archive.accept(path,bytes))return false
      renderer.cellData(new TextDecoder().decode(bytes))
      return true
    },
  }
}
class CellFeed extends Feed {
  constructor(files,asset,options){super(files,asset,{...options,policy})}
  tick(renderer,game){super.tick(cellSink(renderer),game)}
}
function finishCellFrame(renderer,...args){return finish(cellSink(renderer),...args)}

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

// A change of the level loads what the next one adds. Models that both show, and maps or a sky that are
// the same, come out of what is loaded, whatever their place there is.
{
  const seal=bytes=>({bytes:bytes.length,sha256:createHash('sha256').update(Uint8Array.from(bytes)).digest('hex')})
  const next='levels/0123456789abcdef0123/',files={
    'scenery.json':seal([1]),'scenery/foundation.mesh':seal([0]),'scenery/foundation-aa.mesh':seal([1,1,1]),'scenery/foundation-cc.mesh':seal([2,2]),
    'materials/coarse.mat':seal([5,5]),'world.sky':seal([7]),
    [next+'scenery.json']:seal([...enc.encode('{}')]),[next+'scenery/foundation.mesh']:seal([9]),[next+'scenery/foundation-bb.mesh']:seal([8,8]),
    [next+'scenery/foundation-cc.mesh']:seal([2,2]),[next+'materials/coarse.mat']:seal([6]),[next+'world.sky']:seal([7]),
  }
  const made={[next+'scenery.json']:[...enc.encode('{}')],[next+'scenery/foundation.mesh']:[9],[next+'scenery/foundation-bb.mesh']:[8,8],
    [next+'scenery/foundation-cc.mesh']:[2,2],[next+'materials/coarse.mat']:[6],[next+'world.sky']:[7]}
  const current={prefix:'',scenery:{},base:new Uint8Array([0,1,1,1,2,2]),materials:new Uint8Array([5,5]),sky:new Uint8Array([7])}
  const load=async resident=>{
    const asked=[],stream=new Stream(index,files,{policy,send:()=>{},now:()=>0,timeoutMs:1000,resident,
      asset:async(name,_module,_signal,_pending,_near,into)=>{asked.push(name);if(into){into.set(made[name]);return into}return new Uint8Array(made[name])}})
    const job={},bundle=await stream.fetch('w1_a',new AbortController(),job)
    assert.deepEqual([...bundle.base],[9,8,8,2,2])
    assert.deepEqual([[...bundle.materials],[...bundle.sky]],[[6],[7]])
    return {asked:asked.sort(),job,bundle}
  }
  const {asked,job,bundle}=await load(()=>current)
  assert.deepEqual(asked,['materials/coarse.mat','scenery.json','scenery/foundation-bb.mesh','scenery/foundation.mesh'].map(name=>next+name))
  assert.deepEqual([job.bytes,job.keptBytes],[9,3])
  assert.equal(bundle.sky,current.sky)
  // A foundation that isn't the one of the list says nothing about its files, and neither does a player that holds none.
  current.base=new Uint8Array(5)
  assert.equal(heldBytes(files,current).size,2)
  assert.deepEqual((await load(()=>current)).asked.includes(next+'scenery/foundation-cc.mesh'),true)
  assert.equal((await load(undefined)).asked.length,6)
  assert.equal(heldBytes({},{prefix:'',base:new Uint8Array(1)}).size,0)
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

  // Check exact UTF-8 members with the production reader, then evict
  // the bundle and confirm that only its digest metadata remains.
  const archive=new policy.StreamArchive()
  try {
    assert.equal(archive.region('stream/cells/c-17_-3_16.json'),'p-2_-3_1')
    assert.equal(archive.region('stream/cells/c-16_2_-1.json'),'p-1_2_-1')
    assert.equal(archive.region('stream/cells/c16_2_01.json'),'')
    assert.equal(archive.bundle('p0_0_0',bundleBytes),false)
    assert.equal(archive.accept('stream/manifests/p0_0_0.json',manifestBytes),true)
    assert.equal(archive.bundle('p0_0_0',bundleBytes),true)
    assert.equal(archive.valid('p0_0_0','c0_0_0'),true)
    assert.equal(archive.valid('p0_0_0','c1_0_0'),true)
    assert.equal(archive.valid('p0_0_0','c2_0_0'),false)
    archive.discard('p0_0_0')
    assert.equal(archive.valid('p0_0_0','c1_0_0'),false)
    assert.equal(archive.bundle('p0_0_0',bundleBytes),true)
    assert.equal(archive.accept('stream/pages/p0_0_0.json',pageBytes.slice(1)),false)
  } finally {archive.free()}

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
    cellRestore(archive,page,key) {
      if(!archive.valid(page,key))return false
      residentCells.add('stream/cells/'+key+'.json')
      return true
    },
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
    cellRestore(archive,page,key) {
      if(!archive.valid(page,key))return false
      residentCells.add('stream/cells/'+key+'.json')
      return true
    },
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
  assert.equal(feed.attempts('stream/cells/c1_0_0.json'), 3, 'tampered cell stops retrying after 3 attempts')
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
  const ready='stream/cells/c1_0_0.json',bad='stream/cells/c2_0_0.json'
  const feed=new CellFeed({[key]:{},[ready]:{},[bad]:{}},path=>{
    if(path===ready)return Promise.resolve(enc.encode('stale'))
    if(path===bad)return Promise.reject(Error('old failure'))
    return new Promise((resolve,reject)=>requests.push({resolve,reject}))
  },{every:1})
  let asking=true
  const renderer={
    cellGeneration:0,
    cellWants:()=>JSON.stringify({mode:'inline',cells:asking?(renderer.cellGeneration?[key]:[key,ready,bad]):[],pages:[]}),
    cellData:value=>delivered.push(value),
  }
  const turn=()=>new Promise(resolve=>setImmediate(resolve))
  feed.tick(renderer,{})
  assert.equal(requests.length,1)
  await turn()
  assert.equal(feed.ready.length,1)
  assert.equal(feed.attempts(bad),1)
  const old=feed.archive
  renderer.cellGeneration++
  feed.tick(renderer,{})
  assert.equal(requests.length,2)
  assert.notEqual(feed.archive,old)
  assert.equal(feed.ready.length+feed.report().failed,0)
  requests[0].resolve(enc.encode('old'))
  await turn()
  feed.tick(renderer,{})
  assert.equal(requests.length,2)
  assert.deepEqual(delivered,[])
  assert.equal(feed.report().inFlight,1)
  renderer.cellGeneration++
  feed.tick(renderer,{})
  requests[1].reject(new Error('old read failed'))
  requests[2].resolve(enc.encode('fresh'))
  asking=false
  await turn()
  feed.tick(renderer,{})
  assert.deepEqual(delivered,['fresh'])
  assert.equal(feed.report().failed,0)
  assert.equal(feed.report().installed,1)
}
console.log('PASS CellFeed ignores old queued, cached and in-flight data after replacement')

// An installed manifest authorizes the reader. The arrival of syntactically
// correct bytes alone cannot publish it or let a bundle escape the retry cap.
{
  function group(x) {
    const p=Math.floor(x/16), page=[p,0], name='p'+p+'_0_0', id='c'+x+'_0_0'
    const mk='stream/manifests/'+name+'.json', bk='stream/bundles/'+name+'.json'
    const pk='stream/pages/'+name+'.json', key='stream/cells/'+id+'.json'
    // The hash covers UTF-8 and the original exponent spelling.
    const raw='{"text":"snow ☃ \\" } ]","u":1.0000e-3,"cell":['+x+',0,0]}'
    const value=enc.encode(raw)
    const prefix='{"version":1,"page":['+p+',0],"y":0,"name":"'+name+'","cells":{'
    const pair='"'+id+'":'+raw
    const bytes=enc.encode(prefix+pair+'}}'),pageBytes=enc.encode('{}')
    function manifest(bundle){
      return enc.encode(JSON.stringify({version:1,mode:'paged',page,y:0,name,
        pageFile:{path:pk,bytes:pageBytes.length,sha256:sha256(pageBytes)},
        bundle:{path:bk,bytes:bundle.length,sha256:sha256(bundle)},
        cells:{[id]:{cell:[x,0,0],name:id,bytes:value.length,sha256:sha256(value)}}}))
    }
    return {mk,bk,pk,key,name,id,manifest,bytes,prefix,pair,files:{[mk]:manifest(bytes),[bk]:bytes}}
  }
  const a=group(0),b=group(16),c=group(-17),files={...a.files,...b.files,...c.files}
  const reads=[],shown=[]
  let demand=a.key,reject=true
  const feed=new CellFeed(files, async key=>{reads.push(key);return files[key]}, {every:1,bundleCacheLimit:2})
  const renderer={
    cellGeneration:0,
    cellWants:()=>JSON.stringify({mode:'paged',pages:[],cells:demand?[demand,demand]:[]}),
    cellData:()=>{if(reject)throw Error('renderer rejected manifest')},
    cellRestore(archive,page,id){
      if(!archive.valid(page,id))return false
      shown.push(id)
      demand=null
      return true
    },
  }
  const advance=async n=>{for(let i=0;i<n;i++){
    feed.tick(renderer,{})
    await new Promise(r=>setImmediate(r))
  }}
  await advance(7)
  assert.deepEqual(reads,[a.mk,a.mk,a.mk])
  assert.equal(feed.attempts(a.mk),3)
  assert.equal(feed.report().manifestsLoaded,0)
  reject=false
  renderer.cellGeneration++
  reads.length=0
  for(const p of [a,b,a,c,b]){
    demand=p.key
    await advance(4)
    assert.equal(demand,null)
  }
  assert.deepEqual(shown,[a.id,b.id,a.id,c.id,b.id])
  assert.deepEqual(reads,[a.mk,a.bk,b.mk,b.bk,c.mk,c.bk,b.bk])
  assert.equal(feed.report().installed,5)
  assert.equal(feed.report().inFlight,0)
  assert.equal(feed.report().failed,0)
  feed.free()

  const archive=new policy.StreamArchive()
  for(const bytes of [enc.encode(a.prefix+a.pair+','+a.pair+'}}'),
                      enc.encode(a.prefix+a.pair+'},"cells":{'+a.pair+'}}'),
                      enc.encode(a.prefix.replace('[0,0]','[8,0]')+a.pair+'}}')]){
    assert.equal(archive.accept(a.mk,a.manifest(bytes)),true)
    assert.equal(archive.bundle(a.name,bytes),false)
    assert.equal(archive.valid(a.name,a.id),false)
  }
  archive.free()
}
console.log('PASS CellFeed signed ranges, manifest rejection, duplicate reads and LRU across camera changes')

// The cost remains available to reports when an otherwise valid package
// is declined. Duplicate names may not replace an omitted member.
{
  const needed=[['scenery.json',12],['foundation.mesh',988],['coarse.mat',24]]
  const listed=['coarse.mat','foundation.mesh','scenery.json']
  const quote=(files=needed, rows=listed, cap=1024, estimate=1024)=>
    policy.pe_level_quote(JSON.stringify([files,rows,cap,estimate]))
  assert.equal(quote(),1024)
  for(const cap of [null,'1024',1023,1024.5,536870913])assert.equal(quote(needed,listed,cap),-1024)
  assert.equal(quote(needed,listed,1024,1025),-1024)
  assert.equal(quote(needed,['coarse.mat','coarse.mat','scenery.json']),-1024)
  assert.equal(quote(needed,[]),-1024)
  assert.equal(quote([...needed,['x',0]]),0)
  assert.equal(quote([...needed,['x',null]]),0)
  assert.equal(quote([...needed,['x',0.5]]),0)
  assert.equal(quote([...needed,['x',Number.MAX_SAFE_INTEGER]]),0)
  assert.equal(quote([...needed,needed[1]]),0)
  assert.equal(policy.pe_level_quote('{'),0)
  console.log('PASS compiled prefetch budget, exact package members, invalid prices and overflow')
}
