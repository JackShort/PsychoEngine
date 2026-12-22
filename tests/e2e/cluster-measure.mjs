// Measure clustered geometry against the conventional path on one scene.
// For each unpacked app: load every page, then time fixed cameras while the
// simulation runs, and read triangles, page bytes, CPU time and the memory
// estimate. Both apps must come from the same project and revision except
// for the clustered setting. `clustered-flat` is the clustered app with the
// current-depth prepass off, to price occlusion on its own. `--base DIR`
// adds `clustered-base`, the clustered app another run prepared, such as
// the same content with an earlier client.
//
// Runs repeat and alternate which app goes first. Each run reports its own
// medians; the summary gives the median and range across runs per shot.
// Other sessions' browser fixtures, desktop players and GPU tests share the
// adapter. Each run waits for them to finish, notes any that start during
// it, and the summary uses only the runs none overlapped while there are
// any. `--clean N` stops once every app has N such runs; `--repeat` caps
// the attempts.
//
//   node tests/e2e/cluster-measure.mjs target/relief-check [--compact|--mobile] [--frames 240] [--repeat 1] [--size 960x540] [--burst 1]
//   python3 tests/e2e/clustered_geometry.py --out target/crowd-check --crowd 60 --prepare --conventional
//   node tests/e2e/cluster-measure.mjs target/crowd-check
//   python3 tests/e2e/dense_geometry.py --out target/dense-check
//   node tests/e2e/cluster-measure.mjs target/dense-check --shots dense --repeat 3
import {strict as check} from 'node:assert'
import fs from 'node:fs'
import path from 'node:path'
import {execFile} from 'node:child_process'
import {promisify} from 'node:util'
import {fixture} from '../runtime/harness.mjs'

const args=process.argv.slice(2)
const out=path.resolve(args.find(a=>!a.startsWith('--')))
const flag=(name,fallback)=>{const i=args.indexOf('--'+name);return i<0?fallback:args[i+1]}
// Mobile is the Compact path with the mobile tier's smaller budgets.
const mobile=args.includes('--mobile')
const compact=mobile||args.includes('--compact')
const profile=mobile?'mobile':compact?'compact':'standard'
const frames=+flag('frames',240)
const repeat=+flag('repeat',1)
const clean=+flag('clean',repeat)
const [width,height]=flag('size','960x540').split('x').map(Number)
const set=flag('shots','relief')
const burst=+flag('burst',1)
const variants=(flag('variants','clustered,conventional')).split(',')
const apps={clustered:JSON.parse(fs.readFileSync(path.join(out,'state.json'))).app,
  conventional:JSON.parse(fs.readFileSync(path.join(out,'state-conventional.json'))).app}
if(flag('base'))apps['clustered-base']=JSON.parse(fs.readFileSync(path.join(path.resolve(flag('base')),'state.json'))).app
const PASSES=['visibility','shadowNear','shadowFar','indirect','forward','depthHistory','compose','temporal','bloom','present']
const SHOTS={
  relief:{
    near:{eye:[0,2.25,7.5],target:[0,2.25,0],fov:45},
    close:{eye:[-1.2,2.6,2.4],target:[-.4,2.2,0],fov:45},
    far:{eye:[0,2.25,67.5],target:[0,2.25,0],fov:45},
    // Over the relief toward the rows a --crowd build adds behind it.
    wide:{eye:[0,7,14],target:[0,1.5,-12],fov:55},
  },
  // tests/e2e/dense_geometry.py: rows of sheets from z=0 back to z=-42.
  dense:{
    street:{eye:[0,2,8],target:[0,2,-40],fov:45},
    aerial:{eye:[0,32,26],target:[0,0,-21],fov:50},
    edge:{eye:[-44,3,12],target:[10,2,-30],fov:45},
    far:{eye:[0,12,150],target:[0,2,-21],fov:45},
    // Facing away: no copy is in view, so what remains is the fixed cost
    // of cutting every placed node.
    away:{eye:[0,2,8],target:[0,2,60],fov:45},
  },
}
const shots=SHOTS[set]
check(shots,`unknown shot set ${set}`)
const quantile=(s,q)=>s.length?s[Math.min(s.length-1,Math.floor(q*s.length))]:null
const spread=v=>{const s=v.filter(Number.isFinite).sort((a,b)=>a-b);return {p25:quantile(s,.25),p50:quantile(s,.5),p95:quantile(s,.95)}}
const median=v=>spread(v).p50
const bytes=dir=>fs.readdirSync(dir,{withFileTypes:true}).reduce((n,e)=>n+(e.isDirectory()?bytes(path.join(dir,e.name)):fs.statSync(path.join(dir,e.name)).size),0)
const results={profile,set,frames,repeat,burst,viewport:[width,height],
  package:Object.fromEntries(Object.entries(apps).map(([k,app])=>[k,{total:bytes(app),scenery:bytes(path.join(app,'scenery'))}])),
  runs:[],summary:{}}

