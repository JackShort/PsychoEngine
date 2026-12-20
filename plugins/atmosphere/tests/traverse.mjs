// Reproducible fly-through, with a stationary weather sample at tick 14.
// VP8 encoding and container assembly are optional, external delivery steps.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const W=896,H=504,FPS=24,count=144
const hex=v=>Buffer.from(v.toString(16).padStart(Math.ceil(v.toString(16).length/2)*2,'0'),'hex')
const cat=(...args)=>Buffer.concat(args)
function ebml(id,...data){
 const payload=cat(...data)
 let size=1
 while(payload.length>=2**(7*size)-1)size++
 return cat(hex(id),hex(payload.length+2**(size*7)),payload)
}
const num=(id,value)=>ebml(id,hex(value)),str=(id,value)=>ebml(id,Buffer.from(value))
function webm(frames){
 const duration=Buffer.alloc(8)
 duration.writeDoubleBE(1000*frames.length/FPS)
 const head=ebml(0x1a45dfa3,num(0x4286,1),num(0x42f7,1),num(0x42f2,4),num(0x42f3,8),
       str(0x4282,'webm'),num(0x4287,4),num(0x4285,2))
 const info=ebml(0x1549a966,num(0x2ad7b1,1e6),str(0x4d80,'Atmosphere'),str(0x5741,'WebCodecs'),ebml(0x4489,duration))
 const track=ebml(0x1654ae6b,ebml(0xae,num(0xd7,1),num(0x73c5,1),num(0x83,1),str(0x86,'V_VP8'),
       num(0x23e383,Math.round(1e9/FPS)),ebml(0xe0,num(0xb0,W),num(0xba,H))))
 const blocks=frames.map((row,i)=>{
    const bytes=Buffer.alloc(4)
    bytes[0]=129;bytes.writeInt16BE(Math.round(row.time/1000),1);bytes[3]=row.type==='key'?128:0
    assert.equal(row.time,Math.round(i*1e6/FPS))
    return ebml(0xa3,bytes,Buffer.from(row.data,'base64'))
 })
 return cat(head,ebml(0x18538067,info,track,ebml(0x1f43b675,num(0xe7,0),...blocks)))
}
async function clip(folder){
 const record=JSON.parse(await readFile(path.join(folder,'route.json')))
 const fixed=record.observations.find(x=>x.tick===14)
 const light=process.env.MOON?'moon':'sun'
 const sun=light==='moon'?[.33,-.74,-.52]:[-.87,.43,.05]
 const client='app-'+record.build,records=[]
 const dest=path.resolve(process.env.SCAN_ROOT||'scans',record.build,light)
 await mkdir(dest,{recursive:true})
 await fixture(async page=>{
   await page.evaluate(async ({fps,w,h})=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     g.reset(world.game.seed,0)
     g.advance(14)
     window.encoded=[]
     window.encoder=new VideoEncoder({output:c=>{
       const packet=new Uint8Array(c.byteLength)
       c.copyTo(packet)
       let s=''
       for(let i=0;i<packet.length;i+=32768)s+=String.fromCharCode(...packet.subarray(i,i+32768))
       encoded.push({time:c.timestamp,type:c.type,data:btoa(s)})
     },error:e=>{throw e}})
     encoder.configure({codec:'vp8',width:w,height:h,framerate:fps,bitrate:4800000,latencyMode:'realtime'})
     window.submitFrame=async({data,index})=>{
       const bytes=Uint8Array.from(atob(data),x=>x.charCodeAt(0))
       const image=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
       const frame=new VideoFrame(image,{timestamp:Math.round(index*1e6/fps),duration:Math.round(1e6/fps)})
       encoder.encode(frame,{keyFrame:index%fps===0})
       frame.close()
       image.close()
     }
   },{fps:FPS,w:W,h:H})
   for(let i=0;i<count;i++){
     const t=i/(count-1),turn=Math.PI*t
     const eye=[5-10*Math.sin(turn),8+121*t+5*Math.sin(2*turn),128-215*t-17*Math.sin(2*turn)]
     const pitch=.27-.94*t**1.91
     const target=[eye[0]+4*Math.sin(turn),eye[1]+50*Math.sin(pitch),eye[2]-50*Math.cos(pitch)]
     const camera={eye,target,fov:60,sun,strength:3.76}
     const data=await page.evaluate(async({camera,i})=>{
        const digest=g.digest()
        await draw({...camera,seconds:2/60,alpha:1,scale:1,jitter:false,cut:i===0,clearGi:i===0},i===0?6:1)
        if(g.digest()!==digest)throw Error('Camera affected simulation')
        const bytes=await r.extensionData('atmosphere','stormMetrics',191,107,2,2)
        const centre=Array.from(new Float16Array(bytes.buffer,bytes.byteOffset,4))
        const stage=await r.extensionData('atmosphere','stormCache',0,0,80,1)
        const values=Array.from(new Float32Array(stage.buffer,stage.byteOffset,20))
        const cache=values.slice(-2),primary=values.slice(12,16)
        return {camera,digest,centre,cache,primary,frame:r.frame_number(),tick:g.tick()}
     },{camera,i})
     assert.equal(data.tick,14)
     assert.equal(data.digest,fixed.digest)
     assert.equal(data.cache[0],0)
     if(i){
        const axis=records.at(-1).primary.slice(0,3)
        assert.deepEqual(data.primary.slice(0,3),axis)
     }
     if(record.observations.at(-1).tick>=34)assert.equal(data.cache[1],0)
     assert(data.centre.every(Number.isFinite))
     const image=await page.screenshot()
     if(i%FPS===0||i===count-1)await writeFile(path.join(dest,String(i).padStart(3,'0')+'.png'),image)
     await page.evaluate(payload=>submitFrame(payload),{data:image.toString('base64'),index:i})
     records.push({...data,sha256:createHash('sha256').update(image).digest('hex')})
   }
   const bytes=await page.evaluate(async()=>{await encoder.flush();encoder.close();return encoded})
   assert.equal(bytes.length,count)
   const video=webm(bytes)
   await writeFile(path.join(dest,'ascent.webm'),video)
   const review=await page.evaluate(async data=>{
      const raw=Uint8Array.from(atob(data),x=>x.charCodeAt(0))
      const media=document.createElement('video')
      media.muted=true
      media.src=URL.createObjectURL(new Blob([raw],{type:'video/webm'}))
      await new Promise((resolve,reject)=>{
        media.onloadeddata=()=>resolve()
        media.onerror=()=>reject(Error(media.error?.message))
        setTimeout(()=>reject(Error('Review timeout')),8000)
      })
      const result={width:media.videoWidth,height:media.videoHeight,duration:media.duration}
      URL.revokeObjectURL(media.src)
      return result
   },video.toString('base64'))
   assert.equal(review.width,W)
   assert.equal(review.height,H)
   assert(Math.abs(review.duration-count/FPS)<.001)
   assert(new Set(records.map(x=>x.sha256)).size>=count*.95)
   assert(records.at(-1).camera.eye[1]>records[0].camera.eye[1]+20)
   assert(Math.max(...records.map(x=>x.centre[0]))>.5)
   const report={build:record.build,light,relit:records.filter(r=>r.cache[1]).length,fps:FPS,codec:'VP8',review,frames:records}
   await writeFile(path.join(dest,'route.json'),JSON.stringify(report,null,2))
   console.log(light,records.length,review,video.length)
 },{root:path.join(folder,record.build),client,content:client,width:W,height:H})
}
for(const dir of process.argv.slice(2))await clip(path.resolve(dir))
