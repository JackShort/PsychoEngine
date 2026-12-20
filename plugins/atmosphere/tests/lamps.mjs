// Inspect actual WebGPU passes on the exported standalone game. All
// observation variants use the same tick, state, geometry and camera.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import {resolve} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=resolve(process.argv[2]),root=resolve(process.argv[3])
const receipt=JSON.parse(await readFile(resolve(folder,'source.json')))
const alpine=receipt.name==='mountain'
const camera=alpine?{eye:[-3.6,7.32,2.5],target:[-3.15,7.3,-13],fov:57}:
  {eye:[1.83,2.73,.9],target:[-7.2,3.72,1.45],fov:57}
const moon=[.33,-.74,-.52]
const daylight=alpine?[-.45,.61,.36]:[-.87,.43,.05]
const client='app-'+receipt.build
const hash=raw=>createHash('sha256').update(raw).digest('hex')
async function observe({tick,compact,camera,control}){
    if(g.tick()<tick)g.advance(tick-g.tick())
    if(g.tick()!==tick)throw Error(g.status())
    const digest=g.digest()
    const cam={...camera,...control,alpha:1,jitter:false,seconds:tick/60,scale:1}
    await draw({...cam,cut:true,clearGi:true},1)
    await draw(cam,4)
    const info=JSON.parse(r.report()),graph=JSON.parse(r.frame_graph()),ext=info.extensions
    if(ext.frame!==graph.frame||graph.tick!==tick)throw Error('Stale WebGPU frame')
    const read=(name,x,y,width,height=1)=>r.extensionData('atmosphere',name,x,y,width,height)
    const sha=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)))
      .map(x=>x.toString(16).padStart(2,'0')).join('')
    const b=async(name,n)=>sha(await read(name,0,0,n))
    const packets=async name=>{
       const w=compact?192:384,h=compact?108:216
       return [await sha(await read(name,0,h/4,w,4)),await sha(await read(name,0,3*h/4,w,4))]
    }
    const stats=Array.from(new Uint32Array((await read('stormStats',0,0,128)).buffer))
    const receivers=await b('stormReceivers',512),sprites=await b('stormSprites',6144)
    const cloud=await packets('stormMetrics'),mask=await packets('stormMask')
    const raw=(await r.diagnosticHistory(g)).input
    const input=new Float16Array(raw.buffer,raw.byteOffset,raw.byteLength/2)
    const [w,h]=info.internal
    if(input.length!==w*h*4)throw Error('Unexpected diagnostic dimensions '+[w,h,input.length])
    const linear={}
    // Surface and sky vary in coverage. These are spatial averages only.
    for(const [tag,from,to] of [['all',0,h],['upper',0,Math.floor(h*.43)],['lower',Math.floor(h*.65),h]]){
       const rgb=[0,0,0]
       for(let i=4*w*from;i<4*w*to;i+=4){
          rgb[0]+=input[i];rgb[1]+=input[i+1];rgb[2]+=input[i+2]
       }
       linear[tag]=rgb.map(x=>x/(w*(to-from)))
       if(!linear[tag].every(Number.isFinite))throw Error('Nonfinite linear color')
    }
    const names=['stormResolve','stormDraw']
    const passes=ext.packages.find(x=>x.id==='atmosphere').passes.filter(x=>names.includes((x.id??x.name).split('.').pop()))
    const stages=graph.stages.filter(x=>names.some(k=>x.name==='plugin.atmosphere.'+k))
    if(g.digest()!==digest)throw Error('Light change advanced simulation')
    return {tick,digest,frame:graph.frame,camera,control,stats,receivers,sprites,cloud,mask,linear,
        passes,stages,lights:ext.lighting||null,profile:info.profile,memory:info.memoryEstimate,
        atmosphere:info.atmosphere?.optics,device:info.device}
}
for(const compact of [false,true]){
  const dir=resolve(folder,compact?'compact':'standard')
  await mkdir(dir,{recursive:true})
  const width=compact?704:1024,height=width*9/16
  const result={build:receipt.build,archive:receipt.archive,dimensions:[width,height],frames:{}}
  await fixture(async(page,errors)=>{
    result.browser=page.context().browser().version()
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
    const reference=receipt.samples.at(-1)
    for(const [key,control] of [['lamps',{sun:moon}],['unlit',{sun:moon,lights:[]}],
        ['day',{sun:daylight}],['restored',{sun:moon}]]){
      const row=await page.evaluate(observe,{tick:reference.tick,compact,camera,control})
      assert.equal(row.digest,reference.digest)
      assert.equal(row.stages.length,2)
      if(receipt.variant==='current'){
        assert.equal(row.passes.length,2)
        assert(row.passes.every(p=>p.executed&&p.lighting?.directional&&p.lighting?.local))
        assert.equal(row.lights.bytes,1200)
        assert.equal(row.lights.sunFilterTaps,compact?1:4)
        if(key==='unlit')assert.equal(row.lights.localSources,0)
        else assert(row.lights.localSources>0)
        for(const stage of row.stages){
          assert(stage.reads.includes('shadowNear')&&stage.reads.includes('shadowFar'))
          assert(stage.bufferGroups.includes('plugin.lighting'))
        }
      }
      const image=await page.screenshot()
      row.sha256=hash(image)
      if(key!=='restored')await writeFile(resolve(dir,key+'.png'),image)
      result.frames[key]=row
      console.log(receipt.name,receipt.variant,row.profile,key,row.lights?.localSources,row.linear.lower)
    }
    const f=result.frames
    assert.notEqual(f.lamps.sha256,f.unlit.sha256)
    assert.deepEqual(errors,[])
    const repeat=['digest','cloud','mask','receivers','sprites','stats']
    for(const k of repeat)assert.deepEqual(f.lamps[k],f.restored[k],k)
    result.repeatedImage=f.lamps.sha256===f.restored.sha256
    result.errors=errors
    await writeFile(resolve(dir,'observed.json'),JSON.stringify(result,null,2)+'\n')
  },{root,client,content:client,width,height,compact})
}
