// Same replay and centre-of-shutter time as the two film plans, from above.
// This independent view isolates shadow changes on the 18 stationary boards.
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {createHash} from "node:crypto"
import {pathToFileURL} from "node:url"
import path from "node:path"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const dir=path.resolve(process.argv[2])
const read=async key=>JSON.parse(await readFile(path.join(dir,key+".json")))
const [route,lit,control]=await Promise.all(["recording","demo","control"].map(read))
assert.equal(control.source,lit.build)
const width=640,height=400
const camera={eye:[1.37,9.4,.46],target:[1.37,0,-1.22],fov:39}
const samples=[45,79,176].flatMap(start=>Array.from({length:9},(_,i)=>start+i+.5))
const base=path.join(dir,"frames")
await mkdir(base,{recursive:true})
async function run(item,label) {
  const client="app-"+item.build
  const frames=[]
  await fixture(async page=>{
    await page.evaluate(async rec=>{
      await Promise.all(meta.pages.slice(1).map(x=>load(x.id)))
      g.reset(rec.seed,rec.seat)
      for(const cmd of rec.inputs)g.command(JSON.stringify(cmd))
    },route)
    for(const time of samples){
      const frame=await page.evaluate(async ({time,camera})=>{
        const tick=Math.ceil(time)
        g.advance(tick-g.tick())
        const scene={...camera,debug:4,alpha:1+time-tick,jitter:false,seconds:time/60,cut:true}
        await draw(scene,1)
        const tags=new Set(Object.keys(meta.labels).filter(k=>/^prop([1-9]|1[0-8])$/.test(meta.labels[k])).map(Number))
        const ids=await r.objectIds()
        const [w,h]=JSON.parse(r.report()).internal
        await draw({...scene,debug:6},1)
        const rgb=await r.linearPixels(0,0,w,h)
        const mask=new Uint8Array(w*h)
        let ground=0
        for(let i=0;i<mask.length;i++){
          if(!tags.has(ids[i]))continue
          ground++
          mask[i]=Math.min(255,1+Math.round(254*Math.max(0,rgb[3*i])))
        }
        let image=""
        for(let k=0;k<mask.length;k+=8192)image+=String.fromCharCode(...mask.subarray(k,k+8192))
        return {time,w,h,ground,mask:btoa(image),
                revision:JSON.parse(g.ledger()).play.extensions.cloth.channels.deformation.revision}
      },{time,camera})
      if([45.5,87.5,182.5].includes(time)){
        await page.screenshot({path:path.join(base,label+"-"+Math.trunc(time)+".png")})
      }
      assert.equal(frame.w,width)
      assert.equal(frame.h,height)
      assert.ok(frame.ground>50000)
      frame.mask=Buffer.from(frame.mask,"base64")
      frames.push(frame)
    }
  },{root:item.dist,client,content:client,width,height})
  return frames
}
const shadow=await run(lit,"shadow")
const plain=await run(control,"no-casters")
const rows=[]
let last
for(const [index,current] of shadow.entries()){
  const prior=plain[index]
  assert.equal(current.ground,prior.ground)
  assert.equal(current.revision,prior.revision)
  let lost=0,added=0,traveled=0
  const patch=Buffer.alloc(width*height)
  for(let i=0;i<patch.length;i++){
    const a=current.mask[i],b=prior.mask[i]
    if(a===0||b===0)continue
    if(b-a>60){added++;patch[i]=1}
    if(a-b>60)lost++
    if(last&&last[i]!==patch[i])traveled++
  }
  const digest=createHash("sha256").update(patch).digest("hex")
  rows.push({frame:index,time:current.time,ground:current.ground,added,lost,traveled,
             digest,revision:current.revision})
  last=patch
}
const result={width,height,camera,build:lit.build,control:control.build,rows}
await writeFile(path.join(dir,"shadows.json"),JSON.stringify(result,null,2)+"\n")
console.log("Shadow contribution",rows.map(x=>x.added))
assert.ok(rows.every(r=>r.added>500&&r.lost<r.added*.05))
assert.ok(rows.filter(r=>r.traveled>1).length>=20)
