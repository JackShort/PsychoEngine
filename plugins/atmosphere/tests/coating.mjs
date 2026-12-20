// Camera and actor move together. A matching dry panel removes illumination
// changes from the material-specific measurements at each pose.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?resolve(process.env.NODE_LIB,'pngjs'):'pngjs')
const digest=b=>createHash('sha256').update(b).digest('hex')
const read=async f=>JSON.parse(await readFile(f))
const save=(f,r)=>writeFile(f,JSON.stringify(r,null,2)+'\n')
const crop=png=>{
 const {width:w,height:h,data}=PNG.sync.read(png)
 const out=new Float32Array(w*h/4)
 let i=0
 for(let y=h/4;y<3*h/4;y++)for(let x=w/4;x<3*w/4;x++){
   const k=4*(x+y*w)
   out[i++]=data[k]*.2126+data[k+1]*.7152+data[k+2]*.0722
 }
 return out
}
const residual=(wet,dry)=>wet.map((v,i)=>v-dry[i])
function compare(x,y){
 let a=0,b=0,c=0,d=0,e=0,s=0
 for(let i=0;i<x.length;i++){
  const u=x[i],v=y[i]
  a+=u;b+=v;c+=u*u;d+=v*v;e+=u*v;s+=Math.abs(u-v)
 }
 const n=x.length,meanX=a/n,meanY=b/n
 const sigmaX=Math.sqrt(Math.max(0,c/n-meanX*meanX)),sigmaY=Math.sqrt(Math.max(0,d/n-meanY*meanY))
 const pearson=sigmaX*sigmaY>1e-5?(e/n-meanX*meanY)/(sigmaX*sigmaY):null
 return {n,meanX,meanY,sigmaX,sigmaY,pearson,meanAbsolute:s/n}
}
async function measure({tick,compact}){
 g.advance(tick-g.tick())
 if(g.tick()!==tick)throw Error(g.status())
 const camera=JSON.parse(g.game_camera(1))
 const digest=g.digest(),state=JSON.parse(g.ledger()).play.state
 await draw({...camera,cut:true,clearGi:true,seconds:1,jitter:false,alpha:1,scale:1},5)
 const report=JSON.parse(r.report())
 const read=(k,x,y,w)=>r.extensionData('atmosphere',k,x,y,w,1)
 const mask=Array.from(new Float16Array((await read('stormMask',compact?96:192,compact?54:108,1)).buffer).slice(0,4))
 const slot=Array.from(new Float32Array((await read('stormReceivers',0,0,512)).buffer).slice(0,16))
 const {frame,profile,extensions,internal,device}=report
 const graph=extensions.packages.find(x=>x.id==='atmosphere')
 if(frame!==extensions.frame||tick!==extensions.tick||g.digest()!==digest)throw Error('Presentation mismatch')
 return {camera,digest,state,mask,slot,tick,frame,profile,internal,device,shader:graph.digest,bytes:graph.bytes}
}
async function exercise(mode,compact){
 const rec=await read(mode+'/route.json')
 const root=resolve(mode,rec.build),client='app-'+rec.build
 const width=compact?640:896,height=compact?360:504
 const dir=resolve(mode,compact?'compact':'standard')
 await mkdir(dir,{recursive:true})
 const out={source:rec.source,width,height,sdk:rec.sdk,build:rec.build,guest:rec.guest,shader:rec.shader,
    measurements:{},images:[],method:'Fixed 1-second lighting and co-moving camera. The central half-width, half-height crop is compared in unedited 8-bit display luma. A dry control at every pose is subtracted from the snow and wet readings. No screen-space registration or color correction.'}
 const buffers=[]
 await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(it=>load(it.id)))})
    for(let tick=1;tick<=20;tick++){
       const row=await page.evaluate(measure,{tick,compact})
       const png=await page.screenshot()
       buffers.push(crop(png))
       row.image=digest(png)
       if([1,2,3,6,7,8,11,16].includes(tick))await writeFile(resolve(dir,tick+'.png'),png)
       out.images.push(row)
       await save(resolve(dir,'results.json'),out)
       assert.equal(row.state.errors,0)
       assert.equal(row.state.time,tick)
       assert(Math.abs(row.slot[0]-row.state.pose[0])<1e-4)
       assert(Math.abs(row.slot[2]-row.state.pose[1])<1e-4)
       assert(Math.abs(row.slot[1]-1)<1e-4)
       assert.equal(row.slot[3],1)
       for(let k=0;k<3;k++)assert(Math.abs(row.mask[k]-row.state.material[k])<.001,'Material mask '+tick+' '+row.mask)
       const reference=rec.observations.find(x=>x.tick===tick)
       if(reference)assert.equal(reference.digest,row.digest)
    }
    assert.deepEqual(errors,[])
    out.browser=page.context().browser().version()
 },{root,client,content:client,width,height,compact})
 const dry=buffers.slice(10,15)
 const controls={snow:buffers.slice(0,5),water:buffers.slice(5,10),dry,deep:buffers.slice(15)}
 for(const [k,series] of Object.entries(controls)){
    const samples=k==='dry'?series:series.map((x,i)=>residual(x,dry[i]))
    out.measurements[k]=samples.slice(1).map(y=>compare(samples[0],y))
    console.log(compact?'compact':'standard',k,out.measurements[k].map(s=>[s.pearson?.toFixed(4),s.meanAbsolute.toFixed(3)]))
 }
 // Require enough contrast to test movement of the texture.
 const response=out.measurements
 for(const x of response.snow.slice(0,3)){
    assert(x.sigmaX>8 && x.sigmaY>8,'Partial coverage must have contrast')
    assert(x.pearson>.96 && x.meanAbsolute<3,'Snow pattern slips relative to the plate')
 }
 for(const layer of ['water','deep']){
    const translation=response[layer][0]
    assert(translation.sigmaX>.5,'Missing response '+layer)
    assert(translation.pearson>.8 && translation.meanAbsolute<1.8,'Translation moved '+layer)
 }
 out.finished=true
 await save(resolve(dir,'results.json'),out)
 return out
}

const selected=process.argv.slice(3)
const profiles=selected.length?selected:['standard','compact']
for(const profile of profiles){
  assert(['standard','compact'].includes(profile))
  await exercise(resolve(process.argv[2]),profile==='compact')
}
