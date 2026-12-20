import {readFile,writeFile} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const site=path.resolve(process.argv[2])
const book=JSON.parse(await readFile(site+"/species.json"))
const oak=book.specimens.find(x=>x.variant===0&&x.age===1)
const e=book.exports[0],client='app-'+e.build
const distances=[34,55,72,82,92,105,120,156,200,265,330]
const cameras=[]
for(const [bearing,d] of [[0,[.71,.13,.69]],[1,[-.28,-.03,.96]]])
 for(const range of distances){
    const target=[0,10,0],eye=target.map((x,k)=>x+range*d[k]/Math.hypot(...d))
    cameras.push({bearing,range,cam:{eye,target,fov:48,seconds:2,alpha:1,cut:true,clearGi:true,jitter:false,debug:4,scale:1}})
 }
const artifact={build:e.build,oak:oak.specimen,cameras,results:[]}
for(const compact of [false,true]){
 await fixture(async page=>{
   const data=await page.evaluate(async({oak,cameras})=>{
      g.advance(oak.tick-g.tick())
      if(g.tick()!==oak.tick)throw Error(g.status())
      const digest=g.digest()
      const ids=Object.fromEntries(['wood','crown'].map(x=>[x,Number(Object.keys(meta.labels).find(t=>meta.labels[t]===oak.id+'-'+x))]))
      if(!ids.wood||!ids.crown)throw Error('Missing IDs '+JSON.stringify(ids))
      const frame=async cam=>{
        await draw(cam)
        const s=JSON.parse(r.report())
        const [w,h]=s.internal,mask=await r.objectIds()
        if(mask.length!==w*h||digest!==g.digest())throw Error('Mask dimensions or tick changed')
        const {partsSubmitted,partsFine,triangles,draws,visible,missingClips}=s.geometry.visuals
        return {w,h,mask,partsSubmitted,partsFine,triangles,draws,visible,missingClips,profile:s.profile,frame:s.frame}
      }
      const prior=[]
      for(const shot of cameras)prior.push(await frame(shot.cam))
      for(const item of meta.pages.slice(1))await load(item.id)
      const pairs=[]
      for(const [index,shot] of cameras.entries()){
        const {mask:a,...before}=prior[index],{mask:b,...after}=await frame(shot.cam)
        if(before.w!==after.w||before.h!==after.h)throw Error('Resolution drift')
        const parts={}
        for(const [name,key] of Object.entries(ids)){
          let initial=0,resident=0,both=0,inner=0,lost=0
          const width=before.w
          for(let i=0;i<a.length;i++){
            initial+=a[i]===key
            if(b[i]!==key)continue
            resident++
            both+=a[i]===key
            if(b[i+1]===key&&b[i-1]===key&&b[i-width]===key&&b[i+width]===key){
              inner++
              if(a[i]!==key)lost++
            }
          }
          parts[name]={initial,resident,both,inner,lost,delta:resident?(initial-resident)/resident:null,
                 overlap:initial+resident>both?both/(initial+resident-both):null}
        }
        pairs.push({index,range:shot.range,bearing:shot.bearing,before,after,parts})
      }
      return {ids,digest,tick:g.tick(),pages:meta.pages.length,pairs}
   },{oak,cameras})
   data.profile=compact?'compact':'standard'
   assert.equal(data.tick,150)
   for(const p of data.pairs){
     assert.equal(p.before.profile,data.profile)
     assert.equal(p.before.missingClips+p.after.missingClips,0)
     assert.equal(p.before.partsFine,0)
     if(!p.after.partsFine)assert.equal(p.parts.crown.overlap,1)
     assert(p.parts.crown.initial>0&&p.parts.crown.resident>0)
   }
   console.log(data.profile,data.pages,
     data.pairs.filter(x=>x.bearing===0).map(x=>[x.range,x.before.partsFine,x.after.partsFine,x.parts.crown.initial,x.parts.crown.resident]))
   assert(data.pairs.some(x=>x.after.partsFine>0))
   assert(data.pairs.some(x=>x.after.partsFine===0))
   artifact.results.push(data)
 },{width:720,height:720,compact,root:e.export,client,content:client})
}
await writeFile(path.join(site,'range.json'),JSON.stringify(artifact,null,2)+'\n')
