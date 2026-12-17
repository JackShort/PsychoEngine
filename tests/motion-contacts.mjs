// Render the authored route with the shipped player. Observe actual controller
// inputs and committed poses, including level changes. No replacement camera.
import {fixture} from './harness.mjs'
import {readFileSync,writeFileSync,mkdirSync,existsSync} from 'node:fs'
import {resolve,join} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

const [entity,profile,dest,shots='']=process.argv.slice(2)
const plan=JSON.parse(readFileSync(0))
const {author:source,name:routeName,ticks}=plan
assert(source&&/^[a-zA-Z0-9_.-]+$/.test(routeName)&&entity&&['standard','compact'].includes(profile)&&dest,
       'Run tests/motion_contacts.py with a verified route')
const read=p=>JSON.parse(readFileSync(p))
const hash=p=>createHash('sha256').update(readFileSync(p)).digest('hex')
const a=read(join(source,'author.json')), root=resolve(a.export), client='app-'+a.build
const file=join(a.project,'routes',routeName+'.json'),route=read(file)
const app=join(root,client), output=resolve(dest), compact=profile==='compact'
const frames=[...new Set([...shots.split(',').filter(Boolean).map(Number),ticks])].sort((a,b)=>a-b)
assert.equal(a.complete,true)
assert.equal(a.verification.build,a.build)
assert(a.routes.some(d=>d.name===routeName&&d.runner==='native'&&d.verdict==='pass'))
assert(frames.every(k=>Number.isInteger(k)&&k>=1&&k<=ticks))
assert.equal(plan.build,a.build)
assert.equal(plan.horizon,route.ticks)
assert.deepEqual(plan.controls,route.commands)
assert(route.seat===0&&ticks>0&&ticks<=3600&&route.commands.length)
mkdirSync(output,{recursive:true})
const evidence={schema:1,build:a.build,manifest:a.verification.manifestSha256,
  player:hash(join(app,'player_bg.wasm')),route:routeName,input:hash(file),entity,profile,frames:[],
  horizon:plan.horizon,outcomeTick:plan.outcome?.tick??null,native:plan.nativeSha256,browserReplay:plan.browserSha256}
const levelMap=existsSync(join(app,'levels.json'))?read(join(app,'levels.json')).scenes:{}
const skyLevels=Object.entries(levelMap).filter(([,v])=>existsSync(join(app,v,'world.sky'))).map(([k])=>k)
const rows=[],width=800,height=450
await fixture(async page=>{
  evidence.browser=page.context().browser().version()
  evidence.start=await page.evaluate(async commands=>{
    const level=()=>g.levelStatus?JSON.parse(g.levelStatus())?.id:null
    const first=level()
    window.previous=first
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    for(const command of commands)g.command(JSON.stringify(command))
    return {level:first,tick:g.tick(),device:JSON.parse(r.report()).device}
  },route.commands)
  assert.equal(evidence.start.tick,0)
  let start=0
  for(const end of frames){
    const batch=await page.evaluate(async({start,end,client,entity,compact,skyLevels})=>{
      const bytes=async name=>{
        const res=await fetch(client+'/'+name)
        if(!res.ok)throw Error('Missing scene data '+name)
        return new Uint8Array(await res.arrayBuffer())
      }
      async function activate(level){
        const prefix=JSON.parse(new TextDecoder().decode(await bytes('levels.json'))).scenes[level]
        if(prefix!==''&&!/^levels\/[0-9a-f]{20}\/$/.test(prefix))throw Error('Missing scene '+level)
        const scene=new TextDecoder().decode(await bytes(prefix+'scenery.json'))
        const next=JSON.parse(scene)
        const staged=await r.prepareLevel(g,level,scene,await bytes(prefix+'scenery/foundation.mesh'),
          next.materials?.length?await bytes(prefix+'materials/coarse.mat'):new Uint8Array(),
          skyLevels.includes(level)?await bytes(prefix+'world.sky'):new Uint8Array())
        r.commitLevel(g,staged)
        window.meta=next
        if(!compact&&next.backgroundWidth)await loadBackground(await bytes(prefix+'background.sky'))
        for(const m of next.materials??[])r.materials(await bytes(prefix+'materials/'+m.slot+'-'+(compact?256:m.detailEdge??512)+'.mat'))
        for(const p of next.pages.slice(1))r.page(p.id,await bytes(prefix+'scenery/'+p.name+'.mesh'))
      }
      const rows=[]
      for(let tick=start+1;tick<=end;tick++){
        if(g.advance(1)!==tick)throw Error('Route stopped at '+g.tick())
        const level=g.levelStatus?JSON.parse(g.levelStatus())?.id:null
        const cut=level!==window.previous
        if(cut)await activate(level)
        window.previous=level
        const digest=g.digest()
        const camera=JSON.parse(g.game_camera(1))
        if(!camera?.eye||!camera?.target)throw Error('The route needs an authored camera at tick '+tick)
        await draw({...camera,cut:cut||!!camera.cut,alpha:1,audit:true,seconds:tick/60})
        const {geometry,frame}=JSON.parse(r.report()),visuals=geometry.visuals
        if(g.digest()!==digest)throw Error('Presentation changed the simulation at tick '+tick)
        const subject=visuals.audit.find(x=>x.id===entity)
        if(!subject?.locomotion||visuals.missingClips||visuals.unresolvedTargets)
          throw Error('Unresolved character at '+tick+' '+JSON.stringify({subject,clips:visuals.missingClips,targets:visuals.unresolvedTargets}).slice(0,450))
        const {locomotion:l}=subject
        rows.push({tick,digest,level,frame,submitted:subject.status==='submitted',drawn:subject.drawn,
          status:subject.status,xyz:subject.world.slice(12,15),clip:subject.clips[0]?.name,decision:l.tick,
          pelvis:l.pelvisDrop,contacts:l.contacts,cut})
      }
      return rows
    },{start,end,client,entity,compact,skyLevels})
    rows.push(...batch)
    start=end
    writeFileSync(join(output,'poses.json'),JSON.stringify(rows))
    const name='frame-'+end+'.png'
    await page.screenshot({path:join(output,name)})
    const row=rows.at(-1)
    evidence.frames.push({tick:end,level:row.level,clip:row.clip,digest:row.digest,file:name,sha256:hash(join(output,name))})
  }
  const check=await page.evaluate(last=>{
    const before=g.digest(),tape=g.save(),mid=Math.floor(last/2)
    g.seek(mid)
    const checkpoint=g.digest()
    g.advance(last-mid)
    const after=g.digest()
    g.restore(tape)
    return {before,mid,checkpoint,after,restored:g.digest(),identical:tape===g.save()}
  },ticks)
  assert.equal(check.before,plan.digest)
  assert.equal(check.before,rows.at(-1).digest)
  assert.equal(check.after,check.before)
  assert.equal(check.restored,check.before)
  assert.equal(check.checkpoint,rows[check.mid-1].digest)
  assert(check.identical)
  evidence.replay=check
},{width,height,compact,root,client,content:client})

