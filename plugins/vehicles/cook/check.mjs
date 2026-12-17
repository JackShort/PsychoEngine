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
assert.equal(api.report.presets.length,9)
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
const helper=join(ref,"recipes/author.psy")
const reference=existsSync(helper)?readFileSync(helper,"utf8"):null
if(reference)assert.deepEqual(catalog.schema,read(join(ref,"recipes/schema.json")))
let n=0,maxPages=0
function compare(source){
 const input={source}
 const first=run("plan",{},input),second=run("plan",{},input)
 assert.deepEqual(first.hashes,second.hashes)
 const plan=first.files.plan
 assert.equal(first.report.valid,true)
 if(reference){
  const original=runInNewContext(reference+"\nvehicleTools(schema,presets).resolve(recipe)",{...catalog,recipe:source})
  assert(original.ok,JSON.stringify(original.errors))
  for(const k of ["preview","actor","body","freeBodies","mounts","components","channels","bindings","provenance"])equal(plan[k],original[k],k)
 }
 n++
 maxPages=Math.max(maxPages,first.pages)
 return plan
}
for(const preset of api.report.presets){
 const {source}=run("create",{preset}).files
 assert.deepEqual(source,catalog.presets[preset])
 if(reference)assert.deepEqual(source,read(join(ref,"recipes",preset+".json")))
 const plan=compare(source)
 console.log(preset,plan.preview.mass,plan.preview.probes,plan.preview.estimatedFuel)
}
const source=run("create",{preset:"sports-car"}).files.source
const ratio=run("edit",{changes:[
  {op:"add",path:"/parts/gearbox/ratios",value:[3.2,2,1.25]},
  {op:"add",path:"/parts/gearbox/finalDrive",value:3.73},
  {op:"test",path:"/parts/gearbox/finalDrive",value:3.73}
]},{source}).files.source
assert.deepEqual(compare(ratio).components.Drive.ratios,[3.2,2,1.25,1,1,1,1,1])
assert.notDeepEqual(source,ratio)
const loaded={preset:"coupe",body:"rig",mass:750,halfExtents:[1,1,2],parts:{
 mount:{type:"mount",at:[0.2,0.1,-0.2],mass:10,rotation:[0,Math.sin(.23),0,Math.cos(.23)]},
 rightJet:{type:"thruster",at:[.51,.05,.46],parent:"mount",mass:60,release:"outer",solid:[.4,.08,.23]},
 rearRight:{mass:20},
 motor:{outputs:["diff"]},diff:{type:"differential",outputs:["frontLeft","frontRight"],weights:[1,4]}
}}
const custom=compare(loaded)
assert.equal(custom.body.mass,840)
assert.deepEqual(custom.components.Vehicle.roles.slice(0,4).map(row=>row[1]),[.2,.8,0,0])
assert.equal(custom.freeBodies.length,2)
assert.ok(custom.preview.offDiagonal.some(k=>Math.abs(k)>0.01))
const tire={type:"wheel"}
const dozen={body:"tractor",parts:Object.fromEntries(Array.from({length:12},(_,i)=>["tire"+i,{...tire,at:[i%2?-1:1,0,(i>>1)-2.5],axle:1+(i>>1)}]))}
assert.equal(compare(dozen).preview.wheels,12)
const fleet=run("fleet",{entries:[{file:"transport",count:10},{preset:"coupe",count:2}]},{transport:dozen})
assert.equal(fleet.report.ok,true)
assert.equal(fleet.report.remaining.casts,0)
const excess=run("fleet",{entries:[{file:"transport",count:11}]},{transport:dozen})
assert.equal(excess.report.valid,false)
assert.equal(excess.report.remaining.casts,-4)
assert.equal(excess.report.errors[0].path,"capacity.casts")
assert.throws(()=>run("edit",{changes:[{op:"test",path:"/mass",value:0}]},{source}))
assert.throws(()=>run("edit",{changes:[{op:"add",path:"/parts/gearbox/ratios",value:[0]}]},{source}))
assert.throws(()=>run("create",{recipe:loaded,preset:"aircraft"}))
assert.throws(()=>run("fleet",{entries:[{preset:"motorboat"}]},{unused:source}))
let bad=0
function invalid(source){
 const response=run("validate",{},{source})
 assert.equal(response.report.valid,false,JSON.stringify(source))
 assert.deepEqual(Object.keys(response.files),[])
 assert.throws(()=>run("plan",{},{source}))
 bad++
}
for(const recipe of [
 {preset:"sports-car",parts:{gearbox:{gear:7}}},
 {preset:"sports-car",parts:{gearbox:{ratios:[-1,0]}}},
 {preset:"sports-car",parts:{gearbox:{shiftTicks:1.5}}},
 {required:["missing"]},
 {mass:0},
 {parts:{a:{type:"wheel",id:4},b:{type:"wheel",id:4}}},
 {parts:{a:{type:"mount",parent:"b"},b:{type:"mount",parent:"a"}}},
 {parts:{a:{type:"thruster",parent:"ghost"}}},
 {parts:{a:{type:"motor",outputs:["b"]},b:{type:"differential",outputs:["b"]}}},
 {parts:{a:{type:"motor",outputs:["b","b"]},b:tire}},
 {parts:{a:{type:"motor",outputs:["b"]},b:{type:"thruster"}}},
 {parts:{wheel:{...tire,axis:[0,1,0]}}},
 {parts:{a:{type:"hover",range:0.1,clearance:0.2}}},
 {parts:{a:{type:"aerofoil",washFrom:"b"},b:{type:"propeller",medium:"water"}}},
 {parts:{...dozen.parts,overflow:tire}},
 {parts:{a:{...tire,mass:0,release:"debris"}}},
 {parts:{a:{...tire,mass:1},b:{type:"mount",parent:"a"}}},
 {parts:{a:{...tire,mass:1,release:"piece"},b:{...tire,mass:1,release:"piece"}}},
 {parts:{a:{type:"wheel",axle:4},b:{type:"wheel",axle:4},c:{type:"wheel",axle:4}}}
])invalid(recipe)
console.log({resolved:n,invalid:bad,maxPages,reference:!!reference})
