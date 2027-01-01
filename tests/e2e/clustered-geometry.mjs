import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {fixture} from '../runtime/harness.mjs'
import {geometrySweep} from '../runtime/geometry-residency.mjs'

const out=path.resolve(process.argv[2])
const state=JSON.parse(fs.readFileSync(path.join(out,'state.json')))
const compact=process.argv.includes('--compact')
const stem=compact?'compact-':''
const viewport={width:640,height:400}
const entity='ridge'
const view={eye:[0,2.25,7.5],target:[0,2.25,0],fov:45}
const source=Object.fromEntries(['player_bg.wasm','world.json','scenery.json','orders.venom'].map(file=>
  [file,createHash('sha256').update(fs.readFileSync(path.join(state.app,file))).digest('hex')]))
await fixture(async page=>{
  const snap=async name=>page.screenshot({path:path.join(out,stem+name+'.png')})
  const info=await page.evaluate(async()=>{
    const a=await navigator.gpu.requestAdapter()
    return {vendor:a.info.vendor,architecture:a.info.architecture,device:JSON.parse(r.report()).device}
  })
  const report=await geometrySweep({page,view,entity,snap,overview:null,extra:true})
  const record=name=>report.samples.find(s=>s.name===name)
  const check=(name,pass,observed)=>report.checks.push({assert:name,pass:Boolean(pass),observed})
  const compare=['parent','partial','leaves','coarse','near','return']
  const counts=compare.map(s=>record(s).indices/3)
  const cold=record('parent'),mixed=record('partial'),full=record('leaves'),off=record('depth-off'),on=record('depth-on')
  check('feedback',report.samples.every(s=>s.feedback.every(([,frame,failed])=>frame>0&&!failed)),cold.feedback)
  check('subject',cold.subjects>0&&mixed.subjects>0&&full.subjects>0,[cold.subjects,mixed.subjects,full.subjects])
  check('stable.albedo',report.geometry.repeated.changed===0,report.geometry.repeated)
  check('out-of-order',cold.indices===record('out-of-order')?.indices,record('out-of-order')?.indices)
  check('mixed-cut',mixed.levels.length>1&&mixed.substitutions>0&&mixed.refined>0,mixed.levels)
  check('depth.rejected',off.indices>on.indices&&on.occluded>0,[off.indices/3,on.indices/3,on.occluded])
  check('error',full.indices>record('near').indices&&record('near').indices>record('return').indices,counts)
  check('frustum',full.frustum>0,full.frustum)
  {
    // Every model here asks for clusters, or a conventional rebuild turned
    // them off. The advice says which, model by model, and decides nothing.
    const advice=await page.evaluate(()=>({advice:JSON.parse(r.report()).geometry.visuals.clusterAdvice,
      slots:new Set((meta.visuals?.hierarchy??[]).map(g=>g.slot)).size}))
    const models=advice.advice?.models??[]
    check('advice.reported',models.length>0&&models.filter(m=>m.clustered).length===advice.slots&&
      models.every(m=>m.clustered?m.asked&&m.reason==='asked for'&&!('likelyPays' in m):
        m.reason==='disabled'&&typeof m.likelyPays==='boolean'&&typeof m.advice==='string'),advice)
    // A simulation-driven copy keeps the shared hierarchy. Its own cut must
    // follow it, its motion vectors must match its pose change and current
    // depth rejection must not change what it shows.
    const motion=await page.evaluate(async view=>{
      const tag=Number(Object.entries(meta.labels).find(([key,value])=>value==='mover'||key==='mover')?.[0])
      if(!tag)throw Error('the relief scene needs its mover')
      const near={...view,debug:0,jitter:false,audit:true,seconds:1.5}
      const half=h=>{const e=(h>>10)&31,f=h&1023,s=h&0x8000?-1:1;return e?(e===31?NaN:s*(1+f/1024)*2**(e-15)):s*f*2**-24}
      // Rotate by a unit XYZW quaternion, or by its inverse.
      const turn=(q,v,inverse)=>{
        const u=inverse?[-q[0],-q[1],-q[2]]:[q[0],q[1],q[2]],w=q[3]
        const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
        const t=cross(u,v).map(x=>2*x),c=cross(u,t)
        return [0,1,2].map(k=>v[k]+w*t[k]+c[k])
      }
      const snapshot=async()=>{
        const s=JSON.parse(await r.clusterSnapshot(0,8192))
        const rows=s.clusters.filter(c=>c.tag===tag)
        return {valid:s.valid,errors:s.errors,proxies:s.proxies.digest,selected:rows.filter(c=>c.selected).length,
          indices:rows.reduce((n,c)=>n+c.drawnIndices,0),levels:[...new Set(rows.filter(c=>c.selected).map(c=>c.level))].sort()}
      }
      const frames=[]
      await draw({...near,cut:true})
      // At least 24 ticks, then on to one where the slide is brisk, so
      // the last tick's motion is several pixels.
      for(let i=0;i<70&&(i<24||Math.abs(Math.cos(g.tick()*.07))<.8);i++){
        g.advance(1)
        await draw({...near,cut:false})
        frames.push({tick:g.tick(),...await snapshot()})
      }
      // The last frame moved the mover by one tick against a still camera.
      // Each mover pixel's surface point, carried back by the pose change,
      // gives the motion vector it must carry: current minus previous
      // screen position, in pixels, +Y down.
      const tick=g.tick()
      const pose=JSON.parse(g.motion_sample('["mover"]',1)).actors.mover
      const before=JSON.parse(g.motion_sample('["mover"]',0)).actors.mover
      const out=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','velocity']}))
      const info=JSON.parse(out.report)
      const ids=new Uint32Array(out.sight.buffer,out.sight.byteOffset,out.sight.byteLength/4)
      const depth=new Float32Array(out.sight.buffer,out.sight.byteOffset,out.sight.byteLength/4)
      const speed=new Uint16Array(out.velocity.buffer,out.velocity.byteOffset,out.velocity.byteLength/2)
      const m=info.matrix,inv=info.inverse,[w,h]=[info.width,info.height]
      const apply=(m,p)=>[0,1,2,3].map(k=>m[k]*p[0]+m[4+k]*p[1]+m[8+k]*p[2]+m[12+k]*p[3])
      const screen=p=>{const c=apply(m,[...p,1]);return [(c[0]/c[3]*.5+.5)*w,(.5-c[1]/c[3]*.5)*h]}
      let pixels=0,still=0,stillMax=0,sum=[0,0],expect=[0,0],magnitude=0
      const errors=[]
      for(let y=0;y<h;y++)for(let x=0;x<w;x++){
        const i=y*w+x,v=[half(speed[i*4]),half(speed[i*4+1])]
        if(ids[i*4]!==tag){
          if(ids[i*4]){still++;stillMax=Math.max(stillMax,Math.hypot(...v))}
          continue
        }
        const c=apply(inv,[(x+.5)/w*2-1,1-(y+.5)/h*2,depth[i*4+3],1])
        const p=[c[0]/c[3],c[1]/c[3],c[2]/c[3]]
        const local=turn(pose.rotation,p.map((q,k)=>q-pose.translation[k]),true)
        const prior=turn(before.rotation,local).map((q,k)=>q+before.translation[k])
        const [a,b]=[screen(prior),screen(p)],e=[b[0]-a[0],b[1]-a[1]]
        pixels++
        sum[0]+=v[0];sum[1]+=v[1];expect[0]+=e[0];expect[1]+=e[1];magnitude+=Math.hypot(...e)
        errors.push(Math.hypot(v[0]-e[0],v[1]-e[1]))
      }
      errors.sort((a,b)=>a-b)
      const n=Math.max(1,pixels),rank=q=>errors[Math.min(errors.length-1,Math.floor(q*errors.length))]??Infinity
      const velocity={pixels,mean:sum.map(v=>v/n),expected:expect.map(v=>v/n),magnitude:magnitude/n,
        median:rank(.5),p90:rank(.9),still,stillMax,pose,before}
      // Occlusion. Same tick, depth rejection off then on.
      const capture=async clusterDepth=>{
        await draw({...near,cut:false,clusterDepth})
        const o=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','depth']}))
        return new Uint32Array(o.sight.buffer,o.sight.byteOffset,o.sight.byteLength/4)
      }
      const off=await capture(false),on=await capture(true)
      let moverPixels=0,changed=0
      for(let i=0;i<off.length;i+=4){
        if(off[i]!==tag&&on[i]!==tag)continue
        moverPixels++
        if(off[i]!==on[i]||off[i+1]!==on[i+1]||off[i+2]!==on[i+2]||off[i+3]!==on[i+3])changed++
      }
      // Geometry choice at a moved tick leaves simulation and proxies alone.
      await draw({...near,cut:false,clusterError:0})
      const fine={...await snapshot(),digest:g.digest()}
      await draw({...near,cut:false,clusterError:1e6})
      const coarse={...await snapshot(),digest:g.digest()}
      return {tag,frames,velocity,
        occlusion:{moverPixels,changed},fine,coarse}
    },view)
    const v=motion.velocity
    check('moving.cut',motion.frames.every(f=>f.valid&&f.selected>0),motion.frames.map(f=>[f.tick,f.selected,f.indices]))
    check('moving.velocity',v.pixels>50&&v.magnitude>.5&&v.median<=Math.max(.05,.1*v.magnitude)&&
      v.p90<=Math.max(.15,.25*v.magnitude)&&v.stillMax<.01,v)
    check('moving.occlusion',motion.occlusion.moverPixels>50&&motion.occlusion.changed===0,motion.occlusion)
    check('moving.authoritative',motion.fine.digest===motion.coarse.digest&&motion.fine.proxies===motion.coarse.proxies&&
      motion.fine.valid&&motion.coarse.valid&&motion.fine.indices>motion.coarse.indices,{fine:motion.fine,coarse:motion.coarse})
    report.motion=motion
    // A skinned copy keeps a hierarchy. Its clip bends the upper part out
    // through the blocker toward the camera. Node bounds posed from the
    // joints keep that part in the cut; rest-pose bounds would sit behind
    // the blocker and current depth would reject them.
    const skinned=await page.evaluate(async view=>{
      const tag=Number(Object.entries(meta.labels).find(([key,value])=>value==='bender'||key==='bender')?.[0])
      if(!tag)throw Error('the relief scene needs its bender')
      // The clip bends over its first half second of simulation time.
      g.advance(Math.max(0,90-g.tick()))
      const near={...view,debug:0,jitter:false,audit:true,seconds:1.5}
      const snapshot=async()=>{
        const s=JSON.parse(await r.clusterSnapshot(0,8192))
        const rows=s.clusters.filter(c=>c.tag===tag)
        return {valid:s.valid,errors:s.errors,proxies:s.proxies.digest,selected:rows.filter(c=>c.selected).length,
          occluded:rows.filter(c=>c.reason==='occluded').length,
          indices:rows.reduce((n,c)=>n+c.drawnIndices,0),levels:[...new Set(rows.filter(c=>c.selected).map(c=>c.level))].sort()}
      }
      const capture=async(clusterDepth,clusterError)=>{
        await draw({...near,cut:false,clusterDepth,clusterError})
        const o=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','depth']}))
        return {ids:new Uint32Array(o.sight.buffer,o.sight.byteOffset,o.sight.byteLength/4),...await snapshot()}
      }
      const count=ids=>{let n=0;for(let i=0;i<ids.length;i+=4)n+=Number(ids[i]===tag);return n}
      const off=await capture(false),on=await capture(true)
      let pixels=0,changed=0
      for(let i=0;i<off.ids.length;i+=4){
        if(off.ids[i]!==tag&&on.ids[i]!==tag)continue
        pixels++
        if(off.ids[i]!==on.ids[i]||off.ids[i+1]!==on.ids[i+1]||off.ids[i+2]!==on.ids[i+2]||off.ids[i+3]!==on.ids[i+3])changed++
      }
      // Every level shows the same bent shape: the roots at the coarsest
      // setting cover about what the finest cut covers.
      const fine=await capture(true,0),coarse=await capture(true,1e6)
      const strip=({ids,...rest})=>rest
      return {tag,pixels,changed,fine:{...strip(fine),pixels:count(fine.ids),digest:g.digest()},
        coarse:{...strip(coarse),pixels:count(coarse.ids),digest:g.digest()},on:strip(on)}
    },view)
    const k=skinned
    check('skinned.cut',k.fine.valid&&k.coarse.valid&&k.fine.selected>0&&k.fine.levels.length>0&&k.fine.indices>k.coarse.indices,
      {fine:k.fine,coarse:k.coarse})
    check('skinned.occlusion',k.pixels>500&&k.changed===0,{pixels:k.pixels,changed:k.changed,occluded:k.on.occluded})
    check('skinned.posed',k.coarse.pixels>500&&Math.abs(k.fine.pixels-k.coarse.pixels)<=.1*k.fine.pixels,
      {fine:k.fine.pixels,coarse:k.coarse.pixels})
    check('skinned.authoritative',k.fine.digest===k.coarse.digest&&k.fine.proxies===k.coarse.proxies,{fine:k.fine.digest,coarse:k.coarse.digest})
    report.skinned=skinned
    // A cutout keeps its covered area at every level: the alpha-tested
    // pixels of the finest cut, the default cut and the coarsest level
    // agree, near and far. Every level samples the same texture level.
    const cutout=await page.evaluate(async()=>{
      const tag=Number(Object.entries(meta.labels).find(([key,value])=>value==='lattice'||key==='lattice')?.[0])
      if(!tag)throw Error('the relief scene needs its lattice')
      const views={near:{eye:[14,1.3,3.4],target:[14,1.3,0],fov:45},far:{eye:[14,1.3,11],target:[14,1.3,0],fov:45}}
      const rows={}
      for(const [name,view] of Object.entries(views)){
        rows[name]={}
        for(const [level,clusterError] of [['finest',0],['default',undefined],['coarsest',1e6]]){
          await draw({...view,debug:0,jitter:false,audit:true,seconds:1.5,clusterError})
          const o=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','depth']}))
          const ids=new Uint32Array(o.sight.buffer,o.sight.byteOffset,o.sight.byteLength/4)
          let pixels=0
          for(let i=0;i<ids.length;i+=4)pixels+=Number(ids[i]===tag)
          const s=JSON.parse(await r.clusterSnapshot(0,8192))
          const all=s.clusters.filter(c=>c.tag===tag),mine=all.filter(c=>c.selected)
          rows[name][level]={pixels,valid:s.valid,errors:s.errors,selected:mine.length,indices:all.reduce((n,c)=>n+c.drawnIndices,0),
            levels:[...new Set(mine.map(c=>c.level))].sort(),floor:all.find(c=>c.floor)?.floor??null,digest:g.digest(),proxies:s.proxies.digest}
        }
      }
      return rows
    })
    const lat=cutout,spread=v=>Math.abs(v.coarsest.pixels-v.finest.pixels)/Math.max(1,v.finest.pixels)
    const all=Object.values(lat).flatMap(v=>Object.values(v))
    check('cutout.cut',all.every(v=>v.valid)&&lat.near.finest.indices>lat.near.coarsest.indices&&lat.near.finest.levels.at(-1)>0,
      Object.fromEntries(Object.entries(lat).map(([k,v])=>[k,Object.fromEntries(Object.entries(v).map(([l,x])=>[l,[x.indices/3,x.levels,x.floor]]))])))
    check('cutout.coverage',lat.near.finest.pixels>2000&&spread(lat.near)<=.03&&spread(lat.far)<=.03&&
      Math.abs(lat.near.default.pixels-lat.near.finest.pixels)<=.03*lat.near.finest.pixels,
      Object.fromEntries(Object.entries(lat).map(([k,v])=>[k,Object.fromEntries(Object.entries(v).map(([l,x])=>[l,x.pixels]))])))
    check('cutout.authoritative',all.every(v=>v.digest===all[0].digest&&v.proxies===all[0].proxies),all[0].digest)
    report.cutout=cutout
  }
  const steady=record('coarse')
  // The coarsest cut is the roots, or the apex below them where a group
  // has one and every placement drawing it is far enough to use it.
  const roots=cold.indices-cold.supportIndices
  check('coarse',steady.supportIndices===0&&steady.shedDraws===0&&
    steady.indices<=roots&&(steady.apexDraws>0)===(steady.indices<roots),
    {counts,roots:roots/3,apexDraws:steady.apexDraws,supportTriangles:cold.supportIndices/3})
  check('support.onlyOnMiss',report.samples.every(v=>v.supportIndices%3===0&&v.supportIndices<=v.indices&&
    (!v.supportIndices||v.substitutions>0)),report.samples.map(v=>v.supportIndices/3))
  // Compare a fine relief cut through the hardware path, the reverse-Z
  // compute visibility buffer and a return to hardware. These are actual
  // linear pixel reads, independent of cluster-count telemetry.
  if(!compact){
    const result=await page.evaluate(async()=>{
      const camera={eye:[0,2.25,12],target:[0,2.25,0],fov:45,clusterError:0,
        clusterDepth:false,jitter:false,cut:true}
      const passes=['ids','cost','wireframe','normals','material','uv','position','geomNormals']
      const capture=async (visBuffer,debug=0,diagnose=false)=>{
        await draw({...camera,debug,shading:{visBuffer}},8)
        const pixels=await r.linearPixels()
        const {shading,internal}=JSON.parse(r.report())
        const frame=diagnose?await r.diagnosticFrame(g,JSON.stringify({passes})):null
        return {pixels,vis:shading.visBuffer,internal,frame}
      }
      // The diagnostic pass must see both queues, including the posed
      // instances after the aligned gap in the retained index buffer.
      const a=await capture(false,0,true),b=await capture(true,0,true),c=await capture(false)
      const diagnostics={}
      for(const name of ['sight',...passes.slice(1)]){
        const x=a.frame[name],y=b.frame[name]
        if(!x||!y||!x.byteLength||x.byteLength!==y.byteLength)throw Error('Incomplete '+name+' diagnostics')
        let changed=0,nonzero=0
        for(let i=0;i<x.length;i++){
          if(x[i]!==y[i])changed++
          if(x[i])nonzero++
        }
        diagnostics[name]={bytes:x.byteLength,nonzero,changed}
      }
      const ids=await capture(true,4)
      const difference=(x,y)=>{
        let sum=0,worst=0
        for(let i=0;i<x.length;i++){
          const d=Math.abs(x[i]-y[i])
          sum+=d;worst=Math.max(worst,d)
        }
        return {mean:sum/x.length,worst}
      }
      return {hardware:a.vis,software:b.vis,restored:c.vis,ids:ids.vis,internal:b.internal,diagnostics,
        delta:difference(a.pixels,b.pixels),drift:difference(a.pixels,c.pixels)}
    })
    const {hardware:a,software:b,restored:c,ids,delta,drift,internal}=result
    check('visBuffer.render',b.enabled&&b.supported&&b.drawn&&b.swClusters>0&&b.swTriangles>0&&
      b.bufferBytes===40*internal[0]*internal[1],b)
    check('visBuffer.hardware',!a.drawn&&!c.drawn&&a.hwClusters>0&&c.hwClusters>0&&
      !a.swClusters&&!c.swClusters&&!ids.drawn,{a,c,ids})
    check('visBuffer.pixels',delta.mean<drift.mean+0.005,{delta,drift})
    const {diagnostics}=result
    check('visBuffer.diagnostics',diagnostics.cost.bytes===16*internal[0]*internal[1]&&
      Object.values(diagnostics).every(pass=>pass.nonzero>0&&!pass.changed),diagnostics)
    report.visibility=result
    // Large clusters go through the hardware and small ones through the compute raster. Both must
    // give a pixel on the seam between them to one of the two, as the hardware alone does.
    const seam=await page.evaluate(async()=>{
      const sum={views:0,mixed:0,differing:0}
      for(let k=0;k<40;k++){
        const camera={eye:[.0052*k,2.25+.0068*k,5.6+.032*k],target:[0,2.25,0],fov:45,clusterError:0,
          clusterDepth:false,jitter:false,cut:true}
        const taken=[]
        for(const visBuffer of [false,true]){
          await draw({...camera,shading:{visBuffer}},3)
          taken.push(await r.linearPixels())
        }
        const vis=JSON.parse(r.report()).shading.visBuffer,[x,y]=taken
        sum.views++
        if(vis.swClusters&&vis.hwClusters)sum.mixed++
        for(let i=0;i<x.length;i+=4)
          if(Math.max(Math.abs(x[i]-y[i]),Math.abs(x[i+1]-y[i+1]),Math.abs(x[i+2]-y[i+2]))>.08)sum.differing++
      }
      return sum
    })
    check('visBuffer.seam',seam.mixed>seam.views/2&&seam.differing*4<seam.views,seam)
    report.seam=seam
  }
  report.verdict=report.checks.every(c=>c.pass)?'pass':'fail'
  Object.assign(report,{source,viewport,info,browser:page.context().browser().version(),compact,build:state.build})
  fs.writeFileSync(path.join(out,stem+'geometry.json'),JSON.stringify(report,null,2))
  console.log(report.verdict,report.geometry,'triangle counts',counts)
  const errors=report.checks.filter(c=>!c.pass)
  assert.deepEqual(errors,[])
},{root:state.app,client:'.',content:'.',compact,...viewport})
