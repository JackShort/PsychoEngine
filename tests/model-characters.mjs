// Read the exported model through the browser's real frame path. Verify
// gameplay, morph channels and socket matrices against native checkpoints.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {fixture} from './harness.mjs'

const out=path.resolve(process.argv[2])
const {build,samples,prepared}=JSON.parse(fs.readFileSync(path.join(out,'setup.json')))
const root=prepared?path.join(out,'project','.engine','builds',build):path.join(out,'project','dist','guide')
const app='app-'+build
const width=800,height=600
const compact=process.argv.includes('--compact')
const label=compact?'compact':'standard'
const shots=path.join(out,label)
fs.mkdirSync(shots,{recursive:true})

await fixture(async page=>{
  await page.evaluate(({width,height})=>{
    const broad={eye:[.81,1.63,4.18],target:[0,1.128,0],fov:34}
    const face={eye:[.015,1.935,1.418],target:[0,1.878,.18],fov:22}
    const lighting={sun:[.66,.78,.60],strength:4.0,fog:.002,exposure:1.1,audit:true,
       cut:true,clearGi:true,wind:1.2,seconds:0,jitter:false,alpha:1}
    let previous,heldJacket
    const half=x=>{
      const e=(x>>10)&31,m=x&1023
      if(e===31)throw Error('Nonfinite emission')
      if(x&32768)return 0
      return e===0?m*2**-24:(1+m/1024)*2**(e-15)
    }
    window.measureCharacter=async({tick,close,read})=>{
      if(tick>g.tick())g.advance(tick-g.tick())
      if(g.tick()!==tick)throw Error('Unexpected tick')
      await draw({...lighting,...(close?face:broad)},3)
      const visuals=JSON.parse(r.report()).geometry.visuals
      const member=visuals.audit.find(v=>v.id==='pilot')
      if(!member||member.status!=='submitted'||visuals.missingClips||visuals.unresolvedTargets)
        throw Error('Character missing from the submitted frame')
      const digest=g.digest()
      const data=await r.diagnosticFrame(g,JSON.stringify({low:member.tag,high:member.tag,
        passes:close?['emission']:['emission','albedo'],overlays:[]}))
      const report=JSON.parse(data.report)
      if(digest!==g.digest()||!report.pose.available||report.pose.jointRowsOmitted)
        throw Error('Incomplete or stateful pose readback')
      const sockets=report.pose.joints.filter(s=>s.socket)
      const tags=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
      if(tags.length!==width*height*4)throw Error('Unexpected internal dimensions')
      let differences=0,occupied=0
      const floats=a=>new Uint16Array(a.buffer,a.byteOffset,a.byteLength/2)
      const emission=floats(data.emission)
      const base=close?null:floats(data.albedo)
      let jacket=0,lamp=0,sumX=0,sumY=0
      const jacketMask=!close&&tick===1?new Uint8Array(width*height):null
      for(let i=0;i<tags.length;i+=4){
        const hit=tags[i]===member.tag
        if(hit)occupied++
        if(base&&hit){
          if(half(base[i])<.025&&half(base[i+1])>.069&&half(base[i+2])>.16){
            jacket++
            if(jacketMask)jacketMask[i>>2]=1
          }
          if(half(emission[i])>1&&half(emission[i+1])>.32&&half(emission[i+2])<.6){
            lamp++
            sumX+=(i/4)%width+.5
            sumY+=Math.floor(i/4/width)+.5
          }
        }
        if(!read||!previous||!hit&&previous.tags[i]!==member.tag)continue
        let delta=0
        for(let k=0;k<3;k++)delta=Math.max(delta,Math.abs(half(emission[i+k])-half(previous.emission[i+k])))
        differences+=Number(delta>.08)
      }
      if(read)previous={tags,emission}
      let garmentDifference=null
      if(jacketMask) {
        if(heldJacket) garmentDifference=jacketMask.reduce((sum,v,i)=>sum+Number(heldJacket[i]!==v),0)
        else heldJacket=jacketMask
      }
      const convert=(m,v)=>[0,1,2,3].map(i=>v.reduce((s,x,j)=>s+x*m[j*4+i],0))
      const grip=sockets.find(s=>s.socket==='grip').matrix
      const center=convert(grip,[0,-.226,0,1])
      const errorAt=p=>{
        if(!lamp)return null
        const [x,y,,w]=convert(report.matrix,p)
        return Math.hypot((1+x/w)*width/2-sumX/lamp,(1-y/w)*height/2-sumY/lamp)
      }
      // A cylinder's visible surface centroid moves off the projected
      // axis at oblique angles. For a uniformly lit projected disk its
      // mean front depth is integral sqrt(r²-x²) dx / 2r = pi*r/4.
      const toEye=broad.eye.map((x,i)=>x-center[i])
      const dot=i=>toEye.reduce((sum,x,j)=>sum+x*grip[i+j],0)
      const k=Math.PI*.0805/4/Math.max(1e-6,Math.hypot(dot(0),dot(8)))
      const surface=convert(grip,[dot(0)*k,-.226,dot(8)*k,1])
      return {tick,digest,clip:member.clips[0],morphs:member.morphs??[],world:member.world,
        occupied,jacket,garmentDifference,lamp,lampError:errorAt(center),lampSurfaceError:errorAt(surface),
        emissionChanges:differences,partsFine:visuals.partsFine,drawn:member.drawn,
        joints:visuals.joints,triangles:visuals.triangles,poseVertices:report.pose.vertexSamples,
        sockets:Object.fromEntries(sockets.map(s=>[s.socket,s.matrix]))}
    }
  },{width,height})
  const capture=async(tick,close=false,read=false,file=null)=>{
    const row=await page.evaluate(options=>window.measureCharacter(options),{tick,close,read})
    if(file)await page.screenshot({path:path.join(shots,file+'.png')})
    return row
  }
  const verify=row=>{
    const ref=samples[String(row.tick)]
    assert.equal(row.digest,ref.digest)
    assert.equal(row.clip.name,ref.clip)
    assert(Math.abs(row.clip.time-ref.seconds)<1e-5)
    assert(row.occupied>400&&row.poseVertices>0&&row.drawn>0)
    assert.deepEqual(Object.keys(row.sockets).sort(),Object.keys(ref.sockets).sort())
    let error=0
    for(const [key,m] of Object.entries(ref.sockets)){
      const expected=m.map((v,i)=>i>=12&&i<=14?v+ref.translation[i-12]:v)
      for(let k=0;k<16;k++)error=Math.max(error,Math.abs(row.sockets[key][k]-expected[k]))
    }
    assert(error<0.00003,'Socket drift '+error+' at tick '+row.tick)
    for(const {target,weight} of row.morphs)assert(Math.abs(ref.morphs[target]-weight)<1e-6)
    if(!prepared)assert.equal(row.morphs.length,3)
    return error
  }
  let error=0
  const coarse=await capture(1,false,false,'held')
  assert.equal(coarse.partsFine,0)
  error=Math.max(error,verify(coarse))
  await page.evaluate(async()=>{for(const page of meta.pages.slice(1))await load(page.id)})
  const rows=[],expressions=[]
  for(const n of Object.keys(samples)){
    const tick=Number(n)
    const row=await capture(tick,false,false,[1,61,99].includes(tick)?'pose-'+tick:null)
    rows.push(row)
    error=Math.max(error,verify(row))
    if(!prepared&&tick<=14){
      const face=await capture(tick,true,true,'face-'+tick)
      error=Math.max(error,verify(face))
      expressions.push({tick,foreground:face.occupied,emissionChanges:face.emissionChanges})
    }
  }
  assert(rows[0].partsFine>0&&rows[0].triangles>coarse.triangles)
  for(const shot of [coarse,...rows]){
    assert(shot.lamp>100&&shot.lampSurfaceError<5,'Lamp misaligned at '+shot.tick+' by '+shot.lampSurfaceError)
  }
  if(!prepared){
    assert(rows[0].garmentDifference!==null&&rows[0].garmentDifference<rows[0].jacket*.005,
      'Held and resident garment masks differ by '+rows[0].garmentDifference)
    for(const test of expressions.slice(1))assert(test.emissionChanges>100,'Facial geometry did not change')
    for(const shot of [coarse,...rows]){
      assert(shot.jacket>250,'Missing blue garment')
    }
  }
  const replay=await page.evaluate(()=>{
    const state=g.save()
    g.seek(42)
    const midway=g.digest()
    g.advance(57)
    const end=g.digest()
    g.restore(state)
    return {midway,end,identical:g.save()===state}
  })
  assert.equal(replay.midway,samples['42'].digest)
  assert.equal(replay.end,samples['99'].digest)
  assert(replay.identical)
  const result={build,label,prepared,browser:page.context().browser().version(),maxMatrixError:error,
    ticks:rows.length,sockets:Object.keys(rows[0].sockets).length,heldTriangles:coarse.triangles,
    residentTriangles:rows[0].triangles,expressions,replay,
    minJacket:prepared?null:Math.min(...rows.map(r=>r.jacket)),minLamp:Math.min(...rows.map(r=>r.lamp)),
    garmentDifference:prepared?null:rows[0].garmentDifference,
    maxLampPixels:Math.max(...rows.map(r=>r.lampError||0)),
    maxSurfacePixels:Math.max(...rows.map(r=>r.lampSurfaceError||0))}
  console.log(JSON.stringify(result))
  fs.writeFileSync(path.join(shots,'measurements.json'),JSON.stringify({...result,coarse,rows},null,2))
},{root,content:app,client:app,width,height,compact})
