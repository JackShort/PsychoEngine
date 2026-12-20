// Boot the sealed distribution, send exactly the named actions from the
// native run and verify growth independently of camera, clock and profile.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
const {fixture,openGPU}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const dir=path.resolve(process.argv[2]),compactOnly=process.argv.includes('--compact')
const records=JSON.parse(await readFile(path.join(dir,'grove.json')))
const results={}
const hash=a=>createHash('sha256').update(a).digest('hex')
// Matched observation tick. Only T (surface) or W (wind) differs. Recreate
// the authoritative game from the same signed build for each branch.
async function coatingControls(page,client,dest){
 const rows=[]
 for(const [name,keys] of [['bare',[]],['rain',['coating']],['snowpack',['coating','coating']],['wind',['wind']]]){
   const row=await page.evaluate(async({keys,client})=>{
     const {Game}=await import('./'+client+'/player.js')
     const source=await (await fetch(client+'/world.json')).text()
     const code=new Uint8Array(await (await fetch(client+'/orders.psbc')).arrayBuffer())
     const other=new Game(source,code)
     for(let i=0;i<keys.length;i++){
       const tick=3+i*3
       other.command(JSON.stringify({action:'input',id:'d'+i,tick,input:{[keys[i]]:1}}))
       other.command(JSON.stringify({action:'input',id:'u'+i,tick:tick+1,input:{}}))
     }
     other.advance(17)
     if(other.tick()!==17)throw Error(other.status())
     const frame=JSON.parse(other.ledger()).play
     const camera={eye:[-.3,5.1,8.1],target:[-6.8,6.3,-4.1],fov:62}
     for(let i=0;i<10;i++){
       await new Promise(requestAnimationFrame)
       const ok=r.draw(other,JSON.stringify({...camera,seconds:17/60,alpha:1,cut:i===0,
                 clearGi:i===0,scale:1,jitter:false}))
       if(!ok)throw Error('Missing coating control frame')
     }
     const report=JSON.parse(r.report())
     const result={camera,tick:17,hash:other.digest(),frame:report.frame,
       landmark:frame.state.landmark,mask:frame.state.coating,tint:frame.poses['leaf--0'].tint,
       wind:frame.state.windSample,missing:report.geometry.visuals.missingClips}
     other.free()
     return result
   },{keys,client})
   const png=await page.screenshot({path:path.join(dest,'control-'+name+'.png')})
   rows.push({...row,name,image:hash(png)})
 }
 assert.equal(new Set(rows.map(x=>x.image)).size,4)
 assert.equal(new Set(rows.slice(0,3).map(x=>JSON.stringify(x.tint))).size,3)
 assert(rows.every(x=>x.missing===0&&x.landmark.ageDays===rows[0].landmark.ageDays))
 assert.deepEqual(rows[3].wind.velocity,[13,0,-2])
 return rows
}

