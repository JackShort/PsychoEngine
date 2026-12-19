// Decode the player's upload block encoders (BC7, ASTC 4x4, ETC2 RGBA8) on
// this machine's GPU and time them in the shipping Wasm, optionally under
// DevTools CPU throttling. The GPU is the independent decoder: a wrong bit
// layout shows up as a collapsed PSNR or a large single-texel error.
//
//   node tests/texture-compression.mjs [--root=target] [--client=client]
//     [--out=target/texture-compression] [--throttle=1,4,6,20]
//     [--sizes=256,512,1024,2048] [--materials=<folder of N-EDGE.mat tiles>]
//     [--dump=1]
//
// --materials adds real cooked tiles to the synthetic set. --dump writes the
// source texels, the blocks and the GPU's decode of each synthetic image for
// the ignored `hardware_dump_matches_reference_decoders` test in crates/art.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import zlib from 'node:zlib'
import {serve,openGPU,observe} from './harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const root=path.resolve(opts.root??'target')
const client=opts.client??'client'
const out=path.resolve(opts.out??'target/texture-compression')
const rates=(opts.throttle??'1,4,6').split(',').map(Number)
const sizes=(opts.sizes??'256,512,1024,2048').split(',').map(Number)
fs.mkdirSync(out,{recursive:true})

// Hardware PSNR floors in dB against the source, per synthetic image. The
// images, the encoders and block decoding are all deterministic, so these
// sit about 1.5 dB under the value every conformant GPU should report.
const floors={
  bc7:{albedo:50,response:27.5,cutout:49.5,noise:13},
  astc:{albedo:50,response:27.5,cutout:48.5,noise:13},
  etc2:{albedo:45,response:28,cutout:45.5,noise:12.5},
}
// Largest single-channel error allowed on a flat block and on a 2x2 level.
const exact={bc7:{flat:1,tiny:2},astc:{flat:0,tiny:2},etc2:{flat:4,tiny:8}}
const features={bc7:'texture-compression-bc',astc:'texture-compression-astc',etc2:'texture-compression-etc2'}

