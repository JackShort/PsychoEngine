// Read actual prepared, skinned and morphed poses through the SDK's exported
// browser player. All camera paths and observations are local to this proof.
import {strict as check} from 'node:assert'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=path.resolve(process.argv[2])
const proof=JSON.parse(await readFile(path.join(root,'proof.json')))
const encode=data=>JSON.stringify(data,null,2)+'\n'
const dist=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))

async function setup(){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  const adapter=await navigator.gpu.requestAdapter()
  return {vendor:adapter.info.vendor,arch:adapter.info.architecture}
}
async function frame({tick,close}){
  if(tick>g.tick())g.advance(tick-g.tick())
  if(tick!==g.tick())throw Error('Simulation tick mismatch')
  if(tick===89)globalThis.mid=g.save()
  const digest=g.digest()
  const state=JSON.parse(g.ledger()).play
  const position=state.poses.pilot.translation
  const z=position[2]
  const camera=close?{eye:[.02,1.817,z+1.78],target:[0,1.75,z+.18],fov:23}
                    :{eye:[1.19,1.45,z+4.4],target:[0,1.015,z],fov:32}
  const lighting={sun:[.66,.78,.60],strength:3.8,fog:.01,exposure:1,audit:true,cut:true,
                  clearGi:true,seconds:tick/60,jitter:false,alpha:1}
  await draw({...camera,...lighting},3)
  const report=JSON.parse(r.report())
  const geometry=report.geometry.visuals
  const actor=geometry.audit.find(v=>v.id==='pilot')
  if(report.tick!==tick || report.frame!==r.frame_number() || actor?.status!=='submitted'
     || geometry.missingClips || geometry.unresolvedTargets)
    throw Error('Uncorrelated frame or unresolved character')
  const data=await r.diagnosticFrame(g,JSON.stringify({low:actor.tag,high:actor.tag,
                                                      passes:['emission'],overlays:[]}))
  const pose=JSON.parse(data.report).pose
  if(digest!==g.digest() || !pose.available || pose.jointRowsOmitted || !pose.vertexSamples)
    throw Error('Invalid diagnostic pose')
  const joints=Object.fromEntries(pose.joints.filter(j=>j.socket).map(j=>[j.socket,j.matrix]))
  const ids=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
  const emission=new Uint16Array(data.emission.buffer,data.emission.byteOffset,data.emission.byteLength/2)
  const mask=new Uint8Array(ids.length/4)
  let visible=0,emissive=0
  for(let i=0;i<ids.length;i+=4){
    if(ids[i]!==actor.tag)continue
    visible++
    // Positive IEEE half values >= 0.5 survive this unsigned comparison.
    const hot=emission[i+1]>=0x3800 && emission[i+1]<0x7c00
    if(hot)emissive++
    mask[i>>2]=hot?2:1
  }
  const hash=[...new Uint8Array(await crypto.subtle.digest('SHA-256',mask))]
    .map(x=>x.toString(16).padStart(2,'0')).join('')
  return {tick,digest,frame:report.frame,camera,position,visual:actor.clips[0],visible,emissive,
    maskSha256:hash,joints,targets:(actor.targets||[]).map(v=>v.node),morphs:actor.morphs||[],
    contacts:actor.locomotion?.contacts||[],mode:actor.locomotion?.decision?.mode,
    sampleCount:pose.vertexSamples,parts:actor.drawn,vertices:geometry.triangles,
    rendererExtensions:report.extensions?.packages?.map(p=>p.id)||[]}
}
async function capture(name,compact,dir){
  const info=proof[name]
  const profile=compact?'compact':'standard'
  const width=compact?720:960,height=compact?480:640
  const client='app-'+info.build
  const active=name==='active'
  const report={build:info.build,profile,width,height,rows:{}}
  await fixture(async page=>{
    report.adapter=await page.evaluate(setup)
    report.browser=page.context().browser().version()
    for(const [key,expected] of Object.entries(info.checks)){
      const tick=Number(key)
      const row=await page.evaluate(frame,{tick,close:tick<=29})
      check.equal(row.digest,expected.digest,'native and browser state at '+key)
      check.equal(row.visual.name,expected.clip)
      check(Math.abs(row.visual.time-expected.seconds)<.00001)
      check(dist(row.position,expected.translation)<.00001)
      check(row.visible>420 && row.emissive>12 && row.parts>0)
      check(row.joints.head && row.joints['hand.L'] && row.joints['hand.R'])
      check.equal(row.rendererExtensions.length,0,'CPU plugin left a GPU graph')
      if(active){
        check.equal(row.mode,'manual')
        check.deepEqual(row.targets,['spine','head','wrist.L','wrist.R'])
        const w=expected.state.controls.flat()
        check.equal(row.morphs.length,proof.targets.length)
        row.weightError=Math.max(...row.morphs.map(({weight,target,index})=>{
          check.equal(target,proof.targets[index])
          return Math.abs(weight-w[index])
        }))
        check(row.weightError<.00001)
        if(tick>=183){
          const hand=expected.state.handL
          check(hand[3]>.999)
          row.reachErrorM=dist(row.joints['hand.L'].slice(12,15),row.position.map((v,i)=>v+hand[i]))
          check(row.reachErrorM<.001)
        }
      }
      if(active || [8,89,183].includes(tick)){
        row.png=name+'-'+tick+'.png'
        const bytes=await page.screenshot({path:path.join(dir,row.png)})
        row.pngSha256=createHash('sha256').update(bytes).digest('hex')
      }
      report.rows[key]=row
    }
    if(active){
      const restored=await page.evaluate(()=>{
        g.restore(mid)
        const saved=g.digest()
        g.advance(103)
        const replay=g.digest()
        g.seek(54)
        return {saved,replay,sought:g.digest()}
      })
      check.equal(restored.saved,info.checks['89'].digest)
      check.equal(restored.replay,info.checks['192'].digest)
      check.equal(restored.sought,info.checks['54'].digest)
      const sought=await page.evaluate(frame,{tick:54,close:false})
      check.deepEqual(sought.joints,report.rows['54'].joints)
      check.deepEqual(sought.morphs,report.rows['54'].morphs)
      report.replay=restored
    }
  },{root:info.export,client,content:client,width,height,compact})
  await writeFile(path.join(dir,name+'.json'),encode(report))
  return report.rows
}

