// The two 4 m walls from virtual_texturing.py exercise a moving shutter.
// Supply the directory containing world.json in --content= relative to --root=.
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'

const options=Object.fromEntries(process.argv.slice(2).map(s=>s.replace(/^--/,'').split('=')))
const width=320,height=180
await fixture(async page=>{
  const result=await page.evaluate(async height=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const report=()=>JSON.parse(r.report()).virtualTexture
    const near=x=>({eye:[x,2,.9],target:[x,2,0],fov:50})
    const left=near(-2.2),right=near(2.2)
    const drawCamera=(lens,tilesOnly)=> {
      const frame={...lens,scale:1,jitter:false,cut:true,clearGi:true,alpha:1,seconds:0,tilesOnly}
      if(!r.draw(g,JSON.stringify(frame)))throw Error('lost film sample')
    }
    r.filmStart(512)
    const exposure=async cameras=>{
      const start=report()
      r.filmTilesOpen()
      for(const [i,lens] of cameras.entries()){
        drawCamera(lens,true)
        r.filmTiles(i===0,i+1===cameras.length)
      }
      let pages=0
      for(let n=0;;n++){
        const names=await serveTiles()
        if(!names)throw Error('virtual texture stream unavailable')
        if(!names.length&&!report().staged)break
        if(n===256)throw Error('unresolved tiles '+JSON.stringify(report()))
        pages+=names.length
      }
      r.filmTilesShow()
      const end=report()
      return {pages,pending:r.virtualRequests().length,wanted:end.requestedTiles,missing:end.missingTiles,
        resident:end.residentTiles,errors:end.feedbackErrors,
        samples:end.feedbackSamples-start.feedbackSamples,blurred:end.blurredLayers}
    }
    const image=async()=>{
      drawCamera(left,false)
      r.filmSample(1,true,false)
      return r.filmPixels(0,height)
    }
    const both=await exposure([left,right]),a=await image()
    const single=await exposure([right])
    const reverse=await exposure([right,left]),b=await image()
    let different=0
    for(let i=0;i<a.length;i++)if(a[i]!==b[i])different++
    return {both,single,reverse,different,bytes:a.length}
  },height)
  console.log(JSON.stringify(result))
  const {both,single,reverse,bytes,different}=result
  for(const exposure of [both,single,reverse]){
    assert.equal(exposure.samples,1)
    assert.equal(exposure.errors,0)
    assert.equal(exposure.pending,0)
    assert.equal(exposure.blurred,0)
    assert.ok(exposure.wanted>0&&exposure.resident>=exposure.wanted)
  }
  // missingTiles counts misses at feedback collection, before page uploads.
  // Cold requests must all miss, and every subsequent request should hit.
  assert.equal(both.missing,both.wanted)
  assert.equal(single.missing,0)
  assert.equal(reverse.missing,0)
  assert.ok(both.pages>0&&both.wanted>single.wanted)
  assert.equal(reverse.wanted,both.wanted)
  assert.equal(reverse.pages,0)
  assert.equal(bytes,width*height*16)
  assert.equal(different,0)
},{...options,width,height})
