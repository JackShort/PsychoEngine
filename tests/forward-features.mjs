// The same optional GPU attachments and weather guest are present in both
// fixtures. One has a tiled surface, volume cells, box probes, a mapped point source
// and a tinted sky. The other exercises the specialized procedural path.
import {strict as assert} from 'node:assert'
import path from 'node:path'
import {fixture} from './harness.mjs'

const [base,scene]=process.argv.slice(2)
const declared=scene==='declared'
const root=path.dirname(base),client=path.basename(base)
const expected={
  volumeCells:declared,terrainLayers:declared,reflectionBoxes:declared,
  localShadowAtlas:declared,skyImage:declared
}
const results={}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  await fixture(async page=>{
    const frames=await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      g.reset(99,0)
      const poses={eye:[0,2.7,8],target:[0,2.4,-5],fov:54,jitter:false,alpha:1,effects:false}
      const digest=async values=>{
        if(!values.every(Number.isFinite)||!values.some(x=>x>.05))throw Error('Empty or non-finite output')
        const bytes=await crypto.subtle.digest('SHA-256',values)
        return Array.from(new Uint8Array(bytes),v=>v.toString(16).padStart(2,'0')).join('')
      }
      async function inspect(tick,opts={}){
        if(tick>g.tick())g.advance(tick-g.tick())
        const before=g.digest()
        await draw({...poses,seconds:tick/60,...opts},6)
        const frame=JSON.parse(r.report())
        const [w,h]=frame.internal
        const pixels=await r.linearPixels(0,0,w,h)
        const field=await r.probeField()
        const bytes=await r.extensionData('probe','samples',0,0,128,1)
        const signals=new Float32Array(bytes.buffer,bytes.byteOffset,32)
        if(!signals.every(Number.isFinite))throw Error('Non-finite scene sample')
        const objects=Array.from({length:8},(_,i)=>signals.slice(i*4,i*4+4))
        const occupied=objects.filter(([x,y,z,id])=>Math.hypot(x,y,z)>.94&&id>0).length
        if(g.digest()!==before||g.tick()!==tick)throw Error('Presentation changed simulation state')
        return {tick,features:frame.forwardFeatures,active:frame.atmosphere.optics.provider?.active??false,
                volumes:frame.atmosphere.optics.volumeDensities,
                boxes:frame.lighting.reflections.probes.length,rays:frame.lighting.raysScheduled,
                localDepth:frame.localShadows.capacity,mapped:frame.localShadows.assignments.length,
                override:frame.localLights.some(s=>s.override),occupied,
                hdr:await digest(pixels),probeField:await digest(field),world:before}
      }
      const day=await inspect(2)
      const released=await inspect(6)
      const custom=await inspect(6,{lights:[{pos_radius:[0,2,4,8],color_watts:[.3,.5,1,8]}],
                                    sun:[.3,.8,-.55],rain:.85,fog:.19})
      const restored=await inspect(6)
      const dusk=await inspect(12)
      return {day,released,custom,restored,dusk}
    })
    const {day,released,custom,restored,dusk}=frames
    for(const [key,frame] of Object.entries(frames)){
      assert.deepEqual(frame.features,expected)
      assert.equal(frame.active,key==='day')
      assert.equal(frame.override,key==='custom')
      assert.equal(frame.volumes.length,declared?2:0)
      assert.equal(frame.boxes,declared?1:0)
      assert.equal(frame.localDepth>0,declared)
      assert(frame.rays>0)
      assert(frame.occupied>0,JSON.stringify(frame))
    }
    assert.equal(released.world,custom.world)
    assert.equal(custom.world,restored.world)
    assert.notEqual(day.hdr,released.hdr)
    assert.notEqual(released.hdr,custom.hdr)
    assert.notEqual(custom.hdr,restored.hdr)
    assert.notEqual(restored.hdr,dusk.hdr)
    assert.notEqual(day.probeField,released.probeField)
    assert.notEqual(released.probeField,custom.probeField)
    if(declared){
      assert.notDeepEqual(day.volumes,released.volumes)
      assert(day.mapped>0&&restored.mapped>0)
      assert.equal(custom.mapped,0)
    }
    results[profile]=frames
  },{root,client,content:client,width:compact?480:640,height:compact?270:360,compact,scale:1})
}
console.log(JSON.stringify(results))
