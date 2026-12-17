// Browser integration test for a spatial exported game with a 2048px material.
// Supply the app-<build> directory, output JSON, and optional camera/test options.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {openGPU,serve} from './harness.mjs'

const [app,out,raw='{}']=process.argv.slice(2)
const options=JSON.parse(raw)
const modes=options.modes??['full','sliced','interrupt']
const {build}=JSON.parse(fs.readFileSync(path.join(app,'manifest.json')))
assert.equal(path.basename(app),'app-'+build)
const runtime=fs.readFileSync(path.join(app,'runtime.mjs'),'utf8')
const host=await serve(path.dirname(app),{fixture:true})
const browser=await openGPU()

// Appended to a private test response. No probe or authoring endpoint ships.
function observe(mode){
  const proof=!mode.startsWith('time')
  const full=mode.endsWith('full')
  const post=self.postMessage.bind(self),handle=self.onmessage
  let device,bank,packet,request,stale=0
  const turns=[]
  const timed=(slot,edge,bytes,offset,run)=>{
    const before=renderer.residentMaterials()[slot],memory=wasm.memory.buffer.byteLength
    const start=performance.now()
    const next=run()
    const ms=performance.now()-start
    const after=renderer.residentMaterials()[slot]
    if(after!==(next?before:edge)||before>=edge)throw Error('non-atomic material publication')
    if(proof&&edge===2048)packet=bytes
    turns.push({slot,edge,offset,next,ms,before,after,generation:loadGeneration,
      copied:(next||bytes.length)-(offset||16),growth:wasm.memory.buffer.byteLength-memory})
    return next
  }
  if(proof){
    const create=GPUDevice.prototype.createTexture
    GPUDevice.prototype.createTexture=function(desc){
      const t=create.call(this,desc)
      if(t.width===2048&&t.height===2048&&t.mipLevelCount===12&&t.depthOrArrayLayers===2){
        bank=t;device=this
      }
      return t
    }
  }
  function install(){
    const proto=Renderer.prototype,old=proto.materials,slice=proto.materialSlice
    if(typeof slice!=='function')throw Error('expected current player')
    if(full)proto.materialSlice=undefined
    else proto.materialSlice=function(slot,edge,bytes,offset){
      const next=timed(slot,edge,bytes,offset,()=>slice.call(this,slot,edge,bytes,offset))
      if(mode==='sliced'&&edge===2048&&offset===0){
        // An alias, an incorrect cursor and a superseded transfer must fail.
        const reject=(array,n)=>{
          try{slice.call(this,slot,edge,array,n)}catch{stale++;return}
          throw Error('accepted stale detail')
        }
        const alias=bytes.subarray()
        reject(alias,next)
        reject(bytes,next+4)
        slice.call(this,slot,edge,alias,0)
        reject(bytes,next)
        if(slice.call(this,slot,edge,bytes,0)!==next)throw Error('restart changed cursor')
      }
      if(mode==='replace'&&edge===2048&&next>=24*1024*1024){
        // The complete playback API can replace this slot while it streams.
        old.call(this,bytes)
        if(this.residentMaterials()[slot]!==edge)throw Error('replacement not visible')
        try{slice.call(this,slot,edge,bytes,next)}catch{stale++;return 0}
        throw Error('continued a superseded packet')
      }
      return next
    }
    proto.materials=function(bytes){
      if(full&&bytes.length>=16){
        const header=new DataView(bytes.buffer,bytes.byteOffset,16)
        const edge=header.getUint32(8,true)
        if(header.getUint32(0)===0x4d4c5631&&edge>512){
          timed(header.getUint32(4,true),edge,bytes,0,()=>{old.call(this,bytes);return 0})
          return
        }
      }
      return old.call(this,bytes)
    }
  }
  const hash=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),
    v=>v.toString(16).padStart(2,'0')).join('')
  async function readback(){
    if(!device||!bank||!packet)throw Error('No uploaded 2048 pair')
    const rows=[]
    let length=0
    for(let z=0;z<2;z++)for(let mipLevel=0;mipLevel<12;mipLevel++){
      const n=2048>>mipLevel,stride=Math.ceil(n*4/256)*256
      rows.push({n,z,mipLevel,stride,offset:length})
      length+=n*stride
    }
    const buffer=device.createBuffer({size:length,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})
    const enc=device.createCommandEncoder()
    for(const {n,z,mipLevel,stride,offset} of rows)
      enc.copyTextureToBuffer({texture:bank,mipLevel,origin:[0,0,z]},
        {buffer,offset,bytesPerRow:stride,rowsPerImage:n},[n,n,1])
    device.queue.submit([enc.finish()])
    await buffer.mapAsync(GPUMapMode.READ)
    const bytes=new Uint8Array(buffer.getMappedRange())
    let i=16
    for(const {n,stride,offset} of rows)for(let y=0;y<n;y++){
      const base=offset+y*stride
      for(let x=0;x<4*n;x++)if(bytes[base+x]!==packet[i++])throw Error('wrong mip byte '+i)
    }
    if(i!==packet.length)throw Error('incomplete GPU upload')
    buffer.unmap();buffer.destroy()
    return {bytes:i-16,sha256:await hash(packet.subarray(16))}
  }
  self.postMessage=(msg,transfer)=>{
    if(msg.type==='ready')install()
    if(msg.type==='frame'){
      msg.qa={empty:!complete.length&&!activeLoads&&!materialRequests.length&&!loading.size&&!decoder,
        generation:loadGeneration,turns:turns.splice(0),active:activeLoads,queued:complete.length}
      if(request?.capture){
        const sensor=new OffscreenCanvas(width,height).getContext('2d',{alpha:false,willReadFrequently:true})
        sensor.drawImage(output,0,0)
        msg.qa.pixels=sensor.getImageData(0,0,width,height).data
      }
    }
    post(msg,transfer)
  }
  self.onmessage=e=>{
    request=e.data
    if(request.op!=='verify')return handle(e)
    const result=proof?readback():Promise.resolve(null)
    result.then(gpu=>{
      const report=JSON.parse(renderer.report())
      post({type:'proof',gpu,stale,digest:g.digest(),device:report.device,detail:report.materialDetail,
            layers:report.materials,failed:[...failed],level:levels?JSON.parse(g.levelStatus()).id:null})
    }).catch(e=>post({type:'error',reason:String(e)}))
  }
}

