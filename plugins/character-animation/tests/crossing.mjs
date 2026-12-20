// Compare actual distributed game commands and fully resolved skin matrices with headless samples.
import {strict as assert} from 'node:assert'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
import fs from 'node:fs'
const dir=path.resolve(process.argv[2])
const recording=JSON.parse(fs.readFileSync(path.join(dir,'recording.json')))
async function game(folder,recording) {
  const {build,export:root}=JSON.parse(fs.readFileSync(path.join(folder,'build.json')))
  const base=path.join(root,'app-'+build)
  const {initSync,Game}=await import(pathToFileURL(path.resolve(base,'player.js')).href)
  initSync({module:fs.readFileSync(path.join(base,'player_bg.wasm'))})
  const read=name=>fs.readFileSync(path.join(base,name))
  const g=new Game(read('world.json').toString(),read('orders.psbc'))
  g.reset(recording.seed,recording.seat)
  for(const command of recording.inputs)g.command(JSON.stringify(command))
  return g
}

if(!process.argv.includes('--browser-only')){
  const g=await game(dir,recording)
  const rows=[]
  for(let n=1;n<=234;n++){
    g.advance(1)
    const play=JSON.parse(g.ledger()).play
    const deck=play.poses.deck
    const pilot=play.poses.pilot
    pilot.extensions={"character-animation":play.extensions["character-animation"].components.pilot}
    const s={digest:g.digest()}

    assert.equal(n,play.state.tick)
  const ext=pilot.extensions["character-animation"]
  const pose=ext.PoseInput, walk=ext.Mover, voice=ext.Dialogue, stance=ext.Posture, adjust=ext.Adaptation
  if(pose.finalTick!==n||pose.status!==1||pose.written!==15||stance.solvedTick!==n||walk.sourceTick!==n
   ||voice.sourceTick!==n||adjust.sourceTick!==n)throw Error("Missing committed pose "+n)
  const old=pilot.animation??{}
  rows.push({tick:n,digest:s.digest,clip:pilot.clip,seconds:pilot.seconds,translation:pilot.translation,rotation:pilot.rotation,
    deck:{translation:deck.translation,rotation:deck.rotation},clock:walk.state[0],rate:walk.state[2][3],motion:walk.state[3],
    base:stance.base.slice(0,16),basis:stance.basis.slice(0,16),
    joints:pose.finalPose.slice(0,16),q:pose.finalOrientation.slice(0,16),weights:stance.targets.slice(0,4).map(r=>r[3]),
    limits:stance.residuals.slice(0,4),owners:stance.owners.slice(0,4),mask:adjust.plantMask,active:stance.active,
    status:stance.status,pelvis:stance.pelvis,applied:adjust.applied,body:walk.state[1],
    voice:{source:voice.source,sample:voice.sample,rate:voice.sourceRate,clock:voice.sourceTick,cue:voice.cue,
      mouth:voice.mouth,expression:voice.expression,eyes:voice.eyes,focus:voice.focus,active:voice.active},
    morphs:(old.morphs||[]).map(v=>v.weight),manual:old.locomotion?.mode??null})
  }
  fs.writeFileSync(path.join(dir,'wasm.json'),JSON.stringify(rows))
  console.log(dir,rows.length,'standalone ticks recorded')
}

