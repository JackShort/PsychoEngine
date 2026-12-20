// Compare committed particle rows drawn from the real movie schedule.
// A frame's camera jitter may differ between clocks. The birth ledger cannot.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
import {readFile,writeFile} from 'node:fs/promises'
import {join,resolve} from 'node:path'
import {fixture} from '../../../tests/runtime/harness.mjs'

const [dir]=process.argv.slice(2)
const base=resolve(dir),motion=join(base,'motion')
const json=async path=>JSON.parse(await readFile(path+'.json'))
const auth=await json(join(base,'author')),take=await json(join(motion,'take'))
const plans=await Promise.all([24,60].map(fps=>json(join(motion,'plan-'+fps))))
const [states,second]=await Promise.all(plans.map(plan=>
  json(join(auth.project,plan.root,'states'))))
assert.deepEqual(states,second)
assert.equal(states.digests.length,take.ticks+1)
assert.equal(states.tickRate,60)
for(const plan of plans){
  assert.equal(plan.receiptsMatched,24)
  assert.equal(plan.replay.valid,true)
  assert.equal(plan.verification.valid,true)
}
const client=auth.client
const sha=buffer=>createHash('sha256').update(buffer).digest('hex')
assert.equal(sha(await readFile(join(auth.export,client,'player_bg.wasm'))),auth.playerSha256)
const proof={
  version:1,build:auth.build,effect:auth.source.effect,release:auth.release,
  player:auth.playerSha256,take:take.integrity,verifiedTicks:states.digests.length,
  plans:plans.map(p=>p.plan),profiles:[],images:[]}
