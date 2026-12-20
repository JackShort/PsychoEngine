// Headless Chromium consumes the same sealed player as a person. Measurements
// are local full-resolution samples, separate from the encoded inspection clip.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const quick=process.argv.includes('--quick')
const paths=process.argv.slice(2).filter(x=>!x.startsWith('--')).map(x=>path.resolve(x))
const hash=x=>createHash('sha256').update(x).digest('hex')
const write=(dest,obj)=>writeFile(dest,JSON.stringify(obj,null,2))
function stats(xs){
 const a=xs.filter(x=>Number.isFinite(x)&&x>=0).sort((a,b)=>a-b)
 if(!a.length)return {available:false}
 return {samples:a.length,p50:a[Math.floor(.5*(a.length-1))],p95:a[Math.floor(.95*(a.length-1))],max:a.at(-1)}
}
async function meter(page){
 const result=await page.evaluate(async()=>{
    g.advance(120-g.tick())
    const rows=[],timing={}
    function read(){
      const stamps=r.timings()
      if(stamps.length%12)throw Error('Unrecognized timing format')
      for(let k=0;k<stamps.length;k+=12)timing[stamps[k]]=Array.from(stamps.subarray(k+1,k+12))
    }
    r.timings()
    for(let i=0;i<112;i++){
      await new Promise(requestAnimationFrame)
      const begin=performance.now()
      g.advance(1)
      const tick=g.tick(),mid=performance.now(),cam=JSON.parse(g.game_camera(1))
      const ok=r.draw(g,JSON.stringify({...cam,seconds:tick/60,alpha:1,scale:1,cut:i===0,clearGi:i===0}))
      const end=performance.now()
      if(!ok||tick!==121+i)throw Error('Bad render '+tick)
      read()
      const f=r.frame_number()
      if(i>=20&&i<100){
        const s=JSON.parse(r.report())
        rows.push({tick,frame:f,simulationMs:mid-begin,submissionMs:end-mid,cpuMs:end-begin,
             memory:s.memoryEstimate,parts:s.geometry.visuals.partsSubmitted,shadowParts:s.geometry.visuals.partsShadow,
             visible:s.geometry.visuals.visible,draws:s.geometry.visuals.draws,
             triangles:s.geometry.visuals.triangles,shadowDraws:s.geometry.visuals.shadowDraws})
      }
    }
    await r.resolvedSamples('[[0.5,0.5]]')
    read()
    for(const row of rows){row.stamps=timing[row.frame]??null;row.gpuMs=row.stamps?.[0]??null;row.shadowNearMs=row.stamps?.[2]??null;row.shadowFarMs=row.stamps?.[3]??null}
    return {rows,final:JSON.parse(r.report()),digest:g.digest(),camera:JSON.parse(g.game_camera(1)),
       wasmBytes:wasm.memory.buffer.byteLength}
 })
 result.summary=Object.fromEntries(['simulationMs','submissionMs','cpuMs','gpuMs','memory','parts','shadowParts','visible','draws','triangles','shadowDraws','shadowNearMs','shadowFarMs']
     .map(k=>[k,stats(result.rows.map(x=>x[k]))]))
 return result
}
async function captures(page,tag,folder,edit){
  const plan=edit?[[8,'overview'],[23,'trail'],[47,'aerial']]:
      [[8,'ground'],[23,'canopy'],[47,'aerial'],[72,'blend']]
  const output=[]
  await page.evaluate(async edit=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    for(const [k,t] of [['camera',15],['camera',31],['camera',61],['travel',90]]){
      if(edit&&t>31)continue
      for(const [dt,input] of [[0,{[k]:1}],[2,{}]])
        g.command(JSON.stringify({action:'input',id:'i'+(t+dt),tick:t+dt,input}))
    }
  },edit)
  for(const [tick,key] of plan){
    const obs=await page.evaluate(async tick=>{
      g.advance(tick-g.tick())
      if(g.tick()!==tick)throw Error(g.status())
      const game=JSON.parse(g.ledger()).play
      const camera=JSON.parse(g.game_camera(1)),digest=g.digest()
      await draw({...camera,alpha:1,seconds:tick/60,cut:true,clearGi:true,jitter:false},9)
      if(g.digest()!==digest)throw Error('Rendering affected game state')
      const report=JSON.parse(r.report())
      return {camera,digest,state:game.state,extensions:Object.keys(game.extensions||{}),report,
              adapter:report.device,submitted:report.geometry.visuals}
    },tick)
    const png=await page.screenshot({path:path.join(folder,key+'.png')})
    output.push({tick,key,image:hash(png),...obs})
    assert(!obs.extensions.includes('vegetation'),'Baked export includes live updates')
    assert.equal(obs.state.view,output.length-1)
    console.log(tag,key,obs.report.profile,obs.submitted.visible,obs.submitted.surfaceFamilies.foliage)
  }
  assert.equal(new Set(output.map(s=>s.image)).size,output.length)
  return output
}
async function profile(record,dir,compact){
 const edit=record.tag==='before'||record.tag==='after'
 const width=quick?1152:compact?1280:1920,height=width*9/16
 const folder=path.join(dir,edit?record.tag:'screens',compact?'compact':quick?'preview':'standard')
 await mkdir(folder,{recursive:true})
 const client='app-'+record.build
 const result={...record,width,height,compact,captures:[]}
 await fixture(async(page,errors)=>{
    result.browser=page.context().browser().version()
    result.captures=await captures(page,record.tag,folder,edit)
    if(!edit&&!quick){
      result.timing=await meter(page)
      console.log(record.tag,compact?'compact':'standard',result.timing.summary)
    }
    result.errors=errors
    await write(path.join(folder,'report.json'),result)
 },{root:record.export,client,content:client,width,height,compact})
 return result
}
for(const folder of paths){
 const rows=JSON.parse(await readFile(path.join(folder,'exports.json')))
 const all=[]
 for(const row of rows){
   const main=await profile(row,folder,false)
   if(!quick&&rows.length===1){
     const compact=await profile(row,folder,true)
     assert.deepEqual(main.captures.map(x=>x.digest),compact.captures.map(x=>x.digest))
     assert.equal(main.timing.digest,compact.timing.digest)
   }
   all.push(main)
 }
 if(all.length===2){
    assert.deepEqual(all[0].captures.map(x=>x.camera),all[1].captures.map(x=>x.camera))
    assert.notEqual(all[0].captures[0].image,all[1].captures[0].image)
 }
}
