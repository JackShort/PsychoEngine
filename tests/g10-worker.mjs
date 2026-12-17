// Exercise the unmodified published document, its worker, and its page
// scheduler. The more instrumented sweep separately checks each draw.
import {serve,openGPU} from './harness.mjs'
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'

const args=Object.fromEntries(process.argv.slice(2).map(v=>v.replace(/^--/,'').split('=')))
const profile=args.profile
assert(['standard','compact'].includes(profile))
const root=fs.realpathSync(args.build),out=path.resolve(args.out)
assert(!out.startsWith(root+path.sep)&&out!==root&&!fs.existsSync(out))
fs.mkdirSync(out,{recursive:true})
const source=name=>fs.readFileSync(path.join(root,name))
const manifest=JSON.parse(source('manifest.json'))
const sha=x=>createHash('sha256').update(x).digest('hex')
for(const name of ['player_bg.wasm','world.json','orders.psbc','scenery/arcade.mesh'])
  assert.equal(sha(source(name)),manifest.files[name].sha256)
const {Game,initSync}=await import(pathToFileURL(path.join(root,'player.js')).href)
initSync({module:source('player_bg.wasm')})
const witness=new Game(source('world.json').toString(),source('orders.psbc'))
const seed=JSON.parse(source('world.json')).game.seed
witness.reset(seed,255)
const host=await serve(path.dirname(root),{cache:true})
const browser=await openGPU()
const viewport={width:960,height:600}
const page=await browser.newPage({viewport,serviceWorkers:'block'})
const gate=Promise.withResolvers(),arrival=Promise.withResolvers()
const errors=[],requests=[],snapshots=[]
const evidence={profile,build:manifest.build,manifest:sha(source('manifest.json')),browser:browser.version(),viewport,errors,requests,snapshots}
const write=()=>fs.writeFileSync(path.join(out,'worker.json'),JSON.stringify(evidence,null,2)+'\n')
const observe=()=>page.evaluate(()=>({
  marks:window.marks,phase:document.body.dataset.phase,
  load:performance.getEntriesByName('first-playable')[0]?.startTime,
  report:window.inspectFlight&&(({phase,camera,hud,failure,errors,build,ui})=>
    ({phase,camera,hud,failure,errors,build,controls:ui.semantics.map(v=>v.id)}))(window.inspectFlight())
}))
async function click(id){
  const handle=await page.waitForFunction(id=>{
    const node=window.inspectFlight().ui?.semantics?.find(v=>v.id===id&&v.interactive&&!v.disabled)
    return node?.bounds
  },id,{timeout:5000})
  const {x,y,width,height}=await handle.jsonValue()
  await page.mouse.click(x+width/2,y+height/2)
}
async function snapshot(title){
  const {marks,report}=await observe()
  const {phase,camera,hud,build,failure,errors:alerts}=report
  const {tick}=hud
  const checkpoint={title,phase,camera,hud,build,alerts,failure,mark:marks.at(-1)}
  snapshots.push(checkpoint)
  await page.screenshot({path:path.join(out,title+'.png')})
  assert.equal(phase,'playing')
  assert(!failure&&!alerts.length)
  assert.equal(build,manifest.build)
  assert.equal(hud.seed,seed)
  assert.equal(hud.seat,255)
  const delta=tick-witness.tick()
  assert(delta>=0)
  if(delta)assert.equal(witness.advance(delta),tick)
  checkpoint.headless=JSON.parse(witness.hud())
  checkpoint.digest=witness.digest()
  assert.deepEqual(hud,checkpoint.headless,'Public HUD differs from the headless observer')
}
try{
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  page.on('crash',()=>errors.push('page crashed'))
  await page.addInitScript(profile=>{
    localStorage.setItem('game.renderer.profile',profile)
    localStorage.setItem('game.renderer.resolution','1')
    window.marks=[]
    new PerformanceObserver(list=>{
      for(const {name,detail:d} of list.getEntries()){
        if(name!=='game-passes')continue
        const v=d.visibility,q=v?.prototypeRefinement,c=q?.latest
        if(!c)continue
        window.marks.push({phase:document.body.dataset.phase,frame:d.frame,tick:d.tick,
          profile:d.profile,internal:d.internal,cast:d.cast,pages:v.resident,requested:v.requested,
          nodes:q.nodes,feedback:q.feedbackFrame,resident:q.resident,misses:c.pageMisses,
          substitutions:c.substitutions,selected:c.selected,indices:c.indices,
          invalid:q.invalidRanges,failed:q.failed,samples:q.feedbackSamples})
      }
    }).observe({type:'mark',buffered:true})
  },profile)
  await page.context().route(/\/scenery\/arcade\.mesh$/,async route=>{
    requests.push(path.basename(route.request().url()))
    arrival.resolve()
    await gate.promise
    await route.continue()
  })
  await page.goto(host.url,{timeout:15000})
  await page.waitForFunction(()=>document.body.dataset.phase==='menu',null,{timeout:12000})
  await page.evaluate(async()=>{
    window.inspectFlight=(await import(document.querySelector('script[type=module]').src)).inspect
  })
  await click('watch')
  await page.waitForFunction(()=>document.body.dataset.phase==='playing'&&window.inspectFlight().hud.tick>=6,null,{timeout:5000})
  await click('group-9')
  await page.waitForFunction(()=>window.inspectFlight().camera?.eye?.[1]<4,null,{timeout:5000})
  let timer
  try{
    await Promise.race([arrival.promise,new Promise((_,bad)=>{
      timer=setTimeout(()=>bad(Error('No arcade request from the worker')),9000)
    })])
  }finally{clearTimeout(timer)}
  evidence.firstHeldFrame=(await observe()).marks.at(-1)?.frame||0
  await page.waitForFunction(frame=>window.marks.some(c=>c.frame>frame&&c.tick>0&&c.substitutions>0&&c.misses>0&&c.indices>0&&!c.resident),
    evidence.firstHeldFrame,{timeout:8000})
  await snapshot('waiting')
  assert.deepEqual(requests,['arcade.mesh'])
  evidence.lastHeldFrame=(await observe()).marks.at(-1).frame
  gate.resolve()
  await page.waitForFunction(frame=>window.marks.some(c=>c.frame>frame&&c.resident>0&&!c.misses&&!c.substitutions&&c.selected&&c.indices),evidence.lastHeldFrame,{timeout:8000})
  await snapshot('resident')
  const {marks,load}=await observe()
  Object.assign(evidence,{marks,load})
  assert(marks.every(c=>c.profile===profile&&c.nodes>0&&c.samples>0&&!c.failed&&!c.invalid&&(!c.misses||c.substitutions>0)))
  assert(snapshots[1].hud.tick>snapshots[0].hud.tick)
  assert.deepEqual(requests,['arcade.mesh'])
  assert.deepEqual(errors,[])
  evidence.status='pass'
  console.log('Observed published worker handoff',manifest.build,profile,snapshots.map(v=>v.hud.tick),marks.length)
}catch(err){
  evidence.status='fail'
  evidence.reason=String(err)
  try{evidence.final=await observe()}catch{}
  throw err
}finally{
  gate.resolve()
  witness.free()
  write()
  await browser.close()
  await host.close()
}