async function play({build,mode,options}){
  const width=640,height=360,canvas=document.querySelector('canvas')
  canvas.width=width;canvas.height=height
  const surface=canvas.transferControlToOffscreen()
  const worker=new Worker('./app-'+build+'/runtime.mjs',{type:'module'})
  let reject,current,game,sequence=0
  const events=[]
  const exchange=(type,data,transfer=[])=>new Promise((resolve,fail)=>{
    const timer=setTimeout(()=>fail(Error('timeout '+data.op)),20000)
    reject=fail
    current=msg=>{if(msg.type===type){clearTimeout(timer);resolve(msg)}}
    worker.postMessage(data,transfer)
  })
  worker.onerror=e=>reject(Error(e.message))
  worker.onmessage=({data:m})=>{
    if(m.type==='error'||m.type==='skip'||m.type==='notice')reject(Error(m.reason||m.type))
    if(m.type==='world')game=m.game
    if(m.type==='level')events.push(m.phase)
    current(m)
  }
  await exchange('ready',{op:'init',width,height,quality:'standard',scale:1,build,canvas:surface},[surface])
  const camera=options.camera?{...options.camera,jitter:false}:undefined
  const tick=async extra=>{
    await new Promise(requestAnimationFrame)
    return exchange('frame',{op:'frame',sequence:++sequence,width,height,scale:1,speed:0,elapsed:0,camera,
      interface:mode==='interrupt'||options.interface?{model:{phase:'playing',title:game.name,description:game.description,
        teams:game.armies,cameras:[],selected:[],settings:{},display:{profile:'standard',scale:1},caption:'',touch:false},
        viewport:{size:[width,height],pixelRatio:1,safeArea:[0,0,0,0]},timeMs:0,events:[]}:undefined,...extra})
  }
  const shot=async()=>{
    const stop={cut:true,rebuild:true,deferDetail:true}
    await tick(stop)
    const {qa}=await tick({...stop,capture:true})
    return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',qa.pixels)),b=>b.toString(16).padStart(2,'0')).join('')
  }
  for(let i=0;i<10;i++)await tick({deferDetail:true})
  const trace=[],samples=[]
  let previous=performance.now(),swaps=0,quiet=0,advance=false,afterPair=null
  const start=previous
  const levels=mode==='level'
  if(levels)for(let i=1;i<options.switchTick;i++)await tick({speed:1,elapsed:1/60,deferDetail:true})
  while(quiet<6){
    if(performance.now()-start>45000)throw Error('stream timeout')
    const f=await tick(advance?{speed:1,elapsed:1/60,stopAtTick:options.endTick}:{})
    const now=performance.now()
    trace.push({ms:now-start,dt:now-previous,worker:f.worker,tick:f.tick,...f.qa})
    previous=now
    const active=f.qa.turns.find(t=>t.edge===2048&&t.next)
    if(mode==='sliced'&&active&&(!active.offset||active.next>=40*1024*1024))samples.push(await shot())
    if(['full','sliced'].includes(mode)&&f.qa.turns.some(t=>t.edge===2048&&!t.next))afterPair=await shot()
    if(mode==='interrupt'&&swaps<2&&(swaps===0?active?.next>=24*1024*1024:f.qa.empty)){
      await exchange('recovered',{op:'quality',quality:swaps++===0?'compact':'standard'})
      continue
    }
    if(levels&&active?.next>=24*1024*1024)advance=true
    quiet=f.qa.empty&&(!levels||f.tick===options.endTick)?quiet+1:0
  }
  const image=await shot()
  const proof=await exchange('proof',{op:'verify'})
  worker.terminate()
  return {mode,image,samples,afterPair,swaps,events,trace,...proof}
}

