// scripts/with-env node tests/e2e/sun_shadow_width.mjs
// Draw a half-plane casting a shadow onto flat ground. Sample the production
// filter at five-millimetre intervals and average 256 rows of its turned disk.
// Doubling the resolution should retain the width in metres, even at a border
// between the near cascade and its detail map.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {openGPU} from '../runtime/harness.mjs'

const read = name => readFileSync(new URL('../../packages/render/shaders/' + name + '.wgsl', import.meta.url), 'utf8')
const common = read('global'), light = read('light'), source = read('sources')
const helpers = common.split('\n').filter(line => /^const TAU |^fn (disk_reach|golden_turn)/.test(line)).join('\n')
const soft = source.slice(source.indexOf('fn soft_share'), source.indexOf('// Hair shades itself'))
const body = light.slice(light.indexOf('const SUN_DETAIL'), light.indexOf('fn sun_pair_sample'))
assert(body.includes('fn sun_soft(') && soft.includes('fn soft_taps('))
const code = `
struct Frame {
  sun_near:mat4x4f,sun_far:mat4x4f,sun_wide:array<mat4x4f,3>,clip:mat4x4f,
  cascade_pitch:vec4f,cascade_depth:vec4f,cascade_mid:vec4f,soft:vec4f,
  lens:vec4f,screen:vec4f,cascade:vec4u,
}
var<private> f:Frame;
@group(0) @binding(0) var sun_pair:texture_depth_2d_array;
@group(0) @binding(1) var sun_distant:texture_depth_2d_array;
@group(0) @binding(2) var oe_shadow_compare:sampler_comparison;
@group(0) @binding(3) var<storage,read_write> out:array<f32>;
@group(0) @binding(4) var<uniform> params:vec4f;

// The functions below are loaded directly and unmodified from the renderer.
${helpers}
${soft}
${body}

@compute @workgroup_size(8,8)
fn probe(@builtin(global_invocation_id) at:vec3u){
   if at.x>=257u || at.y>=256u{return;}
   let side=f32(textureDimensions(sun_pair).x);
   let width=params.x;
   let i=u32(params.y);
   let height=params.z;
   let offline=params.w==1.;
   let ident=mat4x4f(vec4f(1.,0.,0.,0.),vec4f(0.,1.,0.,0.),vec4f(0.,0.,1.,0.),vec4f(0.,0.,0.,1.));
   f.clip=ident;
   f.sun_near=ident;
   f.sun_far=ident;
   f.sun_wide[2]=ident;
   f.cascade_pitch=vec4f(width,148.,384.,1024.)/side;
   f.cascade_depth=vec4f(246.99);
   f.cascade_mid=vec4f(0.);
   f.soft=vec4f(.035,.45,.5,8./side);
   f.lens=vec4f(1000.,0.,0.,0.);
   f.screen=vec4f(1920.,1080.,0.,0.);
   f.cascade=vec4u(4,select(8u,16u,offline),select(12u,24u,offline),1u);
   let x=(f32(at.x)-128.)/200.;
   let y=(f32(at.y)-128.)/200.;
   let uv=vec2f(x,y)/select(width,8.,i==4u)+.5;
   let px=vec2f(at.xy)+.5;
   out[at.y*257u+at.x]=sun_soft(i,vec3f(x,y,0.),uv,.5+height/246.99,vec3f(0.,0.,1.),px,false);
}`

