// Black-box proof using the sealed player and ordinary game renderer of each export.
import assert from 'node:assert/strict'
import {mkdir, readFile, writeFile} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {serve, initFixture, openGPU} from './harness.mjs'

const [dist, out, mode] = process.argv.slice(2)
const native = JSON.parse(await readFile(resolve(out,'native.json')))
const scenarios = Object.entries(native.scenarios).filter(([,entry])=>entry.export)
const hash = bytes => createHash('sha256').update(bytes).digest('hex')
const save = (name,value) => writeFile(resolve(out,name),JSON.stringify(value,null,2)+'\n')
const close = (a,b,tolerance=1e-5) => assert.ok(Math.abs(a-b) < tolerance,[a,b,tolerance].join(' / '))

function verifyGame(g, seed, entry) {
  g.reset(seed,0)
  assert.equal(g.digest(),entry.initialDigest)
  assert.equal(g.advance(90),90)
  assert.equal(g.digest(),entry.checkpoint)
  const snapshot=g.save()
  g.advance(entry.tick-90)
  assert.equal(g.digest(),entry.digest)
  const ledger=g.ledger()
  const current=JSON.parse(ledger).play
  assert.deepEqual(current.state,entry.state)
  const actors=JSON.parse(g.motion_sample('["east","west"]',1)).actors
  for(const name of ['east','west']){
    actors[name].translation.forEach((value,i)=>close(value,entry.poses[name][i]))
  }
  for(const state of Object.values(current.extensions??{})) {
    if (state.state) assert.equal(state.state,'AAAAAA==','provider query leaked guest memory')
  }
  g.seek(90)
  g.advance(entry.tick-90)
  assert.equal(g.digest(),entry.digest)
  assert.ok(g.ledger()===ledger)
  g.restore(snapshot)
  g.advance(entry.tick-90)
  assert.ok(g.ledger()===ledger)
  return {digest:g.digest(),state:current.state,actors,seek:true,restore:true}
}

async function portable(label,entry) {
  const app=resolve(dist,label,entry.export.client)
  const get=name=>readFile(resolve(app,name))
  const [wasm,source,code]=await Promise.all(['player_bg.wasm','world.json','orders.psbc'].map(get))
  assert.equal(hash(wasm),entry.export.playerSha256)
  assert.equal(hash(source),entry.export.worldSha256)
  assert.equal(hash(code),entry.export.codeSha256)
  const {Game,initSync}=await import(pathToFileURL(resolve(app,'player.js')).href)
  initSync({module:wasm})
  const project=JSON.parse(source)
  const g=new Game(source.toString(),code)
  const row={build:entry.export.build,playerSha256:hash(wasm)}
  try {
    Object.assign(row,verifyGame(g,project.game.seed,entry))
  } finally { g.free() }
  if(label==='combined') {
    row.rejections=[]
    for(const slot of ['water.surface','water.render']){
      const missing=structuredClone(project)
      const plugin=missing.game.play.plugins.sample
      plugin.grants=plugin.grants.filter(id=>id!==slot)
      assert.throws(()=>new Game(JSON.stringify(missing),code).free())
      row.rejections.push('denied '+slot)
    }
    const conflict=structuredClone(project)
    conflict.game.play.plugins.alternate=conflict.game.play.plugins.sample
    assert.throws(()=>new Game(JSON.stringify(conflict),code).free())
    row.rejections.push('duplicate provider')
  }
  return row
}

