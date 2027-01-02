// Games that a service runs in players of their own, asked over its web address as a client does.
// Nothing is shown and no graphics card is used. PE_ENGINE and PSYCHOENGINE_PLAYER_BIN name another
// engine and player than those just built.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {setTimeout as delay} from 'node:timers/promises'
import {fileURLToPath} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const engine=process.env.PE_ENGINE||engineFile(ROOT)
const player=process.env.PSYCHOENGINE_PLAYER_BIN||path.join(ROOT,'target/native',process.platform==='win32'?'psychoengine-player.exe':'psychoengine-player')

/** A service on a copy of the first game, with one session. `ask` gives the result or throws the error. */
async function serve(t,change=text=>text,game=text=>text){
  const folder=await fs.mkdtemp(path.join(os.tmpdir(),'pe-live-'))
  await fs.cp(path.join(ROOT,'tests/fixtures/first-game'),folder,{recursive:true})
  const script=path.join(folder,'scripts/game.venom')
  await fs.writeFile(script,change(await fs.readFile(script,'utf8')))
  const facts=path.join(folder,'game.json')
  await fs.writeFile(facts,game(await fs.readFile(facts,'utf8')))
  const child=spawn(engine,['serve',folder,'--project',folder,'--http','0'],{cwd:ROOT,windowsHide:true,stdio:['ignore','pipe','pipe'],env:{...process.env,PSYCHOENGINE_PLAYER_BIN:player}})
  let err=''
  child.stderr.setEncoding('utf8').on('data',v=>{err+=v})
  const ended=once(child,'exit')
  t.after(async()=>{
    if(child.exitCode===null&&child.signalCode===null){child.kill();await ended}
    await fs.rm(folder,{recursive:true,force:true,maxRetries:20,retryDelay:100})
  })
  const first=await Promise.race([once(createInterface({input:child.stdout}),'line'),ended.then(([code])=>{throw Error(`ended with ${code}: ${err}`)})])
  const {port,token}=JSON.parse(first[0])
  let count=0,session
  const ask=async(op,args={})=>{
    const response=await fetch(`http://127.0.0.1:${port}/api/rpc`,{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},
      body:JSON.stringify({api:1,id:++count,actor:'local',op,args:{...(session&&{session}),byHand:true,...args}})})
    const {result,error}=await response.json()
    if(error)throw Object.assign(Error(error.message),{code:error.code})
    return result
  }
  session=(await ask('session.open',{project:folder,branch:'main',requestKey:'open'})).session
  const open=async(key,controls=false)=>{
    const game=await ask('runtime.open',{controls,requestKey:key})
    const {attachment}=await ask('runtime.attach',{instance:game.instance,access:controls?'control':'read',requestKey:'watch '+key})
    return {...game,attachment,look:()=>ask('runtime.query',{attachment})}
  }
  return {child,ended,ask,open}
}
const lives=pid=>{try{process.kill(pid,0);return true}catch(e){return e.code==='EPERM'}}
async function until(done,what){
  for(const end=Date.now()+10_000;Date.now()<end;await delay(20))if(await done())return
  throw Error(what+' took longer than 10 s')
}

test('a running game has the states of run.step, and two of them run apart',{timeout:180_000},async t=>{
  const {ask,open}=await serve(t)
  const one=await open('one')
  assert.equal(one.state,'running')
  // The service answers others while the second game starts
  const [two,list]=await Promise.all([open('two'),ask('job.list')])
  assert.ok(list)
  assert.notEqual(one.instance,two.instance);assert.notEqual(one.pid,two.pid)
  assert.deepEqual((await ask('runtime.list')).instances.map(v=>v.instance),[one.instance,two.instance])
  await delay(400)
  const seen=[await one.look(),await two.look()]
  for(const [i,{instance,stamp,game}] of seen.entries()){
    assert.equal(instance,[one,two][i].instance)
    assert.ok(stamp.tick>0&&stamp.tick<game.limit,`tick ${stamp.tick}`)
    const {run}=await ask('run.start',{requestKey:'run '+i})
    await ask('run.step',{run,expectedTick:0,ticks:stamp.tick,requestKey:'step '+i})
    assert.equal(game.digest,(await ask('run.inspect',{run})).digest,`at tick ${stamp.tick}`)
  }
  assert.equal((await ask('runtime.close',{instance:one.instance,requestKey:'close'})).closed,true)
  await until(()=>!lives(one.pid),'the end of the closed player')
  await assert.rejects(one.look(),/ended with runtime\.close/)
  assert.ok((await two.look()).stamp.tick>=seen[1].stamp.tick)
})

