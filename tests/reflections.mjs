// A glossy panel faces off-camera emitters and a moving shutter.
// Inspect the covered pixels directly, without altering the game.
import {fixture} from './harness.mjs'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import {strict as check} from 'node:assert'
import path from 'node:path'
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const output=path.join(folder,profile)
 const width=compact?704:960,height=compact?396:540
 const side=compact?10:20
 const rows=[]
 await mkdir(output,{recursive:true})
 await fixture(async(page,errors)=>{
  await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    globalThis.cam={eye:[0,1.65,4],target:[0,1.65,0],fov:48,alpha:1,jitter:false,scale:1,effects:false,gi:0}
    globalThis.readPatch=async(debug,gi=0)=>{
       await draw({...cam,debug,gi,seconds:g.tick()/60},1)
       const [w,h]=JSON.parse(r.report()).internal
       const size=48
       const colors=await r.linearPixels((w>>1)-(size>>1),(h>>1)-(size>>1),size,size)
       const mean=[0,0,0]
       for(let i=0;i<colors.length;i++)mean[i%3]+=colors[i]/(size*size)
       return mean
    }
  })
  for(const [phase,tick] of [['red',8],['blue',38],['blocked',68],['empty',98]]){
    const row=await page.evaluate(async({phase,tick})=>{
       g.advance(tick-g.tick())
       const digest=g.digest()
       const first=await readPatch(17)
       await draw({...cam,debug:0,seconds:g.tick()/60},6)
       const info=JSON.parse(r.report())
       const graph=JSON.parse(r.frame_graph())
       await draw({...cam,debug:4,seconds:g.tick()/60})
       const ids=await r.objectIds()
       const visible=Array.from(new Set(ids)).map(tag=>meta.labels[tag]??tag)
       const [w,h]=info.internal
       const receiver=meta.labels[ids[(h>>1)*w+(w>>1)]]
       const local=await readPatch(17)
       const specular=await readPatch(3)
       const direct=await readPatch(1)
       const emission=await readPatch(10)
       await draw({...cam,seconds:g.tick()/60,debug:0},4)
       if(g.digest()!==digest)throw Error("capture changed the world")
       return {phase,first,tick:g.tick(),digest,local,specular,direct,emission,visible,receiver,frame:r.frame_number(),
          lighting:info.lighting.reflections,graph,device:info.device}
    },{phase,tick})
    await page.screenshot({path:path.join(output,phase+'.png')})
    console.log(phase,row.tick,row.receiver,row.visible,row.local,row.specular)
    rows.push(row)
  }
  const negative=await page.evaluate(async()=>readPatch(17,3))
  const report={build:receipt.build,profile,width,height,rows,negative}
  await writeFile(path.join(output,'reflection.json'),JSON.stringify(report,null,2))
  for(const row of rows){
    check.equal(row.receiver,'panel')
    check(!row.visible.some(v=>['red','blue','shutter'].includes(v)))
    check(row.emission.every(v=>v===0))
    check(row.local.every(Number.isFinite))
    check.equal(row.lighting.probes.length,2)
    check.equal(row.lighting.raysScheduled,side*side*12)
    check.equal(row.lighting.bytes,side*side*96)
    check(row.graph.stages.some(s=>s.name==='indirect'&&s.writes.includes('localRadiance')))
    check(row.graph.stages.some(s=>s.name==='forward'&&s.reads.includes('localRadiance')))
  }
  for(const [index,channel] of [[0,0],[1,2]]){
    for(const k of ['first','local','specular']){
      const rgb=rows[index][k]
      check(rgb[channel]>.3&&rgb[channel]>5*rgb[2-channel],phaseError(rows[index],k))
    }
  }
  for(const row of rows.slice(2)){
    check(Math.max(...row.first)<.08&&Math.max(...row.local)<.08,phaseError(row,'local'))
  }
  check(negative.every(v=>v===0))
  check.deepEqual(errors,[])
 },{root,client,content:client,width,height,compact})
 console.log('Passed both off-camera sources and intervening shutter',receipt.build,profile)
}
function phaseError(row,key){return row.phase+' '+key+' '+row[key].join(', ')}
