// Exercise the ungraded, full-frame shutter accumulator on an actual WebGPU
// device. The scene and its pages are read through the same hooks as a film.
// Use --actor=runner to exercise moving actor layers.
import assert from 'node:assert/strict'
import {authored,fixture} from '../runtime/harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(s=>s.replace(/^--/,'').split('=')))
const width=320,height=192
await fixture(async(page,errors)=>{
  const measures=await page.evaluate(async({width,height,actor})=>{
    const rejects=async (fn,message)=>{
      try { await fn() } catch (e) {
        if(!String(e?.message??e).includes(message))throw e
        return
      }
      throw Error('accepted invalid call '+message)
    }
    await rejects(()=>r.filmSample(1,true,false),'film not started')
    await rejects(()=>r.filmStart(513),'unsupported film')
    if(meta.pages.length>1)await rejects(()=>r.filmStart(512),'resident')
    for(const p of meta.pages.slice(1))await load(p.id)
    const state=g.digest()
    const old=GPUCanvasContext.prototype.getCurrentTexture
    let acquired=0
    GPUCanvasContext.prototype.getCurrentTexture=function(){
      acquired++
      return old.call(this)
    }
    r.filmStart(512)
    await rejects(()=>r.filmStart(512),'fresh standard')
    await rejects(()=>r.filmSample(.5,true,false),'invalid film sample')
    await rejects(()=>r.filmPixels(0,0),'film readback')
    await rejects(()=>r.filmPixels(height,1),'film readback')
    const frame=extra=>{
      const c={eye:[0,2.4,5.5],target:[0,.5,-.5],scale:1,debug:0,alpha:1,
        seconds:g.tick()/60,rays:16,cut:true,clearGi:true,jitter:false,
        filmClip:[.005,400],filmShift:[0,0],...extra}
      if(!r.draw(g,JSON.stringify(c)))throw Error('no frame')
    }
    await rejects(()=>frame({filmUp:[0,0,0]}),'filmUp')
    await rejects(()=>frame({filmClip:[.0009,1]}),'filmClip')
    await rejects(()=>frame({clip:[.01,4]}),'single live view')
    await rejects(()=>frame({scale:.5}),'scale=1')
    frame({})
    await rejects(()=>r.filmSample(0,true,false),'invalid film sample')
    await rejects(()=>r.filmSample(1.01,true,false),'invalid film sample')
    await rejects(()=>r.resolvedPixels(0,0,width,height),'presented game frame')
    const beauty=async()=>{
      r.filmSample(1,true,false)
      const bytes=await r.filmPixels(0,height)
      const rgba=new Float32Array(bytes.buffer,bytes.byteOffset,bytes.length/4)
      return rgba.filter((_,i)=>i%4!==3)
    }
    const a=await beauty()
    r.filmSample(.25,true,false)
    frame({filmShift:[.5,-.125]})
    r.filmSample(.75,false,false)
    const cut=71
    const stripes=await Promise.all([r.filmPixels(0,cut),r.filmPixels(cut,height-cut)])
    const full=await r.filmPixels(0,height)
    const b=await beauty()
    const joined=new Uint8Array(width*height*16)
    joined.set(stripes[0]);joined.set(stripes[1],stripes[0].length)
    if(full.byteLength!==joined.byteLength||joined.some((x,i)=>x!==full[i]))throw Error('stripe mismatch')
    const rgba=new Float32Array(full.buffer,full.byteOffset,full.byteLength/4)
    let changed=0,bright=0
    for(let p=0;p<width*height;p++){
      if(rgba[p*4+3]!==1)throw Error('incorrect integrated weight')
      for(let c=0;c<3;c++){
        const i=p*3+c
        if(!Number.isFinite(rgba[p*4+c])||rgba[p*4+c]!==Math.fround(a[i]*.25+b[i]*.75))throw Error('incorrect HDR at '+p+' '+rgba[p*4+c]+' '+a[i]+' '+b[i])
        if(a[i]!==b[i])changed++
        if(a[i]>0)bright++
      }
    }
    frame({debug:4})
    r.filmSample(1,true,false)
    const ids=await r.linearPixels(0,0,width,height)
    const debug=new Float32Array((await r.filmPixels(0,height)).buffer)
    let seen=0
    for(let p=0;p<width*height;p++){
      for(let c=0;c<3;c++){
        if(debug[p*4+c]!==ids[p*3+c])throw Error('debug sample lost')
        if(debug[p*4+c])seen++
      }
    }
    const tags=await r.objectIds()
    let firstTag=0,visible=0
    for(let p=0;p<width*height;p++){
      const id=Math.round(255*ids[p*3])|(Math.round(255*ids[p*3+1])<<8)|(Math.round(255*ids[p*3+2])<<16)
      if(tags[p]!==id)throw Error('tag readback disagrees with ID camera')
      if(id&&firstTag===0)firstTag=id
      if(id&&id===firstTag)visible++
    }
    if(!firstTag)throw Error('object pass is empty')
    frame({debug:4,mask:[firstTag,firstTag,0,0]})
    const own=await r.objectIds()
    if(own.some(tag=>tag!==0&&tag!==firstTag))throw Error('mask admitted an unrelated object')
    if(own.filter(tag=>tag===firstTag).length<visible)throw Error('mask lost visible geometry')
    frame({debug:12})
    await rejects(()=>r.objectIds(),'set debug to 4')
    const material=await r.linearPixels(0,0,width,height)
    if(!material.some(value=>value>0)||material.some((value,i)=>value<0||value>1||i%3===2&&value!==0))throw Error('invalid material IDs')
    frame({cut:false,clearGi:false,filmPrevious:true,eye:[1,2.4,5.5]})
    frame({cut:false,clearGi:false,filmPrevious:true,eye:[1.2,2.4,5.5]})
    r.filmSample(1,true,true)
    const motion=new Float32Array((await r.filmPixels(0,height)).buffer)
    let moved=0
    for(let p=0;p<width*height;p++){
      if(motion[p*4+2]!==0||motion[p*4+3]!==1)throw Error('motion channel mismatch')
      if(Math.hypot(motion[p*4],motion[p*4+1])>.01)moved++
    }
    // A fixture follows the same lamp path in every scene. A
    // release returns both the lights and the object ID pass to the base shot.
    const lamp={mode:'add',id:'film_key',position:[0,2,2],linearRgb:[1,.1,.05],lumens:18000,radius:12,scattering:.6}
    await rejects(()=>frame({lights:[],filmLights:[lamp]}),'presentation overrides')
    await rejects(()=>frame({filmLights:[lamp,lamp]}),'repeated film light')
    await rejects(()=>frame({filmActors:{missing_actor:{translation:[0,0,0]}}}),'missing actor')
    frame({})
    const baseline=await beauty()
    frame({filmLights:[lamp]})
    const illuminated=await beauty()
    let brightened=0
    for(let i=0;i<baseline.length;i++)if(illuminated[i]-baseline[i]>.05)brightened++
    if(!brightened)throw Error('film light made no visible change')
    let directed=0
    if(actor){
      frame({debug:4})
      const baseTags=await r.objectIds()
      frame({debug:4,filmActors:{[actor]:{translation:[0,.3,1],scale:[2,2,2]}}})
      const directedTags=await r.objectIds()
      directed=directedTags.filter((id,i)=>id!==baseTags[i]).length
      if(!directed)throw Error('actor layer did not displace any visible geometry')
      frame({debug:4})
      const reset=await r.objectIds()
      if(reset.some((id,i)=>id!==baseTags[i]))throw Error('actor layer leaked to following frame')
    }
    frame({})
    const released=await beauty()
    for(let i=0;i<baseline.length;i++)if(Math.abs(released[i]-baseline[i])>.01)throw Error('film lamp leaked into following frame')
    const probes=await r.probeField()
    let lit=0
    for(let i=0;i<probes.length;i+=36)if(probes[i+19]&&probes[i]+probes[i+1]+probes[i+2]>0)lit++
    const visibility=JSON.parse(await r.gpuVisibility())
    GPUCanvasContext.prototype.getCurrentTexture=old
    return {directed,brightened,stateUnchanged:state===g.digest(),changed,bright,seen,moved,lit,firstTag,visible,acquired,bytes:full.byteLength,visibility}
  },{width,height,actor:opts.actor})
  const {visibility,...stats}=measures
  console.log(JSON.stringify({...stats,indices:visibility.indices,requestedMask:visibility.requestedMask}))
  assert.equal(measures.acquired,0)
  assert.ok(measures.stateUnchanged)
  assert.ok(measures.brightened>0)
  if(opts.actor)assert.ok(measures.directed>0)
  assert.ok(measures.bright>0&&measures.changed>0&&measures.seen>0&&measures.moved>0&&measures.lit>0)
  assert.equal(measures.visibility.requestedMask,0)
  assert.deepEqual(errors,[])
},{...authored('bench-courtyard'),...opts,width,height})