test('a running game takes another revision and goes back',{timeout:180_000},async t=>{
  const {ask,open}=await serve(t)
  const {attachment,revision,pid,look}=await open('one',true)
  const raised=await ask('scene.patch',{base:revision,ops:[{op:'set',entity:'crate',component:'Transform',field:'translation',value:[0,9,0]}],requestKey:'raise'})
  const plan=await ask('runtime.preflight',{fromRevision:revision,revision:raised.revision})
  assert.equal(plan.compatible,true);assert.deepEqual(plan.steps[0].changedEntities,['crate'])

  let before
  await until(async()=>(before=await look()).stamp.tick>0,'the first tick')
  const done=await ask('runtime.apply',{attachment,revision:raised.revision,fromRevision:revision,requestKey:'apply'})
  assert.equal(done.revision,raised.revision);assert.equal(done.unchanged,false)
  assert.deepEqual(done.steps,plan.steps);assert.deepEqual(done.kept,[])
  assert.ok(done.tick>=before.stamp.tick)
  const after=await look()
  assert.equal(after.game.state,'running');assert.ok(after.stamp.tick>=done.tick);assert.ok(lives(pid))
  // It does not stand where the old revision has it at this tick
  const {run}=await ask('run.start',{revision,requestKey:'run'})
  await ask('run.step',{run,expectedTick:0,ticks:after.stamp.tick,requestKey:'step'})
  assert.notEqual(after.game.digest,(await ask('run.inspect',{run})).digest)

  // The same request again changes nothing, and the old revision runs no more
  assert.deepEqual(await ask('runtime.apply',{attachment,revision:raised.revision,fromRevision:revision,requestKey:'apply'}),done)
  await assert.rejects(ask('runtime.apply',{attachment,revision:raised.revision,fromRevision:revision,requestKey:'stale'}),{code:'live_revision_changed'})
  await assert.rejects(ask('runtime.apply',{attachment,revision,expectedTick:0,requestKey:'late'}),{code:'live_tick_passed'})
  assert.equal((await ask('runtime.apply',{...done.rollback,requestKey:'back'})).revision,revision)
  assert.equal((await look()).game.state,'running')
})

// Each script sets the same number in every tick, so a run of its revision has the same state at that tick
const plain=n=>`@deterministic\npub fn step(_state: str, _input: str) -> Result<str, str> {\n    .Ok("{\\"state\\":{\\"n\\":${n}}}")\n}\n`
const compiled=n=>`@derive(std.Json)\npub struct State { pub n: i64 = 0i64 }\npub fn step(mut s: State, mut _f: pe.Frame) { s.n = ${n}i64 }\n`
const typed=text=>{const game=JSON.parse(text);game.play.sdk={version:1};return JSON.stringify(game)}
for(const [kind,source,game] of [['a script',plain,text=>text],['a compiled script',compiled,typed]]){
  test(`a running game takes ${kind} between two ticks and goes back`,{timeout:300_000},async t=>{
    const {ask,open}=await serve(t,()=>source(1),game)
    const {attachment,revision,pid,look}=await open('one',true)
    let count=0
    const plays=async(revision,seen)=>{
      const {run}=await ask('run.start',{revision,requestKey:'run '+ ++count})
      await ask('run.step',{run,expectedTick:0,ticks:seen.stamp.tick,requestKey:'step '+count})
      return seen.game.digest===(await ask('run.inspect',{run})).digest
    }
    const later=async tick=>{let seen;await until(async()=>(seen=await look()).stamp.tick>tick,'the next tick');return seen}
    const first=await later(0)
    assert.ok(await plays(revision,first))
    const write=(base,source,requestKey)=>ask('scene.patch',{base,ops:[{op:'script.set',id:'game',source}],requestKey})
    const next=await write(revision,source(7),'next'),broken=await write(next.revision,'fn nothing() {}\n','broken')

    const plan=await ask('runtime.preflight',{fromRevision:revision,revision:next.revision})
    assert.equal(plan.compatible,true);assert.deepEqual(plan.steps,[{kind:'programSwap'}])
    const done=await ask('runtime.apply',{attachment,revision:next.revision,fromRevision:revision,requestKey:'apply'})
    assert.deepEqual(done.steps,plan.steps)
    const after=await later(done.tick)
    assert.equal(after.game.state,'running');assert.ok(lives(pid))
    assert.ok(await plays(next.revision,after));assert.ok(!await plays(revision,after))

    // A script that cannot run is refused before the game takes it, and the game goes on
    assert.equal((await ask('runtime.preflight',{fromRevision:next.revision,revision:broken.revision})).compatible,false)
    await assert.rejects(ask('runtime.apply',{attachment,revision:broken.revision,requestKey:'broken'}))
    assert.equal((await later(after.stamp.tick)).game.state,'running')

    assert.equal((await ask('runtime.apply',{...done.rollback,requestKey:'back'})).revision,revision)
    const back=await later((await look()).stamp.tick)
    assert.ok(await plays(revision,back))
  })
}

test('a project that cannot be played says why',{timeout:120_000},async t=>{
  const {ask}=await serve(t,text=>text.replace('.Ok(','.Err('))
  const why=await ask('run.start',{requestKey:'run'}).then(()=>assert.fail('it plays'),e=>e)
  assert.equal(why.code,'project_not_playable')
  await assert.rejects(ask('runtime.open',{requestKey:'open'}),{code:why.code,message:why.message})
  assert.deepEqual((await ask('runtime.list')).instances,[])
})

test('a player that is killed costs its own game and no other',{timeout:120_000},async t=>{
  const {ask,open}=await serve(t)
  const one=await open('one'),two=await open('two')
  process.kill(one.pid,'SIGKILL')
  await until(async()=>(await ask('runtime.list')).instances.length===1,'noticing the end')
  await assert.rejects(one.look(),e=>e.code==='live_ended'&&/The player of this game (ended with|closed its connection)/.test(e.message))
  assert.equal((await two.look()).game.state,'running')
})

test('no player outlives its service, however that ends',{timeout:180_000},async t=>{
  for(const way of ['shutdown','kill']){
    const {child,ended,ask,open}=await serve(t)
    const {pid}=await open('one')
    assert.ok(lives(pid))
    if(way==='kill')child.kill('SIGKILL');else await ask('daemon.shutdown')
    await ended
    await until(()=>!lives(pid),`the end of the player after ${way}`)
  }
})