const results=[]
try{
  for(const mode of modes){
    const page=await browser.newPage({serviceWorkers:'block'})
    const errors=[]
    page.on('pageerror',e=>errors.push(String(e)))
    page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
    try{
      await page.route('**/runtime.mjs',route=>route.fulfill({contentType:'text/javascript',
        body:runtime+'\n;('+observe.toString()+')('+JSON.stringify(mode)+')\n'}))
      await page.goto(host.url)
      const r=await page.evaluate(play,{build,mode,options})
      const all=r.trace.flatMap(t=>t.turns)
      const big=all.filter(t=>t.edge===2048)
      results.push(r)
      fs.writeFileSync(out,JSON.stringify({build,browser:browser.version(),options,results},null,2)+'\n')
      assert.deepEqual(errors,[])
      assert.deepEqual(r.failed,[])
      assert(r.trace.every(t=>t.active<=2&&t.turns.length<=1))
      assert(r.trace.at(-1).empty&&big.length)
      if(mode==='replace')assert(r.stale===1&&big.at(-1).next>0)
      else assert.equal(big.at(-1).next,0)
      assert.equal(r.detail.banks.find(b=>b.edge===2048).resident,1)
      if(!mode.endsWith('full'))assert(all.every(t=>t.copied<=2*1024*1024))
      if(mode==='sliced'){
        assert.equal(r.stale,3)
        assert(r.samples.length>=2&&r.samples.every(s=>s===r.samples[0]))
      }
      if(mode==='interrupt')assert.equal(r.swaps,2)
      if(mode==='interrupt'||mode==='level'){
        const first=big.filter(t=>t.generation===big[0].generation)
        assert(first.every(t=>t.next>0)&&big.at(-1).generation>first[0].generation)
      }
      const ref=results.find(v=>v.mode==='full')
      if(ref&&(mode==='sliced'||mode==='replace'||mode==='interrupt'&&options.interface)){
        assert.deepEqual(r.gpu,ref.gpu)
        if(mode==='sliced')assert.equal(r.afterPair,ref.afterPair)
        assert.equal(r.image,ref.image)
        assert.equal(r.digest,ref.digest)
      }
      console.log(mode,'2048 turns',big.length,'peak ms',Math.max(...big.map(t=>t.ms)).toFixed(2),
        'bytes',r.gpu?.bytes,'image',r.image.slice(0,12))
    }finally{await page.close()}
  }
}finally{await browser.close();await host.close()}
