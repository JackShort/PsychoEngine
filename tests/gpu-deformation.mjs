// Compare a displaced placement to the same imported model placed by the CPU.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {frames} from './gpu-frames.mjs'

const folder=process.argv[2]
const {builds,n}=JSON.parse(await readFile(path.join(folder,'deformation.json')))
const references={},clean={}
const runs=await frames(folder,builds,async(page,{name,receipt,profile,film})=>{
  const row=await page.evaluate(async({moved,film})=>{
    const camera={eye:[0,1.25,5],target:[0,1.25,0],fov:50}
    submit(camera)
    const report=JSON.parse(r.report())
    const stages=JSON.parse(r.frame_graph()).stages
    const stream=report.geometry.visuals.deformation
    const [w,h]=report.internal
    const p=h/2*w+w/2
    const sample=async()=>[...await r.linearPixels(w/2,h/2,1,1)]
    const hdrPixel=(await hdr([[.5,.5]]))[0]
    const tag=Number(Object.keys(meta.labels).find(k=>meta.labels[k]==='panel'))
    let probe=[]
    if(moved){
      const data=await r.extensionData('surface','samples',0,0,32,1)
      probe=[...new Float32Array(data.buffer,data.byteOffset,8)]
    }
    const idMap=async(extra={})=>{
      submit({...camera,...extra,debug:4})
      return await r.objectIds()
    }
    const ids=await idMap()
    function coverage(map){
      let min=w,max=-1,count=0
      for(let i=0;i<map.length;i++)if(map[i]===tag){
        min=Math.min(min,i%w);max=Math.max(max,i%w);count++
      }
      return [min,max,count]
    }
    const bounds=coverage(ids)
    const observations=[]
    async function diagnostic(ids,alpha){
      if(film||!moved)return
      const digest=g.digest()
      const frame=await r.diagnosticFrame(g,JSON.stringify({
        low:tag,high:tag,isolate:false,passes:['ids'],overlays:[]
      }))
      const words=new Uint32Array(frame.sight.buffer,frame.sight.byteOffset,frame.sight.byteLength/4)
      if(words.length!==ids.length*4)throw Error('Mismatched diagnostic resolution')
      let count=0
      for(let i=0;i<ids.length;i++){
        const visible=words[i*4]===tag
        if(visible!==(ids[i]===tag))throw Error('Wrong deformed visibility at pixel '+i)
        if(visible)count++
      }
      const {pose}=JSON.parse(frame.report)
      const panel=pose.bounds.find(row=>row.tag===tag)
      if(!count||!pose.available||!panel||g.digest()!==digest)throw Error('Invalid deformed observation '+JSON.stringify(pose))
      const x=g.tick()*.5-(g.tick()>0 ? .5*(1-alpha) : 0)
      for(const [edge,expected] of [['min',[x-.8,.25,-.2]],['max',[x+.8,2.25,.2]]]){
        if(panel[edge].some((value,i)=>Math.abs(value-expected[i])>.0001))
          throw Error('Incorrect '+edge+' for deformed panel '+JSON.stringify(panel))
      }
      observations.push({tick:g.tick(),alpha,count,min:panel.min,max:panel.max,digest})
    }
    await diagnostic(ids,1)
    submit({...camera,debug:11})
    const depth=(await sample())[0]
    submit({...camera,debug:14})
    const normal=await sample()
    const above={eye:[0,7,2],target:[0,0,0],fov:49}
    const up=await idMap(above)
    submit({...above,debug:6})
    const raw=await r.linearPixels(0,0,w,h)
    // Exclude the receiver's own silhouette. Compare only visible ground.
    const shade=[]
    for(let i=0;i<up.length;i++){
      if(up[i]!==tag&&raw[3*i]<.94)shade.push(i)
    }
    const motion=[]
    const track=[]
    if(moved){
      submit(camera)
      g.advance(1)
      for(const alpha of [.25,.75,1,1]){
        submit({...camera,alpha,cut:false})
        if(film){
          r.filmSample(1,true,true)
          const data=await r.filmPixels(h/2,1)
          motion.push([...new Float32Array(data.buffer,data.byteOffset+16*w/2,2)])
        }else{
          const data=(await r.diagnosticHistory(g)).motion
          const pixel=new Float16Array(data.buffer,data.byteOffset+8*p,2)
          motion.push([pixel[0]*w,pixel[1]*h])
        }
      }
      for(const alpha of [0,.25,.75,1]){
        const observed=await idMap({alpha})
        track.push(coverage(observed))
        await diagnostic(observed,alpha)
      }
      g.seek(0)
      const restored=await idMap()
      track.push(coverage(restored))
      await diagnostic(restored,1)
    }
    return {hdrPixel,tag,observations,center:ids[p],bounds,depth,normal,probe,stream,
      stages:stages.map(s=>s.name),shade,track,motion,active:report.geometry.visuals.draws}
  },{moved:name==='moved',film})
  const {shade,...metrics}=row
  metrics.shadowPixels=shade.length
  const where=name+' '+profile
  check(row.tag>0,where)
  if(['base','removed'].includes(name)){
    check.equal(row.bounds[2],0,where)
    check.equal(row.stream,null,where)
    if(name==='removed'){
      check.deepEqual(row.hdrPixel,clean[profile].metrics.hdrPixel,where)
      check.deepEqual(shade,clean[profile].shade,where)
    }
  }else{
    check.equal(row.center,row.tag,where)
    check(row.bounds[2]>5000&&Math.abs(row.depth-4.8)<.01,where)
  }
  if(name==='reference')references[profile]={shade,metrics}
  if(name==='base')clean[profile]={shade,metrics}
  if(name==='moved'){
    const control=references[profile]
    const base=new Set(clean[profile].shade)
    const ground=new Set(control.shade.filter(i=>!base.has(i)))
    let same=0
    for(const i of shade)if(ground.has(i))same++
    metrics.shadow={reference:ground.size,overlap:same,new:shade.filter(i=>!base.has(i)).length}
    check(ground.size>1000&&Math.min(same,ground.size)/(ground.size+metrics.shadow.new-same)>.995,where)
    check.deepEqual(row.bounds,control.metrics.bounds,where)
    check.equal(row.depth,control.metrics.depth,where)
    check.equal(row.probe[3],row.tag,where)
    check(Math.abs(row.probe[7]-4.8)<.001&&Math.abs(row.probe[6]-.2)<.001,where)
    for(const [i,v] of [.6,0,.8].entries()){
      check(Math.abs(v-row.normal[i])<.001&&Math.abs(v-row.probe[i])<.005,where)
    }
    const stream=row.stream
    check.equal(row.observations.length,film?0:6,where)
    check.equal(stream.activeDraws,1,where)
    check.equal(stream.historyBytes,128*(3+n),where)
    const [part]=stream.placements
    check.equal(part.stride,64)
    check.equal(part.status,'active')
    check.deepEqual(part.span,{first:3,count:n})
    let last=-1
    for(const stage of ['plugin.surface.bend','surface.deform.shape','shadowNear','forward','plugin.surface.observe']){
      const i=row.stages.indexOf(stage)
      check(i>last,where+' missing or out-of-order '+stage)
      last=i
    }
    const step=(profile==='compact'?272:368)*.5/(2*4.8*Math.tan(Math.PI*25/180))
    for(const [i,f] of [.25,.5,.25,0].entries()){
      const [x,y]=row.motion[i]
      check(Math.abs(x-f*step)<.05&&Math.abs(y)<.01,where+' motion '+row.motion[i])
    }
    for(const [i,f] of [0,.25,.75,1,0].entries()){
      const [left,right]=row.track[i]
      const dx=(left+right-row.bounds[0]-row.bounds[1])*.5
      check(Math.abs(dx-f*step)<.65,where+' coverage '+dx)
    }
    check.deepEqual(row.track.at(-1),row.bounds,where+' rewind')
    console.log(where,'matched',same,'shadow pixels, depth',row.probe[7],'motion',row.motion)
  }
  return metrics
})
await writeFile(path.join(folder,'deformation-browser.json'),JSON.stringify(runs,null,2)+'\n')
