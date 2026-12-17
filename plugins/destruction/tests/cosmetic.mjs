import {replay} from "../../../tools/deliver.mjs"
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"

const folder=process.argv[2]
const {options}=JSON.parse(await readFile(join(folder,"route.json"),"utf8"))
const report={}
for(const label of ["full","compact","thumbnail"]){
  const compact=label==="compact",mute=label==="thumbnail"
  const rows=await replay(folder,{
    label,compact,width:mute?288:1152,height:mute?162:648,
    select:({tick})=>options.captures.includes(tick),
    readback:async ({ids})=>{
      const play=JSON.parse(g.ledger()).play
      const live=ids.filter(id=>play.physics.bodies[id].pose.enabled).sort()
      const buf=new Uint32Array((await r.extensionData("destruction","statistics",0,0,2048,1)).buffer)
      const totals={alive:0,landed:0,resting:0,attributed:0,requested:0,admitted:0,dropped:0}
      const cues={}
      for(let i=0;i<64;i++){
        const j=8*i
        if(buf[j+4]===0)continue
        totals.alive+=buf[j]
        totals.landed+=buf[j+1]
        totals.resting+=buf[j+2]
        totals.attributed+=buf[j+3]
        totals.requested+=buf[j+4]
        totals.admitted+=buf[j+5]
        totals.dropped+=buf[j+6]
        cues[buf[j+7]]=buf[j+3]
      }
      return {live,totals,cues}
    },
    check:({resources:r},expected)=>{
      assert.deepEqual(r.live,expected.owners.slice().sort())
      const a=r.totals
      assert.equal(a.admitted+a.dropped,a.requested)
      assert.ok(a.alive<=a.admitted&&a.landed<=a.alive&&a.resting<=a.landed)
      for(const n of Object.values(r.cues))assert.ok(n<=2)
    }
  })
  const peak=k=>Math.max(...rows.map(x=>x.resources.totals[k]))
  const summary={peak:peak("alive"),landed:peak("landed"),resting:peak("resting"),
    requested:peak("requested"),dropped:peak("dropped"),checks:rows.length,
    attributed:peak("attributed"),final:rows.at(-1).digest}
  console.log(label,summary)
  assert.equal(rows.at(-1).resources.totals.alive,0)
  assert.equal(summary.peak,mute?0:compact?400:800)
  if(!mute)assert.ok(summary.landed>0&&summary.attributed>0&&summary.resting>0)
  report[label]=summary
}
assert.equal(new Set(Object.values(report).map(x=>x.final)).size,1)
await writeFile(join(folder,"profiles.json"),JSON.stringify(report,null,2)+"\n")