const server=await serve(root,{fixture:true})
const browser=await openGPU()
const summary={rates,sizes}
try{
  const page=await browser.newPage({viewport:{width:640,height:360}})
  const errors=observe(page)
  await page.goto(server.url)
  summary.browser=browser.version()
  summary.wasm=sizeOf(path.join(root,client,'player_bg.wasm'))

  summary.device=await page.evaluate(async({client,features})=>{
    const player=await import('./'+client+'/player.js')
    await player.default()
    const adapter=await navigator.gpu?.requestAdapter({powerPreference:'high-performance'})
    if(!adapter)throw Error('No WebGPU adapter')
    const available=Object.fromEntries(Object.entries(features).map(([k,f])=>[k,adapter.features.has(f)]))
    const device=await adapter.requestDevice({requiredFeatures:Object.values(features).filter(f=>adapter.features.has(f))})
    const formats={bc7:'bc7-rgba-unorm',astc:'astc-4x4-unorm',etc2:'etc2-rgba8unorm'}
    const module=device.createShaderModule({code:`
      @group(0) @binding(0) var t:texture_2d<f32>;
      @vertex fn v(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
        return vec4f(f32(i32(i&1u)*4-1),f32(i32(i>>1u)*4-1),0.,1.);}
      @fragment fn f(@builtin(position) p:vec4f)->@location(0) vec4f{return textureLoad(t,vec2u(p.xy),0);}`})
    const pipeline=device.createRenderPipeline({layout:'auto',vertex:{module},fragment:{module,targets:[{format:'rgba8unorm'}]}})
    // Upload blocks, let the GPU decode them and read RGBA8 back.
    async function decode(format,blocks,w,h){
      const texture=device.createTexture({size:[w,h],format:formats[format],usage:GPUTextureUsage.TEXTURE_BINDING|GPUTextureUsage.COPY_DST})
      device.queue.writeTexture({texture},blocks,{bytesPerRow:w/4*16,rowsPerImage:h/4},[w,h])
      const target=device.createTexture({size:[w,h],format:'rgba8unorm',usage:GPUTextureUsage.RENDER_ATTACHMENT|GPUTextureUsage.COPY_SRC})
      const pitch=Math.ceil(w*4/256)*256
      const buffer=device.createBuffer({size:pitch*h,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})
      const e=device.createCommandEncoder()
      const pass=e.beginRenderPass({colorAttachments:[{view:target.createView(),loadOp:'clear',storeOp:'store'}]})
      pass.setPipeline(pipeline)
      pass.setBindGroup(0,device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:[{binding:0,resource:texture.createView()}]}))
      pass.draw(3);pass.end()
      e.copyTextureToBuffer({texture:target},{buffer,bytesPerRow:pitch},[w,h])
      device.queue.submit([e.finish()])
      await buffer.mapAsync(GPUMapMode.READ)
      const raw=new Uint8Array(buffer.getMappedRange())
      const pixels=new Uint8Array(w*h*4)
      for(let y=0;y<h;y++)pixels.set(raw.subarray(y*pitch,y*pitch+w*4),y*w*4)
      buffer.unmap();buffer.destroy();texture.destroy();target.destroy()
      return pixels
    }
    function compare(a,b){
      let sq=0,alpha=0,peak=0
      for(let i=0;i<a.length;i++){
        const d=a[i]-b[i]
        sq+=d*d;if(i%4===3)alpha+=d*d
        if(Math.abs(d)>peak)peak=Math.abs(d)
      }
      const db=mse=>mse<1e-12?99:10*Math.log10(65025/mse)
      return {psnr:db(sq/a.length),alphaPsnr:db(alpha/(a.length/4)),peak}
    }
    // Deterministic images: value noise octaves seeded per name.
    function images(n){
      let seed=0x9e3779b9
      const rand=()=>{seed^=seed<<13;seed^=seed>>>17;seed^=seed<<5;return (seed>>>0)/4294967296}
      const field=cells=>{
        const grid=Float32Array.from({length:cells*cells},rand)
        return (x,y)=>{
          const fx=x/n*cells,fy=y/n*cells,x0=Math.floor(fx),y0=Math.floor(fy)
          const tx=fx-x0,ty=fy-y0,at=(i,j)=>grid[(j%cells)*cells+i%cells]
          const sx=tx*tx*(3-2*tx),sy=ty*ty*(3-2*ty)
          return (at(x0,y0)*(1-sx)+at(x0+1,y0)*sx)*(1-sy)+(at(x0,y0+1)*(1-sx)+at(x0+1,y0+1)*sx)*sy
        }
      }
      const fbm=()=>{
        const layers=[4,16,64].map(c=>field(Math.min(c,n)))
        return (x,y)=>layers[0](x,y)*.6+layers[1](x,y)*.28+layers[2](x,y)*.12
      }
      const [tone,hue,height,rough,mask,leaf]=[fbm(),fbm(),fbm(),fbm(),field(Math.min(8,n)),fbm()]
      const make=fill=>{
        const data=new Uint8Array(n*n*4)
        for(let y=0;y<n;y++)for(let x=0;x<n;x++)data.set(fill(x,y).map(v=>Math.max(0,Math.min(255,Math.round(v)))),(y*n+x)*4)
        return data
      }
      return {
        albedo:make((x,y)=>{const t=tone(x,y),h=hue(x,y);return [60+170*t,40+150*t*(.6+.4*h),30+110*h*t,255]}),
        // Tangent normal XY, roughness and a soft-edged metallic mask.
        response:make((x,y)=>{
          const dx=height(x+1,y)-height(x-1+n,y),dy=height(x,y+1)-height(x,y-1+n)
          const m=Math.max(0,Math.min(1,(mask(x,y)-.5)*12+.5))
          return [128+dx*n*6,128+dy*n*6,40+190*rough(x,y),255*m]
        }),
        cutout:make((x,y)=>{const t=tone(x,y);return [30+70*t,90+140*t,20+60*hue(x,y),leaf(x,y)>.47?255:0]}),
        noise:make(()=>[rand()*256,rand()*256,rand()*256,rand()*256]),
      }
    }
    function pyramid(top,n){
      const levels=[[top,n]]
      while(n>1){
        const src=levels.at(-1)[0],m=n/2,next=new Uint8Array(m*m*4)
        for(let y=0;y<m;y++)for(let x=0;x<m;x++)for(let c=0;c<4;c++){
          const i=(2*y*n+2*x)*4+c
          next[(y*m+x)*4+c]=(src[i]+src[i+4]+src[i+n*4]+src[i+n*4+4]+2)>>2
        }
        levels.push([next,m]);n=m
      }
      return levels
    }
    // One full mip chain through the encoder, as an upload does it. The
    // fastest repeat is the least disturbed by other work on the machine.
    function encodeMs(format,levels,repeats=3){
      let best=Infinity
      for(let r=0;r<repeats;r++){
        const start=performance.now()
        for(const [data,n] of levels)player.encode_blocks(format,data,n,n)
        best=Math.min(best,performance.now()-start)
      }
      return best
    }
    Object.assign(window,{player,decode,compare,images,pyramid,encodeMs,available})
    return {vendor:adapter.info.vendor,architecture:adapter.info.architecture,available,cores:navigator.hardwareConcurrency}
  },{client,features})
  console.log('device',summary.device)
  const formats=Object.keys(features).filter(f=>summary.device.available[f])
  assert(formats.length,'This adapter exposes no block compression feature to decode with')

  // 1. Hardware decode of every encoder on the synthetic set.
  summary.quality={}
  for(const format of formats){
    const rows=await page.evaluate(async({format,dump})=>{
      const result={}
      for(const [name,rgba] of Object.entries(images(256))){
        const blocks=player.encode_blocks(format,rgba,256,256)
        const decoded=await decode(format,blocks,256,256)
        result[name]={...compare(rgba,decoded),files:dump?{source:[...rgba],blocks:[...blocks],hardware:[...decoded]}:null}
      }
      // Levels below one block: 2x2 and 1x1 clamp into a 4x4 block.
      const tiny=new Uint8Array([80,90,100,255, 100,110,120,255, 96,106,116,255, 116,126,136,255])
      const block=player.encode_blocks(format,tiny,2,2)
      const back=await decode(format,block,4,4)
      let peak=0
      for(let y=0;y<2;y++)for(let x=0;x<2;x++)for(let c=0;c<4;c++)peak=Math.max(peak,Math.abs(back[(y*4+x)*4+c]-tiny[(y*2+x)*4+c]))
      result.tiny={peak}
      // A flat block: void extent in ASTC, base colours elsewhere.
      const flat=new Uint8Array(64)
      for(let i=0;i<64;i+=4)flat.set([123,45,200,77],i)
      const same=await decode(format,player.encode_blocks(format,flat,4,4),4,4)
      result.flat={peak:Math.max(...same.map((v,i)=>Math.abs(v-flat[i])))}
      return result
    },{format,dump:!!opts.dump})
    for(const [name,row] of Object.entries(rows)){
      if(row.files){
        for(const [kind,bytes] of Object.entries(row.files))fs.writeFileSync(path.join(out,`${format}-${name}.${kind}`),Uint8Array.from(bytes))
      }
      delete row.files
      if(name in exact[format]){
        console.log(format.padEnd(5),name.padEnd(9),'peak',row.peak)
        assert(row.peak<=exact[format][name],`${format} ${name} block is off by ${row.peak} on the GPU`)
      }else{
        console.log(format.padEnd(5),name.padEnd(9),'psnr',row.psnr.toFixed(2),'alpha',row.alphaPsnr.toFixed(2),'peak',row.peak)
        assert(row.psnr>=floors[format][name],`${format} ${name} decoded at ${row.psnr.toFixed(2)} dB on the GPU`)
      }
    }
    summary.quality[format]=rows
  }

  // 2. Optional real tiles: quality on the GPU and per-tile encode time.
  const tiles=opts.materials?fs.readdirSync(opts.materials).filter(f=>/^\d+-\d+\.mat$/.test(f)).sort((a,b)=>parseInt(a)-parseInt(b)||a.localeCompare(b)):[]
  const session=await page.context().newCDPSession(page)
  const throttle=rate=>session.send('Emulation.setCPUThrottlingRate',{rate})
  if(tiles.length){
    summary.tiles={folder:path.resolve(opts.materials),count:tiles.length,quality:{},encode:{}}
    await page.evaluate(()=>{window.tiles=[]})
    for(const name of tiles){
      const bytes=[...fs.readFileSync(path.join(opts.materials,name))]
      await page.evaluate(({name,bytes})=>{
        const packet=player.prepare_tile(Uint8Array.from(bytes))
        const view=new DataView(packet.buffer,packet.byteOffset)
        const edge=view.getUint32(8,true)
        const maps=[[],[]]
        let offset=16
        for(const map of maps)for(let n=edge;n>=1;n/=2){map.push([packet.subarray(offset,offset+n*n*4),n]);offset+=n*n*4}
        window.tiles.push({name,edge,maps})
      },{name,bytes})
    }
    for(const format of formats){
      summary.tiles.quality[format]=await page.evaluate(async format=>{
        const rows=[]
        for(const tile of window.tiles)for(const [k,map] of tile.maps.entries()){
          const [rgba,n]=map[0]
          rows.push({tile:tile.name,map:k?'response':'color',...compare(rgba,await decode(format,player.encode_blocks(format,rgba,n,n),n,n))})
        }
        const of=map=>{const xs=rows.filter(r=>r.map===map).map(r=>r.psnr);return {mean:xs.reduce((a,b)=>a+b,0)/xs.length,min:Math.min(...xs)}}
        return {color:of('color'),response:of('response'),worst:rows.sort((a,b)=>a.psnr-b.psnr).slice(0,3)}
      },format)
      console.log(format.padEnd(5),'real tiles',JSON.stringify(summary.tiles.quality[format]))
    }
    for(const rate of rates){
      await throttle(rate)
      summary.tiles.encode['x'+rate]=await page.evaluate(formats=>{
        const result={}
        for(const format of formats){
          const byEdge={}
          for(const tile of window.tiles){
            const ms=encodeMs(format,tile.maps[0],2)+encodeMs(format,tile.maps[1],2)
            ;(byEdge[tile.edge]??=[]).push(ms)
          }
          result[format]=Object.fromEntries(Object.entries(byEdge).map(([edge,xs])=>{
            xs.sort((a,b)=>a-b)
            return [edge,{tiles:xs.length,medianMs:xs[xs.length>>1],maxMs:xs.at(-1),totalMs:xs.reduce((a,b)=>a+b,0)}]
          }))
        }
        return result
      },formats)
      console.log('real tiles, CPU x'+rate,JSON.stringify(summary.tiles.encode['x'+rate]))
    }
  }

  // 3. Synthetic tile cost by edge: colour plus response pyramid, one tile.
  summary.encode={}
  for(const rate of rates){
    await throttle(rate)
    const table=await page.evaluate(({formats,sizes,rate})=>{
      const result={}
      for(const n of sizes){
        const set=images(n)
        const color=pyramid(set.albedo,n),response=pyramid(set.response,n),cutout=pyramid(set.cutout,n)
        const repeats=rate>6||n>1024?1:3
        result[n]={}
        for(const format of formats){
          result[n][format]={
            tileMs:encodeMs(format,color,repeats)+encodeMs(format,response,repeats),
            cutoutTileMs:encodeMs(format,cutout,repeats)+encodeMs(format,response,repeats),
          }
        }
      }
      return result
    },{formats,sizes,rate})
    summary.encode['x'+rate]=table
    for(const n of sizes)console.log('CPU x'+rate,String(n).padStart(4),formats.map(f=>`${f} ${table[n][f].tileMs.toFixed(1)} ms (cutout ${table[n][f].cutoutTileMs.toFixed(1)})`).join('  '))
  }
  await throttle(1)
  if(errors.length)throw Error(errors.join('\n').slice(0,2048))
}finally{
  await browser.close()
  await server.close()
}
fs.writeFileSync(path.join(out,'summary.json'),JSON.stringify(summary,null,2)+'\n')
console.log('wasm',summary.wasm,'report',path.join(out,'summary.json'))

function sizeOf(file){
  const data=fs.readFileSync(file)
  return {bytes:data.length,brotli:zlib.brotliCompressSync(data,{params:{[zlib.constants.BROTLI_PARAM_QUALITY]:11,[zlib.constants.BROTLI_PARAM_LGWIN]:24}}).length,gzip:zlib.gzipSync(data,{level:9}).length}
}
