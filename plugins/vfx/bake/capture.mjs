// Read a verified take from a local sealed player. Mutation is limited to a private browser instance.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const [sdk,folder,profile='standard']=process.argv.slice(2)
const {fixture}=await import(pathToFileURL(path.resolve(sdk,'tests/runtime/harness.mjs')))
const read=async name=>JSON.parse(await readFile(path.join(folder,name+'.json')))
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const write=(name,data)=>writeFile(path.join(out,name+'.json'),JSON.stringify(data,null,2)+'\n')
const receipt=await read('author'), take=await read('recording'), seal=await read('build-verify')
const commits=await read('commits')
const plans=await Promise.all([24,60].map(f=>read('receipt-'+f)))
const root=path.resolve(folder,'project','dist',receipt.build), client=receipt.client
const out=path.join(folder,'capture-'+profile)
check.ok(['standard','compact'].includes(profile))
await mkdir(out,{recursive:true})
check.equal(seal.build,receipt.build)
check.equal(sha(await readFile(path.join(root,client,'player_bg.wasm'))),receipt.playerSha256)
const [states,other]=await Promise.all(plans.map(p=>read(path.join('project',p.root,'states'))))
check.deepEqual(states,other)
check.equal(states.tickRate,60)
check.equal(states.digests.length,take.ticks+1)
for(const c of commits)check.equal(states.digests[c.tick],c.digest)
const firstTick=121
const cameras=plans[0].sequence.shots.map(s=>({eye:s.tracks.eye,target:s.tracks.target,fov:56}))
const width=512,height=288
const compact=profile==='compact'