// Processes of other sessions that draw on the GPU.
// Asks in the background, so a slow answer does not hold up the frames.
const processes=process.platform==='win32'?
  ['powershell',['-NoProfile','-Command','Get-CimInstance Win32_Process | ForEach-Object { "$($_.ProcessId) $($_.ParentProcessId) $($_.CommandLine)" }']]:
  ['ps',['-Ao','pid=,ppid=,command=']]
async function others(){
  const {stdout}=await promisify(execFile)(...processes,{encoding:'utf8',maxBuffer:64e6,windowsHide:true})
  return stdout.replaceAll('\\','/').split('\n').map(l=>l.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)).filter(Boolean)
    .filter(m=>+m[1]!==process.pid&&+m[2]!==process.pid)
    .map(m=>m[3]).filter(c=>/node(?:\.exe)?"?\s+\S*tests\/\S+\.mjs|psychoengine-player|cargo test.*-p (?:player|render)/.test(c)&&!/cluster-measure\.mjs|^(grep|ps)\s/.test(c))
    .map(c=>c.slice(0,120))
}
async function quiet(){
  const sleep=ms=>new Promise(r=>setTimeout(r,ms))
  const until=Date.now()+90e3
  let calm=0
  while(calm<2&&Date.now()<until){calm=(await others()).length?0:calm+1;await sleep(3000)}
}
async function measure(label,run){
  await quiet()
  const seen=new Set()
  const watch=setInterval(()=>others().then(list=>{for(const c of list)seen.add(c)},()=>{}),2000)
  const app=apps[label]??apps.clustered
  const flat=label==='clustered-flat'
  const record={label,run,shots:{}}
  await fixture(async page=>{
    record.device=await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      const report=JSON.parse(r.report())
      return {adapter:report.device,browser:navigator.userAgent,internal:report.internal,tier:report.tier?.name,
        cutIndices:report.tier?.cutIndices,advice:report.geometry?.visuals?.clusterAdvice,
        conventional:meta.visuals?.conventional??{},groups:meta.visuals?.hierarchy?.length??0}
    })
    check.equal(record.device.tier,profile,'the renderer runs the asked-for tier')
    for(const [name,camera] of Object.entries(shots)){
      const row=await page.evaluate(async({camera,frames,flat,burst})=>{
        const c={...camera,jitter:false,...(flat?{clusterDepth:false}:{})}
        await draw({...c,cut:true},1)
        const cpu=[],walls=[]
        const opts=JSON.stringify({scale:1,...c,cut:false,clearGi:false})
        // Moving copies move while the camera holds still. A burst submits
        // several frames per display frame, so the GPU never idles and its
        // clock stays up; each frame still has its own timestamps.
        const step=async(n,keep)=>{for(let i=0;i<n;i+=burst){
          await new Promise(requestAnimationFrame)
          const t=performance.now()
          for(let k=0;k<burst&&i+k<n;k++){
            g.advance(1)
            if(!r.draw(g,opts))throw Error('frame not presented')
            if(keep)cpu.push(Array.from(r.cpu()))
          }
          if(keep)walls.push((performance.now()-t)/burst)
        }}
        await step(60,false)
        r.timings()
        await step(frames,true)
        await step(40,false)
        const report=JSON.parse(r.report())
        const v=report.geometry.visuals
        return {rows:Array.from(r.timings()),cpu,walls,memoryEstimate:report.memoryEstimate,
          triangles:v.triangles,directTriangles:v.directTriangles,draws:v.draws,
          refinement:v.refinement&&{indices:v.refinement.latest.indices,selected:v.refinement.latest.selected,
            occluded:v.refinement.latest.occluded,apexDraws:v.refinement.latest.apexDraws,shedDraws:v.refinement.latest.shedDraws,
            demand:v.refinement.latest.demand,errorScale:v.refinement.errorScale,cpuMs:v.refinement.cpuMs,
            levels:v.refinement.latest.levels,bufferBytes:v.refinement.bufferBytes},
          visualBytes:v.bytes,residentPageBytes:report.geometry.residentPageBytes,rendererBytes:report.geometry.bytes}
      },{camera,frames,flat,burst})
      const rows=Array.from({length:row.rows.length/12},(_,k)=>row.rows.slice(12*k,12*k+12)).filter(t=>Number.isFinite(t[1])&&t[1]>0)
      check(rows.length>frames/2,`${label} ${name}: too few timed frames (${rows.length})`)
      const shot={measured:rows.length,gpuMs:spread(rows.map(t=>t[1])),passMs:{},
        cpuMs:{cast:median(row.cpu.map(c=>c[0])),update:median(row.cpu.map(c=>c[1])),rest:median(row.cpu.map(c=>c[2]))},
        frameMs:spread(row.walls),...row,rows:undefined,cpu:undefined,walls:undefined}
      PASSES.forEach((pass,i)=>{shot.passMs[pass]=spread(rows.map(t=>t[2+i])).p50})
      record.shots[name]=shot
      console.log(`run ${run}`,label.padEnd(15),name.padEnd(7),'gpu p50',shot.gpuMs.p50.toFixed(3),'visibility',shot.passMs.visibility.toFixed(3),
        'prepass',(shot.passMs.depthHistory??NaN).toFixed(3),'forward',shot.passMs.forward.toFixed(3),'update cpu',shot.cpuMs.update.toFixed(3),
        'frame',shot.frameMs.p50.toFixed(2),'triangles',row.triangles,'memory',(row.memoryEstimate/1048576).toFixed(2),'MiB')
    }
  },{root:app,client:'.',content:'.',compact,width,height,options:mobile?{tier:'mobile'}:undefined})
  clearInterval(watch)
  for(const c of await others())seen.add(c)
  record.others=[...seen]
  record.contended=seen.size>0
  if(record.contended)console.log(`run ${run}`,label,'overlapped',record.others.join(' | '))
  results.runs.push(record)
}
const settled=()=>variants.every(label=>results.runs.filter(r=>r.label===label&&!r.contended).length>=clean)
for(let run=0;run<repeat&&!settled();run++){
  // Alternate the order so drift over a session does not favour one app.
  for(const label of run%2?[...variants].reverse():variants)await measure(label,run)
}
for(const label of variants){
  results.summary[label]={}
  for(const name of Object.keys(shots)){
    const all=results.runs.filter(r=>r.label===label)
    const quiet=all.filter(r=>!r.contended)
    const rows=(quiet.length?quiet:all).map(r=>r.shots[name])
    const gpu=rows.map(s=>s.gpuMs.p50)
    // Another client on the GPU stretches whole runs; the lower quartile of
    // each run and the quietest run show how far.
    results.summary[label][name]={gpuMs:median(gpu),gpuRange:[Math.min(...gpu),Math.max(...gpu)],runs:gpu,
      quietRuns:quiet.length,allRuns:all.length,
      gpuP25:median(rows.map(s=>s.gpuMs.p25)),
      frameMs:median(rows.map(s=>s.frameMs.p50)),updateCpuMs:median(rows.map(s=>s.cpuMs.update)),
      cutCpuMs:median(rows.map(s=>s.refinement?.cpuMs??NaN)),
      triangles:median(rows.map(s=>s.triangles)),memory:median(rows.map(s=>s.memoryEstimate)),
      passMs:Object.fromEntries(PASSES.map(p=>[p,median(rows.map(s=>s.passMs[p]))]))}
  }
}
for(const [label,row] of Object.entries(results.summary))for(const [name,s] of Object.entries(row))
  console.log('summary',label.padEnd(15),name.padEnd(7),`quiet ${s.quietRuns}/${s.allRuns}`,'gpu',s.gpuMs.toFixed(2),'p25',s.gpuP25.toFixed(2),'range',s.gpuRange.map(v=>v.toFixed(2)).join('-'),
    'frame',s.frameMs.toFixed(2),'triangles',s.triangles,'memory',(s.memory/1048576).toFixed(1),'MiB')
const file=path.join(out,(profile==='standard'?'':profile+'-')+(set==='relief'?'':set+'-')+'measure.json')
fs.writeFileSync(file,JSON.stringify(results,null,1)+'\n')
console.log('wrote',file)
