// Browser reference space and layer format conversions need no player.
import test from 'node:test'
import assert from 'node:assert/strict'
import {tangents,rect,eyes,support} from '../../web/xr.mjs'

// An OpenGL off-axis frustum, column-major, as WebXR reports it.
function frustum(l,r,b,t,n=0.1,f=100){
  const m=new Float32Array(16)
  m[0]=2*n/(r-l);m[5]=2*n/(t-b);m[8]=(r+l)/(r-l);m[9]=(t+b)/(t-b)
  m[10]=-(f+n)/(f-n);m[11]=-1;m[14]=-2*f*n/(f-n)
  return m
}
const near=(a,b,e=1e-6)=>a.length===b.length&&a.every((v,i)=>Math.abs(v-b[i])<e)
test('tangents recover the frustum edges of an off-axis projection',()=>{
  // A headset left eye: the edge toward the nose is narrower.
  const edges=[-1.05,0.84,-1.12,0.96]
  for(const n of [0.05,0.1,1]){
    const out=tangents(frustum(...edges.map(v=>v*n),n))
    assert(near(out,edges,1e-5),JSON.stringify(out))
  }
  assert(near(tangents(frustum(-1,1,-1,1,1)),[-1,1,-1,1]))
  for(const bad of [new Float32Array(16),[NaN,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0],null])assert.throws(()=>tangents(bad))
})

test('layer viewports become top-left display rects',()=>{
  const size=[3664,1920]
  assert.deepEqual(rect({x:0,y:0,width:1832,height:1920},size),[0,0,.5,1])
  assert.deepEqual(rect({x:1832,y:0,width:1832,height:1920},size),[.5,0,.5,1])
  // GL origin is the bottom left: the lower half is the bottom of the picture.
  assert.deepEqual(rect({x:0,y:0,width:100,height:50},[100,100]),[0,.5,1,.5])
})

test('a viewer pose becomes the renderer stereo option',()=>{
  const views=[-1,1].map(side=>({eye:side<0?'left':'right',
    transform:{position:{x:side*.032,y:1.6,z:0,w:1},orientation:{x:0,y:.2588190451,z:0,w:.9659258263}},
    projectionMatrix:frustum(-1+side*.1,1+side*.1,-1,1,1)}))
  const size=[2000,1000]
  const viewport=v=>v.eye==='left'?{x:0,y:0,width:1000,height:1000}:{x:1000,y:0,width:1000,height:1000}
  const out=eyes(views,viewport,size)
  assert.equal(out.length,2)
  assert.deepEqual(out.map(e=>e.rect),[[0,0,.5,1],[.5,0,.5,1]])
  assert.deepEqual(out[0].position,[-.032,1.6,0])
  assert.deepEqual(out[1].orientation,[0,.2588190451,0,.9659258263])
  assert(near(out[0].tangents,[-1.1,.9,-1,1],1e-5))
  // The option is plain JSON for the worker message.
  assert.deepEqual(JSON.parse(JSON.stringify(out)),out)
  // local-floor carries floorOffset cleanly.
  const floor=eyes(views,viewport,size,{floorOffset:1.6})
  assert.equal(floor[0].floorOffset,1.6)
})

test('support reports what the browser offers without starting anything',async()=>{
  assert.deepEqual(await support(undefined),{webxr:false,immersive:false,webgpuBinding:false,layer:false})
  let asked
  const xr={isSessionSupported:async mode=>{asked=mode;return true}}
  assert.equal((await support(xr)).immersive,true)
  assert.equal(asked,'immersive-vr')
  assert.equal((await support({isSessionSupported:async()=>{throw Error('blocked')}})).immersive,false)
})