const player={}
for(const [label,entry] of scenarios){
  player[label]=await portable(label,entry)
}
function trapResult(game,entry,seed){
  game.reset(seed,0)
  game.advance(entry.tick)
  const before=game.ledger()
  let error=''
  try { game.advance(1) } catch (e) { error=String(e) }
  return {tick:game.tick(),unchanged:before===game.ledger(),digest:game.digest(),error:error.slice(0,400)}
}
function checkTrap(result){
  assert.equal(result.tick,native.sensorTrap.tick)
  assert.ok(result.unchanged)
  assert.equal(result.digest,native.sensorTrap.digest)
  assert.match(result.error,/unreachable/)
  return result
}
if(native.sensorTrap){
  const entry=native.sensorTrap
  const folder=resolve(dist,'sensorTrap',entry.export.client)
  const {Game,initSync}=await import(pathToFileURL(resolve(folder,'player.js')).href)
  const content=await readFile(resolve(folder,'world.json'),'utf-8')
  initSync({module:await readFile(resolve(folder,'player_bg.wasm'))})
  const game=new Game(content,await readFile(resolve(folder,'orders.psbc')))
  try { player.sensorTrap=checkTrap(trapResult(game,entry,JSON.parse(content).game.seed)) }
  finally { game.free() }
}
assert.deepEqual(player.baseline,player.restored)
await save('portable.json',player)
console.log('Portable player matched native simulation, seek and restore for',Object.keys(player))

// GPU proof. Screen center and an interior grid all miss the marker triangle.
// The same marker still renders in the no-slot control and the active pass.
const eye=[0,4,7], target=[0,0,0], fov=45
const camera={eye,target,fov,jitter:false,alpha:1,cut:true,clearGi:true,effects:false,seconds:3}
const grid=[[.5,.5],[.45,.4],[.55,.4],[.45,.5],[.55,.5],[.45,.6],[.5,.6],[.55,.6]]
const marker=[.15,.15]
async function paint(browser,url,compact,profile,label,entry){
  const width=compact?640:960,height=compact?360:540
  const page=await browser.newPage({viewport:{width,height}})
  const errors=[]
  page.on('pageerror',e=>errors.push(String(e)))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  page.on('crash',()=>errors.push('GPU page crashed'))
  try {
    await page.goto(url)
    const client=label+'/'+entry.export.client
    const fixture=await initFixture(page,{width,height,client,content:client,compact})
    const row=await page.evaluate(async({entry,camera,points})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(world.game.seed,0)
      g.advance(90)
      const checkpoint=g.save()
      const halfway=g.digest()
      g.advance(entry.tick-90)
      const digest=g.digest(), state=JSON.parse(g.ledger()).play.state
      g.seek(90)
      g.advance(entry.tick-90)
      const sought=g.digest()
      g.restore(checkpoint)
      g.advance(entry.tick-90)
      await draw(camera,4)
      const report=JSON.parse(r.report())
      const graph=JSON.parse(r.frame_graph())
      const hdr=JSON.parse(await r.resolvedSamples(JSON.stringify(points)))
      const center=await r.resolvedPixels(hdr.width/2,hdr.height/2,1,1)
      const poses=JSON.parse(g.motion_sample('["east","west"]',1)).actors
      return {
        tick:g.tick(), frame:r.frame_number(), graphFrame:graph.frame, state, poses,
        digest, halfway, sought, restored:g.digest(),
        center:[...center], hdr, providers:report.providers,
        stages:graph.stages.map(p=>p.name).filter(id=>id.startsWith("plugin.")),
        packages:report.extensions?.packages?.map(p=>p.id)??[],
      }
    },{entry,camera,points:[...grid,marker]})
    row.adapter=fixture.adapter
    row.build=entry.export.build
    row.image=profile+'/'+label+'.png'
    row.pngSha256=hash(await page.screenshot({path:resolve(out,row.image)}))
    assert.deepEqual(errors,[])
    assert.equal(row.tick,entry.tick)
    assert.equal(row.halfway,entry.checkpoint)
    assert.equal(row.digest,entry.digest)
    assert.equal(row.sought,entry.digest)
    assert.equal(row.restored,entry.digest)
    assert.deepEqual(row.state,entry.state)
    assert.equal(row.graphFrame,row.frame)
    assert.equal(row.hdr.gpuFrame,row.frame)
    if(!native.preview) assert.deepEqual(row.providers,entry.providers)
    const marked=!['baseline','restored','dry'].includes(label)
    assert.deepEqual(row.stages,marked?['plugin.sample.surfaceDraw']:[])
    assert.deepEqual(row.packages,marked?['sample']:[])
    row.center.forEach((v,i)=>close(v,row.hdr.samples[0].rgb[i]))
    for(const name of ['east','west']){
      row.poses[name].translation.forEach((v,i)=>close(v,entry.poses[name][i]))
    }
    if (marked) {
      const sample=row.hdr.samples.at(-1)
      assert.ok(sample.rgb[0]>1.8 && sample.rgb[1]<.12 && sample.rgb[2]>.65,JSON.stringify(sample))
    }
    const centerDepth=row.hdr.samples[0].depthMeters
    const plane=entry.providers['water.render'] ? -2 : 0
    const expected=Math.hypot(...eye)*(eye[1]-plane)/eye[1]
    console.log(profile,label,entry.export.build,{depth:centerDepth,center:row.center})
    close(centerDepth,expected,.08)
    return row
  } finally { await page.close() }
}

