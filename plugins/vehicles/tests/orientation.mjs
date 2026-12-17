// Check editable source, the installed-family authoring guest and an independent
// axis/parallel-axis reconstruction without using a physics solver.
import {readFileSync} from "node:fs"
import {fileURLToPath} from "node:url"
import {join} from "node:path"
import {runInNewContext} from "node:vm"
import assert from "node:assert/strict"
import {buildHarness} from "../../../tools/cookcheck.mjs"
const root=fileURLToPath(new URL('..',import.meta.url))
const catalog=JSON.parse(readFileSync(join(root,'cook/catalog.json')))
const source=readFileSync(join(root,'recipes/author.psy'),'utf8')
const api=runInNewContext(source+"\nvehicleTools(schema,presets)",catalog)
const run=buildHarness(root)
const axes=[0,1,2]
let seed=93847
function random(){seed=(Math.imul(seed,747796405)+2891336453)>>>0;return seed/4294967296}
function quaternion(){
 const a=[random()-.5,random()-.5,random()-.5,random()-.5],l=Math.hypot(...a)
 return a.map(x=>x/l)
}
function tensor([x,y,z,w]=[0,0,0,1],d){
 const m=[[1-2*(y*y+z*z),2*(x*y-z*w),2*(x*z+y*w)],
 [2*(x*y+z*w),1-2*(x*x+z*z),2*(y*z-x*w)],
 [2*(x*z-y*w),2*(y*z+x*w),1-2*(x*x+y*y)]]
 return axes.map(i=>axes.map(j=>axes.reduce((s,k)=>s+m[i][k]*m[j][k]*d[k],0)))
}
function body(data){
 const pieces=[{mass:data.mass,frame:data.inertiaOrientation,center:data.centerOfMass,d:data.inertia}]
 for(const p of Object.values(data.parts)){
  const d=axes.map(i=>p.mass*(p.solid[(i+1)%3]**2+p.solid[(i+2)%3]**2)/3)
  pieces.push({mass:p.mass,frame:p.rotation,center:p.at,d})
 }
 const m=pieces.reduce((s,p)=>s+p.mass,0)
 const center=axes.map(i=>pieces.reduce((s,p)=>s+p.center[i]*p.mass,0)/m)
 const mat=axes.map(()=>[0,0,0])
 for(const p of pieces){
  const base=tensor(p.frame,p.d)
  const a=p.center.map((x,i)=>x-center[i]),r2=a.reduce((s,x)=>s+x*x,0)
  for(const i of axes)for(const j of axes)mat[i][j]+=base[i][j]+p.mass*((i===j?r2:0)-a[i]*a[j])
 }
 return mat
}
let peak=0
for(let i=0;i<96;i++){
 const request={body:"rig",mass:400+random()*1000,centerOfMass:axes.map(()=>random()-.5),
  inertia:[[200,300,440],[120,120,120],[120,120,200],[900,901,2]][i%4],
  inertiaOrientation:quaternion(),parts:{}}
 for(let j=0;j<i%5;j++)request.parts["pod"+j]={type:"thruster",mass:1+random()*100,
  at:axes.map(()=>random()*6-3),rotation:quaternion(),solid:axes.map(()=>.01+random()*.5),release:"free"+j}
 const expected=body(request)
 const ps=api.resolve(request)
 assert(ps.ok,JSON.stringify(ps.errors))
 const cooked=run("plan",{recipe:request}).files.plan
 for(const info of [cooked,ps]){
  const frame=info.body
  const actual=tensor(frame.inertiaOrientation,frame.inertia)
  for(const r of axes)for(const c of axes)peak=Math.max(peak,Math.abs(expected[r][c]-actual[r][c]))
  assert(info.freeBodies.length===i%5)
  if(i%5)assert(info.components.Mass.products.length===12)
 }
}
assert(peak<1e-7,peak)
for(const recipe of [{inertiaOrientation:[0,0,0,1]},{inertia:[1,2,3],inertiaOrientation:[0,0,0,0]}]){
 assert.equal(run("validate",{recipe}).report.valid,false)
 assert.equal(api.resolve(recipe).ok,false)
}
console.log(JSON.stringify({recipes:96,authoringPaths:2,invalidInputs:2,maxAbsoluteTensorError:peak}))
