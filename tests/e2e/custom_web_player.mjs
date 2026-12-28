// Invoked by custom_player.py with the compiled player, the same project
// used on desktop, and the digest that desktop reached after five ticks.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {
  Game, SoundBank, initSync, runArtSlice, runInterfaceSlice, runOceanBuoyancySlice, verifyGoldenMath,
} from '../../web/player.mjs'

const [wasm,project,desktopDigest,stockWasm,stockDigest]=process.argv.slice(2)
const module=new WebAssembly.Module(readFileSync(wasm))
assert.deepEqual(WebAssembly.Module.imports(module),[])
const {exports:e}=initSync({module})
assert.equal(e.pe_profile_clock.get(0),null)
for(const name of [
  'pe_gpu_open_scene','pe_gpu_frame_game','pe_gpu_ui_load','pe_gpu_ui_frame','pe_gpu_ui_route_events',
  'pe_game_attach_wasm','pe_game_wasm_prepare_step','pe_game_wasm_commit_step','pe_game_command',
  'pe_sound_probe_open','pe_sound_mix','pe_game_profile','pe_game_take_tick_spans',
])assert.equal(typeof e[name],'function',name)

const read=path=>readFileSync(join(project,path),'utf8')
const game=JSON.parse(read('game.json'))
const scene=JSON.parse(read('scenes/main.scene.json'))
const world={game,scenes:{main:scene},scripts:{game:read('scripts/game.venom')}}
const instance=new Game(world)
try{
  const initial=JSON.parse(instance.status())
  assert.deepEqual(initial.linked,['pe-ocean','stand-in-units'])
  assert.deepEqual(initial.activePlugins,['stand-in-units'])
  assert.deepEqual(initial.nativeStates,{'stand-in-units':'AAAAAA=='})
  instance.instrument(true)
  instance.advance_profiled(5)
  const status=JSON.parse(instance.status())
  assert.deepEqual(status.nativeStates,{'stand-in-units':'AQAAAA=='})
  assert.equal(status.tick,5)
  assert.equal(status.digest,desktopDigest)
  const spans=instance.tick_spans()
  assert.equal(spans.length,40)
  assert.ok(spans[7]>spans[1]&&spans[1]>0)
  const saved=instance.save()
  instance.advance(3)
  instance.restore(saved)
  assert.equal(instance.digest(),desktopDigest)
  instance.seek(0)
  assert.equal(instance.tick(),0)
  instance.seek(5)
  assert.equal(instance.digest(),desktopDigest)
  instance.reset(1,0)
  assert.deepEqual(JSON.parse(instance.status()).nativeStates,initial.nativeStates)
}finally{instance.free()}
assert.throws(()=>new Game({...world,game:{...game,pluginConfigs:{missing:{}}}}))
assert.equal(verifyGoldenMath().ok,true)
assert.ok(runArtSlice().shapeVerts>0)
assert.ok(runInterfaceSlice().quadCount>0)
assert.ok(Number.isFinite(runOceanBuoyancySlice().buoySphereY))
const {config,mix,digest}=JSON.parse(readFileSync(new URL('../fixtures/spatial-audio.json',import.meta.url)))
const audio=new SoundBank(config)
try{
  assert.equal(audio.mix(JSON.stringify({...mix,stem:null})).length,mix.samples*2)
  assert.equal(JSON.parse(audio.report()).digest,digest.mix)
}finally{audio.free()}
const plain=structuredClone(world)
delete plain.game.pluginConfigs
for(const binary of [wasm,stockWasm]){
  initSync({module:readFileSync(binary)})
  const stock=new Game(plain)
  try{
    stock.advance(5)
    assert.equal(stock.digest(),stockDigest,binary)
    stock.seek(1)
    stock.seek(5)
    assert.equal(stock.digest(),stockDigest,binary)
  }finally{stock.free()}
}
console.log(JSON.stringify({exports:Object.keys(e).length,digest:desktopDigest,stockDigest,audio:digest.mix}))
