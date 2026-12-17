// Compare the player's presented linear HDR history to an independent
// integration of the pre-temporal raster at eight different sample positions.
// No engine changes, alternate shaders or game-specific state are required.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(arg=>arg.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target'),client=opts.client??'client',content=opts.content??'demo'
const folder=path.resolve(opts.out??'target/reconstruction')
const width=Number(opts.width??640),height=Number(opts.height??360),tick=Number(opts.tick??12)
const compact=opts.profile==='compact',scale=Number(opts.scale??1)
assert(width>=256&&height>=144&&scale>=.5&&scale<=1&&Number.isSafeInteger(tick)&&tick>=0)
const pose=opts.camera?JSON.parse(fs.readFileSync(opts.camera,'utf8')):null
const digest=(sub,file)=>createHash('sha256').update(fs.readFileSync(path.join(root,sub,file))).digest('hex')
const pin={width,height,compact,scale,tick,player:digest(client,'player_bg.wasm'),
           world:digest(content,'world.json'),scenery:digest(content,'scenery.json')}
fs.mkdirSync(folder,{recursive:true})
await fixture(async page=>{
  const metrics=await page.evaluate(async({width,height,tick,scale,pose})=>{
    for(const page of meta.pages.slice(1))await load(page.id)
    if(tick)g.advance(tick)
    const before=g.digest()
    if(tick!==g.tick())throw Error('replay stopped early')
    const selected=pose??JSON.parse(g.game_camera(1))??{eye:[11,53,58],target:[0,0,0],fov:57}
    const camera={...selected,seconds:tick/60,jitter:true,cut:false,alpha:1,debug:0,scale}
    const span=width*height
    function pan(pixels){
      const {eye,target,fov}=camera
      const a=Math.atan(2*pixels*Math.tan(fov*Math.PI/360)/height)
      const x=target[0]-eye[0],z=target[2]-eye[2]
      return {...camera,target:[eye[0]+Math.cos(a)*x-Math.sin(a)*z,target[1],eye[2]+Math.sin(a)*x+Math.cos(a)*z]}
    }
    const tone=y=>y/(.18+y)
    const luma=(data,j)=>.2126*data[j]+.7152*data[j+1]+.0722*data[j+2]
    const read=async()=>{
      const image=await r.resolvedPixels(0,0,width,height)
      return Float32Array.from({length:span},(_,i)=>tone(luma(image,3*i)))
    }
    const summary=(sum,rms,peak,over,n)=>({count:n,mae:sum/n,rmse:Math.sqrt(rms/n),peak,over})
    function error(a,b){
      let sum=0,squares=0,peak=0,over=0
      for(let i=0;i<span;i++){
        const d=Math.abs(a[i]-b[i])
        sum+=d;squares+=d*d;peak=Math.max(peak,d)
        if(d>.05)over++
      }
      if(!Number.isFinite(sum))throw Error('nonfinite linear samples')
      return summary(sum,squares,peak,over,span)
    }
    function energy(a){
      let total=0
      for(let i=width;i<a.length;i++)if(i%width)
        total+=Math.abs(a[i]-a[i-1])+Math.abs(a[i]-a[i-width])
      return total/(2*(width-1)*(height-1))
    }
    function compare(a,b){
      const result=error(a,b)
      return {...result,contrast:energy(a),referenceContrast:energy(b)}
    }
    async function reference(location){
      const direct={...pan(location),scale:1}
      // Reset the sequence to phase one and skip a full cycle. The total
      // integrates the unfiltered radiance of one pixel footprint. No resample.
      await draw({...direct,cut:true},8)
      const samples=new Float32Array(span),shifts=new Set()
      for(let phase=0;phase<8;phase++){
        await draw(direct)
        const raw=await r.diagnosticHistory(g)
        const values=new Float16Array(raw.input.buffer,raw.input.byteOffset,raw.input.byteLength/2)
        const info=JSON.parse(raw.report)
        if(info.internal[0]!==width||info.internal[1]!==height||info.tick!==tick||info.reset)
          throw Error('invalid sample raster')
        shifts.add(JSON.stringify(info.jitter))
        for(let i=0;i<span;i++)samples[i]+=luma(values,4*i)/8
      }
      if(shifts.size!==8)throw Error('missing jitter phases')
      return samples.map(tone)
    }
    await draw({...camera,cut:true,clearGi:true},24)
    const referenceFrame=JSON.parse(r.report())
    const still=[],path=[]
    for(let k=0;k<8;k++){
      await draw(camera)
      still.push(await read())
    }
    const samples=[.35,1.4,2.8,4.2]
    for(let index=1;index<=12;index++){
      await draw(pan(.35*index))
      if(index===1||index%4===0)path.push(await read())
    }
    const moveEnd=pan(4.2)
    await draw(moveEnd,8)
    const held=await read()
    await draw(moveEnd,24)
    const settled=await read()
    await draw({...camera,cut:true})
    const cut=JSON.parse((await r.diagnosticHistory(g)).report)
    if(!cut.reset)throw Error('camera cut did not invalidate the history')
    const original=await reference(0)
    const moving=[]
    for(let i=0;i<path.length;i++)moving.push({offset:samples[i],...compare(path[i],await reference(samples[i]))})
    const stability=still.map((v,i)=>error(v,still[(i+1)%still.length]))
    const quality=still.map(s=>compare(s,original))
    const mean=(list,key)=>list.reduce((a,b)=>a+b[key],0)/list.length
    const scores={
      staticChange:mean(stability,'rmse'),staticError:mean(quality,'rmse'),
      movingError:mean(moving,'rmse'),highChange:mean(stability,'over')/span,
      edgeRetention:mean(quality,'contrast')/energy(original),
      motionEdgeRetention:mean(moving,'contrast')/mean(moving,'referenceContrast')
    }
    if(g.digest()!==before||g.tick()!==tick||Object.values(scores).some(v=>!Number.isFinite(v)))
      throw Error('changed simulation or invalid frame')
    await draw({...camera,cut:true},24)
    return {digest:before,camera,internal:cut.internal,frame:referenceFrame.frame,
      scores,settled:error(held,settled),cut:cut.reset,stability,quality,moving}
  },{width,height,tick,pose,scale})
  await page.screenshot({path:path.join(folder,'hold.png')})
  fs.writeFileSync(path.join(folder,'metrics.json'),JSON.stringify({...pin,...metrics},null,2)+'\n')
  console.log(JSON.stringify(metrics.scores))
},{root,content,client,width,height,compact,scale})
