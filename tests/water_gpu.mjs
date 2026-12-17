// Evaluate the actual compositor's shared water library against Rust samples.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {openGPU,serve} from './harness.mjs'

const source=readFileSync(new URL('../crates/world/src/water/surface.wgsl',import.meta.url),'utf8')
const fixtures=process.argv[2]?JSON.parse(readFileSync(process.argv[2])):[]
const shader=`
struct TestFrame { eye: vec4f, }
@group(0) @binding(1) var<uniform> f:TestFrame;
@group(0) @binding(2) var<storage,read_write> observed:array<vec4f>;
@group(0) @binding(3) var<storage,read> rays:array<vec4f>;
`+source+`
@compute @workgroup_size(1) fn compare(@builtin(global_invocation_id) tid:vec3u){
    let i=tid.x;
    // Check the projected footprint along/across the first wave.
    if i<u32(hydro_records[0].y){
        let w=hydro_records[124u+2u*i];
        let u=normalize(w.xy)*sqrt(.9999);
        let a=vec3f(u.x,-.01,u.y);
        let b=vec3f(-u.y,-.01,u.x);
        let head=vec4f(1.,f32(i),1.,0.);
        let width=.0625/length(w.xy);
        let along=hydro_band(head,vec2f(0.),a,a.y,width);
        let across=hydro_band(head,vec2f(0.),b,b.y,width);
        let exact=hydro_band(head,vec2f(0.),a,a.y,0.);
        let lake=hydro_band(vec4f(2.,head.yzw),vec2f(0.),b,b.y,width);
        let start=arrayLength(&rays)*2u;
        observed[start+2u*i]=vec4f(along.gain.x,across.gain.x,along.variance,exact.gain.x);
        // Grazing ocean reflections broaden even when the geometric wave
        // remains sharp across its crest. Lakes and point samples do not.
        observed[start+2u*i+1u]=vec4f(across.spread,across.variance+across.spread,
                                      exact.spread,lake.spread);
    }
    let o=rays[i*2u];
    let hit=hydro_trace(o.xyz,rays[i*2u+1u].xyz,o.w);
    observed[i*4u]=vec4f(hit.position,f32(hit.kind));
    observed[i*4u+1u]=vec4f(hit.normal,hit.edge);
    observed[i*4u+2u]=vec4f(hit.velocity,hit.distance);
    observed[i*4u+3u]=vec4f(hit.foam,hit.wake,hydro_underwater(),select(0.,1.,hydro_enabled()));
}
`
let browser
const host=await serve(process.cwd(),{fixture:true})
try{
  browser=await openGPU()
  const page=await browser.newPage()
  await page.goto(host.url)
  const batches=await page.evaluate(async({shader,fixtures})=>{
    const adapter=await navigator.gpu?.requestAdapter()
    if(!adapter)throw Error('WebGPU adapter unavailable')
    const device=await adapter.requestDevice()
    const module=device.createShaderModule({code:shader})
    const messages=(await module.getCompilationInfo()).messages
    if(messages.some(m=>m.type==='error'))throw Error(messages.map(m=>m.lineNum+':'+m.linePos+' '+m.message).join('\n'))
    const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'compare'}})
    const results=[]
    for(const batch of fixtures){
      const count=batch.rays.length
      device.pushErrorScope('validation')
      const upload=(words,usage=GPUBufferUsage.STORAGE)=>{
        const data=new Float32Array(words.flat())
        const buffer=device.createBuffer({size:data.byteLength,usage:usage|GPUBufferUsage.COPY_DST})
        device.queue.writeBuffer(buffer,0,data)
        return buffer
      }
      const words=upload(batch.packed)
      const frame=upload(batch.frame,GPUBufferUsage.UNIFORM)
      const rays=upload(batch.rays)
      const size=count*64+batch.packed[0][1]*32
      const output=device.createBuffer({size,usage:GPUBufferUsage.STORAGE|GPUBufferUsage.COPY_SRC})
      const read=device.createBuffer({size,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})
      const group=device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:
        [[27,words],[1,frame],[2,output],[3,rays]].map(([binding,buffer])=>({binding,resource:{buffer}}))})
      const command=device.createCommandEncoder()
      const pass=command.beginComputePass()
      pass.setPipeline(pipeline);pass.setBindGroup(0,group);pass.dispatchWorkgroups(count);pass.end()
      command.copyBufferToBuffer(output,0,read,0,size)
      device.queue.submit([command.finish()])
      const error=await device.popErrorScope()
      if(error)throw Error(error.message)
      await read.mapAsync(GPUMapMode.READ)
      results.push([...new Float32Array(read.getMappedRange())])
      read.unmap()
      for(const b of [words,frame,rays,output,read])b.destroy()
    }
    device.destroy()
    return results
  },{shader,fixtures})
  let compared=0,filtered=0,maxHeightError=0,maxFlowError=0
  for(const [batchIndex,b] of fixtures.entries()){
    assert.equal(b.packed.length,256)
    for(let j=0;j<b.packed[0][1];j++){
      const [kx,kz,amp]=b.packed[124+j*2]
      const along=Math.exp(-(6.25**2)/12),across=Math.exp(-(.0625**2)/12)
      const variance=.5*(1-along**2)*amp**2*(kx*kx+kz*kz)
      const power=.5*amp**2*(kx*kx+kz*kz)
      const expected=[along,across,variance,1,across**2*power,power,0,0]
      const start=b.rays.length*16+j*8
      const measured=batches[batchIndex].slice(start,start+8)
      for(const [k,v] of expected.entries()){
        assert.ok(Math.abs(measured[k]-v)<.0001,
            JSON.stringify({batchIndex,j,k,expected,measured}))
      }
      filtered++
    }
    for(const [i,expected] of b.expected.entries()){
      const actual=batches[batchIndex].slice(i*16,i*16+16)
      for(const [k,value] of expected.entries()){
        if(value==null)continue
        const delta=Math.abs(actual[k]-value)
        const tolerance=k===3||k===15?0:k===7?.005:.0025
        assert.ok(delta<=tolerance,JSON.stringify({batchIndex,i,k,delta,expected,actual,ray:b.rays[i]}))
        if(k===1)maxHeightError=Math.max(maxHeightError,delta)
        if(k>=8&&k<=10)maxFlowError=Math.max(maxFlowError,delta)
      }
      compared++
    }
  }
  console.log(JSON.stringify({compiled:true,batches:fixtures.length,compared,filtered,maxHeightError,maxFlowError}))
}finally{
  await browser?.close()
  await host.close()
}
