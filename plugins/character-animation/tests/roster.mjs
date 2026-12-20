// Compare committed post-physics markers to real WebGPU diagnostic palettes.
// Only private output captures are written. The source project is never opened.
import assert from 'node:assert/strict'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=path.resolve(process.argv[2])
const read=async id=>JSON.parse(await readFile(path.join(root,id+'.json')))
const game=await read('roster'),native=await read('native')
const {placements}=await read('attention')
assert.equal(game.build,native.build)
const pairs=placements.filter(r=>r.kind==='human'&&r.partner).map(row=>({
  rider:row.tag,mount:placements.find(v=>v.entity===row.partner).tag}))
assert.equal(pairs.length,40)
const ordered=Object.keys(native.frames).map(Number)
function setup({pairs,scheduled}){
  g.reset(world.game.seed,255)
  window.measurements=[]
  const units=JSON.parse(g.ledger()).units
  const norm=tag=>Math.hypot(...units[tag-1].p)
  const {rider,mount}=pairs.sort((a,b)=>norm(a.rider)-norm(b.rider))[0]
  window.watch=async(tick,near,subjects)=>{
    const times=[]
    while(g.tick()<tick){
      const start=performance.now()
      const now=g.tick()
      g.advance(1)
      if(g.tick()!==now+1)throw Error('Failed commit at '+now)
      times.push(performance.now()-start)
    }
    if(g.tick()!==tick)throw Error('Unexpected tick '+g.tick())
    if(tick===8)window.saved=g.save()
    const digest=g.digest()
    const pilot=subjects.find(s=>s.tag===rider)
    const [x,y,z]=pilot.solved
    const inv=1/Math.max(Math.hypot(x,z),1)
    const view=near?
      {eye:[x+(2.3*z-2.5*x)*inv,y+.55,z-(2.5*z+2.3*x)*inv],target:[x,y-.72,z],fov:48}:
      {eye:[8,49,62],target:[0,1,0],fov:57}
    const frame={...view,alpha:1,audit:true,jitter:false,seconds:tick/60}
    await draw({...frame,cut:true,clearGi:true},3)
    const first=r.frame_number()+1
    const durations=scheduled?[]:await draw(frame,6)
    const last=r.frame_number()
    const p=scheduled?[]:r.timings(),gpu=[]
    for(let i=0;i<p.length;i+=12){
      window.measurements.push({frame:p[i],ms:p[i+1]})
    }
    const report=JSON.parse(r.report())
    const cast=report.cast
    if(near&&!cast.actors.some(a=>a.tag===rider&&a.status==='submitted'))
      throw Error('Missing selected rider in close view')
    const index=new Map()
    const tags=subjects.map(s=>s.tag).sort((a,b)=>a-b)
    // Page by actual contiguous tag ranges, bounded by the diagnostic row limit.
    const groups=[]
    for(const tag of tags){
      const group=groups.at(-1)
      if(!group||tag-group[0]>=90)groups.push([tag,tag])
      else group[1]=tag
    }
    for(const [low,high] of groups){
      const sample=await r.diagnosticFrame(g,JSON.stringify({low,high,passes:['ids'],overlays:[]}))
      const {pose}=JSON.parse(sample.report)
      if(pose.jointRowsOmitted)throw Error('Truncated diagnostic palette')
      for(const j of pose.joints)index.set(j.tag+'.'+j.node,j.world)
    }
    let peakM=0,moved=0,maxShiftM=0
    for(const item of subjects){
      const joint=index.get(item.tag+'.'+item.node)
      if(!joint)throw Error('Missing marker on actor '+item.tag)
      const error=Math.hypot(...joint.map((v,j)=>v-item.solved[j]))
      const shift=Math.hypot(...joint.map((v,j)=>v-item.incoming[j]))
      peakM=Math.max(peakM,error)
      maxShiftM=Math.max(maxShiftM,shift)
      if(shift>.0001)moved++
    }
    if(g.digest()!==digest)throw Error('A camera or diagnostic operation changed simulation')
    return {tick,digest,near,view,peakM,maxShiftM,moved,rider,mount,markers:subjects.length,
      sampled:index.size,tiers:cast.tiers,people:cast.soldiers,mounts:cast.mounts,
      seatM:cast.seatDriftM,penetrationM:cast.penetrationM,first,last,gpu,
      timingsAvailable:Boolean(gpu.length),advanceMs:times,frameMs:durations}
  }
}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const width=compact?1280:1920,height=compact?720:1080
  const folder=path.join(root,profile)
  await mkdir(folder,{recursive:true})
  const client='app-'+game.build
  await fixture(async page=>{
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
    const selected=native.scheduled?pairs.filter(p=>p.rider===placements.find(r=>r.entity===native.pilot).tag):pairs
    await page.evaluate(setup,{pairs:selected,scheduled:!!native.scheduled})
    const draws=[]
    async function compare(n,near,replay=false){
      const sample=native.frames[n]
      const row=await page.evaluate(args=>window.watch(...args),[n,near,Object.values(sample.actors)])
      assert.equal(row.digest,sample.digest)
      assert.equal(row.people,200)
      assert.equal(row.mounts,40)
      assert.equal(row.markers,240)
      assert.ok(row.sampled>=240)
      assert.ok(row.peakM<.00002,'Palette mismatch '+row.peakM)
      assert.ok(row.seatM<.001,'Seat drift '+row.seatM)
      if(native.scheduled){
        const count=Object.keys(sample.gains).length
        assert.ok(row.moved<=count)
        if(n>=8)assert.ok(row.moved>=Math.min(8,count))
      }else if(n>=8)assert.ok(row.moved>=200)
      if(n===35&&!replay)await page.screenshot({path:path.join(folder,near?'close.png':'overview.png')})
      draws.push({...row,replay})
      console.log(profile,n,near?'rider':'wide',row.moved,row.peakM,row.seatM)
    }
    for(const tick of ordered){
      await compare(tick,[8,9,34,35,56,57].includes(tick))
      if(tick===35)await compare(tick,false)
    }
    await page.evaluate(()=>{g.restore(window.saved)})
    await compare(ordered.at(-1),false,true)
    const all=native.scheduled?[]:await page.evaluate(async({view,until})=>{
      for(let attempt=0;attempt<20;attempt++){
        const p=r.timings()
        for(let i=0;i<p.length;i+=12)window.measurements.push({frame:p[i],ms:p[i+1]})
        if(window.measurements.some(s=>s.frame>=until))break
        await draw({...view,audit:true,alpha:1,jitter:false},4)
      }
      return window.measurements
    },{view:draws.at(-1).view,until:draws.at(-1).last})
    for(const row of draws){
      row.gpu=all.filter(t=>t.frame>=row.first&&t.frame<=row.last)
      row.timingsAvailable=row.gpu.length===6
    }
    const summary={profile,build:game.build,frames:draws.length,
      maxJointM:Math.max(...draws.map(row=>row.peakM)),maxSeatM:Math.max(...draws.map(row=>row.seatM)),
      gpuSamples:draws.reduce((n,row)=>n+row.gpu.length,0),draws}
    await writeFile(path.join(folder,'roster.json'),JSON.stringify(summary,null,2))
  },{root:game.export,client,content:client,width,height,compact})
}