for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const dir=path.join(root,profile)
  await mkdir(dir,{recursive:true})
  const baseline=await capture('baseline',compact,dir)
  const active=await capture('active',compact,dir)
  const restored=await capture('restored',compact,dir)
  let changed=0
  for(const [tick,prior] of Object.entries(baseline)){
    const again=restored[tick],live=active[tick]
    check.deepEqual(live.camera,prior.camera)
    check.deepEqual(again.camera,prior.camera)
    for(const field of ['digest','maskSha256','visual','morphs','joints','contacts'])
      check.deepEqual(prior[field],again[field],'removal changed '+field+' at '+tick)
    if(prior.maskSha256!==live.maskSha256)changed++
  }
  check(changed>=4)
  const rows=Object.values(active)
  const locked=rows.flatMap(r=>r.contacts.filter(c=>c.weight>=.999 && c.contact))
  check(locked.length>4 && locked.every(c=>c.solved))
  check(active[8].joints.head[8]-active[23].joints.head[8]>.3)
  check(active[23].emissive<active[8].emissive*.79)
  const summary={profile,verifiedFrames:rows.length,matchedAfterRemoval:Object.keys(baseline).length,
    visiblyChanged:changed,facialWeights:rows.reduce((n,r)=>n+r.morphs.length,0),
    maxWeightError:Math.max(...rows.map(r=>r.weightError)),reachErrorM:active[183].reachErrorM,
    fullWeightContacts:locked.length,maxFootAnchorErrorM:Math.max(...locked.map(c=>c.error)),
    expressionPixels:{speaking:active[8].emissive,blinking:active[23].emissive}}
  await writeFile(path.join(dir,'summary.json'),encode(summary))
  console.log(summary)
}
