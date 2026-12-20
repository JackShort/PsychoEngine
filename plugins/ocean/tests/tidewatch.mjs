// Registered, sealed exports only. The public fixture supplies one real Renderer and Game.
import assert from 'node:assert/strict'
import {review} from './tidewatch-review.mjs'
import {sampleContact} from './tidewatch-contact.mjs'
import {createHash} from 'node:crypto'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const [,,folder,choice='both',saveEvery='1']=process.argv
const out=path.resolve(folder),stride=Number(saveEvery)
assert(['standard','compact','both'].includes(choice))
assert(Number.isInteger(stride)&&stride>=1&&stride<=16)
const read=async file=>JSON.parse(await readFile(file))
const write=(file,data)=>writeFile(file,JSON.stringify(data,null,2)+'\n')
const hash=data=>createHash('sha256').update(data).digest('hex')
const trial=await read(path.join(out,'trial.json'))
const {shots,hz,fps}=trial.cameras
const step=hz/fps
assert(Number.isInteger(step)&&step>1)
function spread(values){
  const a=values.filter(Number.isFinite).sort((x,y)=>x-y)
  const p=t=>a[Math.ceil(a.length*t)-1]??null
  return {n:a.length,min:a[0]??null,p50:p(.5),p95:p(.95),max:a.at(-1)??null}
}
function frames(){
  const result=[]
  for(const [view,shot] of shots.entries()){
    const [eye,target,fov]=shot.anchor
    for(let tick=shot.start-1+step;tick<=shot.end;tick+=step){
      const u=(tick-shot.start+1-step)/(shot.end-shot.start+1-step)
      const offset=u*u*(3-2*u)-.5
      const travel=(pos,k)=>pos.map((p,i)=>p+shot.travel[k][i]*offset)
      const camera={eye:travel(eye,0),target:travel(target,1),fov,cut:u===0,
                    seconds:tick/hz,alpha:1,selected:[],scale:1}
      result.push({tick,view,id:shot.id,anchor:shot.anchor,camera})
    }
  }
  return result
}
const trajectory=frames()

// Executed inside the exported scene. Preserve the original crossing's starting seed.
async function setup(commands){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  for(const c of commands)g.command(JSON.stringify(c))
  globalThis.samples=[]
  globalThis.drain=()=>{
    const a=r.timings()
    if(a.length%12)throw Error('Unknown GPU timestamp layout')
    for(let i=0;i<a.length;i+=12)samples.push([...a.subarray(i,i+12)])
  }
  const adapter=await navigator.gpu.requestAdapter({powerPreference:'high-performance'})
  return {seed:JSON.parse(g.status()).seed,arch:adapter.info.architecture,vendor:adapter.info.vendor}
}

async function render({tick,camera,view,anchor,initial}){
  const count=tick-g.tick()
  if(count<2)throw Error('Unexpected game clock')
  g.advance(count-1)
  const prev=JSON.parse(g.ledger()).play.hits
  g.advance(1)
  const ledger=JSON.parse(g.ledger()).play
  const base=JSON.parse(g.game_camera(1))
  if(g.tick()!==tick||ledger.state.view!==view||ledger.state.fixed||
     [...base.eye,...base.target,base.fov].some((v,i)=>Math.abs(v-anchor.flat()[i])>1e-5))throw Error('Shot diverged at '+tick)
  const digest=g.digest()
  await draw(camera,initial?4:1)
  drain()
  const report=JSON.parse(r.report())
  if(report.tick!==tick||report.frame!==r.frame_number()||g.digest()!==digest)
    throw Error('Renderer stamp or simulation changed at '+tick)
  const {translation,rotation}=ledger.poses.packet
  const row={tick,frame:report.frame,digest,translation,rotation,
    eye:report.eye,target:report.target,sun:report.sun,projection:report.matrix,
    memoryBytes:report.memoryEstimate,indirectRays:report.lighting.raysScheduled}
  if(!report.extensions){
    const origins=Array.from({length:8},(_,i)=>ledger.poses['foam'+i].translation[1])
    row.contact={bow:ledger.hits.bow.height,aft:ledger.hits.aft.height,
      measuredTick:tick-1,sourceTick:tick-2,origins,
      priorErrorM:origins.map((y,i)=>y-.085-prev['w'+i].height),
      lagErrorM:origins.map((y,i)=>y-.085-ledger.hits['w'+i].height),
      sternWake:ledger.hits.aft.wake,sternFoam:ledger.hits.aft.foam}
  }else{
    const ex=report.extensions
    if(ex.tick!==tick||ex.frame!==row.frame||ex.packages.length!==1)throw Error('Unexpected GPU extension stamp')
    row.contact={bow:ledger.state.bow,aft:ledger.state.aft,measuredTick:tick-1}
    row.passes=ex.packages[0].passes.map(p=>({name:p.name,executed:p.executed,timing:p.timing}))
  }
  if(initial){
    const {profile,internal,device,extensions}=report
    row.first={profile,internal,device,extensions,graph:JSON.parse(r.frame_graph()).stages.map(s=>s.name)}
  }
  return row
}

