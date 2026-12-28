// Match game UI layout points to actual rendered pixels on a high-DPI surface.
// scripts/with-env node tests/e2e/ui-density.mjs --content=bench-courtyard
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(s=>s.replace(/^--/,'').split('=')))
const width=640,height=384
await fixture(async(page,errors)=>{
  const frames=await page.evaluate(async({width,height})=>{
    r.interface_load(await fetchItem('interface.pui'))
    const measure=async (left,ratio,scale)=>{
      r.interface_frame(JSON.stringify({
        css:'screen { width:100%; height:100%; } box { position:absolute; left:'+(left??0)+'px; top:16px; width:48px; height:24px; background:#2266aa; }',
        pieces:[{tag:'screen',props:{id:'root'},children:left===null?[]:[{tag:'box',props:{id:'sample'}}]}],
        viewport:{size:[width/ratio,height/ratio],pixelRatio:ratio,scale},timeMs:16,
      }))
      r.interface_layer(g,1,true)
      const data=await r.interface_pixels()
      const bounds=[width,height,0,0]
      let count=0
      for(let i=0;i<width*height;i++){
        if(data[i*4+3]===0)continue
        if(data[i*4]!==34||data[i*4+1]!==102||data[i*4+2]!==170||data[i*4+3]!==255)
          throw Error('unexpected pixel '+[...data.slice(i*4,i*4+4)])
        const x=i%width,y=Math.floor(i/width)
        bounds[0]=Math.min(bounds[0],x)
        bounds[1]=Math.min(bounds[1],y)
        bounds[2]=Math.max(bounds[2],x+1)
        bounds[3]=Math.max(bounds[3],y+1)
        ++count
      }
      return {left,ratio,scale,bounds,count,bytes:data.byteLength}
    }
    return [await measure(16,1,1),await measure(80,2,1),await measure(128,1,1.5),await measure(null,1,1)]
  },{width,height})
  assert.deepEqual(errors,[])
  for(const {left,ratio,scale,bounds,count,bytes} of frames){
    const k=ratio*scale
    assert.equal(bytes,width*height*4)
    if(left===null){
      assert.equal(count,0,'an empty overlay must clear the preceding frame')
      continue
    }
    assert.deepEqual(bounds,[left*k,16*k,(left+48)*k,40*k])
    assert.equal(count,48*24*k*k)
  }
  console.log('UI density and layer clear passed',frames)
},{content:'bench-courtyard',...opts,width,height})