async function sample(code) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter) throw Error('No WebGPU adapter')
    const dev = await adapter.requestDevice(), errors = []
    dev.onuncapturederror = event => errors.push(event.error.message)
    const sampler = dev.createSampler({compare:'less-equal', magFilter:'linear', minFilter:'linear'})
    const pipeline = await dev.createComputePipelineAsync({
        layout:'auto', compute:{module:dev.createShaderModule({code}), entryPoint:'probe'}
    })
    const size = 257 * 256 * 4
    const uniform = dev.createBuffer({size:16, usage:GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST})
    const storage = dev.createBuffer({size, usage:GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC})
    const readback = dev.createBuffer({size, usage:GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ})
    const block = await dev.createRenderPipelineAsync({
        layout:'auto',
        vertex:{module:dev.createShaderModule({code:`
            @vertex fn main(@builtin(vertex_index) v:u32) -> @builtin(position) vec4f {
                let xy=array<vec2f,3>(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3));
                return vec4f(xy[v],.5,1.);
            }`}), entryPoint:'main'},
        depthStencil:{format:'depth32float', depthWriteEnabled:true, depthCompare:'always'}
    })
    const rows = []
    for (const side of [2048,4096]) {
        const tex = dev.createTexture({
            size:[side,side,3], format:'depth32float',
            usage:GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING
        })
        const map = tex.createView({dimension:'2d-array'})
        const setup = dev.createCommandEncoder()
        for (const i of [0,2]) {
            const view = tex.createView({baseArrayLayer:i, arrayLayerCount:1, dimension:'2d'})
            const pass = setup.beginRenderPass({colorAttachments:[], depthStencilAttachment:{
                view, depthLoadOp:'clear', depthClearValue:1, depthStoreOp:'store'
            }})
            pass.setPipeline(block)
            pass.setScissorRect(0,0,side/2,side)
            pass.draw(3)
            pass.end()
        }
        dev.queue.submit([setup.finish()])
        const entries = [map,map,sampler,{buffer:storage},{buffer:uniform}]
        const group = dev.createBindGroup({
            layout:pipeline.getBindGroupLayout(0),
            entries:entries.map((resource,binding) => ({binding,resource}))
        })
        for (const width of [18,28,56]) for (const cascade of [0,4]) {
            for (const gap of [.8,14]) for (const film of [0,1]) {
                dev.queue.writeBuffer(uniform,0,new Float32Array([width,cascade,gap,film]))
                const encoder = dev.createCommandEncoder()
                const pass = encoder.beginComputePass()
                pass.setPipeline(pipeline)
                pass.setBindGroup(0,group)
                pass.dispatchWorkgroups(33,32)
                pass.end()
                encoder.copyBufferToBuffer(storage,0,readback,0,size)
                dev.queue.submit([encoder.finish()])
                await readback.mapAsync(GPUMapMode.READ)
                const pixels = new Float32Array(readback.getMappedRange())
                const line = Array(257).fill(0)
                for (let i=0; i<pixels.length; ++i) line[i%257] += pixels[i]/256
                function crossing(y) {
                    const k = line.findIndex(v => v>=y)
                    if (k<1) throw Error('No edge at ' + y)
                    return (k-1+(y-line[k-1])/(line[k]-line[k-1])-128)*.005
                }
                rows.push({side,width,cascade,gap,film,span:crossing(.9)-crossing(.1)})
                readback.unmap()
            }
        }
        tex.destroy()
    }
    dev.destroy()
    if (errors.length) throw Error(errors.join('\n'))
    return rows
}

const browser = await openGPU()
try {
    const page = await browser.newPage()
    await page.route('http://127.0.0.1/**', route => route.fulfill({contentType:'text/html',body:'<!doctype html>'}))
    await page.goto('http://127.0.0.1/')
    const rows = await page.evaluate(sample, code)
    for (const edge of rows) {
        const {gap,span} = edge
        if (gap < 1) {
            assert(span>0 && span < .09, JSON.stringify(edge))
            continue
        }
        const reference = rows.find(row => row.side===2048 && row.gap===gap && row.width===edge.width &&
                                            row.cascade===0 && row.film===edge.film)
        assert(span>.25 && span<.65 && Math.abs(span-reference.span)<.01, JSON.stringify({edge,reference}))
    }
    console.log(JSON.stringify(rows))
} finally {
    await browser.close()
}
