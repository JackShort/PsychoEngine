// The same slot is sampled on adjacent committed ticks. Restrict numerical
// observations to the inner 9 m of the periodic drop volume, away from wrap.
import {resolve} from 'node:path'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=resolve(process.argv[2])
const baseline=process.argv.includes('--baseline')
const series=process.argv.includes('--series')
const trial=JSON.parse(await readFile(resolve(root,'travel.json')))
const client='app-'+trial.build
const camera={eye:[2.8,8.1,5.52],target:[-3,8.35,-5.1],fov:57}
const classes=['rain','snow','hail']
const q=(v,x)=>[...v].sort((a,b)=>a-b)[Math.floor(x*(v.length-1))]
const sha=x=>createHash('sha256').update(x).digest('hex')
function compare(a,b,tick,velocity=tick<243?7:-7){
 const rates=(tick>=247?[7,3.8,9]:[10,2,13])
 return classes.map((kind,i)=>{
   const x=[],delta=[],err=[]
   const dx=velocity*[.7,1,.31][i]/60
   const dy=-rates[i]/60
   for(let k=i;k<a.length;k+=3){
     const p=a[k],r=b[k]
     if(!p||!r)continue
     const du=r[0]-p[0],dv=r[1]-p[1],dw=r[2]-p[2]
     delta.push(Math.hypot(du,dv,dw))
     x.push(du)
     err.push(Math.hypot(du-dx,dv-dy,dw))
   }
   assert(x.length>=20,[kind,tick,x.length].join(' '))
   const row={kind,count:x.length,medianX:q(x,.5),max:q(delta,1),p95:q(delta,.95),
      p95Error:q(err,.95),maxError:q(err,1),expectedX:dx,expectedY:dy}
   if(!baseline){
      assert(row.maxError<.04,JSON.stringify({tick,...row}))
      assert(Math.abs(row.medianX-dx)<.006,JSON.stringify({tick,...row}))
   }
   return row
 })
}
function compareRotation(a,b,tick) {
 const tangent=[],step=[]
 for(let i=0;i<a.length;i++){
    const p=a[i],r=b[i]
    if(!p||!r)continue
    const x=p[0],z=p[2]-39,dx=r[0]-p[0],dz=r[2]-p[2]
    step.push(Math.hypot(dx,dz,r[1]-p[1]))
    tangent.push((z*dx-x*dz)/Math.max(.0001,Math.hypot(x,z)))
 }
 assert(step.length>=40)
 const result={count:step.length,p95:q(step,.95),max:q(step,1),medianTangent:q(tangent,.5)}
 if(!baseline){
    assert(result.max<.23,JSON.stringify({tick,...result}))
    assert((tick<243?1:-1)*result.medianTangent>.009,JSON.stringify({tick,...result}))
 }
 return result
}
async function setup(){
 await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
 g.reset(world.game.seed,0)
 const read=(name,x,w)=>r.extensionData('atmosphere',name,x,0,w,1)
 window.observeDrops=async({tick,camera,seek=false,extra=false})=>{
    if(seek)g.seek(tick)
    if(tick>g.tick())g.advance(tick-g.tick())
    if(g.tick()!==tick)throw Error(g.status())
    const digest=g.digest(),play=JSON.parse(g.ledger()).play
    if(extra)await draw({...camera,eye:[10,10,-10],seconds:55,cut:true,alpha:1},2)
    await draw({...camera,alpha:1,seconds:tick/60,cut:true,clearGi:true,jitter:false},extra?4:1)
    const report=JSON.parse(r.report())
    const rows=[],opacity=[0,0,0]
    for(let i=0;i<96;i++){
       const n=128*48
       const bytes=await read('stormSprites',n*i,n)
       const values=new Float32Array(bytes.buffer,bytes.byteOffset,n/4)
       for(let k=0;k<values.length;k+=12){
          const [x,y,z]=values.slice(k,k+3)
          const distance=Math.hypot(x-camera.eye[0],y-camera.eye[1],z-camera.eye[2])
          opacity[rows.length%3]+=values[k+9]
          rows.push(distance<9&&values[k+9]>.015?[x,y,z]:null)
       }
    }
    const packet=await read('storm',0,4096)
    const storm=new Float32Array(packet.buffer,packet.byteOffset,1024)
    const spin=[]
    for(let i=0;i<storm[8];i++){
       if(storm[100+i*52]!==3)continue
       for(let j=0;j<2;j++){
          const data=await read('stormSprites',48*(14336+256*i+128*j),6144)
          const a=new Float32Array(data.buffer,data.byteOffset,1536)
          for(let k=0;k<1536;k+=12)spin.push(a[k+9]>.012?[a[k],a[k+1],a[k+2]]:null)
       }
    }
    if(g.digest()!==digest)throw Error('Readback mutated the simulation')
    return {rows,spin,opacity,digest,state:play.state,frame:report.frame,device:report.device}
 }
}
const evidence={slots:12288,radiusM:9,minOpacity:.015,release:trial.release,build:trial.build,sdk:trial.sdk,baseline,profiles:{}}
const full=new Map()
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const location=resolve(root,profile)
 await mkdir(location,{recursive:true})
 const rows=[],history=new Map()
 await fixture(async page=>{
   await page.evaluate(setup)
   let prev,oldSpin,older
   for(let tick=238;tick<=273;tick++){
     const value=await page.evaluate(args=>observeDrops(args),{tick,camera})
     const target=trial.rows.find(r=>r.tick===tick)
     if(target)assert.equal(value.digest,target.digest)
     const positions=sha(JSON.stringify([value.rows,value.spin]))
     history.set(tick,{positions,digest:value.digest})
     const row={tick,frame:value.frame,digest:value.digest,positions,native:!!target,
       visible:value.rows.filter(Boolean).length,opacity:value.opacity}
     if(series&&((tick>=240&&tick<=249)||(tick>=258&&tick<=269))){
       const file='sample-'+tick+'.jpg'
       row.image={file,sha256:sha(await page.screenshot({path:resolve(location,file),type:'jpeg',quality:92}))}
     }
     if(tick<=254){
       if(!compact)full.set(tick,value.rows)
       else{
         let both=0
         for(const [i,p] of value.rows.entries()){
           if(!p||!full.get(tick)[i])continue
           assert.deepEqual(p,full.get(tick)[i])
           both++
         }
         assert(both>60)
         row.matchedSlots=both
       }
       if(prev){
         row.samples=compare(prev,value.rows,tick)
         row.tracer=compareRotation(oldSpin,value.spin,tick)
       }
       if([242,243,247,251].includes(tick)){
         row.screen=sha(await page.screenshot({path:resolve(location,'T'+tick+'.png')}))
         const angle=await page.evaluate(async tick=>{
            const digest=g.digest()
            await draw({eye:[4.6,13.2,48.3],target:[0,14.8,39],fov:58,seconds:tick/60,cut:true,jitter:false,clearGi:true,alpha:1},2)
            return digest===g.digest()
         },tick)
         assert(angle)
         row.spinScreen=sha(await page.screenshot({path:resolve(location,'spin'+tick+'.png')}))
         console.log(profile,tick,JSON.stringify(row.samples?.map(r=>[r.kind,r.count,r.p95Error,r.maxError])))
       }
     }
     if(tick===256)assert(!value.state.reading.active)
     if(tick===258)assert(value.state.reading.active)
     // Frame T+1 exposes T's committed reading. Compare the rendered
     // displacement to that public field through a signed gust cycle.
     if(tick>=260&&tick<=269){
       const target=rows.at(-1)
       assert.equal(value.state.reading.tick,target.tick)
       target.wind=value.state.reading.wind[0]
       target.samples=compare(older,prev,target.tick,target.wind)
     }
     if(tick===271)assert.equal(row.visible,0)
     if(tick===273)assert(row.visible>60)
     rows.push(row)
     older=prev;prev=value.rows;oldSpin=value.spin
     evidence.device=value.device
   }
   const wind=rows.filter(r=>r.wind!==undefined).map(r=>r.wind)
   assert(Math.min(...wind)<-17&&Math.max(...wind)>4,JSON.stringify(wind))
   for(const tick of [243,254,258,265,273]){
     const {rows:particles,spin,digest}=await page.evaluate(args=>observeDrops(args),{tick,camera,seek:true,extra:true})
     assert.deepEqual({positions:sha(JSON.stringify([particles,spin])),digest},history.get(tick))
   }
 },{root:resolve(root,trial.build),client,content:client,width:compact?768:1104,height:compact?432:621,compact})
 const stable=rows.filter(r=>r.tick<=254)
 const modulation=classes.map((kind,i)=>{
   const values=stable.map(r=>r.opacity[i])
   const mean=values.reduce((a,b)=>a+b)/values.length
   assert(mean>0)
   const peakToPeak=(Math.max(...values)-Math.min(...values))/mean
   if(!baseline)assert(peakToPeak<.085,JSON.stringify({kind,profile,peakToPeak}))
   return {kind,mean,peakToPeak}
 })
 evidence.profiles[profile]={rows,modulation,seek:[243,254,258,265,273]}
}
await writeFile(resolve(root,'motion.json'),JSON.stringify(evidence,null,2))
