// Probe an authored collider, independently of mixer sample tests. An exported
// scene can also supply its compiled rules for a reference player comparison.
import assert from 'node:assert/strict'
import {existsSync,readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const app = resolve(process.argv[2] || 'target/client')
const {Game,SoundProbe,initSync} = await import(pathToFileURL(resolve(app,'player.js')))
initSync({module:readFileSync(resolve(app,'player_bg.wasm'))})
const rules = resolve(app,'orders.venom')
const blank = {
  scripts:{hall:''},
  game:{schema:1,id:'hall',name:'Hall',rules:'hall',scene:'main',seed:1,tickLimit:4000,terrain:{form:'flat',water:'dry'},
    environment:{},play:{state:{},physics:{}}},
  scene:{schema:1,scene:'main',entities:[
    {id:'camera',name:'Eye',components:{Transform:{translation:[0,2,6]},Camera:{target:[0,2,0],fov:45}}}
  ]}
}
const project = existsSync(rules) ? JSON.parse(readFileSync(resolve(app,'world.json'),'utf8')) : blank
project.scene.entities.push({id:'blocker',name:'Blocker',components:{
  Transform:{translation:[3,2,0]}, Body:{kind:'static',layer:4,shape:{type:'box',halfExtents:[.2,1,1]}}
}})
const game = new Game(JSON.stringify(project),existsSync(rules) ? readFileSync(rules) : new Uint8Array())
const tone = [{id:'n',type:'oscillator',hz:330}]
const graphs = {hum:{continuous:true,nodes:tone}, tick:{duration:.1,nodes:tone}}
const open = (occlusion={},zones=[],extra={}) => SoundProbe.open(JSON.stringify({graphs,graphMix:{zones,spatial:{occlusion,...extra}}}))
const hear = (probe,tick,packets=[],eye=[0,2,0]) => JSON.parse(probe.measure(game,...eye,JSON.stringify(packets),tick))
const hum = (tick,instance,at=[6,2,0]) => ({tick,packet:{cue:'hum',instance,at}})
const startDigest = game.digest()
const blocked = (voice,gain=.2,hz=710) => ({voice,obstruction:[Math.fround(gain),hz,1,20000]})
const direct = (p,tick,sounds) => hear(p,tick,sounds).map(({voice,obstruction}) =>
  ({voice,obstruction:obstruction.map(Math.fround)}))
try {
  assert.equal(SoundProbe.open('{}'),undefined)
  assert.equal(open({enabled:false}),undefined)
  assert.throws(() => open({rays:65}),/occlusion/)
  const probe = open({materials:{stone:{transmission:.2,lowpass:710}},surfaces:{blocker:'stone'}})
  try {
    assert.deepEqual(direct(probe,1,[hum(1,'engine')]),[blocked('engine')])
    assert.deepEqual(direct(probe,2,[{tick:2,packet:{move:'engine',at:[0,2,4]}}]),[blocked('engine',1,20000)])
    assert.deepEqual(hear(probe,1),[])
    assert.deepEqual(direct(probe,2,[hum(2,'left')]),[blocked('left')])
    probe.jump()
    const past = Array.from({length:900},(_,i)=>({tick:i+10,voice:'shot'+i,packet:{cue:'tick',at:[3,1,0]}}))
    past.push(hum(990,'loaded'))
    assert.deepEqual(direct(probe,1000,past),[blocked('loaded')])
    assert.deepEqual(hear(probe,undefined),[])
  } finally { probe.free() }
  for (const [config,pass,hz] of [
    [{ignore:['blocker']},1,20000],
    [{mask:2},1,20000],
    [{materials:{hard:{transmission:.1,lowpass:570}},layers:[{mask:4,material:'hard'}]},.1,570],
  ]) {
    const p = open(config)
    try { assert.deepEqual(direct(p,1,[hum(1,'n')]),[blocked('n',pass,hz)]) }
    finally { p.free() }
  }
  const tied = open({enabled:false},[{id:'cab',entity:'blocker',center:[0,0,0],halfExtents:[1,1,1],send:.5}])
  try {
    assert.deepEqual(hear(tied,1,[],[3,2,0]),[{
      rooms:[{zone:'cab',at:[3,2,0],rotation:[0,0,0,1],level:1}],cut:false,room:{zone:'cab',send:.5}
    }])
    assert.equal(hear(tied,2,[],[10,2,0])[0].room,null)
  } finally { tied.free() }
  const limited = open({rays:5,budget:5})
  try {
    const voices = [hear(limited,1,[hum(1,'first'),hum(1,'second')]),hear(limited,2),hear(limited,3)]
    assert.deepEqual(voices.map(rows=>rows.map(r=>r.voice)),[['first'],['second'],['first']])
  } finally { limited.free() }
  const many = open({rays:1,budget:64})
  try {
    const rows = Array.from({length:64},(_,i)=>hum(1,'source'+i))
    assert.deepEqual(hear(many,1,rows).map(r=>r.voice),rows.map(r=>r.packet.instance))
  } finally { many.free() }
  const zones = [{id:'shed',center:[6,2,0],halfExtents:[1,1,1]}]
  const portal = open({default:{transmission:.2,lowpass:700}},zones,
    {portals:[{id:'door',zones:['shed'],center:[5,2,4],halfExtents:[.1,.1,.1]}]})
  try { assert.deepEqual(direct(portal,1,[hum(1,'via')]),[blocked('via',.2,700)]) }
  finally { portal.free() }
  assert.equal(game.digest(),startDigest)
  console.log('SoundProbe geometry, tied rooms, voice clocks, seek, budget, portal and nonmutation checks passed')
} finally { game.free() }
