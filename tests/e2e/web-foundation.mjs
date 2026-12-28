// The complete sealed HTTP package must activate on first load and on
// replacement. A partial read cannot silently rebuild placeholder visuals.
import assert from 'node:assert/strict'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const base=path.resolve(process.argv[2])
const app=path.basename(base)
const width=384,height=216
await fixture(async(page, errors)=>{
  const result=await page.evaluate(async({app,width,height})=>{
    const {Renderer,Game}=await import('./'+app+'/player.js')
    const catalogue=await fetchItem('scenery.json',true)
    const page=meta.pages[0], data=await fetchFoundation('',meta.pages)
    const checksum=g.digest()
    for(const detail of meta.pages.slice(1))await load(detail.id)
    const draw=async()=>{
      const camera=JSON.stringify({eye:[0,3,12],target:[0,1,0],fov:63,jitter:false,seconds:0})
      r.capturePresented()
      if(!r.draw(g,camera))throw Error('No frame after activation')
      const pixels=await r.presentedPixels()
      if(pixels.length!==width*height*3)throw Error('Unexpected pixel count')
      const report=JSON.parse(r.report())
      return {clips:report.atmosphere?.gas?.clips, triangles:report.opaqueTriangles}
    }
    const valid=await draw()
    const attempt=async f=>{
      try{const session=await f();session?.free?.();return null}
      catch(e){return String(e.message)}
    }
    const open=(manifest,bytes,game=g)=>Renderer.connect(new OffscreenCanvas(width,height),game,manifest,bytes,false,width,height,1,false)
    const part=page.parts.at(-1), partial=data.subarray(0,data.length-part.bytes)
    const plain=structuredClone(world)
    plain.scene.entities=plain.scene.entities.filter(e=>!e.components.Gas)
    const bare=new Game(JSON.stringify(plain),await fetchItem('orders.venom'))
    const silent=await attempt(()=>open(catalogue,partial,bare))
    const intentional=await attempt(()=>open('',new Uint8Array(),bare))
    bare.free()
    const missing=await attempt(()=>open(catalogue,partial))
    const empty=await attempt(()=>open(catalogue,new Uint8Array()))
    const malformed=await attempt(()=>open('{"pages":',data))
    const corrupt=data.slice()
    corrupt[page.bytes+1]^=1
    const rejected=await attempt(()=>r.replaceScene(g,g.tick(),catalogue,corrupt))
    const retained=await draw()
    const replacement=await attempt(()=>r.replaceScene(g,g.tick(),catalogue,data))
    const restored=await draw()
    if(checksum!==g.digest())throw Error('A failed load changed simulation state')
    return {valid,retained,restored,parts:page.parts.length,pages:meta.pages.length,total:data.length,
            silent,intentional,missing,empty,malformed,rejected,replacement}
  },{app,width,height})
  console.log(JSON.stringify(result))
  assert.match(result.silent,/invalid geometry page 0/i)
  assert.equal(result.intentional,null)
  assert.match(result.missing,/invalid geometry page 0/i)
  assert.match(result.empty,/foundation/i)
  assert.match(result.malformed,/scenery\.json/i)
  assert.match(result.rejected,/invalid geometry of .* in foundation-/i)
  assert.equal(result.replacement,null)
  assert.equal(result.parts,2)
  assert.ok(result.pages>=3)
  for(const report of [result.valid,result.retained,result.restored]){
    assert.equal(report.clips,1)
    assert.ok(report.triangles>1000)
  }
  assert.deepEqual(errors,[])
},{root:path.dirname(base),client:app,content:app,width,height})
