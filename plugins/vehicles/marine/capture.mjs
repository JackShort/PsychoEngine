// Use the authored cameras and the same inputs as the native probe.
import {replay} from "../../../tools/deliver.mjs"
import assert from "node:assert/strict"

const profile=process.argv[3]||"both"
const pictures=new Set([36,60,84,145,166,185,190,216,240,253,264,290,314,355,400])
for(const compact of [false,true]){
  if(profile!=="both"&&compact!==(profile==="compact"))continue
  const rows=await replay(process.argv[2],{
    compact,select:frame=>pictures.has(frame.tick),
    readback:async options=>{
      const body=JSON.parse(g.ledger()).play.physics.bodies.launch
      const extension=JSON.parse(r.report()).extensions
      const data={body:body.body.kind,pose:body.pose,passes:extension?.passes}
      if(options.ocean){
        const sea=new Float32Array((await r.extensionData("ocean","sea",0,0,160,1)).buffer)
        data.hulls=sea[20]
        data.time=sea[1]
      }
      return data
    },
    check:({resources:r,tick,state},expected,opts)=>{
      assert.equal(r.body,"dynamic")
      assert.equal(state.issues,0)
      if(opts.ocean){
        assert.equal(r.hulls,1)
        assert.ok(Math.abs(r.time-tick/60)<1e-4)
      }
      assert.ok(Math.abs(state.thrust-expected.state.thrust)<1e-4)
    }})
  console.log(compact?"Compact":"Standard",rows.length,"matching commits",
    rows.filter(x=>x.image).length,"captures",rows.at(-1).digest)
}
