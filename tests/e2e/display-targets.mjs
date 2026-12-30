// scripts/with-env node tests/e2e/display-targets.mjs <served root> <content folder> <client folder>
// For an unpacked web export, pass its app directory for both folders.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {initFixture,observe,openGPU,serve} from '../runtime/harness.mjs'
import {connectDisplay,Resolution} from '../../web/resolution.mjs'

const [root='target',content='demo',client='client']=process.argv.slice(2)
const bindings=await import(pathToFileURL(resolve(root,client,'player.js')))
bindings.initSync({module:readFileSync(resolve(root,client,'player_bg.wasm'))})
connectDisplay(bindings)
const source=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
const first=source.indexOf('function configureTarget(')
const worker=source.slice(first,source.indexOf('\n}',first)+2)

// Observe frame uniforms at the WebGPU boundary. The screen and lens rows
// start at offsets 400 and 416 in the common Frame layout. No GPU readback.
function instrument(){
  window.framesSent=[]
  window.allocations=[]
  window.presented=[]
  const acquire=GPUCanvasContext.prototype.getCurrentTexture
  GPUCanvasContext.prototype.getCurrentTexture=function(){
    const texture=acquire.call(this)
    presented.push([texture.width,texture.height])
    return texture
  }
  // `bytes` go to the start of a buffer, by themselves or with all data of a picture.
  const sent=(buffer,offset,bytes)=>{
    if(offset||bytes.length<432||buffer.label!=='frame'&&buffer.label!=='view'||!(buffer.usage&GPUBufferUsage.UNIFORM))return
    framesSent.push([...new Float32Array(bytes.slice(400,432).buffer)])
  }
  const write=GPUQueue.prototype.writeBuffer
  GPUQueue.prototype.writeBuffer=function(buffer,offset,data,start=0,length){
    const unit=ArrayBuffer.isView(data)?data.BYTES_PER_ELEMENT??1:1
    const size=(length??(data.byteLength/unit-start))*unit
    sent(buffer,offset,new Uint8Array(data.buffer??data,(data.byteOffset??0)+start*unit,size))
    return write.apply(this,arguments)
  }
  const uploads=new WeakMap(),range=GPUBuffer.prototype.getMappedRange,unmap=GPUBuffer.prototype.unmap
  GPUBuffer.prototype.getMappedRange=function(){
    const got=range.apply(this,arguments)
    if(this.label==='uploads')uploads.set(this,got)
    return got
  }
  GPUBuffer.prototype.unmap=function(){
    const got=uploads.get(this)
    if(got)uploads.set(this,new Uint8Array(got.slice(0)))
    return unmap.call(this)
  }
  const copy=GPUCommandEncoder.prototype.copyBufferToBuffer
  GPUCommandEncoder.prototype.copyBufferToBuffer=function(from,at,to,offset,size){
    const got=uploads.get(from)
    if(got)sent(to,offset,got.subarray(at,at+size))
    return copy.apply(this,arguments)
  }
  const create=GPUDevice.prototype.createTexture
  GPUDevice.prototype.createTexture=function(d){
    const [w,h]=Array.isArray(d.size)?d.size:[d.size.width,d.size.height]
    window.edgeLimit=this.limits.maxTextureDimension2D
    allocations.push([w,h])
    return create.call(this,d)
  }
}

async function exercise({worker,automatic,tier}){
  const cfg={width:1920,height:1080,resolveWidth:1920,resolveHeight:1080,scale:.5}
  const send=Function('renderer','width','height','resolveWidth','resolveHeight','scale',
    worker+';return configureTarget')(r,...Object.values(cfg))
  const rows={}
  async function frame(label,update={},opts={},count=1){
    Object.assign(cfg,update)
    allocations.length=0
    presented.length=0
    framesSent.length=0
    if(!['initial','direct','keep'].includes(label))send(cfg)
    await draw({scale:cfg.scale,...opts},count)
    const {display,internal,shading}=JSON.parse(r.report())
    rows[label]={display,backing:presented.at(-1),...shading.upscaling,grid:internal,
      sent:[...framesSent],textures:[...allocations]}
  }
  await frame('initial')
  await frame('small',{scale:.501})
  await frame('same',{scale:.5011})
  await frame('direct',{scale:.502})
  await frame('keep',{},{scale:undefined})
  await frame('auto',{width:1280,height:720,resolveWidth:1280,resolveHeight:720,scale:automatic})
  await frame('pinned',{scale:1},{},17)
  await frame('still',{},{jitter:false})
  const halves=[[0,0,.5,1],[.5,0,.5,1]]
  const views=halves.map((rect,i)=>({eye:[i-.5,50,0],target:[i-.5,50,-6],rect,fov:50}))
  const stereo=halves.map((rect,i)=>({position:[i ? .032 : -.032,0,0],orientation:[0,0,0,1],rect,tangents:[-.5,.5,-.6,.6]}))
  await frame('split',{},{views})
  await frame('stereo',{},{stereo})
  await frame('single')
  if(tier==='compact'){
    await frame('odd',{width:721,height:209,resolveWidth:850,resolveHeight:450})
    await frame('super',{width:1280,height:720,resolveWidth:642,resolveHeight:360,scale:1.5})
    await frame('partial',{resolveWidth:602,resolveHeight:0,scale:.8})
    // Probe both 8K axes at the exact pinned scale change while keeping
    // the other axis short enough for compact devices.
    if(edgeLimit>=7680){
      await frame('wide',{width:7680,height:192,resolveWidth:7680,resolveHeight:192,scale:.8})
      await frame('wider',{scale:.801})
      await frame('tall',{width:192,height:4320,resolveWidth:192,resolveHeight:4320,scale:.8})
      await frame('taller',{scale:.801})
    }
    const edge=Math.min(edgeLimit,16384)
    await frame('edge',{width:edge+71,height:64,resolveWidth:edge,resolveHeight:64,scale:2})
    await frame('uniform',{width:edge,resolveWidth:edge*3/4,resolveHeight:48})
    await frame('minimum',{width:3,height:4,resolveWidth:0,resolveHeight:0,scale:.5})
  }
  await frame('restored',{width:1920,height:1080,resolveWidth:1920,resolveHeight:1080,scale:.5})
  return {edge:Math.min(edgeLimit,16384),rows}
}

