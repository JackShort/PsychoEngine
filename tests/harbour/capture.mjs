// Standalone WebGPU verification of the package assembly on each supported profile.
import {replay} from "../../tools/deliver.mjs"
import assert from "node:assert/strict"
import {join} from "node:path"
import {readFile} from "node:fs/promises"

const folder=process.argv[2]
const options=JSON.parse(await readFile(join(folder,"route.json"),"utf8")).options
const profile=process.argv[3]||"both"
const visibility={
  "ocean":"surfaceDraw", "atmosphere":"stormDraw","cloth":"surfaceDraw",
  "crowds":"actors","destruction":"fragmentDraw","fluids":"resolve"
}
function check({state,resources:r,tick},expected,opts) {
  assert.equal(state.issues,0)
  if(expected.owners)assert.deepEqual(r.owners.sort(),expected.owners.slice().sort())
  for(const id of opts.names){
    if(visibility[id]){
      const pass="plugin."+id+"."+visibility[id]
      if(id==="destruction"){
        const active=tick>=19
        assert.ok(r.passes.includes("plugin.destruction.fragmentPose"))
        for(const name of [pass,"plugin.destruction.fragmentShade"]){
          const draw=r.rows[name]
          assert.equal(draw.stride,4)
          assert.equal(draw.submitted%32,0)
          assert.equal(draw.submitted>0,active,"Unexpected debris source state at "+tick)
          assert.equal(draw.ignored,0)
        }
      }else if(id==="cloth"){
        const fabric=r.rows["plugin.cloth.fabricDraw"]
        assert.equal(fabric.submitted,0,"Only the mapped cloth stream is bound")
        assert.equal(fabric.ignored,0)
        assert.equal(r.rows[pass].submitted,1,"Missing mapped cloth at "+tick)
        assert.equal(r.rows["plugin.cloth.garmentDraw"].submitted,0)
      }else if(id==="crowds"){
        for(const name of [pass,"plugin.crowds.contact"]){
          // T1 creates the flock. Gameplay reads it on the following tick.
          assert.equal(r.rows[name].submitted,tick===1?8:state.birds)
          assert.equal(r.rows[name].ignored,16)
        }
      }else assert.ok(r.passes.includes(pass),"Missing "+pass+" at "+tick)
    }
  }
  for(const [name,row] of Object.entries(r.rows)){
    assert.equal(r.passes.includes(name),row.submitted>0,name+" pass state at "+tick)
    assert.ok(row.submitted>=0&&row.submitted<=row.instances)
  }
  if(opts.names.includes("vfx")){
    assert.deepEqual(state.effect,expected.state.effect,"Effect counters or tone differ at "+tick)
    assert.ok(r.passes.includes("plugin.vfx.classify"))
    if(state.effect?.spray>0)assert.ok(r.passes.includes("plugin.vfx.sprite"))
  }
  if(opts.names.includes("ocean")){
    assert.equal(r.hulls,1)
    assert.ok(Math.abs(r.time-tick/60)<1e-4)
    if(opts.names.includes("atmosphere")){
      const order=["atmosphere.stormResolve","ocean.surfaceDraw","ocean.sprayDraw","atmosphere.stormDraw"]
        .map(n=>"plugin."+n)
      assert.deepEqual(r.passes.filter(p=>order.includes(p)),order)
    }
  }
  for(const k of ["thrust","holds","birds","gateActive","days","open","sailTick","weatherTick"]){
    if(typeof expected.state[k]==="number"){
      assert.ok(Math.abs(state[k]-expected.state[k])<1e-4,k+" at "+tick)
    }else assert.equal(state[k],expected.state[k])
  }
}
async function readback({ids,names}){
  const play=JSON.parse(g.ledger()).play
  const gpu=JSON.parse(r.report()).extensions
  const passes=(gpu?.packages||[]).flatMap(p=>p.passes).filter(p=>p.executed)
     .sort((a,b)=>a.order-b.order)
  const result={owners:ids.filter(id=>play.physics.bodies[id].pose.enabled),
     passes:passes.map(p=>p.name),order:gpu?.order,rows:{}}
  for(const pkg of gpu.packages)for(const p of pkg.passes){
    if(p.instanceRows)result.rows[p.name]={
       stride:p.instanceRows.stride,submitted:p.submittedInstances,instances:p.instances,
       ignored:p.ignoredTailBytes,vertices:p.vertices
    }
  }
  if(names.includes("ocean")){
    const sea=new Float32Array((await r.extensionData("ocean","sea",0,0,160,1)).buffer)
    result.hulls=sea[20]
    result.time=sea[1]
  }
  return result
}
for(const compact of [false,true]){
 if(profile!=="both"&&compact!==(profile==="compact"))continue
 const rows=await replay(folder,{compact,select:item=>options.captures.includes(item.tick),readback,check})
 console.log(compact?"Compact":"Standard",rows.length,"matching commits",rows.at(-1).resources.passes.length,
     "executed passes",rows.filter(x=>x.image).length,"captures",rows.at(-1).digest)
}
