// Several views of one frame, checked against single-view renders.
//
//   node tests/views.mjs [--content=bench-courtyard] [--client=client] [--out=target/views] [--apart=15]
//
// The content folder is a staged build under target/ (see docs/multi-view.md).
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const content=opts.content??'bench-courtyard',client=opts.client??'client'
const out=path.resolve(opts.out??'target/views')
const width=1280,height=720
fs.mkdirSync(out,{recursive:true})

await fixture(async page=>{
  const shot=name=>page.screenshot({path:path.join(out,content+'-'+name+'.png'),timeout:20000})
  await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const camera=world.scene.entities.find(e=>e.components.Camera)
    const eye=camera.components.Transform.translation,target=camera.components.Camera.target
    Object.assign(globalThis,{eye,target,fov:camera.components.Camera.fov??48})
    globalThis.layout=()=>JSON.parse(r.viewLayout())
    globalThis.frame=async(options,ticks=0)=>{
      await new Promise(requestAnimationFrame)
      if(ticks)g.advance(ticks)
      if(!r.draw(g,JSON.stringify({scale:1,alpha:1,debug:0,seconds:g.tick()/60,...options})))throw Error('frame not presented')
    }
    // Compare scene-linear images after a soft shoulder, so one hot pixel
    // cannot dominate. Returns the mean and the share of clearly wrong samples.
    globalThis.differ=(a,b)=>{
      if(a.length!==b.length)throw Error('image sizes differ: '+a.length+' '+b.length)
      let sum=0,over=0,peak=0
      for(let i=0;i<a.length;i++){
        const d=Math.abs(a[i]/(1+a[i])-b[i]/(1+b[i]))
        sum+=d;if(d>.03)over++;if(d>peak)peak=d
      }
      return {mean:sum/a.length,over:over/a.length,peak}
    }
    globalThis.crop=(image,full,x0,w)=>{
      const h=image.length/3/full,part=new Float32Array(w*h*3)
      for(let y=0;y<h;y++)part.set(image.subarray(3*(y*full+x0),3*(y*full+x0+w)),3*y*w)
      return part
    }
    globalThis.mean=image=>image.reduce((a,b)=>a+b,0)/image.length
  })
  const flat={grade:{vignette:0,bloom:0,sharpen:0,grain:0}}

  // 1. Two off-axis halves of one frustum reproduce the single view. Each run
  //    draws an even number of frames: some passes alternate by frame parity,
  //    which carries across g.reset, so only equal parity is bit-repeatable.
  const tiling=await page.evaluate(async({width,height,flat})=>{
    const base={eye,target,fov,jitter:false,...flat}
    g.reset(41,0)
    await frame({...base,cut:true,clearGi:true})
    for(let i=0;i<25;i++)await frame(base,i<12?1:0)
    const whole=await r.viewPixels(0,false)
    const single=layout()
    const t=Math.tan(fov*Math.PI/360),a=t*width/height
    const views=[{eye,target,rect:[0,0,.5,1],tangents:[-a,0,-t,t]},{eye,target,rect:[.5,0,.5,1],tangents:[0,a,-t,t]}]
    g.reset(41,0)
    await frame({...base,views,cut:true,clearGi:true})
    for(let i=0;i<25;i++)await frame({...base,views},i<12?1:0)
    const split=layout()
    const left=await r.viewPixels(0,false),right=await r.viewPixels(1,false)
    return {single,split,left:differ(crop(whole,width,0,width/2),left),right:differ(crop(whole,width,width/2,width/2),right),
      energy:mean(whole)}
  },{width,height,flat})
  await shot('halves')
  console.log('tiling',JSON.stringify(tiling))
  assert.equal(tiling.single.split,false)
  assert.deepEqual(tiling.single.views.map(v=>v.internal),[[width,height,width,height]])
  assert.deepEqual(tiling.split.views.map(v=>v.port),[[0,0,width/2,height],[width/2,0,width/2,height]])
  assert.deepEqual(tiling.split.views.map(v=>v.internal),Array(2).fill([width/2,height,width/2,height]))
  assert(tiling.energy>.01,'the scene must not be black')
  for(const side of [tiling.left,tiling.right]){
    assert(side.mean<.002,'half differs from the single view: '+JSON.stringify(side))
    assert(side.over<.004,'half has wrong regions: '+JSON.stringify(side))
  }

  // 2. Each view of a pair matches the same camera drawn alone at that size,
  //    with reprojection, bloom, depth of field, motion blur and eye
  //    adaptation all running, while the game advances.
  const effects={grade:{bloom:.32,bloomThreshold:.7,autoExposure:{},motionBlur:{}},optics:{focusMeters:7,aperture:2.8},jitter:true}
  const pair=await page.evaluate(async({effects})=>{
    const orbit=(angle,lift)=>{
      const x=eye[0]-target[0],z=eye[2]-target[2],c=Math.cos(angle),s=Math.sin(angle)
      return [target[0]+c*x-s*z,eye[1]+lift,target[2]+s*x+c*z]
    }
    const cameras=[{eye,target,fov},{eye:orbit(.5,.6),target,fov:fov*.8}]
    const play=async views=>{
      g.reset(41,0)
      await frame({...effects,views,cut:true,clearGi:true})
      for(let i=0;i<37;i++)await frame({...effects,views},i<24?1:0)
    }
    const rect=[[0,0,.5,1],[.5,0,.5,1]]
    const alone=[]
    for(const k of [0,1]){
      // Anchor the shared lighting where the pair anchors it: on the first view's target.
      await play([{...cameras[k],rect:rect[0]}])
      alone.push({opaque:await r.viewPixels(0,false),resolved:await r.viewPixels(0,true),exposure:JSON.parse(r.report()).exposureMultiplier})
    }
    await play(cameras.map((c,k)=>({...c,rect:rect[k]})))
    const together=layout(),result=[]
    for(const k of [0,1]){
      result.push({opaque:differ(alone[k].opaque,await r.viewPixels(k,false)),resolved:differ(alone[k].resolved,await r.viewPixels(k,true)),
        level:mean(alone[k].resolved)})
    }
    // Swapping the views must swap the images: nothing may depend on being first.
    await play([{...cameras[1],rect:rect[0]},{...cameras[0],rect:rect[1]}])
    const swapped=[differ(alone[1].resolved,await r.viewPixels(0,true)),differ(alone[0].resolved,await r.viewPixels(1,true))]
    return {together,result,swapped,cross:differ(alone[0].resolved,alone[1].resolved)}
  },{effects})
  await shot('pair')
  console.log('pair',JSON.stringify(pair))
  assert.deepEqual(pair.together.views.map(v=>v.generation),[38,38],'no view may lose its history')
  assert(pair.cross.mean>.02,'the two cameras must show different images')
  for(const [k,view] of pair.result.entries()){
    assert(view.opaque.mean<.004&&view.opaque.over<.02,`view ${k} opaque image differs from the same camera alone: `+JSON.stringify(view.opaque))
    assert(view.resolved.mean<.004&&view.resolved.over<.02,`view ${k} resolved image differs from the same camera alone: `+JSON.stringify(view.resolved))
  }
  for(const [k,view] of pair.swapped.entries())assert(view.mean<.004&&view.over<.02,`swapped view ${k}: `+JSON.stringify(view))

  // 2b. Two players far apart. The shared sun cascades sit between them and
  //     reach both, so each view keeps its shadows, at a coarser size.
  const apart=await page.evaluate(async({effects,gap})=>{
    const shift=(p,dx)=>[p[0]+dx,p[1],p[2]]
    const cameras=[{eye:shift(eye,-gap),target:shift(target,-gap),fov},{eye:shift(eye,gap),target:shift(target,gap),fov}]
    const rect=[[0,0,.5,1],[.5,0,.5,1]]
    const play=async views=>{
      g.reset(41,0)
      await frame({...effects,views,cut:true,clearGi:true})
      for(let i=0;i<37;i++)await frame({...effects,views},i<24?1:0)
    }
    const result=[]
    for(const k of [0,1]){
      await play([{...cameras[k],rect:rect[0]}])
      result.push(await r.viewPixels(0,false))
    }
    await play(cameras.map((c,k)=>({...c,rect:rect[k]})))
    return [differ(result[0],await r.viewPixels(0,false)),differ(result[1],await r.viewPixels(1,false))]
  },{effects,gap:+(opts.apart??15)})
  console.log('apart',JSON.stringify(apart))
  for(const [k,view] of apart.entries())assert(view.mean<.004&&view.over<.008,`view ${k} of a far pair lost its lighting: `+JSON.stringify(view))

  // 3. Four views, then back to one. Layout, history and sizes follow.
  const quad=await page.evaluate(async({effects})=>{
    const rects=[[0,0,.5,.5],[.5,0,.5,.5],[0,.5,.5,.5],[.5,.5,.5,.5]]
    const views=rects.map((rect,k)=>({eye:[eye[0]+k*.6,eye[1]+k*.2,eye[2]],target,fov,rect}))
    await frame({...effects,views,cut:true})
    for(let i=0;i<12;i++)await frame({...effects,views},1)
    const four=layout()
    const split=JSON.parse(r.report())
    const levels=[]
    for(let k=0;k<4;k++)levels.push(mean(await r.viewPixels(k,true)))
    // Dropping to three views frees the fourth and keeps the others' history.
    await frame({...effects,views:views.slice(0,3)})
    const three=layout()
    await frame({...effects,eye,target,fov})
    const one=layout()
    for(let i=0;i<6;i++)await frame({...effects,eye,target,fov})
    const errors=[]
    for(const bad of [{views:Array(5).fill({eye,target,fov})},{views:[{eye,target,rect:[.5,0,.6,1]}]},{views:[{eye,target,tangents:[1,-1,-1,1]}]}]){
      try{await frame(bad);errors.push(null)}catch(e){errors.push(String(e))}
    }
    await frame({...effects,eye,target,fov})
    const whole=JSON.parse(r.report())
    return {four,three,one,levels,errors,after:layout(),memory:{single:whole.memoryEstimate,four:split.memoryEstimate,
      views:split.allocations.filter(a=>/^view\d$/.test(a.id)).map(a=>a.bytes),left:whole.allocations.filter(a=>/^view\d$/.test(a.id)).length}}
  },{effects})
  await shot('single-again')
  console.log('quad',JSON.stringify(quad))
  assert.deepEqual(quad.four.views.map(v=>v.port),[[0,0,640,360],[640,0,640,360],[0,360,640,360],[640,360,640,360]])
  assert.deepEqual(quad.four.views.map(v=>v.generation),[13,13,13,13])
  assert(quad.levels.every(v=>v>.01),'every view must hold an image')
  assert.deepEqual(quad.three.views.map(v=>v.generation),[14,14,14])
  assert.equal(quad.one.split,false)
  assert.deepEqual(quad.one.views.map(v=>v.internal),[[width,height,width,height]])
  assert.equal(quad.errors.length,3)
  assert(quad.errors.every(e=>e),'invalid layouts must be rejected: '+JSON.stringify(quad.errors))
  assert.equal(quad.after.split,false)
  assert.equal(quad.memory.views.length,3,'each extra view is accounted')
  assert(quad.memory.views.every(v=>v>1e6))
  assert.equal(quad.memory.left,0,'a single view frees the others')

  // 4. Cost. Frames are submitted without waiting for the display and one
  //    readback waits for the GPU, so this is throughput, not paced time.
  const cost=await page.evaluate(async({effects})=>{
    const rects={1:[[0,0,1,1]],2:[[0,0,.5,1],[.5,0,.5,1]],4:[[0,0,.5,.5],[.5,0,.5,.5],[0,.5,.5,.5],[.5,.5,.5,.5]]}
    const measure=async(options)=>{
      for(let i=0;i<12;i++)await frame(options)
      await r.viewPixels(0,false)
      const samples=[]
      for(let round=0;round<5;round++){
        const start=performance.now()
        for(let i=0;i<20;i++)if(!r.draw(g,JSON.stringify({scale:1,alpha:1,debug:0,seconds:g.tick()/60,...options})))throw Error('not presented')
        await r.viewPixels(0,false)
        samples.push((performance.now()-start)/20)
      }
      return samples.sort((a,b)=>a-b)[2]
    }
    const result={single:await measure({...effects,eye,target,fov})}
    for(const n of [1,2,4])result['views'+n]=await measure({...effects,views:rects[n].map((rect,k)=>({eye:[eye[0]+k*.6,eye[1],eye[2]],target,fov,rect}))})
    result.singleAgain=await measure({...effects,eye,target,fov})
    return result
  },{effects})
  console.log('cost ms per frame',JSON.stringify(cost))
  fs.writeFileSync(path.join(out,content+'.json'),JSON.stringify({tiling,pair,quad,cost},null,2)+'\n')
  console.log('Verified multi-view rendering on',content)
},{width,height,content,client})
