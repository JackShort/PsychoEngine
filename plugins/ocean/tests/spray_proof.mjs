// All measurements come from the installed shader's storage in the public
// browser player. The calibration grid is only for seeing the spray in isolation.
import assert from 'node:assert/strict'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile} from 'node:fs/promises'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=path.resolve(process.argv[2])
const receipt=JSON.parse(await readFile(path.join(folder,'spray.json')))
const {sources,fields,pools,build}=receipt
const client='app-'+build

async function init(){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  globalThis.cam={eye:[8.7,3.2,8.5],target:[3,1.5,1],fov:47,jitter:false,alpha:1,effects:false}
  globalThis.stats=async (which='')=>[...new Uint32Array(
    (await r.extensionData('sprayprobe','sprayStats'+which,0,0,256,1)).buffer)]
  globalThis.drop=async (id,which='')=>[...new Float32Array(
    (await r.extensionData('sprayprobe','sprayDrops'+which,64*(id-1),0,64,1)).buffer)]
  globalThis.run=async (tick,cut=false)=>{
    if(tick>g.tick())g.advance(tick-g.tick())
    await draw({...cam,cut,seconds:g.tick()/60})
    const ex=JSON.parse(r.report()).extensions
    if(ex.tick!==tick||ex.frame!==r.frame_number())throw Error('stale GPU frame')
    return ex
  }
  g.reset(221,0)
  await run(0,true)
  return stats()
}

async function measure({tick,labels,prev}){
  const ex=await run(tick)
  const rows={}
  for(const key of labels)rows[key]=await stats(key)
  const launches=[],moved=[]
  for(let i=0;i<4;i++){
    const index=rows[''][i*16+8]
    if(index)launches.push({source:i,index,p:await drop(index)})
  }
  for(const {index,p} of prev){
    const windy=await drop(index)
    const still=await drop(index,'wind')
    if(windy[11]===p[11]&&still[11]===p[11]&&windy[7]>0&&still[7]>0)
      moved.push({index,p,windy,still})
  }
  const timings=ex.packages[0].passes.filter(p=>
    ['sprayDraw','sprayClear','sprayFlight'].includes(p.name.split('.').at(-1)))
    .map(p=>({name:p.name,...p.timing}))
  return {tick,frame:ex.frame,rows,launches,moved,timings}
}

const group=(all,i)=>all.slice(i*16,i*16+16)
const obj=arr=>Object.fromEntries(fields.map((k,j)=>[k,arr[j]]))
function checkLaunch(tick,{index,source,p}){
  assert(p.every(Number.isFinite))
  assert.equal(p[3],0)
  assert(p[5]>0 && p[7]>0 && p[7]<=1.7)
  assert.equal(p[11],tick)
  assert.equal(p[12],source)
  const start=pools.slice(0,source).reduce((a,b)=>a+b,0)
  assert(index>start && index<=start+pools[source])
  assert.deepEqual(p.slice(0,3),p.slice(8,11))
  const [x,y,z]=p
  const t=tick/60
  const crest=Math.sin(.86*x+2.7*t)
  const predicted=1.2+.52*crest+.13*Math.sin(1.3*z-.9*t)+.074*Math.cos(.45*z+1.6*t)
  const err=Math.abs(predicted-y)
  assert(err<.00003,'release height mismatch '+err)
  if(source===0)assert(crest>.59,'not a breaking face')
  if(source===1)assert(Math.abs(Math.hypot(x-.42,z-5.4)-1.46)<.56)
  if(source===2)assert(x-2*t>2.62 && x-2*t<5.24 && Math.abs(z)<1.45)
  if(source===3)assert(x-2*t< -4.70 && x-2*t> -5.36 && Math.abs(z)<1.4)
  return err
}

