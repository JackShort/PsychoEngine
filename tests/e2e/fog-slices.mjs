// scripts/with-env node tests/e2e/fog-slices.mjs
// Identical rays at different depth jitters should see the same small bank.
// Run both production passes. Use flat lighting, a clear depth pyramid and
// a mist with no erosion so the analytical column is easy to integrate.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {openGPU} from '../runtime/harness.mjs'

const shader = name => readFileSync(new URL('../../packages/render/shaders/'+name+'.wgsl',import.meta.url),'utf8')
const air = shader('air')
const cells = shader('global').match(/struct AirCell\s*\{[^}]+\}/)[0]
const density = air.slice(air.indexOf('fn air_value('),air.indexOf('fn air_sun_shadow('))
const start = air.search(/fn air_chord\(|\/\/ Temporal view-aligned 3D froxel pipeline/)
const passes = air.slice(start,air.indexOf('fn resolve_medium('))
assert(passes.includes('fn inject_medium(') && passes.includes('fn integrate_medium('))
const code = `
${cells}
struct Frame {
    air:array<AirCell,1>,air_counts:vec4u,air_reach:vec4f,screen:vec4f,
    eye:vec4f,prev_eye:vec4f,lens:vec4f,settings:vec4u,counts:vec4u,
    sun:vec4f,weather:vec4f,storm:vec4f,aerial:vec4f,clip:mat4x4f,previous:mat4x4f
}
@group(0) @binding(0) var<uniform> f:Frame;
@group(0) @binding(1) var interpolate_color:sampler;
fn sat(x:f32)->f32{return clamp(x,0.,1.);}
fn camera_ray(uv:vec2f)->vec3f{return vec3f(0.,0.,1.);}
fn uv_for(c:vec4f)->vec2f{return vec2f(.5);}
fn clip_directed()->bool{return false;}
fn near_along(ray:vec3f)->f32{return 0.;}
fn hash2(v:vec2f)->f32{return fract(v.x/32.);}
fn air_sun_shadow(p:vec3f)->f32{return 1.;}
fn air_sun(p:vec3f)->vec3f{return vec3f(1.);}
fn cloud_shadow(p:vec3f)->f32{return 1.;}
fn sunlight()->vec3f{return vec3f(0.);}
fn haze_shafts()->f32{return 0.;}
fn haze_density(y:f32)->f32{return 0.;}
fn horizon(ray:vec3f)->vec3f{return vec3f(0.);}
fn medium_seen(light:vec3f,share:f32,p:vec3f,d:f32,sky:vec3f)->vec3f{return light;}
fn sky_ambient()->vec3f{return vec3f(1.);}
fn air_lamps(p:vec3f,ray:vec3f,sigma:f32)->vec3f{return vec3f(0.);}
${density}
${passes}`

async function probe({code,cases}) {
    const adapter = await navigator.gpu.requestAdapter({powerPreference:'high-performance'})
    if(!adapter)throw Error('No WebGPU adapter')
    const {vendor,architecture,description} = adapter.info || {}
    const fallback=Boolean(adapter.info?.isFallbackAdapter ?? adapter.isFallbackAdapter)
    const dev = await adapter.requestDevice()
    dev.pushErrorScope('validation')
    const errors = []
    dev.onuncapturederror = e=>errors.push(e.error.message)
    const module = dev.createShaderModule({code})
    const pipeline = entryPoint => dev.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint}})
    const inject = await pipeline('inject_medium'), integrate = await pipeline('integrate_medium')
    const size = [32,1,64], bytes = 256*64
    const tex = () => dev.createTexture({dimension:'3d',size,format:'rgba16float',
        usage:GPUTextureUsage.STORAGE_BINDING|GPUTextureUsage.TEXTURE_BINDING|GPUTextureUsage.COPY_SRC})
    const empty=tex(), first=tex(), second=tex(), result=tex()
    const depth = dev.createTexture({size:[1,1],format:'r16float',usage:GPUTextureUsage.TEXTURE_BINDING})
    const params = dev.createBuffer({size:24*16,usage:GPUBufferUsage.UNIFORM|GPUBufferUsage.COPY_DST})
    const sampler = dev.createSampler({minFilter:'linear',magFilter:'linear'})
    const group = (pipeline,index,bindings) => dev.createBindGroup({
        layout:pipeline.getBindGroupLayout(index),entries:Object.entries(bindings).map(([binding,resource])=>({binding:+binding,resource}))})
    const bind = (dst,src) => group(inject,0,{0:{buffer:params},1:sampler,30:dst.createView(),32:src.createView()})
    const inject0=bind(first,empty), inject1=bind(second,first)
    const behind=group(inject,1,{0:depth.createView()})
    const sum = src=>group(integrate,0,{0:{buffer:params},30:result.createView(),32:src.createView()})
    const sum0=sum(first),sum1=sum(second)
    const output=dev.createBuffer({size:bytes*2,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})
    const rows=[]
    for(const {distance,far,x} of cases) {
        const data=new Float32Array(24*4), u=new Uint32Array(data.buffer)
        data.set([x,0,distance,1,4.8,7,5.9,.115,1,1,1,0])
        u[13]=1 // mist
        u.set([1,0,far,1],16)
        data.set([.08,.08,0,0,32,1,0,0],20)
        data[37]=.2 // jitter enabled
        data[95]=1 // previous clip w
        for(let i=0;i<2;i++){
            data[35]=i*far
            dev.queue.writeBuffer(params,0,data)
            const encoder=dev.createCommandEncoder()
            const write=encoder.beginComputePass()
            write.setPipeline(inject)
            write.setBindGroup(0,i?inject1:inject0)
            write.setBindGroup(1,behind)
            write.dispatchWorkgroups(8,1,16)
            write.end()
            const read=encoder.beginComputePass()
            read.setPipeline(integrate)
            read.setBindGroup(0,i?sum1:sum0)
            read.dispatchWorkgroups(4,1)
            read.end()
            encoder.copyTextureToBuffer({texture:result},{buffer:output,offset:i*bytes,bytesPerRow:256,rowsPerImage:1},size)
            dev.queue.submit([encoder.finish()])
        }
        await output.mapAsync(GPUMapMode.READ)
        const words=new Uint16Array(output.getMappedRange())
        const through=i=>{
            const w=words[i*4+3], exp=w>>10
            return ((exp?1:0)+(w&1023)/1024)*2**(Math.max(1,exp)-15)
        }
        const values=Array.from({length:32},(_,i)=>through(63*32+i))
        let drift=0
        for(let i=0;i<32*64;i++)drift=Math.max(drift,Math.abs(through(i)-through(i+32*64)))
        rows.push({min:Math.min(...values),max:Math.max(...values),drift})
        output.unmap()
    }
    await dev.queue.onSubmittedWorkDone()
    const validation=await dev.popErrorScope()
    if(validation)errors.push(validation.message)
    for(const r of [params,output,first,second,empty,result,depth])r.destroy()
    dev.destroy()
    if(errors.length)throw Error(errors.join('\n'))
    return {vendor,architecture,description,fallback,rows}
}