const schedules=plans.map(p=>p.exposures.flatMap(e=>e.rows))
for(const compact of [true,false]){
  const width=compact?640:960,height=compact?360:540
  await fixture(async page=>{
    const data=await page.evaluate(async({take,digests,schedules})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(take.seed,take.seat)
      for(const cmd of take.inputs)g.command(JSON.stringify(cmd))
      const require=(ok,msg)=>{if(!ok)throw Error('Tick '+g.tick()+', '+msg)}
      const hash=async bytes=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))]
        .map(b=>b.toString(16).padStart(2,'0')).join('')
      const read=async(name,n)=>new Uint8Array(await r.extensionData('vfx',name,0,0,n,1))
      const drawRows=async camera=>{
        const tick=g.tick()
        require(g.digest()===digests[tick],'native state')
        const opts={scale:1,cut:true,clearGi:true,jitter:false,gi:0,rays:16,...camera}
        require(r.draw(g,JSON.stringify(opts)),'draw failed')
        const frame=r.frame_number()
        const bytes=await read('counters',384)
        const c=new Uint32Array(bytes.buffer,bytes.byteOffset,96)
        const count=c[2]
        require(c[0]===tick&&c[1]===frame,'frame tag')
        require(count>0&&count<=2048&&!c[15],'unexpected count')
        require(c[86]===c[88]+c[89],'light capacity')
        const [raw,old,present]=await Promise.all([
          read('particles',64*count),read('extra',16*count),read('pose',16*count)])
        const positions=new Float32Array(raw.buffer,raw.byteOffset,16*count)
        const bits=new Uint32Array(raw.buffer,raw.byteOffset,16*count)
        const prior=new Float32Array(old.buffer,old.byteOffset,4*count)
        const pose=new Float32Array(present.buffer,present.byteOffset,4*count)
        const births=new Map()
        let error=0
        for(let i=0;i<count;i++){
          const flags=bits[16*i+14]
          const a=flags&(1<<28)?1:camera.alpha
          for(let k=0;k<3;k++){
            const v=prior[4*i+k]*(1-a)+positions[16*i+k]*a
            error=Math.max(error,Math.abs(v-pose[4*i+k]))
          }
          births.set(bits[16*i+15],(flags>>>16)&255)
        }
        require(count===births.size,'duplicate birth id')
        require(error<1e-5,'interpolated position error '+error)
        require(g.digest()===digests[tick],'draw altered replay')
        const together=new Uint8Array(80*count)
        together.set(raw)
        together.set(old,64*count)
        return {tick,frame,count,sha256:await hash(together),error,births,
                mesh:c[80],coarse:c[81],segments:c[83],lights:c[88],candidates:c[3]}
      }
      const ledger=[]
      const births=[]
      let previous=new Map()
      let snapshot
      const initial={...schedules[0][0].camera,alpha:1}
      for(let tick=1;tick<=take.ticks;tick++){
        require(g.advance(1)===tick,'playback ended')
        if(tick===120)snapshot=g.save()
        const row=await drawRows({...initial,seconds:tick/60})
        for(const [id,emitter] of row.births)if(!previous.has(id))births.push([tick,emitter,id])
        previous=row.births
        delete row.births
        ledger.push(row)
      }
      require(JSON.parse(g.save()).integrity===take.integrity,'take integrity')
      const check=async sample=>{
        const {tick,camera,state}=sample
        if(g.tick()!==tick)require(g.seek(tick)===tick,'seek')
        require(state===digests[tick],'film receipt state')
        const row=await drawRows(camera)
        require(row.sha256===ledger[tick-1].sha256,'different particles after seek')
        delete row.births
        return {...row,alpha:camera.alpha}
      }
      const checks=[]
      for(const schedule of schedules){
        const list=[]
        for(const row of schedule)list.push(await check(row))
        checks.push(list)
      }
      g.restore(snapshot)
      require(g.tick()===120,'checkpoint')
      const probe=schedules[0].find(row=>row.tick>190)
      for(let t=121;t<=probe.tick;t++)require(g.advance(1)===t,'restore advance')
      const replay=await check(probe)
      const other=await drawRows({...schedules[1][0].camera,alpha:probe.camera.alpha})
      require(other.sha256===replay.sha256,'camera change')
      delete other.births
      return {device:JSON.parse(r.report()).device,ledger,births,checks,replay,other}
    },{take,digests:states.digests,schedules})
    const birthSchedule=sha(JSON.stringify(data.births))
    const streams=sha(JSON.stringify(data.ledger.map(t=>t.sha256)))
    const error=Math.max(...data.checks.flatMap(list=>list.map(r=>r.error)))
    const name=compact?'compact':'standard'
    if(proof.profiles.length){
      assert.equal(birthSchedule,proof.profiles[0].birthSchedule)
      assert.equal(streams,proof.profiles[0].streams)
    }
    for(let i=0;i<data.checks[0].length;i++){
      const x=data.checks[0][i], y=data.checks[1][i]
      assert.equal(x.tick,y.tick)
      assert.equal(x.sha256,y.sha256)
      assert.ok(Math.abs(x.alpha-y.alpha)<1e-9)
    }
    const stats={name,width,height,device:data.device,birthSchedule,streams,
      ticks:data.ledger.length,births:data.births.length,checks:data.checks.flat().length,
      maxPoseError:error,restoredTick:data.replay.tick}
    proof.profiles.push(stats)
    console.log(stats)
    await writeFile(join(motion,'ledger-'+name+'.json'),JSON.stringify(data))
  },{root:auth.export,client,content:client,width,height,compact})
}
const require=createRequire(import.meta.url)
const {PNG}=require(process.env.NODE_LIB?join(process.env.NODE_LIB,'pngjs'):'pngjs')
for(let i=0;i<plans[0].exposures.length;i++){
  const frames=plans.map(p=>p.exposures[i].frame)
  const [a,b]=await Promise.all(plans.map(async (p,k)=>{
    const name=String(frames[k]).padStart(6,'0')+'.png'
    return PNG.sync.read(await readFile(join(auth.project,p.root,'png',name)))
  }))
  assert.equal(a.width,b.width)
  assert.equal(a.height,b.height)
  const pixels=a.width*a.height
  let sum=0,changed=0
  for(let j=0;j<pixels*4;j+=4){
    let max=0
    for(let k=0;k<3;k++){
      const d=Math.abs(a.data[j+k]-b.data[j+k])
      sum+=d
      max=Math.max(max,d)
    }
    if(max>=8)changed++
  }
  proof.images.push({frames,meanAbsolute8:sum/(pixels*3),changedFraction8:changed/pixels})
}
proof.meanPixelDifference8=proof.images.reduce((s,x)=>s+x.meanAbsolute8,0)/proof.images.length
proof.peakMeanDifference8=Math.max(...proof.images.map(x=>x.meanAbsolute8))
console.log('Mean RGB8 difference',proof.meanPixelDifference8,'worst frame pair',proof.peakMeanDifference8)
await writeFile(join(motion,'proof.json'),JSON.stringify(proof,null,2))