async function test(compact){
  const width=compact?640:960,height=compact?360:540
  const profile=compact?'compact':'standard'
  const captures=[],rows=[],errors=[],windErrors=[],positions=sources.map(()=>[])
  const retired=sources.map(()=>({sumMs:0,n:0}))
  let prev=[],repeated=false,restored=false
  await fixture(async page=>{
    const blank=await page.evaluate(init)
    assert(blank.every(x=>x===0))
    // Mix single and skipped ticks. Continue long enough after emission stops
    // to retire even the longest-lived mist parcel.
    const ticks=[1,2,3,6,9,12,15,18,21,24,27,30,33,36,39,42,45,48,
      51,54,57,60,63,66,69,72,73,77,81,85,89,93,97,101,105,109,113,117,121,
      125,129,133,137,141,145,149,153,157,161,165,169,173,177,181]
    for(const tick of ticks){
      const data=await page.evaluate(measure,{tick,labels:['',...sources],prev})
      const {frame,rows:raw,launches,moved,timings}=data
      const counts={}
      for(let i=0;i<4;i++){
        const name=sources[i]
        const s=obj(group(raw[''],i))
        counts[name]=s
        assert.equal(s.bornTotal,s.live+s.expiredTotal+s.returnedTotal)
        assert.equal(s.born>0,s.birthWitness!==0)
        assert.equal(s.live>0,s.liveWitness!==0)
        if(tick>72)assert.equal(s.born,0)
        assert(s.live<=pools[i]/(compact?2:1) && s.mistLive<=s.live)
        retired[i].sumMs+=s.retiredAgeSumMs
        retired[i].n+=s.returned+s.expired
        for(let j=0;j<4;j++){
          const alt=group(raw[sources[j]],i)
          if(i===j)assert(alt.every(x=>x===0),name+' still present when disabled')
          else assert.deepEqual(alt,group(raw[''],i),name+' changed with '+sources[j]+' off')
        }
      }
      for(const birth of launches){
        errors.push(checkLaunch(tick,birth))
        positions[birth.source].push(birth.p[1])
      }
      for(const {windy,still,p} of moved){
        const dt=(tick-p[11])/60
        const drag=p[13]===1?3.8+2.7*(1-p[14]):.19+.49*(1-p[14])
        const dx=-13*(.36+.18*p[14])*(1-Math.exp(-drag*dt))
        const err=Math.abs(windy[4]-still[4]-dx)
        assert(err<.00002 && windy[4]<still[4], 'air drag error '+err)
        windErrors.push(err)
      }
      rows.push({tick,frame,counts,launches,timings})
      prev=launches
      if(tick===36){
        const repeatedStats=await page.evaluate(async()=>{
          globalThis.saved=g.save()
          await run(g.tick(),true)
          return stats()
        })
        assert.deepEqual(repeatedStats,raw[''])
        repeated=true
      }
      if([36,72,105,181].includes(tick)){
        const file=profile+'-'+tick+'.png'
        await page.screenshot({path:path.join(folder,file)})
        captures.push(file)
      }
    }
    const after=await page.evaluate(async()=>{
      g.restore(saved)
      await run(36)
      return stats()
    })
    assert(after.every(x=>x===0))
    restored=true
  },{root:receipt.export,content:client,client,width,height,compact})
  const at=t=>rows.find(row=>row.tick===t).counts
  const summary=sources.map((source,i)=>{
    const active=at(72)[source],firstOff=at(73)[source],last=at(181)[source]
    const span=Math.max(...positions[i])-Math.min(...positions[i])
    assert(span>.2,source+' height did not vary')
    assert(active.mistLive>0 && active.peakRiseMm>0 && active.energyCenti>0)
    assert(active.horizontalTravelMm>0)
    assert(firstOff.live>0 && firstOff.born===0 && firstOff.energyCenti>0)
    assert(last.live===0 && last.energyCenti===0 && last.bornTotal===active.bornTotal)
    assert(last.returnedTotal>0 && last.expiredTotal>0)
    assert.equal(retired[i].n,last.bornTotal)
    return {source,launchSpanM:span,meanLifeMs:retired[i].sumMs/retired[i].n,
      born:last.bornTotal,returned:last.returnedTotal,expired:last.expiredTotal,
      remainingAfterOneTick:firstOff.live,remainingFinal:last.live}
  })
  assert(errors.length>45 && windErrors.length>32)
  const proof={build,profile,width,height,sameTickUnchanged:repeated,restoreCleared:restored,
    checkedLaunches:errors.length,maxVerticalErrorM:Math.max(...errors),
    checkedDrag:windErrors.length,maxDragErrorMps:Math.max(...windErrors),
    maskComparisonFrames:rows.length,summary,captures}
  console.log(JSON.stringify(proof))
  await writeFile(path.join(folder,profile+'.json'),JSON.stringify({...proof,rows},null,2)+'\n')
}
await test(false)
await test(true)
