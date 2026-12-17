// Build a local presentation plan only after checking the pixel buffers,
// complementary material selections and independent replay captures.
import {strict as assert} from "node:assert"
import {createHash} from "node:crypto"
import {readFile,writeFile} from "node:fs/promises"
import {createRequire} from "node:module"
import {join,resolve} from "node:path"
const args=process.argv.slice(2)
assert.equal(args.length,2,"node tests/decal_review.mjs <decals evidence directory> <new plan.json>")
const base=resolve(args[0])
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const json=async p=>JSON.parse(await readFile(join(base,p+".json")))
const digest=b=>createHash("sha256").update(b).digest("hex")
const notes={
  plain:"The same projection reaches both materials.",
  allow:"Only the ground receives the decal. The raised plate is untouched.",
  deny:"The ground rejects the decal. Only the raised plate is marked.",
  both:"Two emitters project different colors onto complementary materials.",
  reject:"Neither visible material appears in the allow list.",
  off:"Before projection.",
  clear:"After clearing the effect."
}
const replays={allow:"replay",deny:"replay-deny",both:"replay-both"}
const plan={schema:1,title:"Decal materials",games:[{id:"projection",title:"Decal materials",start:"both",
  compare:"both",focus:"Look along the step between the ground and the plate. Check the projected color on each side."}],
  assets:[],requirements:[]}
let pin
for(const profile of ["standard","compact"]){
  const result=await json(profile+"-result")
  const {build,release,player,frames,width,height}=await json(profile+"-frames")
  assert.deepEqual([result.build,result.release,result.player,result.profile],[build,release,player,profile])
  pin??=[build,release,player]
  assert.deepEqual(pin,[build,release,player])
  const rows=Object.fromEntries(frames.map(row=>[row.label,row]))
  assert.equal(Object.keys(rows).length,frames.length)
  const coverage=result.coverage
  assert.equal(Object.keys(coverage.allow).length,1)
  assert.equal(Object.keys(coverage.deny).length,1)
  assert.equal(Object.keys(coverage.plain).length,2)
  assert.deepEqual({...coverage.allow,...coverage.deny},coverage.plain)
  assert.deepEqual(coverage.both,coverage.plain)
  assert.deepEqual(coverage.reject,{})
  for(const key of ["clear","reject"])assert.equal(rows[key].rgba,rows.off.rgba)
  for(const [label,replay] of Object.entries(replays)){
    const a=rows[label],b=rows[replay]
    assert.deepEqual([a.rgba,a.tick,a.digest,a.mask],[b.rgba,b.tick,b.digest,b.mask])
    assert.deepEqual(coverage[label],coverage[replay])
  }
  for(const [label,row]of Object.entries(rows)){
    const file=join(base,profile+"-"+label+".png")
    const encoded=await readFile(file)
    const image=PNG.sync.read(encoded)
    assert.deepEqual([image.width,image.height,digest(image.data)],[width,height,row.rgba])
  }
  for(const [label,meaning] of Object.entries(notes)){
    const path=join(base,profile+"-"+label+".png")
    const counts=Object.values(coverage[label]).reduce((a,b)=>a+b,0)
    const note=meaning+" "+counts.toLocaleString("en-US")+" positive pixels."+
      (replays[label]?" The restored image reproduced every pixel.":"")
    plan.assets.push({game:"projection",build,profile,case:label,path,sha256:digest(await readFile(path)),tick:rows[label].tick,note})
  }
  plan.requirements.push({game:"projection",build,profile,source:"image",cases:Object.keys(notes)})
}
await writeFile(resolve(args[1]),JSON.stringify(plan,null,2)+"\n",{flag:"wx"})
console.log("Verified both profiles and six restores on",pin[0])
