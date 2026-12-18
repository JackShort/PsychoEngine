// Build the site first, then exercise its shipped Wasm without a browser.
import assert from 'node:assert/strict'
import {readFileSync,readdirSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import test from 'node:test'
import {brotliDecompressSync} from 'node:zlib'

const site=resolve(import.meta.dirname,'../../../target/bunker/site')
const root=resolve(site,readdirSync(site).find(name=>name.startsWith('player-')))
const {files}=JSON.parse(readFileSync(resolve(root,'manifest.json')))
const path=name=>resolve(root,files[name].path)
const asset=name=>files[name].brotli?.only===1
  ?brotliDecompressSync(readFileSync(path(name)+'.br')):readFileSync(path(name))
const {initSync,Game}=await import(pathToFileURL(path('player.js')))
const {gameControls}=await import(pathToFileURL(path('embed.mjs')))
initSync({module:asset('player_bg.wasm')})

function bunker(t){
  const game=new Game(asset('world.json').toString(),asset('orders.psbc'))
  t.after(()=>game.free())
  return {game,...gameControls(game)}
}

test('paused preview leaves the camera and recording alone, ignition replays once',async t=>{
  const {game,describeParams,setParamPreview,setParam,trigger}=bunker(t)
  const initial=game.save(),lens=game.game_camera(1)
  for(const value of [.5,.94,.2,0]){
    await setParamPreview('fuse.progress',value)
    const {params}=await describeParams()
    assert.ok(Math.abs(params['fuse.progress'].value-value)<1e-6)
    assert.equal(game.game_camera(1),lens)
    assert.equal(game.save(),initial)
  }
  assert.equal(await setParam('fuse.progress',1),1)
  assert.equal(await trigger('bunker.ignite'),1)
  game.advance(2)
  const state=await describeParams()
  assert.equal(state.params['fuse.progress'].value,1)
  assert.equal(state.triggers['bunker.ignite'].count,1)
  game.seek(0)
  assert.equal((await describeParams()).triggers['bunker.ignite'].count,0)
  game.seek(2)
  assert.deepEqual(await describeParams(),state)
})

test('a held shot can animate the fuse independently of simulation ticks',async t=>{
  const {game,sequence}=bunker(t)
  await sequence({op:'load',sequence:{version:1,fps:[24,1],
    shots:[{id:'hold',range:[0,24],camera:'game',startTick:0,speed:0,muteEvents:true,
      params:{'fuse.progress':{interpolation:'linear',keys:[{frame:0,value:0},{frame:24,value:1}]}}}],
    triggers:[{frame:12,name:'bunker.ignite'}]}})
  await sequence({op:'play'})
  const half=await sequence({op:'step',seconds:.5})
  assert.equal(half.params['fuse.progress'],.5)
  assert.equal(half.triggers[0].name,'bunker.ignite')
  assert.equal(game.tick(),0)
  await sequence({op:'pause'})
  assert.equal((await sequence({op:'step',seconds:.4})).frame,12)
  assert.equal((await sequence({op:'seek',frame:6})).params['fuse.progress'],.25)
  assert.equal((await sequence({op:'clear'})).loaded,false)
})
