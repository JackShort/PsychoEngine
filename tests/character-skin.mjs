// Draw an exported character stage with one close-up feature on and off: the
// skin filter, or hair strands over their cards. For each lens: whether it
// ran, what it changed in resolved linear HDR and what the GPU spent on the
// frame and on each pass.
//
//   python3 -B tests/character_stage.py --engine ./pe --out target/stage --export hero=Hero.glb
//   node tests/character-skin.mjs target/stage [--size 1280x720] [--frames 96] [--compact]
//   node tests/character-skin.mjs target/stage --feature strands     (a stage made with --groom)
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from './harness.mjs'

const args=process.argv.slice(2)
const folder=args.find(a=>!a.startsWith('--'))
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
const stage=JSON.parse(await readFile(join(folder,'stage.json')))
check(stage.export,'stage.json holds no export. Run tests/character_stage.py with --export')
const content='app-'+stage.export.build
const [width,height]=flag('size','1280x720').split('x').map(Number)
const frames=+flag('frames',96)
const compact=args.includes('--compact')
const feature=flag('feature','subsurface')
check(['subsurface','strands'].includes(feature),'--feature is subsurface or strands')
const label=feature==='subsurface'?'skin':feature
const output=join(folder,compact?label+'-compact':label)
await mkdir(output,{recursive:true})

// The public timing row: frame, whole GPU span, then these ten passes.
const PASSES=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','compose','temporal','bloom','present']
const first=stage.cast[0].name
const shots=[
  ...(feature==='strands'?['portrait','crown','profile','dialogue']:['cheek','ear','portrait','dialogue']).map(k=>[k,stage.lenses[first][k]]),
  ...Object.entries(stage.play),
  // Open ground with no character in the frame.
  ['empty',{eye:[0,2,200],target:[0,1,260],fov:38}],
]
const variants={on:{},off:{shading:{[feature]:false}}}

const quantile=(sorted,q)=>sorted.length?sorted[Math.min(sorted.length-1,Math.floor(q*sorted.length))]:null
function timing(rows){
  // Rows without a completed batch carry no span.
  const good=rows.filter(r=>Number.isFinite(r[1])&&r[1]>0)
  const column=i=>good.map(r=>r[i]).filter(Number.isFinite).sort((a,b)=>a-b)
  const whole=column(1)
  const out={frames:good.length,gpuMs:{p50:quantile(whole,.5),p95:quantile(whole,.95),p99:quantile(whole,.99)},passMs:{}}
  PASSES.forEach((name,i)=>{out.passMs[name]=quantile(column(2+i),.5)})
  return out
}

const results={stage:{build:stage.export.build,rig:stage.export.rig,cast:stage.cast.map(c=>c.name)},
  resolution:[width,height],profile:compact?'compact':'standard',frames,shots:{}}
await fixture(async page=>{
  results.device=await page.evaluate(async()=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const report=JSON.parse(r.report())
    return {adapter:report.device,browser:navigator.userAgent,internal:report.internal,profile:report.profile}
  })
  for(const [name,camera] of shots){
    const row=await page.evaluate(async({camera,variants,frames})=>{
      const before=g.digest()
      const out={},pixels={}
      for(const [variant,extra] of Object.entries(variants)){
        const c={...camera,seconds:g.tick()/60,...extra}
        await draw({...c,cut:true,clearGi:true},1)
        await draw(c,40)
        r.timings()
        const intervals=await draw(c,frames)
        // Timestamps resolve a batch behind the frames they measure.
        await draw(c,40)
        const rows=Array.from(r.timings())
        const report=JSON.parse(r.report())
        const [w,h]=report.internal.slice(2)
        pixels[variant]=await r.resolvedPixels(0,0,w,h)
        const shading=report.shading
        out[variant]={subsurface:shading.subsurface,strands:shading.strands,transparentMs:shading.refraction.timing.transparentMs??null,
          memoryEstimate:report.memoryEstimate,rows,intervals,
          skinLight:report.allocations?.find(a=>a.id==='skin.scatter')??null}
      }
      // What the filter changed, in resolved linear HDR.
      const [a,b]=[pixels.on,pixels.off]
      let sumA=0,sumB=0,delta=0,peak=0,changed=0
      const lum=(p,i)=>.2126*p[i]+.7152*p[i+1]+.0722*p[i+2]
      for(let i=0;i<a.length;i+=3){
        const [x,y]=[lum(a,i),lum(b,i)]
        const d=Math.abs(a[i]-b[i])+Math.abs(a[i+1]-b[i+1])+Math.abs(a[i+2]-b[i+2])
        sumA+=x;sumB+=y;delta+=d/3;peak=Math.max(peak,d/3)
        if(d/3>.002*Math.max(.05,y))changed++
      }
      const n=a.length/3
      out.change={meanOn:sumA/n,meanOff:sumB/n,energy:sumA/Math.max(1e-9,sumB),meanAbs:delta/n,peak,changedShare:changed/n}
      if(g.digest()!==before)throw Error('Drawing changed the authoritative game')
      return out
    },{camera,variants,frames})
    const record={camera,change:row.change}
    for(const variant of Object.keys(variants)){
      const v=row[variant]
      const span=v.rows.length/12
      const rows=Array.from({length:span},(_,k)=>v.rows.slice(12*k,12*k+12))
      const paced=v.intervals.slice().sort((x,y)=>x-y)
      record[variant]={subsurface:v.subsurface,strands:v.strands,transparentMs:v.transparentMs,memoryEstimate:v.memoryEstimate,skinLight:v.skinLight,
        ...timing(rows),presentMs:{p50:quantile(paced,.5),p95:quantile(paced,.95),p99:quantile(paced,.99)}}
    }
    await page.evaluate(async c=>{await draw({...c,seconds:g.tick()/60,cut:true,clearGi:true},1);await draw({...c,seconds:g.tick()/60},40)},camera)
    await page.screenshot({path:join(output,name+'-on.png')})
    await page.evaluate(async({c,feature})=>{const o={...c,seconds:g.tick()/60,shading:{[feature]:false}};await draw({...o,cut:true,clearGi:true},1);await draw(o,40)},{c:camera,feature})
    await page.screenshot({path:join(output,name+'-off.png')})
    results.shots[name]=record
    const s=record.on[feature]
    if(feature==='strands')console.log(name.padEnd(9),'hair',s.widestPx.toFixed(0).padStart(5),'px  drawn',String(s.drawn).padEnd(5),
      'triangles',String(s.triangles).padStart(7),'gpu on/off',record.on.gpuMs.p50?.toFixed(2),record.off.gpuMs.p50?.toFixed(2),
      'changed',(100*record.change.changedShare).toFixed(1)+'%','energy',record.change.energy.toFixed(4))
    else console.log(name.padEnd(9),'reach',s.reachPx.toFixed(2).padStart(6),'px  drawn',String(s.drawn).padEnd(5),
      'gpu on/off',record.on.gpuMs.p50?.toFixed(2),record.off.gpuMs.p50?.toFixed(2),
      'filter',s.timing?.filterMs?.toFixed(3)??'-','changed',(100*record.change.changedShare).toFixed(1)+'%',
      'energy',record.change.energy.toFixed(4))
  }
},{root:stage.export.path,client:content,content,width,height,compact})

