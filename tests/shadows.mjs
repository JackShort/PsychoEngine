// Real mesh depth versus shared proxy visibility. The caster intentionally
// has gi:false, so a proxy-only implementation would fail this test.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export
const client='app-'+receipt.build
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const width=compact?640:960,height=compact?360:540
 const output=path.join(folder,profile)
 await mkdir(output,{recursive:true})
 const rows=[]
 await fixture(async(page,errors)=>{
  await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    globalThis.cam={eye:[0,1.5,4],target:[0,1.5,-1],fov:48,jitter:false,alpha:1,scale:1,effects:false}
    globalThis.readCenter=async()=>{
       const [w,h]=JSON.parse(r.report()).internal
       const rgb=await r.linearPixels((w>>1)-12,(h>>1)-12,24,24)
       const sum=[0,0,0]
       for(let i=0;i<rgb.length;i++)sum[i%3]+=rgb[i]/576
       return sum
    }
  })
  for(const [phase,tick] of [['blocked',8],['open',36],['tinted',66],['return',96],['moved',117]]){
    const row=await page.evaluate(async({phase,tick})=>{
       g.advance(tick-g.tick())
       const digest=g.digest()
       const fixed={...cam,seconds:g.tick()/60}
       await draw(fixed,1)
       const first=JSON.parse(r.report()).localShadows
       const firstGraph=JSON.parse(r.frame_graph())
       await draw({...fixed,debug:1})
       const direct=await readCenter()
       await draw(fixed,10)
       const info=JSON.parse(r.report())
       const stable=info.localShadows
       const graph=JSON.parse(r.frame_graph())
       if(g.digest()!==digest)throw Error("shadow renderer mutated world")
       return {phase,tick:g.tick(),digest,first,stable,lights:info.localLights,direct,firstGraph,graph,
             clock:info.device.timestampsAvailable}
    },{phase,tick})
    rows.push(row)
    console.log(profile,phase,row.tick,row.direct,'updated',row.first.updated,'hits',row.stable.cached,'fallback',row.stable.fallback)
    await page.screenshot({path:path.join(output,phase+'.png')})
  }
const timings=await page.evaluate(async()=>{
     g.advance(128-g.tick())
     const samples=new Map()
     for(let i=0;i<74;i++){
        g.advance(1)
        await draw({...cam,seconds:g.tick()/60})
        const m=JSON.parse(r.report()).localShadows
        for(const t of m.timings)samples.set(t.frame+'/'+t.updateIndex,t)
     }
     return [...samples.values()]
  })
  const data={build:receipt.build,profile,rows,timings}
  await writeFile(path.join(output,'shadows.json'),JSON.stringify(data,null,2))
  const [blocked,open,tinted,returned,moved]=rows
  const keyState=info=>info.assignments.find(a=>a.source==='key')?.state
  for(const row of rows){
     check.equal(row.first.requests,13)
     check(row.first.updated<=row.first.updateBudget)
     check.equal(row.stable.cached,compact?6:12)
     check.equal(row.stable.fallback,compact?7:1)
     check.equal(row.stable.updated,0)
     check.equal(keyState(row.stable),'cached')
     check(!row.graph.stages.some(x=>x.name==='localShadows'))
     check(row.graph.stages.find(x=>x.name==='forward').reads.includes('localShadows'))
     check(row.graph.stages.find(x=>x.name==='indirect').reads.includes('localShadows'))
     check.equal(row.stable.resolution,compact?128:256)
     check.equal(row.stable.depthBytes,(compact?6:12)*row.stable.resolution**2*4)
  }
  for(const row of [blocked,open,returned,moved]){
     check.equal(keyState(row.first),'updated',row.phase)
     check(row.firstGraph.stages.some(x=>x.name==='localShadows'))
  }
  check.equal(keyState(tinted.first),'cached')
  check(open.direct[0]>.2&&tinted.direct[2]>.2)
  check(tinted.direct[2]>3*tinted.direct[0])
  check(Math.max(...blocked.direct)<.05*open.direct[0])
  check(Math.max(...returned.direct)<.05*tinted.direct[2])
  if(blocked.clock)check(timings.some(t=>t.gpu>0&&t.frame>0),'No measured depth update')
  check.deepEqual(errors,[])
 },{root,client,content:client,width,height,compact})
 console.log('Local shadow test passed',profile,receipt.build)
}