async function capture(variant,profile){
  const receipt=await read(path.join(out,variant,'author.json'))
  const {build,native}=trial.variants[variant]
  assert.equal(receipt.build,build)
  const root=receipt.export,client='app-'+build
  const compact=profile==='compact',width=compact?768:1152,height=compact?432:648
  const dir=path.join(out,variant,profile)
  await mkdir(dir)
  const rows=[]
  const report={build,profile,width,height,stride,hz,fps}
  await fixture(async page=>{
    report.browser=page.context().browser().version()
    report.host=await page.evaluate(setup,trial.commands)
    for(const [i,step] of trajectory.entries()){
      const row=await page.evaluate(render,{...step,initial:i===0})
      row.shot=step.id
      if(variant==='ocean'&&(i%10===9||i===0)){
        row.surface=await page.evaluate(sampleContact)
        assert.equal(row.surface.tick,row.tick)
        assert.equal(row.surface.frame,row.frame)
        assert.equal(row.surface.hulls,1)
        assert.equal(row.surface.seed,trial.variants.ocean.phaseSelection.phaseSeed)
        assert.equal(row.surface.enabled,511)
        assert(Math.abs(row.surface.hull[1]-row.translation[1])<1e-5)
        assert.equal(row.surface.hull[3],8)
      }
      if(i===0){
        report.first=row.first
        delete row.first
        assert.equal(report.first.profile,profile)
        assert.deepEqual(report.first.internal,[width,height,width,height])
        assert.equal(Boolean(report.first.extensions),variant==='ocean')
      }
      const checkpoint=native.find(n=>n.tick===row.tick)
      if(checkpoint)assert.equal(row.digest,checkpoint.digest,'native and browser states differ at '+row.tick)
      if(i%stride===0||checkpoint||step.camera.cut){
        row.image=String(i).padStart(3,'0')+'-'+step.id+'.jpg'
        row.sha256=hash(await page.screenshot({path:path.join(dir,row.image),quality:94}))
      }
      rows.push(row)
    }
    report.timestamps=await page.evaluate(async camera=>{
      // GPU batches are delayed. Drain into the same frame-ID domain, excluding these tail draws.
      const last=r.frame_number()
      const tail=(32-last%32)%32
      if(tail)await draw({...camera,cut:false},tail)
      for(let i=0;i<40;i++){
        drain()
        if(samples.some(t=>t[0]===last))break
        await new Promise(requestAnimationFrame)
      }
      return samples.filter(t=>t[0]<=last)
    },trajectory.at(-1).camera)
  },{root,client,content:client,width,height,compact})
  const timings=new Map(report.timestamps.map(t=>[t[0],t]))
  for(const row of rows)row.gpuMs=timings.get(row.frame)?.[1]??null
  report.cost=spread(rows.map(r=>r.gpuMs))
  report.peakEstimatedBytes=Math.max(...rows.map(r=>r.memoryBytes))
  report.cameraSha256=hash(JSON.stringify(rows.map(r=>[r.tick,r.eye,r.target,r.projection,r.sun])))
  report.views={}
  for(const {id} of shots){
    const group=rows.filter(row=>row.shot===id)
    const captured=group.filter(row=>row.image)
    assert(new Set(captured.map(r=>r.sha256)).size>=3,'Insufficient unique frames for '+id)
    report.views[id]={frames:group.length,images:captured.length,gpuMs:spread(group.map(r=>r.gpuMs)),
      bowM:spread(group.map(r=>r.contact.bow)),aftM:spread(group.map(r=>r.contact.aft))}
  }
  if(variant==='control'){
    report.sprayOffsetErrorM=spread(rows.flatMap(r=>r.contact.priorErrorM.map(Math.abs)))
    report.sprayLagM=spread(rows.flatMap(r=>r.contact.lagErrorM.map(Math.abs)))
    assert(report.sprayOffsetErrorM.max<.00001,'Original spray did not use the preceding water query')
  }
  if(variant==='ocean'){
    const surfaces=rows.filter(row=>row.surface).map(row=>row.surface)
    const measured=new Set(rows.map(r=>r.frame))
    const packageInfo=report.first.extensions.packages[0]
    assert.equal(packageInfo.id,'ocean')
    assert.equal(packageInfo.digest,trial.variants.ocean.guestDigest,'Unpinned GPU package')
    for(const stage of ['surfaceDraw','sprayDraw']){
      assert(rows.every(row=>row.passes.some(p=>p.name==='plugin.ocean.'+stage&&p.executed)),
             'No '+stage+' on one or more captured frames')
    }
    report.passCosts={}
    for(const {name} of packageInfo.passes){
      const unique=new Map()
      let executed=0
      for(const row of rows){
        const pass=row.passes.find(p=>p.name===name)
        if(pass.executed)executed++
        const t=pass.timing
        if(t?.unit==='ms'&&measured.has(t.frame)&&Number.isFinite(t.gpu))unique.set(t.frame,t.gpu)
      }
      report.passCosts[name]={executed,gpuMs:spread([...unique.values()])}
    }
    report.birthErrorM={}
    for(const side of ['bow','stern']){
      const samples=surfaces.map(s=>s.spray[side].birth?.errorM)
      const observed=report.birthErrorM[side]=spread(samples)
      assert(observed.n>=3&&observed.max<.01,'Unexpected '+side+' spray origin '+JSON.stringify(observed))
    }
    report.wakeHistory=surfaces.at(-1).astern
    assert(report.wakeHistory[1].propwash>0,'Missing propwash behind transom')
    assert(report.wakeHistory.at(-1).propwash>0,'Missing transported wake 32 m behind transom')
    assert(surfaces[0].astern.at(-1).propwash<report.wakeHistory.at(-1).propwash,
           'Wake did not develop along the route')
  }
  report.rows=rows
  await write(path.join(dir,'capture.json'),report)
  console.log(variant,profile,report.cost,report.cameraSha256)
  return report
}