function verify(tier,{edge,rows}){
  const mobile=tier==='mobile'
  const full=mobile?[960,540,1280,720]:[1280,720,1280,720]
  const eye=mobile?[480,540,640,720]:[640,720,640,720]
  const phases=mobile?16:8
  const initial=[960,540,1920,1080]
  const expected={
    initial,small:mobile?initial:[962,542,1920,1080],same:mobile?initial:[962,542,1920,1080],
    direct:mobile?initial:[964,542,1920,1080],keep:mobile?initial:[964,542,1920,1080],
    auto:mobile?[844,476,1280,720]:[934,526,1280,720],
    pinned:full,still:full,split:eye,stereo:eye,single:full,restored:initial,
    odd:[722,210,721,209],super:[964,540,642,360],partial:[1024,576,1280,720],
    wide:[6144,154,7680,192],wider:[6152,154,7680,192],
    tall:[154,3456,192,4320],taller:[154,3460,192,4320],
    edge:[edge,64,edge,64],uniform:[edge,64,edge*3/4,48],minimum:[8,8,8,8]
  }
  for(const [label,row] of Object.entries(rows)){
    const name=tier+' '+label
    assert.deepEqual(row.grid,expected[label],name)
    assert.deepEqual(row.backing,row.display,name+' canvas')
    assert.deepEqual([...row.internal,...row.resolve],row.grid,name)
    assert.ok(row.sent.length,name+' has no frame uniform')
    for(const f of row.sent){
      assert.deepEqual(f.slice(0,4),row.grid,name+' GPU dimensions')
      assert.equal(f[7],Math.fround(f[0]/f[2]),name+' GPU scale')
      assert.equal(row.scale,Math.round(f[7]*1000)/1000,name+' reported scale')
    }
    assert.ok(row.textures.every(([w,h])=>w<=edge&&h<=edge),name+' exceeds the device limit')
  }
  assert.equal(rows.pinned.jitterPhases,phases)
  assert.equal(rows.pinned.active,mobile)
  assert.equal(rows.pinned.sent.length,17)
  const offsets=rows.pinned.sent.map(f=>f.slice(5,7))
  assert.equal(new Set(offsets.map(v=>v.join())).size,phases)
  assert.deepEqual(offsets[0],offsets[phases])
  assert.equal(rows.still.jitterPhases,1)
  assert.deepEqual(rows.still.sent[0].slice(5,7),[0,0])
  assert.equal(rows.stereo.sent.length,2)
  assert.equal(rows.split.sent.length,2)
  assert.equal(rows.auto.jitterPhases,16)
  assert.equal(rows.pinned.rcasGain,mobile ? .287 : 0)
  if(!mobile){
    assert.ok(rows.small.textures.some(([w,h])=>w===962&&h===542))
    assert.ok(!rows.same.textures.some(([w,h])=>w===962&&h===542))
    assert.deepEqual(rows.edge.display,[edge,64])
    assert.deepEqual(rows.minimum.display,[8,8])
  }
  console.log(tier,JSON.stringify({edge,phases,targets:Object.fromEntries(Object.entries(rows).map(([name,row])=>[name,row.grid]))}))
}

const server=await serve(root,{fixture:true})
let browser
try{
  browser=await openGPU()
  for(const tier of ['compact','mobile']){
    const page=await browser.newPage({viewport:{width:1280,height:720}})
    const errors=observe(page)
    page.on('console',m=>{
      if(m.type()==='warning'&&/invalid texture|exceeded maximum|while validating|validation error/i.test(m.text()))errors.push(m.text())
    })
    try{
      await page.goto(server.url)
      await page.evaluate(instrument)
      const info=await initFixture(page,{client,content,width:1920,height:1080,scale:.5,compact:true,options:{tier}})
      console.log(browser.version(),info.adapter)
      const automatic=new Resolution(tier,'auto',{resolveWidth:1280,resolveHeight:720}).scale
      const report=await page.evaluate(exercise,{worker,automatic,tier})
      assert.deepEqual(errors,[])
      verify(tier,report)
    }finally{await page.close()}
  }
}finally{await browser?.close();await server.close()}