await writeFile(join(output,label+'.json'),JSON.stringify(results,null,1)+'\n')
console.log('wrote',join(output,label+'.json'))

if(feature==='strands'){
  // Strands belong to hair that grew them, near the camera, on the profile
  // that has them. Everything else draws its cards alone.
  const groomed=stage.cast.some(c=>c.groom)
  for(const [name,record] of Object.entries(results.shots)){
    check.equal(record.off.strands.drawn,false,name+': a draw that switches strands off must draw none')
    check.equal(record.on.strands.enabled,!compact)
    if(compact||!groomed)check.equal(record.on.strands.drawn,false,name+': no strands on the compact profile or without groomed hair')
  }
  check.equal(results.shots.empty.change.peak,0,'The strands setting must not change a frame without hair')
  for(const name of Object.keys(stage.play)){
    check.equal(results.shots[name].on.strands.drawn,false,name+': hair at play distance must draw no strands')
    check.equal(results.shots[name].change.peak,0,name+': the strands setting must not change hair at play distance')
  }
  if(!compact&&groomed){
    const near=results.shots.portrait
    check.equal(near.on.strands.drawn,true,'Groomed hair in a portrait must draw strands')
    check(near.on.strands.triangles>0&&near.change.changedShare>.01,'Strands must change the hair in a portrait')
    // Strands add detail to a head of hair. They should not change its weight in the frame.
    check(Math.abs(near.change.energy-1)<.1,'Strands change the frame too much in a portrait: '+near.change.energy)
  }
  console.log('strand checks passed')
  process.exit(0)
}

// The filter belongs to skin that is near, on the profile that has it.
const shot=k=>results.shots[k]
for(const [name,record] of Object.entries(results.shots)){
  check.equal(record.off.subsurface.drawn,false,name+': a draw that switches the filter off must not run it')
  check.equal(record.on.subsurface.enabled,!compact)
  if(compact)check.equal(record.on.subsurface.drawn,false,name+': the compact profile has no skin filter')
}
check.equal(shot('empty').on.subsurface.reachPx,0,'A frame without skin reports no reach')
check.equal(shot('empty').on.subsurface.drawn,false,'A frame without skin must skip the filter')
check.equal(shot('empty').change.peak,0,'The filter setting must not change a frame without skin')
for(const name of Object.keys(stage.play)){
  check.equal(shot(name).on.subsurface.drawn,false,name+': skin at play distance must skip the filter')
  check.equal(shot(name).change.peak,0,name+': the filter setting must not change skin at play distance')
}
const skinned=stage.cast.some(c=>c.materials.some(m=>m.shading?.family==='skin'))
if(!compact)check.equal(shot('cheek').on.subsurface.available,skinned,'A world holds the skin attachment exactly when it holds skin')
if(!compact&&skinned){
  check.equal(shot('cheek').on.subsurface.drawn,true,'Skin in a close-up must run the filter')
  check(shot('cheek').change.changedShare>.02,'The filter must change skin in a close-up')
  // Scattering moves light. It neither adds nor removes any.
  check(Math.abs(shot('cheek').change.energy-1)<.02,'The filter must conserve light: '+shot('cheek').change.energy)
}
console.log('skin filter checks passed')