await fixture(async page=>{
  const gpu=await page.evaluate(async ({take,cameras,digests})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    const start=()=>{
      g.reset(take.seed,take.seat)
      for(const input of take.inputs) g.command(JSON.stringify(input))
    }
    start()
    const read=async(id,n)=>n?new Uint8Array(await r.extensionData('vfx',id,0,0,n,1)):new Uint8Array()
    const digest=async b=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',b))]
      .map(u=>u.toString(16).padStart(2,'0')).join('')
    const need=(condition,message)=>{if(!condition)throw Error('tick '+g.tick()+' '+message)}
    const sample=async(view,alpha,transfer=false)=>{
      const tick=g.tick(),before=g.digest()
      need(before===digests[tick],'Wasm vs native digest')
      const options={...cameras[view],alpha,scale:1,seconds:(tick-1+alpha)/60,
        cut:true,jitter:false,clearGi:true,rays:32,gi:0,effects:false}
      need(r.draw(g,JSON.stringify(options)),'GPU did not draw')
      const frame=r.frame_number(),b=await read('counters',320)
      const c=new Uint32Array(b.buffer,b.byteOffset,80)
      const [t,f,n,k,candidates,passed]=c
      need(t===tick && f===frame,'stale GPU counters '+t+'/'+f+' on frame '+frame)
      need(n<=2048 && n>=k && k>=candidates && candidates>=passed,'invalid coverage')
      need(!c[15],'unsupported pass')
      const emitters=Array.from({length:16},(_,i)=>c[16+4*i])
      need(emitters.reduce((n,a)=>n+a,0)===n,'emitter count mismatch')
      const [raw,extra,posed]=await Promise.all([
        read('particles',64*n),read('extra',16*n),read('pose',16*n)])
      const packed=new Uint8Array(80*n)
      let maxError=0
      const pose=new Float32Array(posed.buffer,posed.byteOffset,n*4)
      for(let i=0;i<n;i++){
        packed.set(raw.subarray(i*64,i*64+64),i*80)
        packed.set(extra.subarray(i*16,i*16+16),i*80+64)
        const rec=new Float32Array(packed.buffer,80*i,20)
        const bits=new Uint32Array(packed.buffer,80*i,20)
        const a=bits[14] & (1<<28)?1:alpha
        for(let j=0;j<3;j++){
          const expected=rec[16+j]*(1-a)+rec[j]*a
          maxError=Math.max(maxError,Math.abs(pose[i*4+j]-expected))
        }
        need(rec[19]===pose[i*4+3],'rotation mismatch')
      }
      need(maxError<1e-5,'interpolated position mismatch '+maxError)
      need(g.tick()===tick && g.digest()===before,'draw advanced or mutated simulation')
      let bytes
      if(transfer){
        let s=''
        for(let i=0;i<packed.length;i+=16384)s+=String.fromCharCode(...packed.subarray(i,i+16384))
        bytes=btoa(s)
      }
      return {tick,frame,count:n,sha256:await digest(packed),emitters:emitters.slice(0,2),
        candidates:k,centerDepthPassed:passed,projectedQuadPixels:c[12],maxError,bytes}
    }
    globalThis.study={sample,start,hashes:[],need}
    return JSON.parse(r.report()).device
  },{take,cameras,digests:states.digests})
  const rows=[],parts=[]
  let offset=0
  let previous=new Set()
  const births=[0,0],born=createHash('sha256')
  for(let tick=1;tick<=take.ticks;tick++){
    const row=await page.evaluate(async tick=>{
      const {need,hashes,sample}=study
      need(g.advance(1)===tick,'incomplete playback')
      const data=await sample(0,1,true)
      hashes[tick]=data.sha256
      if(tick===89)study.snapshot=g.save()
      return data
    },tick)
    const block=Buffer.from(row.bytes,'base64')
    delete row.bytes
    check.equal(block.length,row.count*80)
    check.equal(sha(block),row.sha256)
    const ids=new Set(),added=[0,0]
    for(let at=0;at<block.length;at+=80){
      const flags=block.readUInt32LE(at+56),id=block.readUInt32LE(at+60)
      const emitter=flags>>>16&255
      check.ok(emitter<2)
      check.ok(!ids.has(id),'duplicate live particle '+id)
      ids.add(id)
      if(!previous.has(id)){
        born.update(JSON.stringify([tick,emitter,id]))
        added[emitter]++
        births[emitter]++
      }
    }
    previous=ids
    parts.push(block)
    rows.push({...row,offset,length:block.length,born:added,state:states.digests[tick]})
    offset+=block.length
    if(tick===1||tick%60===1)console.log(profile,tick,row.emitters,births)
    const commit=commits.find(c=>c.tick===tick)
    if(commit){
      check.equal(commit.extension.channels.particles.used,64*row.count)
      check.equal(commit.extension.channels.extras.used,16*row.count)
    }
    if(tick===241){
      const audited=commits.find(c=>c.tick===242).state.observed
      check.equal(audited.tick,tick)
      check.deepEqual(row.emitters,[110,288])
      check.deepEqual(births,[audited.requested,audited.children])
    }
  }
  const checks=await page.evaluate(async ({plans,firstTick,take})=>{
    const {need,hashes,sample}=study
    need(JSON.parse(g.save()).integrity===take.integrity,'take integrity')
    const run=async(view,time)=>{
      const tick=Math.ceil(time), alpha=1-(tick-time)
      if(g.tick()!==tick)need(g.seek(tick)===tick,'seek '+tick)
      const state=await sample(view,alpha)
      need(state.sha256===hashes[tick],'backward or view-dependent world rows')
      return {time,alpha,view,...state}
    }
    const atEnd=g.tick()
    const backward=await run(0,firstTick)
    const other=await run(1,firstTick)
    g.restore(study.snapshot)
    need(g.tick()===89,'restore failed')
    g.advance(firstTick-g.tick())
    const restored=await sample(0,1)
    need(restored.sha256===hashes[firstTick],'restored state changed')
    g.advance(atEnd-g.tick())
    need(JSON.parse(g.save()).integrity===take.integrity,'restored ledger')
    const scans=[]
    for(const {sequence:seq} of plans){
      const fps=seq.fps[0], rows=[]
      for(let i=0;i<seq.shots.length;i++){
        const shot=seq.shots[i]
        for(let frame=shot.range[0];frame<shot.range[1];frame++){
          const center=shot.startTick+(frame-shot.range[0]+.5)*60/fps
          for(let s=-1;s<=1;s++){
            const time=center+s*seq.shutter/360*60/fps/3
            rows.push({frame,subsample:s,...await run(i,time)})
          }
        }
      }
      scans.push({fps,rows})
    }
    return {backward,other,restored,scans}
  },{plans:plans.map(p=>({sequence:p.sequence})),firstTick,take})
  const all=Buffer.concat(parts)
  const source={build:receipt.build,revision:receipt.revision,seal:seal.manifestSha256,
    plugin:receipt.manifests.vfx,release:receipt.release,player:receipt.playerSha256,
    document:receipt.source.effect,compiled:receipt.source.source.compiled,
    take:take.integrity,simulation:take.simulation,seed:take.seed,tickRate:states.tickRate}
  await writeFile(path.join(out,'cache.bin'),all)
  await write('cache',{format:'vfx.world/1',profile,gpu,source,cameraDependent:false,
    stride:80,tickRate:states.tickRate,rows,births,
    birthSchedule:born.digest('hex'),sha256:sha(all),bytes:all.length})
  await write('checks',checks)
  console.log('verified committed rows and all subframe samples',rows.length,
    checks.scans.map(s=>[s.fps,s.rows.length]),sha(all))
},{root,client,content:client,compact,width,height,scale:1})
