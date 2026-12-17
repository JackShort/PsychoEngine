// Check the committed extension records AND physical owners on the exact frame.
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"
import assert from "node:assert/strict"
import {replay} from "../../../tools/deliver.mjs"
const root=process.argv[2]
const modes=process.argv.length>3?process.argv.slice(3):["exact","column","none"]
for(const mode of modes){
 const folder=join(root,mode),rep=[]
 const route=JSON.parse(await readFile(join(folder,"route.json")))
 for(const compact of [false,true]){
  let comparisons=0,empty=0
  const rows=await replay(folder,{
    compact,width:compact?768:1024,height:compact?432:576,stride:6,
    select:row=>route.options.captures.includes(row.tick),
    readback:async({ids})=>{
      const play=JSON.parse(g.ledger()).play
      const poses={},records={}
      for(const id of ids){
        const pose=play.physics.bodies[id].pose
        if(pose.enabled)poses[id]=pose
        const piece=play.extensions.ocean.components?.[id]?.Piece
        if(piece)records[id]=piece
      }
      return {poses,records}
    },
    check:({resources:{poses,records},tick},expected)=>{
      const ids=Object.keys(expected.owners)
      assert.deepEqual(Object.keys(poses).sort(),ids.sort())
      assert.equal(Object.keys(records).length,mode==="none"?0:route.options.ids.length)
      for(const [id,pose]of Object.entries(poses)){
        for(const key of ["rotation","translation","velocity","angularVelocity"]){
          assert.ok(Math.hypot(...expected.owners[id][key].map((x,i)=>x-pose[key][i]))<.00002,
            mode+" "+id+" "+key+" tick "+tick)
        }
      }
      for(const [id,v]of Object.entries(records)){
        const ref=expected.loads[id]
        if(!ref){
          assert.equal(v.geometry,0)
          assert.equal(v.displacement,0)
          assert.ok([...v.buoyancy,...v.dragForce,...v.moment].every(x=>x===0))
          empty++
          continue
        }
        for(const key of ["geometry","capacity","displacement","center","buoyancy","dragForce","moment"]){
          const lhs=[].concat(v[key]).map(Math.fround)
          const rhs=[].concat(ref[key]).map(Math.fround)
          assert.ok(lhs.length===rhs.length&&lhs.every((x,i)=>x===rhs[i]),id+" "+key+" at "+tick)
        }
        comparisons++
      }
    }
  })
  rep.push({compact,steps:rows.length,tick:rows.at(-1).tick,digest:rows.at(-1).digest,comparisons,empty})
  console.log(mode,rep.at(-1))
 }
 assert.equal(rep[0].digest,rep[1].digest)
 await writeFile(join(folder,"checks.json"),JSON.stringify(rep,null,2)+"\n")
}
