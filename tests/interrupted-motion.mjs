// Reproduce fast direction and gait changes on an unchanged Witchlight app.
// Compare the joints actually submitted to WebGPU, including subframes.
import fs from 'node:fs'
import path from 'node:path'
import { createHash } from 'node:crypto'
import assert from 'node:assert/strict'
import { fixture } from './harness.mjs'

const gap=(a,b)=>Math.hypot(...a.map((v,k)=>v-b[k]))
function summarize(rowset){
  let prior
  const changes=[]
  const offsets=[]
  for(const r of rowset.records){
    offsets.push(gap(r.joints.hand_r.world,r.joints.weapon_r.world))
    if(!prior){prior=r; continue}
    const names=Object.keys(prior.joints)
    const movement=k=>Math.max(...names.map(name=>gap(prior.joints[name][k],r.joints[name][k])))
    changes.push({tick:r.tick,alpha:r.alpha,history:r.retained,changed:r.changed,union:r.union,
      peakPx:movement('px'),peakWorld:movement('world')})
    if(r.alpha===1)prior=r
  }
  const integral=changes.filter(r=>r.alpha===1)
  const boundaries=changes.filter(r=>r.alpha===0)
  return {sampleCount:rowset.records.length,changes,weaponSocketDistance:[Math.min(...offsets),Math.max(...offsets)],
    boundaryMax:Math.max(...boundaries.map(v=>v.peakWorld)),boundaryXor:boundaries.reduce((s,v)=>s+v.changed,0),
    peakPx:Math.max(...integral.map(r=>r.peakPx)),integralXor:integral.reduce((s,v)=>s+v.changed,0)}
}
function compare(before,after){
  for(const k of ['profile','width','height','manifest','replay'])assert.equal(before[k],after[k],k)
  assert.equal(before.records.length,after.records.length)
  for(const [i,r] of after.records.entries()){
    for(const k of ['tick','alpha','clip','body','camera','translation','rotation'])
      assert.deepEqual(r[k],before.records[i][k],k)
  }
  const prior=summarize(before), next=summarize(after)
  assert(next.boundaryMax<.00002,'Pose boundary discontinuity')
  assert(next.boundaryXor<=3,'Pose silhouette jumps at the boundary')
  assert(next.weaponSocketDistance[1]-next.weaponSocketDistance[0]<.00002,'Hand socket drift')
  assert(next.peakPx<prior.peakPx*.5,'Projected motion spike remains')
  assert(next.integralXor<prior.integralXor,'No aggregate improvement in silhouette continuity')
  assert(Math.max(...next.changes.map(v=>v.history))>=3,'Missing interrupted transitions')
  return {manifest:before.manifest, modules:[before.module,after.module], prior, next}
}

const [app, player, out, reference, profile='standard'] = process.argv.slice(2)
assert(app&&player&&out,'Pass a built app, client directory, fresh output, [reference directory or -] and [profile]')
const root=path.resolve('target')
const relative=dir=>{
  const sub=path.relative(root,path.resolve(dir))
  assert(sub && !sub.startsWith('..') && !path.isAbsolute(sub),'Use local copies under engine/target')
  return sub
}
const read=(dir,file)=>fs.readFileSync(path.join(dir,file))
const sha=b=>createHash('sha256').update(b).digest('hex')
const manifest=JSON.parse(read(app,'manifest.json'))
for(const file of ['world.json','orders.psbc','scenery.json','scenery/foundation.mesh'])
  assert.equal(sha(read(app,file)),manifest.files[file].sha256,file)
