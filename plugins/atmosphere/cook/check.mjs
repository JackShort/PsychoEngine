// A project-independent packet test. Optionally pass the active package
// directory to compare public wire declarations and exact shipped presets.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'
import {join} from 'node:path'
import {buildHarness} from '../../../tools/cookcheck.mjs'
const root=fileURLToPath(new URL('../',import.meta.url))
const read=p=>JSON.parse(readFileSync(p))
const run=buildHarness(root)
const loads=[]
let rejected=0
function twice(method,args={},files={}){
 const a=run(method,args,files),b=run(method,args,files)
 for(const key of ['hashes','report','files','bytes','pages'])assert.deepEqual(a[key],b[key],method+' '+key)
 loads.push({method,bytes:a.bytes,pages:a.pages})
 return a
}
function reject(method,args={},files={},reason=/atmosphere/){
 assert.throws(()=>run(method,args,files),reason)
 rejected++
}
const info=twice('describe').report
for(const section of info.sections)assert.ok(twice('describe',{section}).report.fields)
let wireMatches=0
if(process.argv[2]){
 const manifest=read(join(process.argv[2],'plugin.json'))
 const specs=read(join(root,'cook/wire.json'))
 for(const [method,row] of Object.entries(specs)){
   assert.deepEqual(row,manifest.wasm.manifest.simulation.methods[method].params)
   wireMatches++
 }
}
const commands=(f,args)=>twice('compile',args,f).files.commands.rows
const frames=(f,ticks)=>twice('frames',{ticks},f).files.frames.rows.map(t=>t.frame)
for(const preset of info.presets){
 const initial=twice('create',{preset})
 const source=initial.files.source
 assert.deepEqual(read(join(root,'presets',preset+'.json')),source)
 if(process.argv[2])assert.deepEqual(read(join(process.argv[2],'presets',preset+'.json')),source)
 assert.equal(initial.hashes.source,initial.report.canonicalSha256)
 assert.deepEqual(twice('validate',{},initial.files).report,initial.report)
 const setup=commands(initial.files,{count:4})
 assert.deepEqual(setup[0].commands.map(r=>r.name),['configure','setRegion','setPrecip','setCloud','setSurface','setSurface','setSurface'])
 assert.deepEqual(setup[0].commands.map(r=>r.args.mask),[undefined,458751,undefined,16383,3,67,3])
 assert.deepEqual(setup.slice(1),commands(initial.files,{start:2,count:3}))
 assert.equal(commands(initial.files,{layers:2})[0].commands.filter(x=>x.name==='setCloud').length,2)
 const mid=commands(initial.files,{start:601})
 const strike=mid[0].commands.find(x=>x.name==='strike')
 assert.ok(strike)
 assert.deepEqual(strike.args.listener,source.point)
 assert.equal(twice('timeline',{},initial.files).files.timeline.events[0].guestThunderTick,preset==='harbour'?604:605)
 if(preset==='harbour'){
   assert.deepEqual(frames(initial.files,[1,601,1201]).map(x=>x.region.center[0]),[-240,0,240])
   assert.deepEqual(setup[1].commands,[{name:'setRegion',args:{id:1,mask:8192,center:[-239.6,40,0]}}])
   assert.deepEqual(commands(initial.files,{start:1202})[0].commands,[{name:'removeRegion',args:{id:1}}])
 }else{
   assert.deepEqual(frames(initial.files,[301,601,901]).map(x=>x.region.wind),[[8,0,-3],[0,0,0],[-8,0,3]])
   assert.deepEqual(setup[1].commands,[])
 }
}
const harbour=twice('create',{preset:'harbour'}).files
const patched=twice('edit',{patch:{name:'bay',region:{rain:0},tracks:[
 {section:'region',start:0,ticks:120,ease:'linear',fields:{rain:1}},
 {section:'cloud',start:20,ticks:40,ease:'smoothstep',switchTick:43,fields:{shape:4,density:0.29}},
 {section:'region',start:78,ticks:0,ease:'cut',fields:{hail:0.42}}
]},appendTrack:{section:'region',start:60,ticks:60,ease:'linear',fields:{rain:0}},
appendStrike:{id:819,point:[1,0,0],issue:2,startTick:4}},harbour).files
assert.equal(patched.source.version,2)
assert.deepEqual(patched.source.tracks.map(t=>t.start),[0,20,60,78])
assert.deepEqual(frames(patched,[60,90,120]).map(x=>x.region.rain),[0.5,0.25,0])
assert.deepEqual(frames(patched,[43,42,43]).map(x=>x.cloud.shape),[4,2,4])
assert.deepEqual(frames(patched,[77,78]).map(x=>x.region.hail),[0.05,0.42])
assert.equal(twice('timeline',{},patched).files.timeline.events[0].id,819)
const framesA=commands(patched,{start:1,count:64,layers:2})
assert.deepEqual(framesA.slice(28,45),commands(patched,{start:29,count:17,layers:2}))
const clock=twice('edit',{patch:{strikes:[{id:1,issue:90,point:[0,0,0]}],audio:{timing:'sample'}}},harbour).files
const sound=twice('timeline',{listener:[0,0,4]},clock).files.timeline.events[0]
assert.equal(sound.dueTick,90);assert.equal(sound.offsetSamples,560)
assert.equal(sound.lateIfConfirmedNextTick,true)
const worst=twice('create',{preset:'harbour',patch:{tracks:Array.from({length:64},(_,i)=>({
  section:'region',start:i,ticks:30,ease:'smoothstep',fields:{rain:i/64,wind:[0,i,0],center:[i,0,80],snow:i/128}
}))}})
commands(worst.files,{count:64})
frames(worst.files,Array.from({length:16},(_,i)=>i))
for(const patch of [
 {name:'bad name'}, {point:[0,0]}, {region:{fade:101}},{upper:{id:1}},{open:{id:2}},{covered:{id:1}},
 {region:{rotation:[0,0,0,0]}},{region:{id:0}},{cloud:{shape:0}},{cloud:{extent:[1,0,1]}},
 {precip:{size:[0,0.2,0.2]}},{precip:{impact:2}},{audio:{timing:'millisecond'}},{audio:{speed:0}},
 {rates:{ponding:-1}},{audio:{cue:'ab cd'}},{configure:{resolution:[8,8,8]}},{configure:{layers:3}},
 {configure:{lanes:255}},{configure:{center:[100000,0,0]}},{region:{mask:0}},{configure:{effects:64}},
 {configure:{resolution:[1.5,2,3]}},{configure:{span:[0.1,1,1],fade:1}},
 {strikes:[{issue:2,id:1,point:[0,0,0],startTick:1}]},
 {strikes:[{issue:0,id:1,point:[0,0,0]}]},{strikes:Array(9).fill({})},
 {strikes:[{issue:1,id:2,point:[0,0,0]},{issue:2,id:2,point:[0,0,1]}]},
 {tracks:[{section:'cloud',start:20,ticks:10,ease:'linear',fields:{shape:1}}]},
 {tracks:[{section:'region',start:1,ticks:1,ease:'cut',fields:{hail:0}}]},
 {tracks:[{section:'flow',start:1,ticks:0,ease:'cut',fields:{swirl:3}}]},
 {tracks:[{section:'region',start:1,ticks:1,ease:'linear',fields:{center:[0,2]}}]},
 {tracks:[{section:'cloud',start:10,ticks:5,ease:'linear',fields:{id:2},switchTick:11}]},
 {tracks:[{section:'region',start:10,ticks:5,ease:'smoothstep',fields:{fade:200}}]},
 {tracks:[{section:'region',start:10,ticks:5,ease:'linear',fields:{active:false},switchTick:9}]},
 {tracks:[{section:'region',start:16777215,ticks:2,ease:'linear',fields:{rain:0}}]},
 {tracks:Array(65).fill({})},{version:2},{schema:2},{nonexistent:{x:3}}
])reject('edit',{patch},harbour)
reject('edit',{},harbour)
reject('create',{preset:'unregistered'})
reject('compile',{start:0},harbour)
reject('compile',{count:65},harbour)
reject('frames',{ticks:Array(17).fill(1)},harbour)
reject('timeline',{listener:[1,2]},harbour)
reject('validate',{},{source:{x:'a'.repeat(512*1024)}},/512 KiB/)
reject('describe',{section:'other'})
console.log(JSON.stringify({presets:info.presets.length,wireMatches,rejected,paired:loads.length,
 maxPages:Math.max(...loads.map(x=>x.pages)),maxPacket:Math.max(...loads.map(x=>x.bytes))}))