function difference(before,after){
  return grid.map((_,i)=>{
    const a=before.hdr.samples[i],b=after.hdr.samples[i]
    return {uv:a.uv,depth:b.depthMeters-a.depthMeters,
      rgb:Math.hypot(...a.rgb.map((v,j)=>v-b.rgb[j]))}
  })
}
function verifyProfile(rows) {
  const comparisons={}
  const check=(first,second,changed)=>{
    const a=rows[first],b=rows[second]
    assert.deepEqual(a.state,b.state)
    assert.deepEqual(a.poses,b.poses)
    const changes=difference(a,b)
    if(changed){
      assert.ok(changes[0].rgb>.025,JSON.stringify(changes))
      assert.ok(changes.filter(x=>x.rgb>.02).length>=6,JSON.stringify(changes))
      assert.ok(changes.every(x=>x.depth>2.5),JSON.stringify(changes))
    }else{
      assert.ok(changes.every(x=>x.rgb<.015 && Math.abs(x.depth)<.01),JSON.stringify(changes))
    }
    comparisons[first+'To'+second[0].toUpperCase()+second.slice(1)] = changes
  }
  check('baseline','control',false)
  check('baseline','restored',false)
  if(!native.preview){
    check('control','render',true)
    check('surface','combined',true)
  }
  return comparisons
}

if(mode==='--browser'){
  const browser=await openGPU()
  const server=await serve(dist,{fixture:true})
  const report={browser:browser.version(),camera,grid,marker,profiles:{}}
  try {
    if(native.sensorTrap){
      const page=await browser.newPage()
      try{
        await page.goto(server.url)
        await page.evaluate(async entry=>{
          const dir='./sensorTrap/'+entry.export.client+'/'
          const {Game,default:init}=await import(dir+'player.js')
          await init()
          const content=await (await fetch(dir+'world.json')).text()
          const bytes=await (await fetch(dir+'orders.psbc')).arrayBuffer()
          globalThis.args={entry,seed:JSON.parse(content).game.seed,game:new Game(content,new Uint8Array(bytes))}
        },native.sensorTrap)
        report.sensorTrap=checkTrap(await page.evaluate(({game,entry,seed}=globalThis.args)=>{
          game.reset(seed,0)
          game.advance(entry.tick)
          const before=game.ledger()
          let error=''
          try {game.advance(1)} catch(e){error=String(e)}
          return {tick:game.tick(),unchanged:before===game.ledger(),digest:game.digest(),error:error.slice(0,400)}
        }))
      }finally{await page.close()}
    }
    for(const compact of [false,true]){
      const profile=compact?'compact':'standard'
      await mkdir(resolve(out,profile),{recursive:true})
      const rows={}
      for(const [label,entry] of scenarios) {
        rows[label]=await paint(browser,server.url,compact,profile,label,entry)
      }
      report.profiles[profile]={rows,comparisons:verifyProfile(rows)}
      await save('browser.json',report)
    }
  }finally{
    await browser.close()
    await server.close()
  }
}