const context={manifest:sha(read(app,'manifest.json')),module:sha(read(player,'player_bg.wasm')),client:sha(read(player,'player.js')),profile}
const useReference=reference&&reference!=='-'
const width=640,height=400,compact=profile==='compact'
assert(compact||profile==='standard')
if(!useReference){
  assert.equal(context.module,manifest.files['player_bg.wasm'].sha256)
  assert.equal(context.client,manifest.files['player.js'].sha256)
}
fs.mkdirSync(out)
await fixture(async page=>{
  await page.evaluate(async()=>{
    const type=meta.visuals.models.find(m=>m.source==='witch')
    if(!type?.detail?.page)throw Error('Missing animated model detail')
    await load(type.detail.page)
    const ids=JSON.stringify(['witch','player'])
    const bones=['pelvis','head','hand_l','hand_r','foot_l','foot_r','ball_l','ball_r','weapon_r']
    const run={moveY:1,run:1},walk={moveY:1}
    for(const [n,input] of [[13,{}],[5,run]]){
      g.controls(JSON.stringify(input))
      g.advance(n)
    }
    let last
    window.observeMotion=async({tick,alpha,restore})=>{
      if(restore)g.restore(window.replay)
      if(tick>g.tick()){
        if(tick%2===1)g.controls(JSON.stringify(tick%4===3?walk:run))
        g.advance(1)
      }
      if(tick!==g.tick())throw Error('wrong tick')
      const state=JSON.parse(g.motion_sample(ids,alpha))
      const actor=state.actors.witch
      await draw({...state.camera,alpha,seconds:(tick-1+alpha)/60,audit:true,jitter:false,clearGi:true,cut:true})
      const visuals=JSON.parse(r.report()).geometry.visuals
      const member=visuals.audit.find(v=>v.id==='witch')
      if(!member||member.status!=='submitted'||!visuals.partsFine||visuals.missingClips||visuals.unresolvedTargets)
        throw Error('Missing protagonist, detail or clip '+JSON.stringify(member))
      const digest=g.digest()
      const data=await r.diagnosticFrame(g,JSON.stringify({low:member.tag,high:member.tag,passes:['ids'],overlays:[]}))
      const report=JSON.parse(data.report)
      if(digest!==g.digest()||!report.pose.available||report.pose.jointRowsOmitted)
        throw Error('Incomplete or stateful pose probe')
      const joints={}
      for(const name of bones) {
        const j=report.pose.joints.find(s=>s.tag===member.tag&&s.name===name)
        if(!j)throw Error('Joint unavailable: '+name+' '+report.pose.joints.map(s=>s.name).join(','))
        const p=j.world,M=report.matrix
        const map=i=>M[i+12]+p.reduce((s,v,k)=>s+M[4*k+i]*v,0)
        joints[name]={world:p,px:[(1+map(0)/map(3))*320,(1-map(1)/map(3))*200]}
      }
      const tags=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
      const mask=new Uint8Array(tags.length/4)
      let visible=0,changed=0,union=0
      for(let k=0;k<mask.length;k++){
        const bit=mask[k]=Number(tags[4*k]===member.tag)
        visible+=bit
        if(last){changed+=bit^last[k];union+=bit|last[k]}
      }
      if(alpha===1&&!restore)last=mask
      if(tick===21&&alpha===1&&!restore)window.replay=g.save()
      if(visible<2000)throw Error('Character not visible')
      return {tick,alpha,clip:actor.clip,digest,translation:actor.translation,rotation:actor.rotation,
              camera:state.camera,body:state.actors.player,joints,visible,changed,union,
              retained:actor.animation?.history?.length||0}
    }
  })
  const records=[]
  for(let tick=18;tick<=25;tick++){
    for(const alpha of [19,21,22].includes(tick)?[0,.5,1]:[1]){
      const row=await page.evaluate(input=>observeMotion(input),{tick,alpha})
      if(alpha===1&&[20,21,22].includes(tick))await page.screenshot({path:path.join(out,tick+'.png')})
      records.push(row)
    }
  }
  const old=records.find(v=>v.tick===21&&v.alpha===1)
  const replay=await page.evaluate(input=>observeMotion(input),{tick:21,alpha:1,restore:true})
  assert.deepEqual(replay.joints,old.joints)
  assert.equal(replay.digest,old.digest)
  assert.equal(replay.visible,old.visible)
  const report={...context,width,height,records,replay:true}
  fs.writeFileSync(path.join(out,'motion.json'),JSON.stringify(report,null,2)+'\n')
  if(useReference){
    const checks=compare(JSON.parse(read(reference,'motion.json')),report)
    fs.writeFileSync(path.join(out,'comparison.json'),JSON.stringify(checks,null,2)+'\n')
  }
  console.log(context.module.slice(0,16),records.map(r=>[r.tick,r.alpha,r.clip,r.visible,r.changed,r.retained]))
}, {root,client:relative(player),content:relative(app),compact,width,height})
