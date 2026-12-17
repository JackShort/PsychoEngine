// Shader ID masks on a sealed web build. Reuse a previous JSON for the
// exact same camera paths after recooking, regardless of bound changes.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'
const [app,file,...options]=process.argv.slice(2)
const root=path.resolve(app)
const compact=options.includes('--compact')
const width=512,height=320
const prior=options.find(v=>v.startsWith('--reference='))
const reference=prior?JSON.parse(fs.readFileSync(prior.slice(12))):null
const strict=options.includes('--opaque')
const single=options.includes('--single')
const paired=options.includes('--paired')
const only=options.find(v=>v.startsWith('--only='))?.slice(7).split(',')
const grazing=options.includes('--grazing')
const parallax=options.includes('--parallax')
const suppliedSeed=options.find(v=>v.startsWith('--seed='))
const seed=suppliedSeed===undefined?reference?.seed:Number(suppliedSeed.slice(7))
if(seed!==undefined){
  assert(suppliedSeed!=='--seed='&&Number.isInteger(seed)&&seed>=0&&seed<=0xffffffff,'Expected an unsigned 32-bit camera seed')
  if(reference)assert.equal(reference.seed,seed,'Reference camera seed differs')
  if(only?.length!==1)throw Error('Choose one mesh with --only=name for a seeded sweep')
}
const cuts=options.includes('--cuts')
const leaves=options.includes('--leaves')
const captures=options.includes('--captures')
const isolated=options.includes('--isolated')
if(isolated&&!captures)throw Error('Use --captures for isolated lit readback')
if(grazing&&!only)throw Error('Choose one or two meshes with --only=name')
if(parallax&&only?.length!==1)throw Error('Choose one mesh with --only=name for the parallax sweep')
if(Number(single)+Number(grazing)+Number(parallax)+Number(seed!==undefined)>1)throw Error('Choose one sweep type')
if(reference)assert(reference.width===width&&reference.height===height&&Array.isArray(reference.poses),'Expected a matching mask resolution and camera list')
if(captures&&(!single||!only||only.length>8))throw Error('Captures require --single and --only with up to eight subjects')
const controls=Object.fromEntries(['player_bg.wasm','world.json','scenery.json','scenery/foundation.mesh','orders.psbc'].map(name=>{
  const data=fs.readFileSync(path.join(root,name))
  return [name,{bytes:data.byteLength,sha256:createHash('sha256').update(data).digest('hex')}]
}))
const turns=[[.62,.59,2.62],[-2.09,.285,1.72],[.812,1.228,-2.371],[-1.086,.04,-2.568],[2.22,1.47,-.805]]
// An independent orbit varies distance and elevation as it goes around.
// Its camera positions are never supplied to the geometry cooker.
let state=seed
const uniform=()=>((state=(Math.imul(1664525,state)+1013904223)>>>0)/4294967296)
const angles=seed!==undefined?Array.from({length:192},(_,i)=>{
  // Four equally sized groups cover the horizon, a broad distribution,
  // close approaches and more distant views. Pick the seed after cooking.
  const t=uniform()*2*Math.PI
  const y=(2*uniform()-1)*[.08,.99,.32,.48][i%4]
  const r=[2.6,2.6,2.3,3.8][i%4]+[1.6,1.6,.5,1.4][i%4]*uniform()
  const xz=Math.sqrt(1-y*y)*r
  return [Math.sin(t)*xz,y*r,Math.cos(t)*xz]
}):parallax?Array.from({length:160},(_,i)=>{
  const t=(i+.37)*2*Math.PI/160,y=.35*Math.sin((i+.13)*1.413)
  const r=(2.56+((i*11)%19)*.08)/Math.hypot(1,y)
  return [Math.sin(t)*r,y*r,Math.cos(t)*r]
}):grazing?Array.from({length:72},(_,i)=>{
  const t=i*2.3999632,y=.22*Math.sin(i*3.78224)
  const r=Math.hypot(...turns[0])/Math.hypot(1,y)
  return [Math.sin(t)*r,y*r,Math.cos(t)*r]
}):single?turns.slice(0,1):turns
await fixture(async page=>{
  if(captures)await page.exposeFunction('saveSubject',async(id,residency,png)=>{
    assert(Number.isInteger(id)&&['parent','resident'].includes(residency))
    const dest=file.replace(/\.json$/,'')+'-'+id+'-'+residency+'.png'
    if(isolated){
      assert(png.startsWith('data:image/png;base64,')&&png.length<2_000_000)
      fs.writeFileSync(dest,Buffer.from(png.split(',')[1],'base64'))
    }else await page.screenshot({path:dest})
  })
  const result=await page.evaluate(async({angles,anchors,paired,only,captures,cuts,leaves,isolated})=>{
    const [w,h]=[512,320]
    const digest=g.digest()
    const stage={debug:4,alpha:1,jitter:false,cut:true,audit:true,wind:1.55,fog:1.35,seconds:0,fov:46}
    if(leaves)stage.clusterError=0
    await draw({...stage,eye:[11,53,58],target:[0,0,0]})
    const regions=JSON.parse(r.diagnosticRoster(g)).regions.filter(v=>!v.permanent&&(!v.instanced||v.sample))
    const poses=[]
    for(const region of regions){
      const {tag,bounds}=region.instanced?region.sample:region
      const proto=meta.prototypes.find(v=>v.id===region.tag)
      const name=proto?.name??meta.labels[tag]
      if(only&&!only.includes(name))continue
      const foliage=['tree','pine','shrub'].includes(proto?.role)
      for(const [k,dir] of angles.entries()){
        const old=anchors?.find(v=>v.id===region.tag&&v.bearing===k)
        if(anchors&&(!old?.camera||old.name!==name))throw Error('Reference is missing a matching camera for '+name+' at bearing '+k)
        const target=bounds.slice(0,3)
        const camera=old?.camera??{eye:target.map((v,i)=>v+bounds[3]*dir[i]),target}
        poses.push({name,id:region.tag,tag,page:region.page,bearing:k,camera,foliage,
          coarse:region.distantTriangles??region.parentTriangles,extra:region.supportTriangles??0})
      }
    }
    if(poses.length>192)throw Error('Use a smaller scene or --single to stay within mask memory limits')
    if(only)for(const name of only){
      if(!poses.some(v=>v.name===name))throw Error('No delayed region found for '+name)
    }
    const capture=async(pose,residency)=>{
      const {camera,tag,id}=pose
      let radiance
      if(captures){
        await draw({...stage,...camera,mask:[tag,tag,0,0],debug:0,clearGi:true},4)
        const {color,output,sight}=isolated
          ?await r.diagnosticFrame(g,JSON.stringify({passes:['color'],isolate:true,low:tag,high:tag}))
          :await r.diagnosticHistory(g)
        const data=isolated?color:output
        const bytes=new Uint16Array(data.buffer,data.byteOffset,data.byteLength/2)
        if(bytes.length!==w*h*4)throw Error('Unexpected display resolution')
        // Use the same bounded HDR residual as the temporal audit. Skip
        // alpha and retain the largest absolute RGB channel delta per pixel.
        const linear=x=>{
          const e=(x>>10)&31,m=x&1023
          if(e===31)throw Error('Non-finite WebGPU colour')
          if(x&32768)return 0
          return e===0?m*2**-24:(1+m/1024)*2**(e-15)
        }
        radiance=Float32Array.from(bytes,x=>{const c=linear(x);return c/(1+c)})
        if(isolated){
          const records=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
          if(records.length!==w*h*4)throw Error('Unexpected sight buffer')
          const canvas=document.createElement('canvas')
          canvas.width=w;canvas.height=h
          const ctx=canvas.getContext('2d')
          const image=ctx.createImageData(w,h)
          // Same display curve as the engine inspector, fixed exposure 1.
          for(let i=0;i<records.length;i+=4)if(records[i]===tag){
            for(let k=i;k<i+3;k++){
              const v=linear(bytes[k])*.87
              const x=v*(2.51*v+.03)/(v*(2.43*v+.59)+.14)
              image.data[k]=255*(x<=.0031308?12.92*x:1.055*x**(1/2.4)-.055)
            }
            image.data[i+3]=255
          }
          ctx.putImageData(image,0,0)
          await window.saveSubject(id,residency,canvas.toDataURL())
        }else await window.saveSubject(id,residency)
      }
      await draw({...stage,...camera,mask:[tag,tag,0,0]})
      const ids=await r.objectIds()
      if(ids.length!==w*h)throw Error('Unexpected internal resolution')
      if(cuts){
        const audit=JSON.parse(await r.clusterSnapshot(0,8192))
        if(!audit.valid||audit.count>audit.clusters.length)throw Error('Expected valid complete cluster decisions')
        const draw=audit.clusters.filter(t=>t.tag===tag&&t.selected)
        if(draw.length){
          pose.cuts??={}
          pose.cuts[residency]={
            triangles:draw.reduce((n,t)=>n+t.drawnIndices,0)/3,
            sourceFaces:draw.reduce((n,t)=>n+t.drawnIndices-t.indices,0)/3,
            parents:draw.filter(t=>t.reason==='parent').length,
            fallback:draw.filter(t=>t.reason==='fallback').length,
            leaves:draw.filter(t=>t.reason==='leaf').length,
          }
        }
      }
      return {mask:Uint8Array.from(ids,x=>x===tag),radiance}
    }
    const compare=async(pose,{mask:a,radiance:parent})=>{
      const {mask:b,radiance:resident}=await capture(pose,'resident')
      const field=new Uint16Array(a.length)
      let whole=0,base=0,added=0,uncovered=0
      for(let i=0;i<a.length;i++){
        whole+=b[i];base+=a[i]
        added+=Number(a[i]&&!b[i])
        uncovered+=Number(!a[i]&&b[i])
        if(b[i]&&i>=w&&i%w&&i%w<w-1&&i<a.length-w)
          field[i]=1+Math.min(field[i-1],field[i-w],field[i-w-1],field[i-w+1])
      }
      const deep=[2,5,9].map(radius=>({radius,protected:0,missing:0}))
      const examples=[]
      for(let i=a.length-1;i>=0;i--)if(field[i]){
        field[i]=Math.min(field[i],1+Math.min(field[i+1],field[i+w-1],field[i+w],field[i+w+1]))
        for(const test of deep)if(field[i]>test.radius){
          test.protected++
          if(!a[i])test.missing++
        }
        if(field[i]>5&&!a[i]&&examples.length<8)examples.push([i%w,Math.floor(i/w),field[i]])
      }
      Object.assign(pose,{whole,base,added,uncovered,deep,examples})
      if(captures){
        const delta=[]
        for(let i=0;i<b.length;i++)if(b[i]){
          const offset=i*4
          const d=k=>Math.abs(parent[offset+k]-resident[offset+k])
          delta.push(Math.max(d(0),d(1),d(2)))
        }
        delta.sort((a,b)=>a-b)
        pose.lighting={samples:delta.length,mean:delta.reduce((a,b)=>a+b,0)/delta.length,
          p95:delta[Math.floor(delta.length*.95)],above05:delta.filter(v=>v>.05).length}
      }
    }
    // Some procedural scenery shares a forest tag across different
    // prototypes. Installing just one page between observations separates
    // a changed opaque mesh from another plant with that same identity.
    const pages=meta.pages.slice(1)
    for(const batch of paired?pages.map(p=>[p]):[pages]){
      const list=poses.filter(v=>batch.some(p=>p.id===v.page))
      const masks=[]
      for(const v of list)masks.push(await capture(v,'parent'))
      for(const p of batch)await load(p.id)
      for(const [n,pose] of list.entries())await compare(pose,masks[n])
    }
    return {poses,digest,unchanged:g.digest()===digest,device:JSON.parse(r.report()).device}
  },{angles,anchors:reference?.poses,paired,only,captures,cuts,leaves,isolated})
  const summary=rows=>rows.reduce((s,v)=>{
    s.shots++
    s.projected+=v.whole
    s.extraPixels+=v.added
    s.missingPixels+=v.uncovered
    s.protected+=v.deep[1].protected
    s.holes+=v.deep[1].missing
    s.deep+=v.deep[2].missing
    return s
  },{shots:0,projected:0,extraPixels:0,missingPixels:0,protected:0,holes:0,deep:0})
  const opaque=result.poses.filter(v=>!v.foliage)
  const referenceView=summary(opaque.filter(v=>v.bearing===0))
  const all=summary(opaque)
  const foliage=summary(result.poses.filter(v=>v.foliage))
  const rows=opaque.filter(v=>!v.bearing).map(v=>[v.name,v.coarse,v.extra,...opaque.filter(x=>x.id===v.id).map(x=>x.deep[1].missing)])
  console.log('Opaque reference',JSON.stringify(referenceView))
  console.log('Opaque all',JSON.stringify(all))
  console.log('Foliage all',JSON.stringify(foliage))
  for(const item of rows)console.log(...item)
  fs.writeFileSync(file,JSON.stringify({...result,controls,width,height,compact,paired,grazing,parallax,seed,cuts,leaves,captures,isolated,browser:page.context().browser().version(),referenceView,all,foliage},null,2))
  assert(result.unchanged&&result.poses.length&&opaque.every(v=>v.whole>0&&v.base>0))
  if(strict){
    assert(opaque.length&&opaque.every(v=>v.deep[1].protected>0),'Each tested opaque view must have a protected interior')
    assert.equal(all.holes,0)
  }
},{root,client:'.',content:'.',width,height,compact})