if(!process.argv.includes('--browser')&&!process.argv.includes('--browser-only'))process.exit(0)
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const compact=process.argv.includes('--compact')
const read=async f=>JSON.parse(await readFile(f,'utf8'))
const contact=process.argv.includes('--contact')
if(contact&&compact)throw Error('Use the standard resolution for matched side cameras')
const shots=contact?[
  [43,'knees'],[44,'knees'],[107,'full'],[118,'face'],[144,'face'],[154,'face'],[183,'palm'],
  ...[187,188,189,190,196,197,198,199,200,201,202,206,211].map(t=>[t,'knees']),
  [234,'full']
]:[[10,'full'],[24,'full'],[34,'full'],[42,'full'],[42,'feet'],[50,'full'],[60,'full'],[60,'feet'],[70,'full'],[82,'full'],[82,'feet'],[87,'full'],[92,'full'],[107,'full'],[111,'palm'],[118,'face'],[120,'full'],[130,'face'],[144,'face'],[150,'full'],[154,'face'],[166,'face'],[178,'face'],[188,'full'],[192,'full'],[199,'full'],[206,'full'],[206,'feet'],[211,'full'],[211,'feet'],[232,'full'],[234,'full']]
// Multiple views share a committed tick. The game advances once, without seeking back.
for(const [i,[tick]] of shots.entries()){
  if(i)assert.ok(tick>=shots[i-1][0],"Camera ticks must be chronological")
}
assert.equal(new Set(shots.map(s=>s.join('-'))).size,shots.length)
assert.ok(shots.some(([n])=>n===107)&&shots.at(-1)[0]===234)
const render=async ([tick,view])=>{
  while(g.tick()<tick){
    g.advance(1)
    window.states.push(g.digest())
  }
  if(g.tick()!==tick)throw Error('Clock did not advance')
  if(tick===107)window.checkpoint=g.save()
  const time=tick/60, yaw=.095*Math.sin(1.37*time)
  const z=(Math.min(tick,86)-86)*1.25/60-Math.max(0,Math.min(33,tick-188))*1.15/60
  const root=[.11*Math.sin(1.53*time)+Math.sin(yaw)*z,.40+.016*Math.sin(1.94*time),.04*Math.cos(1.72*time)+Math.cos(yaw)*z]
  const follow=p=>p.map((v,i)=>v+root[i])
  const cameras={
    full:[[-1.48,1.38,3.71],[.08,1.00,0],36],
    feet:[[-1.02,.285,.915],[0,.265,0],32],
    knees:[[-1.86,.58,.16],[-.06,.44,.09],36],
    palm:[[1.47,1.50,2.0],[.39,1.16,.33],26],
    face:[[-.07,1.82,1.78],[0,1.73,.14],26]}
  const [off,aim,fov]=cameras[view]
  const camera={eye:follow(off),target:follow(aim),fov}
  const digest=g.digest()
  await draw({...camera,sun:[.60,.74,.49],strength:3.0,fog:.013,exposure:1,seconds:time,
     jitter:false,alpha:1,cut:true,clearGi:true,audit:true},3)
  const report=JSON.parse(r.report())
  const v=report.geometry.visuals
  const actor=v.audit.find(s=>s.id==='pilot')
  if(report.tick!==tick||report.frame!==r.frame_number()||actor?.status!=='submitted'||
     v.missingClips||v.unresolvedTargets)throw Error('Unresolved character, tick '+tick)
  const diagnostic=await r.diagnosticFrame(g,JSON.stringify({low:actor.tag,high:actor.tag,passes:['emission'],overlays:[]}))
  const pose=JSON.parse(diagnostic.report).pose
  const joints=Object.fromEntries(pose.joints.filter(j=>j.socket).map(j=>[j.socket,j.matrix]))
  if(digest!==g.digest())throw Error('Inspection changed game state')
  return {tick,view,frame:report.frame,digest,camera,joints,morphs:actor.morphs,clip:actor.clips[0],vertices:pose.vertexSamples}
}
{
  const build=await read(path.join(dir,'build.json'))
  const client='app-'+build.build
  const {seed,seat,inputs}=recording
  assert.deepEqual(inputs.map(({action,id,tick,input})=>({action,id,tick,input})),build.inputs)
  const dest=path.join(dir,contact?'contact':compact?'compact':'gpu')
  await mkdir(dest,{recursive:true})
  await fixture(async page=>{
    await page.evaluate(async ({seed,seat,inputs})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,seat)
      window.states=[]
      for(const c of inputs)g.command(JSON.stringify(c))
    },{seed,seat,inputs})
    const frames=[]
    for(const shot of shots){
      const row=await page.evaluate(render,shot)
      row.image=shot.join('-')+'.png'
      const png=await page.screenshot({path:path.join(dest,row.image)})
      row.sha256=createHash('sha256').update(png).digest('hex')
      frames.push(row)
      console.log(dir,row.tick,row.view,row.clip?.name||row.clip?.clip,row.sha256.slice(0,12))
    }
    const states=await page.evaluate(()=>window.states)
    const replay=await page.evaluate(()=>{
      g.restore(checkpoint)
      const result=[]
      for(let n=108;n<=234;n++){g.advance(1);result.push(g.digest())}
      return result
    })
    assert.equal(states.length,234)
    assert.deepEqual(states.slice(107),replay)
    const report={build:build.build,release:build.release,states,replay,frames}
    await writeFile(path.join(dest,'observed.json'),JSON.stringify(report))
    console.log(dir,frames.length,'frames',states.length,'states',replay.length,'restored ticks')
  },{root:build.export,client,content:client,width:compact?720:1024,height:compact?480:640,compact})
}
