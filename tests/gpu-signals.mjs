// Use two distinct consumers. A compute guest publishes the signals and a
// fullscreen post expresses the center pixel as a known scene-linear value.
// Independently render the engine's signed-normal and integer diagnostic views.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {frames} from './gpu-frames.mjs'

const folder=process.argv[2]
const {builds,points}=JSON.parse(await readFile(path.join(folder,'signals.json')))
check.deepEqual(Object.keys(builds).sort(),['all','both','control','identities','ids','materials','normals','surface'])
const runs=await frames(folder,builds,async(page,{name,receipt,profile,film})=>{
  const rows=await page.evaluate(async({film,points})=>{
    const rows=[]
    const front={eye:[0,1,5],target:[0,1,0],fov:50}
    const side={eye:[-5,1,0],target:[0,1,0],fov:50}
    const read=async(event,camera)=>{
      submit(camera)
      const state=JSON.parse(r.report())
      const graph=JSON.parse(r.frame_graph())
      const bytes=await r.extensionData('probe','samples',0,0,256,1)
      const data=new Float32Array(bytes.buffer,bytes.byteOffset,64)
      const width=state.internal[0],height=state.internal[1]
      const rgb=(await hdr([[.5,.5]]))[0]
      const xy=points.map(([u,v])=>[Math.trunc(Math.fround(Math.fround(u)*width)),
                                     Math.trunc(Math.fround(Math.fround(v)*height))])
      submit({...camera,debug:4})
      const ids=await r.objectIds()
      // Independently decode the material-ID diagnostic. Sky encodes 0.
      submit({...camera,debug:12})
      const kinds=[]
      for(const [x,y] of xy){
        const c=await r.linearPixels(x,y,1,1)
        kinds.push(Math.round(c[0]*255)+256*Math.round(c[1]*255)+65536*Math.round(c[2]*255))
      }
      submit({...camera,debug:14})
      const samples=[]
      for(let i=0;i<xy.length;i++){
        const [x,y]=xy[i]
        const expected=[...await r.linearPixels(x,y,1,1)]
        samples.push({raw:[...data.slice(i*4,i*4+4)],normal:expected,id:ids[y*width+x],material:data[32+i*4],expectedMaterial:kinds[i]})
      }

      const channels=['plugin.ids','plugin.normals','plugin.materialIds']
      rows.push({event,width,height,rgb,tick:g.tick(),digest:g.digest(),samples,
        tile:Number(Object.keys(meta.labels).find(k=>meta.labels[k]==='tile')),
        allocations:state.allocations.filter(a=>channels.includes(a.id)),
        stages:graph.stages.filter(s=>s.name.startsWith('plugin.')||channels.some(c=>s.writes.includes(c)))})
    }
    await read('front',front)
    g.advance(2)
    await read('side',side)
    if(!film){
      await read('resize',{...front,scale:.67})
      // Resize twice before submission, ending at the previous dimensions.
      // The stale view must never point at the old texture.
      const report=JSON.parse(r.report())
      r.resize(report.internal[2],report.internal[3],1)
      r.resize(report.internal[2],report.internal[3],.67)
      await read('replace',{...side,scale:.67})
    }
    await read('reset',{...front,clusterDepth:false})
    return rows
  },{film,points})

  let worst=0
  const formats={}
  if(receipt.normals)formats['plugin.normals']='Rgba8Unorm'
  if(receipt.ids)formats['plugin.ids']='R32Uint'
  if(receipt.materials)formats['plugin.materialIds']='R32Uint'
  const resources=Object.keys(formats).sort()
  for(const row of rows){
    const where=[name,profile,row.event].join(' ')
    check.deepEqual(row.allocations.map(a=>a.id).sort(),resources,where)
    for(const img of row.allocations){
      check.equal(img.bytes,4*row.width*row.height)
      check.equal(img.format,formats[img.id])
    }
    const stages=row.stages.filter(s=>s.name.startsWith('plugin.'))
    check.deepEqual(stages.map(s=>s.name),['plugin.probe.diagnose','plugin.probe.mark'])
    for(const stage of stages){
      check.deepEqual(stage.reads.filter(id=>id.startsWith('plugin.')).sort(),resources)
    }

    for(const id of resources){
      const writers=row.stages.filter(s=>s.writes.includes(id))
      check.equal(writers.length,1)
      check(writers[0].index<stages[0].index)
      check(['forward','clusterDepth'].includes(writers[0].name))
    }
    const [center,sky,ground]=row.samples
    check.ok(row.tile>0)
    check.equal(center.id,row.tile,where)
    check.equal(sky.id,0,where)
    check.equal(Math.hypot(...sky.normal),0,where)
    check(ground.normal[1]>.7,where)
    if(receipt.normals){
      const side=['side','replace'].includes(row.event)
      check(side?center.raw[0]<-.95:center.raw[2]>.95,JSON.stringify([where,center]))
    }
    check.ok(center.expectedMaterial>0,where)
    check.equal(sky.expectedMaterial,0,where)
    check.notEqual(ground.expectedMaterial,center.expectedMaterial,where)
    const predicted=[receipt.materials?.25:Math.abs(center.raw[1]),Math.abs(center.raw[2]),center.raw[3]>.5?.8:.05]
    check.ok(row.rgb.every((v,i)=>Math.abs(v-predicted[i])<.015),JSON.stringify([where,row.rgb,predicted]))
    for(const sample of row.samples){
      check.equal(sample.raw[3],receipt.ids?sample.id:0,JSON.stringify([where,sample]))
      check.equal(sample.material,receipt.materials?sample.expectedMaterial:0,JSON.stringify([where,sample]))
      const target=receipt.normals?sample.normal:[0,0,0]
      const distance=Math.hypot(...target.map((v,i)=>v-sample.raw[i]))
      check.ok(distance<.012,JSON.stringify([where,sample,distance]))
      worst=Math.max(worst,distance)
    }
  }
  if(!film)check.notEqual(rows[0].width,rows[2].width)
  check.deepEqual(rows[0].samples[0].raw,rows.at(-1).samples[0].raw)
  return {worst,steps:rows}
})
await writeFile(path.join(folder,'signals-browser.json'),JSON.stringify({runs},null,2)+'\n')