const dist=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))
const stats=values=>{
  if(!values.length)return null
  assert(values.every(Number.isFinite))
  const sorted=[...values].sort((a,b)=>a-b)
  return {n:sorted.length,p50:sorted[Math.ceil(sorted.length*.5)-1],p95:sorted[Math.ceil(sorted.length*.95)-1],max:sorted.at(-1)}
}
const holds=[],step=[],current=new Map(),prior=new Map()
let nAnchors=0
for(const [i,row]of rows.entries()){
  assert.equal(row.tick,i+1)
  if(row.cut){current.clear();prior.clear()}
  for(const p of row.contacts){
    if(!p.contact||p.weight<.999)continue
    const id=[row.level,p.node,p.support,p.since].join('/')
    if(!current.has(id)){current.set(id,p.anchor);nAnchors++}
    const raw=dist(p.rawSole,p.anchor),error=dist(p.worldSole,p.anchor)
    const anchorMotion=dist(current.get(id),p.anchor)
    const last=prior.get(id)
    if(last&&last.tick===row.tick-1)step.push({raw:dist(last.raw,p.rawSole),corrected:dist(last.sole,p.worldSole)})
    prior.set(id,{tick:row.tick,sole:p.worldSole,raw:p.rawSole})
    holds.push({tick:row.tick,node:p.node,clip:row.clip,solved:p.solved,raw,error,anchorMotion,toe:p.toe})
  }
}
const toes=holds.filter(x=>x.toe?.weight>=.999)
Object.assign(evidence,{ticks:rows.length,levels:[...new Set(rows.map(v=>v.level))],clips:[...new Set(rows.map(v=>v.clip))],
  cuts:rows.filter(v=>v.cut).map(v=>v.tick),poses:hash(join(output,'poses.json')),submitted:rows.filter(v=>v.submitted).length,
  contacts:rows.reduce((n,x)=>n+x.contacts.length,0),full:holds.length,solved:holds.filter(x=>x.solved).length,
  anchors:nAnchors,anchorTravel:stats(holds.map(x=>x.anchorMotion)),
  sole:{raw:stats(holds.map(x=>x.raw)),solved:stats(holds.map(x=>x.error))},
  slide:{raw:stats(step.map(x=>x.raw)),solved:stats(step.map(x=>x.corrected))},
  toe:{raw:stats(toes.map(x=>x.toe.rawAngle)),solved:stats(toes.map(x=>x.toe.angle))},
  worst:holds.slice().sort((a,b)=>b.error-a.error).slice(0,6)})
writeFileSync(join(output,'receipt.json'),JSON.stringify(evidence,null,2)+'\n')
console.log(JSON.stringify({ticks:evidence.ticks,levels:evidence.levels,clips:evidence.clips,full:evidence.full,
  solved:evidence.solved,submitted:evidence.submitted,sole:evidence.sole,slide:evidence.slide,toe:evidence.toe}))
assert.equal(rows.length,ticks)
assert(holds.length&&step.length&&evidence.solved,'No fully planted steps were measured')
assert(evidence.sole.solved.p95<evidence.sole.raw.p95,'Full plant p95 must improve over the uncorrected feet')
