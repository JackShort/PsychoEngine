// The production browser player and the atmosphere reference room in gas_volume.py.
import assert from 'node:assert/strict'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const base=path.resolve(process.argv[2])
const app=path.basename(base)
const width=256,height=144
await fixture(async(page, errors)=>{
  const views=await page.evaluate(async ({width,height})=>{
    const samples=[]
    for(const [i,z] of [6,0,-2.6,6].entries()){
      const options=JSON.stringify({eye:[0,2,z],target:[0,2,-4],fov:48,strength:0,
        jitter:i!==0,seconds:i===3?1:0,exposure:1})
      const before=g.digest()
      for(let frame=0;frame<5;frame++){
        await new Promise(requestAnimationFrame)
        if(frame===4)r.capturePresented()
        if(!r.draw(g,options))throw Error('No gas frame was presented')
      }
      const pixels=await r.presentedPixels()
      if(pixels.length!==width*height*3)throw Error('Unexpected presentation size')
      const red=x=>{
        const at=(width*(height/2)+x)*3
        return Math.round(pixels[at]*255)-Math.round(pixels[at+2]*255)
      }
      const air=JSON.parse(r.report()).atmosphere
      samples.push({left:red(width/2-26),right:red(width/2+26),
        lighting:air?.lighting?.active, clips:air?.gas?.clips})
      if(before!==g.digest())throw Error('Rendering changed simulation state')
      g.advance(1)
    }
    return samples
  },{width,height})
  console.log(JSON.stringify(views))
  assert.deepEqual(errors,[])
  for(const [i,{left,right,lighting,clips}] of views.entries()){
    assert.equal(lighting,true,'Participating fog lighting')
    assert.equal(clips,1,'One clip in the resident page')
    if(i===0)assert.ok(right>24 && left<Math.trunc(right/2),'The wall occludes half the gas')
    else if(i===1)assert.ok(left>24 && right>24,'Both rays originate in the gas')
    else assert.ok(left<24 && right<24,i===2?'Volume behind camera':'Empty second frame')
  }
},{root:path.dirname(base),client:app,content:app,width,height})