const cases=[
    {distance:425,far:464,x:0}, {distance:425,far:480,x:0},
    {distance:425,far:464,x:2}, {distance:425,far:480,x:4.4},
    {distance:425,far:464,x:4.81}, {distance:468,far:464,x:0}
]
const browser=await openGPU()
try {
    const page=await browser.newPage()
    await page.route('http://127.0.0.1/**',route=>route.fulfill({contentType:'text/html',body:'<!doctype html>'}))
    await page.goto('http://127.0.0.1/')
    const result=await page.evaluate(probe,{code,cases})
    const {rows}=result
    for(const [i,{distance,far,x}] of cases.entries()){
        let optical=0
        for(let k=0;k<4096;k++){
            const z=distance+5.9*((k+.5)/2048-1)
            if(z>far)continue
            const r2=(x/4.8)**2+((z-distance)/5.9)**2
            const t=Math.max(0,Math.min(1,(r2-.12)/.88))
            optical+=.115*(1-t*t*(3-2*t))*5.9/2048
        }
        const expected=Math.exp(-optical), {min,max,drift}=rows[i]
        const reason=JSON.stringify({...cases[i],expected,min,max,drift})
        assert(max-min<.002 && drift<.003,reason)
        assert(Math.abs(min-expected)<.04,reason)
    }
    console.log(JSON.stringify(result))
} finally {
    await browser.close()
}