const results={trajectory,profiles:{},review:'Human review pending'}
for(const profile of choice==='both'?['standard','compact']:[choice]){
  const control=await capture('control',profile)
  const result=results.profiles[profile]={cameraSha256:control.cameraSha256,control:control.cost}
  if(trial.variants.ocean){
    const ocean=await capture('ocean',profile)
    for(const item of ['browser','host','width','height','cameraSha256']){
      assert.deepEqual(ocean[item],control[item],'Unmatched '+item)
    }
    const errors=[],differences=[],waveDifference=[]
    for(const [i,a] of control.rows.entries()){
      const b=ocean.rows[i]
      assert.equal(a.tick,b.tick)
      assert.equal(a.contact.measuredTick,b.contact.measuredTick)
      for(const sensor of ['bow','aft']){
        waveDifference.push(Math.abs(a.contact[sensor]-b.contact[sensor]))
      }
      for(const key of ['translation','rotation']){
        errors.push(...a[key].map((x,j)=>Math.abs(x-b[key][j])))
      }
      if(a.image)differences.push(a.sha256!==b.sha256)
    }
    result.maxPoseError=Math.max(...errors)
    result.surfaceDifferenceM={...spread(waveDifference),
      rms:Math.sqrt(waveDifference.reduce((sum,x)=>sum+x*x,0)/waveDifference.length)}
    assert.equal(result.surfaceDifferenceM.n,2*control.rows.length)
    result.ocean=ocean.cost
    result.changedImages=differences.filter(Boolean).length
    result.pairs=differences.length
    assert(result.maxPoseError<1e-5,'Changed packet path: '+result.maxPoseError)
    assert.equal(result.changedImages,result.pairs,'One or more comparison frames is identical')
    await review(out,control,ocean)
  }
}
await write(path.join(out,'capture-'+choice+'.json'),results)
