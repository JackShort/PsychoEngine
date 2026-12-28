// Headset eyes through the multi-view renderer, checked against each eye
// drawn alone. No headset is involved: the eyes are what a WebXR viewer pose
// gives web/xr.mjs, placed at the scene camera.
//
//   node tests/e2e/stereo.mjs [--content=bench-courtyard] [--client=client] [--out=target/stereo]
//
// The content folder is a staged build under target/ (see docs/multi-view.md).
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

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
    // local-floor standing eye height (y = 1.6, floorOffset = 1.6) must align
    // with the same world camera eye as local (y = 0, floorOffset = 0), while
    // crouching (y = 1.0, floorOffset = 1.6) shifts the viewpoint downward.
    const floorEyes=eyes.map(e=>({...e,position:[e.position[0],e.position[1]+1.6,e.position[2]],floorOffset:1.6}))
    await play(floorEyes)
    const floorViews=[]
    for(const k of [0,1])floorViews.push({resolved:differ(alone[k].resolved,await r.viewPixels(k,true))})
    const crouchEyes=eyes.map(e=>({...e,position:[e.position[0],e.position[1]+1.0,e.position[2]],floorOffset:1.6}))
    await play(crouchEyes)
    const crouchDelta=differ(alone[0].resolved,await r.viewPixels(0,true))
    await play(eyes)
    Object.assign(globalThis,{eye,target,eyes,effects,frame,layout})
    return {pair,views,floorViews,crouchDelta,parallax:differ(alone[0].resolved,alone[1].resolved)}
  })
  await shot('pair')
  const after=await page.evaluate(async()=>{
    // The renderer accepts more cameras than a local game has seats.
    // Exercise both the previous five-eye regression and the current limit.
    await frame({eye,target,stereo:Array(5).fill(eyes[0])})
    const repeated=layout().views.length
    const rects=Array.from({length:16},(_,i)=>[(i%4)/4,Math.floor(i/4)/4,.25,.25])
    const stereo=rects.map((rect,i)=>({...eyes[i%2],rect}))
    const views=rects.map(rect=>({eye,target,rect}))
    await frame({eye,target,stereo})
    const eyePorts=layout().views.map(v=>v.port)
    await frame({eye,target,views})
    const cameraPorts=layout().views.map(v=>v.port)
    const errors=[]
    for(const bad of [{stereo:eyes,views:[{eye,target}]},{stereo:[{...eyes[0],orientation:[0,0,0,2]}]},{stereo:[...stereo,stereo[0]]},{views:[...views,views[0]]},
                      {stereo:[{...eyes[0],tangents:[1,-1,-1,1]}]},{stereo:[{...eyes[0],fov:40}]},
                      {stereo:[{...eyes[0],floorOffset:25}]},{stereo:[{...eyes[0],floorOffset:-25}]}]){
      try{await frame({eye,target,...bad});errors.push(null)}catch(e){errors.push(String(e))}
    }
    // Deterministic 6DoF WebXR controller & hand input validation through Wasm Game.controls.
    const xrPayload={
      xr:{
        space:'local-floor',yawOffset:0,
        head:{position:[0,1.65,0],orientation:[0,0,0,1]},
        right:{
          aim:{position:[0.2,1.25,-0.3],orientation:[0,0,0,1]},
          grip:{position:[0.2,1.2,-0.25],orientation:[0,0,0,1]},
          trigger:0.75,squeeze:0,thumbstick:[0.5,-0.25],buttons:1,select:true,squeezePressed:false,
          hand:{
            wrist:{position:[0.2,1.2,-0.25],orientation:[0,0,0,1]},
            thumbTip:{position:[0.2,1.25,-0.3],orientation:[0,0,0,1]},
            indexTip:{position:[0.21,1.25,-0.3],orientation:[0,0,0,1]},
            pinch:0.9,pinching:true,
          },
        },
      },
    }
    const xrTick=g.controls(JSON.stringify(xrPayload))
    g.advance(1)
    let xrBadError=null
    try{g.controls(JSON.stringify({xr:{space:'bogus'}}))}catch(e){xrBadError=String(e)}
    await frame({...effects,eye,target})
    return {repeated,eyePorts,cameraPorts,errors,xrTick,xrBadError,after:layout()}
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
  for(const [k,view] of result.floorViews.entries()){
    assert(view.resolved.mean<.004&&view.resolved.over<.02,`local-floor eye ${k} must match standing local eye: `+JSON.stringify(view.resolved))
  }
  assert(result.crouchDelta.mean>.001,'local-floor crouch must shift the rendered viewpoint: '+JSON.stringify(result.crouchDelta))
  assert.equal(result.repeated,5)
  const grid=Array.from({length:16},(_,i)=>[(i%4)*width/4,Math.floor(i/4)*height/4,width/4,height/4])
  assert.deepEqual(result.eyePorts,grid)
  assert.deepEqual(result.cameraPorts,grid)
  assert(result.errors.every(e=>e),'invalid eyes must be rejected: '+JSON.stringify(result.errors))
  assert(Number.isInteger(result.xrTick)&&result.xrTick>=0,'valid XR controls must be accepted')
  assert(result.xrBadError,'invalid XR controls must be rejected')
  assert.equal(result.after.split,false)
  fs.writeFileSync(path.join(out,content+'.json'),JSON.stringify(result,null,2)+'\n')
  console.log('Verified stereo rendering on',content)
},{width,height,content,client})
