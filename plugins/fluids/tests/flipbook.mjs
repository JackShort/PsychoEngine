// Bake a reusable sprite atlas directly from the installed GPU integrator.
// Only its owned volume passes are sampled. The background and spray draw
// are outside this sprite. Refraction remains tied to the recorded view.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import {resolve} from 'node:path'
import {createHash} from 'node:crypto'
const root=resolve(process.argv[2])
const load=async name=>JSON.parse(await readFile(resolve(root,name+'.json')))
const author=await load('author'),spatial=await load('spatial')
assert.equal(spatial.source.build,author.build)
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const client='app-'+author.build
const ticks=Array.from({length:16},(_,i)=>44+i*10)
const reference=await load('samples')
assert(reference.at(-1).tick>=ticks.at(-1))
await fixture(async page=>{
 const result=await page.evaluate(async({ticks,camera})=>{
   await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
   g.reset(world.game.seed,0)
   const width=256,height=144,columns=4,rows=4
   const image=new OffscreenCanvas(width*columns,height*rows)
   const paint=image.getContext('2d',{willReadFrequently:true})
   const plane=async(name,layer)=>{
     const data=new Float32Array(width*height*4)
     for(let y=0;y<height;y+=16){
       const raw=await r.extensionData('fluids',name,0,y+288*layer,width,16)
       const fp=new Float16Array(raw.buffer,raw.byteOffset,raw.byteLength/2)
       data.set(fp,y*width*4)
     }
     return data
   }
   const values=[],frames=[]
   const srgb=x=>x<=.0031308?12.92*x:1.055*Math.pow(x,1/2.4)-.055
   const combine=(a,b,aa)=>a+(1-aa)*b
   for(const [i,t] of ticks.entries()){
     g.advance(t-g.tick())
     if(g.tick()!==t)throw Error('Take ended at '+g.tick())
     const digest=g.digest()
     await draw({...camera,alpha:1,seconds:t/60,cut:true,clearGi:true,jitter:false},3)
     const a=await plane('radiance',0),b=await plane('radiance',1)
     const near=await plane('ranges',0),far=await plane('ranges',1)
     const raw=new Uint8ClampedArray(width*height*4)
     let lit=0
     for(let j=0;j<raw.length;j+=4){
       const x=near[j]<=far[j]?a:b,y=x===a?b:a
       const alpha=combine(x[j+3],y[j+3],x[j+3])
       if(alpha<.5/255)continue
       for(let k=0;k<3;k++){
          const v=combine(x[j+k],y[j+k],x[j+3])/alpha
          raw[j+k]=255*srgb(v/(1+v))
       }
       raw[j+3]=255*alpha
       if(alpha>.04)lit++
     }
     if(g.digest()!==digest)throw Error('Bake changed simulation')
     if(lit<64)throw Error('Empty sprite at '+t)
     const x=i%columns*width,y=Math.floor(i/columns)*height
     paint.putImageData(new ImageData(raw,width,height),x,y)
     values.push(raw)
     frames.push({tick:t,seconds:t/60,digest,x,y,lit})
   }
   const blob=await image.convertToBlob({type:'image/png'})
   const bitmap=await createImageBitmap(blob)
   const replay=new OffscreenCanvas(width,height).getContext('2d',{willReadFrequently:true})
   const error=(a,b)=>{
     let sum=0,count=0
     for(let i=0;i<a.length;i+=4){
       for(let j=0;j<3;j++)sum+=((a[i+j]*a[i+3]-b[i+j]*b[i+3])/65025)**2
       sum+=((a[i+3]-b[i+3])/255)**2
       count+=4
     }
     return Math.sqrt(sum/count)
   }
   for(const [i,f]of frames.entries()){
     replay.clearRect(0,0,width,height)
     replay.drawImage(bitmap,f.x,f.y,width,height,0,0,width,height)
     const restored=replay.getImageData(0,0,width,height).data
     f.error=error(restored,values[i])
   }
   const buffer=new Uint8Array(await blob.arrayBuffer())
   let str=''
   for(let i=0;i<buffer.length;i+=8192)str+=String.fromCharCode(...buffer.slice(i,i+8192))
   return {bytes:btoa(str),frames,width,height,columns,rows,loopError:error(values[0],values.at(-1))}
 },{ticks,camera:author.views[0]})
 const {bytes,...timing}=result
 const png=Buffer.from(bytes,'base64')
 const layout={version:1,source:spatial.source,kind:'presentation',secondsPerFrame:10/60,warmupTicks:ticks[0]-1,
      camera:author.views[0],bounds:author.plan.calls.filter(r=>r.method==='create').map(({args:a})=>({
         center:a.center,size:a.size,orientation:a.rotation??[0,0,0,1],region:a.region,seed:a.seed})),
      image:'volume.png',sha256:createHash('sha256').update(png).digest('hex'),loop:false,
      light:'Baked scene lighting and refraction in the recorded camera. Procedural spray and the opaque scene are excluded.',
      encoding:'RGBA8 sRGB with straight alpha. Tone map scene-linear RGB by c/(1+c).',
      metric:'RMS over premultiplied RGB and alpha in [0,1]. Loop error compares the first and last frames.',
      ...timing}
 const worst=Math.max(...timing.frames.map(f=>f.error))
 assert(worst<.003)
 assert.equal(timing.frames.at(-1).digest,reference.at(-1).digest)
 await writeFile(resolve(root,layout.image),png)
 await writeFile(resolve(root,'volume.json'),JSON.stringify(layout,null,2))
 console.log('Verified',timing.frames.length,'sprites, maximum error',worst,'loop error',layout.loopError)
},{root:author.export,content:client,client,compact:true,width:768,height:432})
