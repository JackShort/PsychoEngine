// Compare the packaged, import-free authoring guest with the public Psychoscript recipe helper.
import assert from "node:assert/strict"
import {readFileSync,existsSync} from "node:fs"
import {fileURLToPath} from "node:url"
import {join,resolve} from "node:path"
import {runInNewContext} from "node:vm"
import {buildHarness} from "../../../tools/cookcheck.mjs"
const folder=fileURLToPath(new URL("../",import.meta.url))
const ref=resolve(process.argv[2]||folder),run=buildHarness(folder)
const read=name=>JSON.parse(readFileSync(name))
const catalog=read(join(folder,"cook/catalog.json"))
const api=run("describe")
assert.equal(api.report.presets.length,10)
const methods=read(join(folder,"cook/tools.json"))
for(const [method,m]of Object.entries(methods))assert.notEqual(run(method,m.example).report.valid,false)
function equal(a,b,path="result"){
 if(typeof b==="number"){
  assert.ok(typeof a==="number"&&Math.abs(a-b)<1e-8*Math.max(1,Math.abs(b)),path)
  return
 }
 if(!b||typeof b!=="object"){assert.equal(a,b,path);return}
 assert.deepEqual(Object.keys(a).sort(),Object.keys(b).sort(),path)
 for(const k of Object.keys(b))equal(a[k],b[k],path+"/"+k)
}
const helper=join(ref,"examples/lib/crowds.psy")
const reference=existsSync(helper)?readFileSync(helper,"utf8"):null
if(reference){
 const m=read(join(ref,"plugin.json")).wasm.manifest.simulation
 assert.deepEqual(m.components.Member.fields,catalog.member)
 for(const [cmd,entry] of Object.entries(m.methods))if(entry.mode==="command"){
  assert.deepEqual(entry.params,catalog.commands[cmd])
  assert.equal(entry.fuel,catalog.fuel[cmd])
 }
}
let n=0,maxPages=0
function compare(source){
 const input={source}
 const first=run("plan",{},input),second=run("plan",{},input)
 assert.deepEqual(first.hashes,second.hashes)
 const plan=first.files.plan
 assert.equal(first.report.valid,true)
 if(reference){
  const original=runInNewContext(reference+"\n crowdPlan(recipe)",{recipe:source})
  assert(original.preview.accepted)
  for(const k of ["preview","commands","actors","bindings"])equal(plan[k],original[k],k)
 }
 n++
 maxPages=Math.max(maxPages,first.pages)
 return plan
}
for(const preset of api.report.presets){
 const create=run("create",{preset})
 const source=create.files.source
 assert.deepEqual(source,catalog.presets[preset])
 if(reference)assert.deepEqual(source,read(join(ref,"profiles",preset+".json")))
 const plan=compare(source)
 console.log(preset,plan.actors.length,plan.preview.budget.commands,plan.peakMethodFuel)
}
const base=run("create",{preset:"walkers"}).files.source
const revised=run("edit",{changes:[{op:"test",path:"/groups/0/count",value:8},{op:"replace",path:"/groups/0/count",value:12},{op:"replace",path:"/groups/0/formation/columns",value:6}]},{source:base})
assert.equal(compare(revised.files.source).actors.length,12)
assert.equal(base.groups[0].count,8)
const at=Array.from({length:256},(_,i)=>[i%16,0,-Math.floor(i/16)])
const full={groups:[{name:"full",count:256,from:[0,1,0],to:[0,1,4],formation:{columns:16}}]}
assert.equal(compare(full).preview.budget.neighbours,2048)
const custom={groups:[{...full.groups[0],count:64,offsets:at.slice(0,64)}]}
assert.equal(compare(custom).preview.slots.length,64)
const linked={groups:[{name:"linked",members:[{existing:true,name:"one",at:[0,0,0],binding:{owner:2,partner:2}},{existing:true,name:"two",at:[2,0,0],binding:{owner:2,partner:1}}]}]}
assert.equal(compare(linked).bindings.one.Member.partner,2)
let bad=0
function invalid(source){
 const result=run("validate",{},{source})
 assert.equal(result.report.valid,false)
 assert.deepEqual(Object.keys(result.files),[])
 assert.throws(()=>run("plan",{},{source}))
 bad++
}
const plaza=run("create",{preset:"junction"}).files.source
const revisedPlaza=run("edit",{changes:[{op:"replace",path:"/prepare/2/args/quantum",value:210},{op:"replace",path:"/counter/dwell",value:168}]},{source:plaza}).files.source
const gate=compare(revisedPlaza).preview.budget.junctions[0]
assert.equal(gate.quantum,210)
assert(Math.abs(gate.strips[0].entry-4.13)<1e-6)
assert(Math.abs(gate.strips[1].exit-21.87)<1e-6)
for(const change of [
 p=>p.counter.exit.pop(),
 p=>p.counter.dwell=17,
 p=>p.prepare[0].args.direction=[0,1,0],
 p=>p.prepare[0].args.distance=26,
 p=>p.prepare[0].args.stride=2,
 p=>p.prepare[0].args.origin[1]=.8,
 p=>p.prepare[2].args.other=1,
 p=>p.prepare.push(p.prepare[2]),
 p=>p.prepare.splice(2,1),
 p=>p.prepare.splice(2,0,{tick:1,method:"barrier",args:{stream:1,distance:24}}),
 p=>p.events.push({tick:42,method:"barrier",args:{stream:1,distance:24}}),
 p=>p.events.push({tick:42,method:"redirect",args:{stream:2,id:257,distance:50}}),
 p=>p.events.push({tick:42,method:"redirect",args:{stream:1,id:257,distance:10}})
]){
 const x=structuredClone(plaza)
 change(x)
 invalid(x)
}
for(const recipe of [
 {groups:[{name:"a",count:257}]},
 {groups:[{...full.groups[0],offsets:at}]},
 {groups:[{name:"a",members:[{at:[1,0,0]},{at:[1.01,0,0]}]}]},
 {groups:[{name:"a",members:[{at:[1,0,0],binding:{partner:2}}]}]},
 {groups:[{name:"a",count:3,from:[0,0,0],to:[1,0,0],offsets:[[0,0,0],[1,0,0],[0,0,0]]}]},
 {groups:[{name:"a",formation:{facing:[0,0]}}]},
 {groups:[{name:"a",profile:{unavailable:true}}]},
 {groups:[{name:"a"},{name:"a"}]},
 {events:Array.from({length:65},()=>({tick:1,method:"pause",args:{group:1}}))},
 {prepare:[{tick:1,method:"stream",args:{count:5599,columns:20,origin:[0,0,0]}}]},
 {logical:50,groups:[]}
])invalid(recipe)
assert.throws(()=>run("edit",{changes:[{op:"replace",path:"/groups/0/count",value:257}]},{source:base}))
assert.throws(()=>run("edit",{changes:[{op:"test",path:"/groups/0/count",value:6}]},{source:base}))
assert.throws(()=>run("edit",{changes:[{op:"add",path:"/__proto__",value:{}}]},{source:base}))
assert.throws(()=>run("create",{preset:"unknown"}))
assert.deepEqual(run("create",{preset:"walkers"}).files.source,base)
console.log(JSON.stringify({plans:n,reference:!!reference,invalid:bad,maxPages}))
