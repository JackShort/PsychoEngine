// GPU time per pass of one export in Chromium, for docs/parity.md.
// Draws several frames per display refresh (--bursts). With one, the display
// paces the frames, the GPU idles between them and lowers its clock. Turns
// shading features off one at a time (--off) and alternates the order.
//
//   node tests/e2e/scene-speed.mjs target/scene-speed/courtyard [--size 1920x1080] [--bursts 1,3,10]
//     [--off ambientOcclusion,softShadows,meshTracing] [--frames 240] [--rounds 2] [--lens JSON]
//
// The export must be under target/. Needs scripts/build.sh. With an NVIDIA
// card it also reports the median GPU clock of each configuration.
import fs from 'node:fs'
import path from 'node:path'
import {spawn} from 'node:child_process'
import {fixture} from '../runtime/harness.mjs'

const args=process.argv.slice(2)
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
const list=name=>flag(name,'').split(',').filter(Boolean)
const root=path.resolve('target')
const PASSES='culling shadowNear shadowFar giUpdate forward pyramid atmosphere reconstruct bloom transfer'.split(' ')
const median=values=>{const s=values.filter(Number.isFinite).sort((a,b)=>a-b);return s.length?+s[s.length>>1].toFixed(2):null}

// `scenes` writes OUT/ID/ID/dist/web/app-HASH.
function unpacked(dir){
  const below=(at,test)=>fs.readdirSync(at).filter(test).map(name=>path.join(at,name))
  if(fs.existsSync(path.join(dir,'scenery.json')))return dir
  const web=fs.existsSync(path.join(dir,'manifest.json'))?dir:
    below(dir,()=>true).map(at=>path.join(at,'dist','web')).find(at=>fs.existsSync(at))
  return below(web,name=>name.startsWith('app-'))[0]
}
const clocks=[]
const smi=spawn('nvidia-smi',['--query-gpu=clocks.gr','--format=csv,noheader,nounits','-lms','100'])
smi.on('error',()=>{})
smi.stdout.on('data',data=>{for(const line of String(data).trim().split('\n'))clocks.push([Date.now(),+line])})

const [width,height]=flag('size','1920x1080').split('x').map(Number)
const options={bursts:(list('bursts').length?list('bursts'):['1','3','10']).map(Number),off:list('off'),
  frames:+flag('frames',240),rounds:+flag('rounds',2),lens:JSON.parse(flag('lens','null'))}
await fixture(async page=>{
  const out=await page.evaluate(async({bursts,off,frames,rounds,lens})=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const e=world.scene.entities.find(e=>e.components.Camera)
    const camera=lens||{eye:e.components.Transform.translation,target:e.components.Camera.target,fov:e.components.Camera.fov??48}
    const measure=async(into,burst,shading)=>{
      const view=JSON.stringify({...camera,scale:1,jitter:true,cut:false,clearGi:false,...(shading?{shading}:{})})
      const start=Date.now()+400
      r.timings()
      for(let i=0;i<frames+66;i+=burst){
        await new Promise(requestAnimationFrame)
        const t=performance.now()
        for(let k=0;k<burst;k++){g.advance(1);if(!r.draw(g,view))throw Error('no frame')}
        into.cpu.push((performance.now()-t)/burst)
        const rows=r.timings()
        if(i>40)for(let q=0;q+11<rows.length;q+=12)into.rows.push(Array.from(rows.slice(q,q+12)))
      }
      into.spans.push([start,Date.now()])
    }
    const runs={}
    const run=name=>runs[name]??={rows:[],cpu:[],spans:[]}
    for(const burst of bursts)await measure(run('burst '+burst),burst)
    const most=Math.max(...bursts),names=off.length?['all on',...off]:[]
    for(let k=0;k<rounds;k++)for(const name of k%2?[...names].reverse():names)
      await measure(run(name),most,name==='all on'?null:{[name]:false})
    const report=JSON.parse(r.report())
    return {runs,internal:report.internal,memory:report.memoryEstimate}
  },options)
  const result={scene:args[0],internal:out.internal.slice(0,2),memoryMiB:Math.round(out.memory/2**20),runs:{}}
  for(const [name,{rows,cpu,spans}] of Object.entries(out.runs))
    result.runs[name]={frames:rows.length,gpuMs:median(rows.map(r=>r[1])),cpuMs:median(cpu),
      coreMHz:median(clocks.filter(([t])=>spans.some(([a,b])=>t>=a&&t<=b)).map(c=>c[1])),
      passes:Object.fromEntries(PASSES.map((pass,i)=>[pass,median(rows.map(r=>r[i+2]))]))}
  console.log('RESULT',JSON.stringify(result))
},{width,height,root,content:path.relative(root,unpacked(path.resolve(args[0]))).replaceAll('\\','/'),client:'client'})
smi.kill()
