// Headset eyes through the multi-view renderer, checked against each eye
// drawn alone. No headset is involved: the eyes are what a WebXR viewer pose
// gives web/xr.mjs, placed at the scene camera.
//
//   node tests/stereo.mjs [--content=bench-courtyard] [--client=client] [--out=target/stereo]
//
// The content folder is a staged build under target/ (see docs/multi-view.md).
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const content=opts.content??'bench-courtyard',client=opts.client??'client'
const out=path.resolve(opts.out??'target/stereo')
const width=1600,height=800
fs.mkdirSync(out,{recursive:true})

await fixture(async page=>{
  const shot=name=>page.screenshot({path:path.join(out,content+'-'+name+'.png'),timeout:20000})
  const result=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const camera=world.scene.entities.find(e=>e.components.Camera)
    const eye=camera.components.Transform.translation,target=camera.components.Camera.target
    const layout=()=>JSON.parse(r.viewLayout())
    const frame=async(options,ticks=0)=>{
      await new Promise(requestAnimationFrame)
      if(ticks)g.advance(ticks)
      if(!r.draw(g,JSON.stringify({scale:1,alpha:1,debug:0,seconds:g.tick()/60,...options})))throw Error('frame not presented')
    }
    const differ=(a,b)=>{
      if(a.length!==b.length)throw Error('image sizes differ: '+a.length+' '+b.length)
      let sum=0,over=0
      for(let i=0;i<a.length;i++){
        const d=Math.abs(a[i]/(1+a[i])-b[i]/(1+b[i]))
        sum+=d;if(d>.03)over++
      }
      return {mean:sum/a.length,over:over/a.length}
    }
    // A headset-like pair: 64 mm apart, the head turned a little left and
    // down, each frustum wider toward its own side.
    const turn=[Math.sin(-.06)*Math.cos(.15),Math.sin(.15)*Math.cos(-.06),0,Math.cos(.15)*Math.cos(-.06)]
    const norm=Math.hypot(...turn),orientation=turn.map(v=>v/norm)
    const eyes=[
      {position:[-.032,0,0],orientation,tangents:[-1.05,.9,-1,.95],rect:[0,0,.5,1]},
      {position:[.032,0,0],orientation,tangents:[-.9,1.05,-1,.95],rect:[.5,0,.5,1]}]
    // Depth of field and motion blur are asked for and must not apply.
    const effects={grade:{bloom:.32,bloomThreshold:.7,autoExposure:{},motionBlur:{}},jitter:true}
    const blur={optics:{focusMeters:1,aperture:1.4}}
    const play=async stereo=>{
      g.reset(41,0)
      await frame({...effects,eye,target,stereo,cut:true,clearGi:true})
      for(let i=0;i<37;i++)await frame({...effects,eye,target,stereo,...(stereo.length>1&&blur)},i<24?1:0)
    }
    const alone=[]
    for(const k of [0,1]){
      await play([{...eyes[k],rect:[0,0,.5,1]}])
      alone.push({opaque:await r.viewPixels(0,false),resolved:await r.viewPixels(0,true)})
    }
    await play(eyes)
    const pair=layout()
    const views=[]
    for(const k of [0,1])views.push({opaque:differ(alone[k].opaque,await r.viewPixels(k,false)),resolved:differ(alone[k].resolved,await r.viewPixels(k,true))})
    Object.assign(globalThis,{eye,target,eyes,effects,frame,layout})
    return {pair,views,parallax:differ(alone[0].resolved,alone[1].resolved)}
  })
  await shot('pair')
  const after=await page.evaluate(async()=>{
    const errors=[]
    for(const bad of [{stereo:eyes,views:[{eye,target}]},{stereo:[{...eyes[0],orientation:[0,0,0,2]}]},{stereo:Array(5).fill(eyes[0])},
                      {stereo:[{...eyes[0],tangents:[1,-1,-1,1]}]},{stereo:[{...eyes[0],fov:40}]}]){
      try{await frame({eye,target,...bad});errors.push(null)}catch(e){errors.push(String(e))}
    }
    await frame({...effects,eye,target})
    return {errors,after:layout()}
  })
  Object.assign(result,after)
  console.log('stereo',JSON.stringify(result))
  assert.deepEqual(result.pair.views.map(v=>v.port),[[0,0,width/2,height],[width/2,0,width/2,height]])
  assert.deepEqual(result.pair.views.map(v=>v.generation),[38,38],'no eye may lose its history')
  assert(result.parallax.mean>.001,'the eyes must see different images: '+JSON.stringify(result.parallax))
  for(const [k,view] of result.views.entries()){
    assert(view.opaque.mean<.004&&view.opaque.over<.02,`eye ${k} opaque image differs from the eye alone: `+JSON.stringify(view.opaque))
    assert(view.resolved.mean<.004&&view.resolved.over<.02,`eye ${k} resolved image differs from the eye alone: `+JSON.stringify(view.resolved))
  }
  assert(result.errors.every(e=>e),'invalid eyes must be rejected: '+JSON.stringify(result.errors))
  assert.equal(result.after.split,false)
  fs.writeFileSync(path.join(out,content+'.json'),JSON.stringify(result,null,2)+'\n')
  console.log('Verified stereo rendering on',content)
},{width,height,content,client})
