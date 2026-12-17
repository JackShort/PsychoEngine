// Compare exactly matched poses with and without the secondary motion layer.
// Regenerate the local, licensed fixture first with tests/model_drape.py.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {fixture} from './harness.mjs'

const out=path.resolve(process.argv[2])
const {build,cycle,samples}=JSON.parse(fs.readFileSync(path.join(out,'setup.json')))
const root=path.join(out,'project','.engine','builds',build)
const app='app-'+build
const width=800,height=640
const compact=process.argv.includes('--compact')
const label=compact?'compact':'standard'
const shots=path.join(out,label)
fs.mkdirSync(shots,{recursive:true})

await fixture(async page=>{
  await page.evaluate(({width,height,cycle})=>{
    const rear={eye:[-.92,1.28,-3.10],target:[0,1.055,0],fov:39}
    const side={eye:[-2.13,1.27,-2.08],target:[0,1.028,0],fov:43}
    const lighting={sun:[-.71,.68,-.45],strength:4.2,exposure:1.06,fog:.001,
      cut:true,clearGi:true,audit:true,seconds:0,jitter:false,alpha:1}
    const half=x=>{
      const e=(x>>10)&31,m=x&1023
      if(e===31)throw Error('Nonfinite albedo')
      if(x&32768)return 0
      return e===0?m*2**-24:(1+m/1024)*2**(e-15)
    }
    const reference=new Map()
    window.measureDrape=async({tick,angle})=>{
      if(tick>g.tick())g.advance(tick-g.tick())
      if(tick!==g.tick())throw Error('Unexpected tick')
      await draw({...lighting,...(angle==='side'?side:rear)},4)
      const v=JSON.parse(r.report()).geometry.visuals
      const member=v.audit.find(m=>m.id==='pilot')
      if(!member||member.status!=='submitted'||v.missingClips||v.unresolvedTargets)
        throw Error('Character missing from the submitted frame')
      const digest=g.digest()
      const data=await r.diagnosticFrame(g,JSON.stringify({low:member.tag,high:member.tag,
        passes:['albedo'],overlays:[]}))
      const report=JSON.parse(data.report)
      if(digest!==g.digest()||!report.pose.available||report.pose.jointRowsOmitted)
        throw Error('Incomplete or stateful pose readback')
      const collar=report.pose.joints.find(m=>m.socket==='collar').matrix
      const tags=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
      if(tags.length!==width*height*4)throw Error('Unexpected internal dimensions')
      const {albedo:b}=data
      const base=new Uint16Array(b.buffer,b.byteOffset,b.byteLength/2)
      const mask=new Uint8Array(width*height)
      let pixels=0,cloth=0
      for(let p=0;p<mask.length;p++){
        const i=4*p
        if(tags[i]!==member.tag)continue
        pixels++
        const r=half(base[i]),g=half(base[i+1]),b=half(base[i+2])
        if(r>.03&&r>g*3&&r>b*1.8){mask[p]=2;cloth++}
        else mask[p]=1
      }
      const key=angle+'-'+(tick%cycle)
      if(tick<cycle)reference.set(key,mask)
      const prior=reference.get(key)
      let silhouette=0,changed=0
      for(let p=0;p<mask.length;p++){
        if(Boolean(prior[p])!==Boolean(mask[p]))silhouette++
        if((prior[p]===2)!==(mask[p]===2))changed++
      }
      return {tick,angle,digest,clip:member.clips[0],morphs:member.morphs??[],collar,
        partsFine:v.partsFine,triangles:v.triangles,joints:v.joints,
        pixels,cloth,changed,silhouette}
    }
  },{width,height,cycle})
  let maxError=0
  const capture=async(tick,angle='rear',file=null)=>{
    const row=await page.evaluate(options=>window.measureDrape(options),{tick,angle})
    if(file)await page.screenshot({path:path.join(shots,file+'.png')})
    const ref=samples[String(tick)]
    assert.equal(row.digest,ref.digest)
    assert.equal(row.clip.name,ref.clip)
    assert(Math.abs(row.clip.time-ref.seconds)<1e-5)
    assert(row.pixels>4000&&row.cloth>1000,'Cloth not visible '+JSON.stringify(row))
    const expected=ref.collar.map((v,i)=>i>=12&&i<=14?v+ref.translation[i-12]:v)
    for(let k=0;k<16;k++)maxError=Math.max(maxError,Math.abs(row.collar[k]-expected[k]))
    assert(maxError<.00003,'Socket drift '+maxError+' at tick '+tick)
    let total=0
    for(const {target,weight} of row.morphs){
      assert(Math.abs(ref.morphs[target]-weight)<1e-6)
      total+=weight
    }
    assert(Math.abs(total-Number(tick>=cycle))<1e-5)
    return row
  }
  const coarse=await capture(1,'rear','held')
  assert.equal(coarse.partsFine,0)
  await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id)})
  const rows=[]
  for(const key of Object.keys(samples)){
    const tick=Number(key),label=tick>=cycle?'moving':'static'
    const save=[19,59,109].includes(tick%cycle)
    rows.push(await capture(tick,'rear',save?label+'-'+tick%cycle:null))
    if(tick%cycle===59)rows.push(await capture(tick,'side',label+'-profile'))
  }
  assert(rows[0].partsFine>0&&rows[0].triangles>coarse.triangles)
  const moving=rows.filter(r=>r.tick>=cycle)
  assert(moving.every(r=>r.changed>50))
  assert(Math.max(...moving.map(r=>r.silhouette))>500)
  const replay=await page.evaluate(({cycle})=>{
    const state=g.save()
    g.seek(59)
    const midway=g.digest()
    g.advance(cycle)
    const end=g.digest()
    g.restore(state)
    return {midway,end,identical:g.save()===state}
  },{cycle})
  assert.equal(replay.midway,samples['59'].digest)
  assert.equal(replay.end,samples[String(59+cycle)].digest)
  assert(replay.identical)
  const result={build,label,browser:page.context().browser().version(),maxError,
    pairs:moving.length,heldTriangles:coarse.triangles,residentTriangles:rows[0].triangles,
    minCloth:Math.min(...rows.map(r=>r.cloth)),minChange:Math.min(...moving.map(r=>r.changed)),
    maxChange:Math.max(...moving.map(r=>r.changed)),maxSilhouette:Math.max(...moving.map(r=>r.silhouette)),
    replay}
  console.log(JSON.stringify(result))
  fs.writeFileSync(path.join(shots,'measurements.json'),JSON.stringify({...result,coarse,rows},null,2))
},{root,content:app,client:app,width,height,compact})