async function play(tag,record,compact){
 const root=record.export,client='app-'+record.build
 const width=compact?960:1280,height=width*9/16
 const dest=path.join(dir,'screens',compact?tag+'-compact':tag)
 await mkdir(dest,{recursive:true})
 const report={build:record.build,width,height,frames:[]}
 await fixture(async page=>{
   report.browser=page.context().browser().version()
   await page.evaluate(async keys=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     for(const [t,k] of keys)for(const [dt,input] of [[0,{[k]:1}],[2,{}]]){
       g.command(JSON.stringify({action:'input',id:'i'+(t+dt),tick:t+dt,input}))
     }
   },record.schedule)
   for(const {tick,id,state,digest} of record.samples){
     const row=await page.evaluate(async tick=>{
       const n=tick-g.tick(),start=performance.now()
       g.advance(n)
       const ms=performance.now()-start
       if(g.tick()!==tick)throw Error(JSON.stringify(JSON.parse(g.status()).error)+' at '+g.tick())
       const ledger=JSON.parse(g.ledger()).play,camera=JSON.parse(g.game_camera(1)),digest=g.digest()
       await draw({...camera,alpha:1,seconds:tick/60,cut:true,clearGi:true,jitter:false},6)
       if(g.digest()!==digest)throw Error('Presentation changed simulation')
       const r0=JSON.parse(r.report()),plots=ledger.extensions?.vegetation
       const poses=Object.entries(ledger.poses).filter(([k])=>k.startsWith('leaf--')).map(([k,p])=>[k,p.scale,p.tint,p.visible])
       return {tick,digest,frame:r0.frame,camera,state:ledger.state,advanceMs:ms,ticks:n,
         foliage:r0.geometry.visuals.surfaceFamilies,submitted:r0.geometry.visuals.visible,
         lighting:r0.lighting.probes,memoryBytes:r0.memoryEstimate,device:r0.device,
         plugin:Boolean(plots),leaves:poses.filter(p=>p[3]).length,first:poses[0],
         visible:ledger.poses['stem--0']?.visible,flag:ledger.poses['wind-pennant']?.animation,
         actor:ledger.poses['grass--4'],visuals:r0.geometry.visuals}
     },tick)
     row.id=id
     if(row.digest!==digest){
        await writeFile(path.join(dest,'mismatch.json'),JSON.stringify({row,state,digest},null,2))
        throw Error('native mismatch at '+tick+' '+row.digest+' vs '+digest)
     }
     if(!compact||['winter','summer','vehicle','felled'].includes(id)){
       const img=await page.screenshot({path:path.join(dest,id+'.png')})
       row.imageSha256=hash(img)
     }
     report.frames.push(row)
     console.log(tag,id,row.state.living,row.state.losses,row.state.recruits,row.leaves)
   }
   report.restore=await page.evaluate(async client=>{
      const end=g.save(),digest=g.digest()
      g.seek(32)
      const winter=g.digest()
      g.restore(end)
      const {Game}=await import('./'+client+'/player.js')
      const source=await (await fetch(client+'/world.json')).text()
      const code=new Uint8Array(await (await fetch(client+'/orders.psbc')).arrayBuffer())
      const second=new Game(source,code)
      second.restore(end)
      const same=second.digest()===digest&&second.save()===end
      second.advance(8);g.advance(8)
      const equal=second.digest()===g.digest()
      second.free()
      g.restore(end)
      return {winter,identical:g.digest()===digest&&g.save()===end,reload:same,continuation:equal}
   },client)
   if(tag==="active"&&!compact)report.controls=await coatingControls(page,client,dest)
   assert.equal(report.restore.winter,report.frames[1].digest)
   assert(report.restore.identical&&report.restore.reload&&report.restore.continuation)
 },{root,client,content:client,width,height,compact})
 await writeFile(path.join(dest,'capture.json'),JSON.stringify(report,null,2))
 if(tag==='active'){
   const s=Object.fromEntries(report.frames.map(x=>[x.id,x]))
   assert.equal(s.summer.state.plots,128)
   assert.equal(s.winter.leaves,0)
   assert(s.winter.visible)
   assert(s.summer.leaves>0)
   assert.equal(s.winter.state.landmark.ageDays,s.summer.state.landmark.ageDays)
   assert(s.gap.state.losses>0&&s.recovery.state.recruits>0)
   assert(s.walker.state.maxBend>0&&s.vehicle.state.maxBend>s.walker.state.maxBend)
   assert.equal(s['foot-rest'].state.maxBend+s['wheel-rest'].state.maxBend,0)
   assert.deepEqual(s.vehicle.state.distant,[0,0])
   assert.equal(s.calm.state.windSample.treeWeight,0)
   assert.equal(s.gust.state.windSample.tick,389)
   assert.deepEqual(s.front.state.windSample.line.map(x=>x.weight>0),[true,false,false])
   assert.deepEqual(s.gust.state.windSample.line.map(x=>x.tick),[389,389,389])
   assert.deepEqual(s.gust.state.windSample.line.map(x=>x.weight>0),[true,true,true])
   assert.equal(s.gust.state.windSample.treeWeight,s.gust.state.windSample.flagWeight)
   assert(s.gust.state.windSample.flagWeight>0)
   assert.equal(s.felled.state.oldCollider,false)
   assert.equal(s.felled.state.replacement,true)
   assert.equal(s.retired.state.landmark.removed,true)
   assert.equal(s.retired.visible,false)
   assert.equal(s.retired.state.landmark.stable,12000)
   assert.equal(s.retired.state.transfer.event,s.retired.state.landmark.event)
   assert.notDeepEqual(s.wet.first[2],s.snow.first[2])
 }
 return report
}
for(const [tag,record] of Object.entries(records)){
 if(process.argv.includes('--compare')){
   results[tag]=JSON.parse(await readFile(path.join(dir,'screens',tag,'capture.json')))
   continue
 }
 if(!compactOnly)results[tag]=await play(tag,record,false)
 if(tag==='active'&&process.argv.includes('--both')||compactOnly&&tag==='active'){
   results.compact=await play(tag,record,true)
 }
}
if(results.control&&results.removed){
 assert.equal(results.control.build,results.removed.build)
 assert.deepEqual(results.control.frames.map(x=>x.digest),results.removed.frames.map(x=>x.digest))
 // Independent GPU executions can differ in low-order bits. Compare decoded
 // bytes separately from exact build, state and browser checkpoint identity.
 const browser=await openGPU()
 const pairs=[]
 try{
   const page=await browser.newPage()
   for(const {id} of results.control.frames){
     const sources=await Promise.all(['control','removed'].map(async tag=>
         'data:image/png;base64,'+(await readFile(path.join(dir,'screens',tag,id+'.png'))).toString('base64')))
     const diff=await page.evaluate(async sources=>{
       const [a,b]=await Promise.all(sources.map(async src=>{
         const im=new Image();im.src=src;await im.decode()
         const c=document.createElement('canvas');c.width=im.width;c.height=im.height
         const ctx=c.getContext('2d');ctx.drawImage(im,0,0)
         return ctx.getImageData(0,0,c.width,c.height).data
       }))
       if(a.length!==b.length)throw Error('Image size mismatch')
       let sum=0,changed=0,worst=0,large=0
       for(let i=0;i<a.length;i+=4){
         let m=0
         for(let k=0;k<3;k++){const d=Math.abs(a[i+k]-b[i+k]);sum+=d;m=Math.max(m,d)}
         changed+=m>0;large+=m>8;worst=Math.max(m,worst)
       }
       return {meanAbsoluteRgb:4*sum/(3*a.length),largeFraction:4*large/a.length,changed,worst}
     },sources)
     pairs.push({id,...diff})
   }
 }finally{await browser.close()}
 await writeFile(path.join(dir,'differences.json'),JSON.stringify(pairs,null,2))
 console.log('Control vs removal',pairs.sort((a,b)=>b.meanAbsoluteRgb-a.meanAbsoluteRgb).slice(0,2))
 assert(pairs.every(p=>p.meanAbsoluteRgb<1&&p.largeFraction<.01))
 console.log('Plugin removal restored build and state with matched images')
}
