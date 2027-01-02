// scripts/with-env node tests/e2e/ui-start-event.mjs
// Exercise real portable UI command packets across the player's asynchronous
// reset boundary. Only the simulation records what made it through.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtempSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile,openGPU,serve,opened} from '../runtime/harness.mjs'

const root=fileURLToPath(new URL('../..',import.meta.url))
const work=mkdtempSync(join(tmpdir(),'ui-start-'))
const project=join(work,'game')
const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:join(work,'state')}
delete env.ENGINE_SESSION
delete env.ENGINE_SOCKET
let session,server,browser
function call(op,data={}){
  const input=JSON.stringify({session,byHand:true,...data})
  try{
    return JSON.parse(execFileSync(engineFile(root),[op,'-'],{cwd:root,input,env,encoding:'utf8'}))
  }catch(e){throw Error(op+': '+(e.stdout||e.message))}
}
const play={sdk:{version:1},state:{seen:[],moves:0},
  controls:{move:true,actions:[{id:'fire',label:'Fire',key:'Space'}]}}
const script=[
  '@deterministic',
  'pub fn step(state: str, input: str) -> Result<str, str> {',
  '    let cs = std.json.Cursor.new(state)',
  '    let ci = std.json.Cursor.new(input)',
  '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }',
  '    let seed = ci.u64_or("seed", 0u64) catch { _ => 0u64 }',
  '    let moves = cs.u64_or("moves", 0u64) catch { _ => 0u64 }',
  '    let mx = ci.f64_or("move_x", 0.0f64) catch { _ => 0.0f64 }',
  '    let fire = ci.bool_or("fire", false) catch { _ => false }',
  '    if mx != 0.0f64 || fire {',
  '        moves += 1u64',
  '    }',
  '    let seen_buf = std.bytes.Bytes.with_capacity(256u64)',
  '    seen_buf.push_str("[")',
  '    let first_s = true',
  '    let prev_it = cs.field("seen") catch { _ => std.json.Cursor.new("[]") }',
  '    while (prev_it.next_elem() catch { _ => .None }) is .Some(item) {',
  '        if !first_s {',
  '            seen_buf.push_str(",")',
  '        }',
  '        let raw_item = std.text.from_utf8_lossy(item.raw() catch { _ => "[]" })',
  '        seen_buf.push_str(raw_item)',
  '        first_s = false',
  '    }',
  '    let ev_it = ci.field("uiEvents") catch { _ => std.json.Cursor.new("[]") }',
  '    while (ev_it.next_elem() catch { _ => .None }) is .Some(ev) {',
  '        let kind = ev.str_or("kind", "") catch { _ => "" }',
  '        if !first_s {',
  '            seen_buf.push_str(",")',
  '        }',
  '        seen_buf.push_str("[\\"${kind}\\",${tick}]")',
  '        first_s = false',
  '    }',
  '    seen_buf.push_str("]")',
  '    let seen_json = seen_buf.into_str_lossy()',
  '    .Ok("{\\"state\\":{\\"seen\\":${seen_json},\\"moves\\":${moves}},\\"ui\\":{\\"seen\\":${seen_json},\\"moves\\":${moves},\\"seed\\":${seed}}}")',
  '}',
  '',
].join('\n')
const ui={
  presentation:{audio:{ambient:'wind'}},
  css:'screen{padding:16px;gap:12px}button{width:170px;height:46px;background:#283644;color:white}',
  jsx:`
function view(u){
  if(u.game.phase==='menu')return <screen>
    <button id="start" onPress="start">Start</button>
    <button id="quiet" onPress="quiet">Start muted</button>
    <button id="fresh" onPress="fresh">New session</button>
  </screen>
  if(u.game.phase==='paused')return <screen>
    <button id="settings" onPress="settings">{u.state.saved?'Saved':'Settings'}</button>
    <button id="resume" onPress="resume">Resume</button>
    <button id="restart" onPress="restart">Restart</button>
    <button id="exit" onPress="exit">Exit</button>
    <button id="sound" onPress="sound">Sound</button>
  </screen>
  return <screen>
    <button id="pause" onPress="pause">Pause</button>
    <button id="sound" onPress="sound">Sound</button>
  </screen>
}
function handle(e,s){
  if(e.action==='fresh'){
    s.fresh=true
    command('start',{seed:'session'})
    send({kind:e.action})
  }else if(e.action==='start'||e.action==='restart'){
    if(e.action==='restart'&&s.fresh)command('restart',{seed:'session'})
    else command(e.action)
    send({kind:e.action})
  }else if(e.action==='settings'){
    send({kind:'settings'})
    s.saved=true
  }else if(e.action==='pause'){
    s.saved=false
    emit('fire')
    command('pause')
  }else if(e.action==='resume'){
    send({kind:'apply'})
    command('resume')
  }else if(e.action==='quiet'){
    command('audio',{sound:false})
    command('start')
  }else if(e.action==='sound')command('audio',{sound:true})
  else if(e.action==='exit')command('menu')
}`
}

try{
  call('project.create',{path:project,template:'blank',id:'ui-start',requestKey:'create'})
  const first=call('session.open',{project,branch:'main',requestKey:'open'})
  session=first.session
  const {revision}=call('scene.patch',{base:first.revision,requestKey:'setup',ops:[
    {op:'game.set',field:'play',value:play},
    {op:'game.set',field:'rules',value:'game'},
    {op:'script.set',id:'game',source:script},
    {op:'ui.set',source:ui},
  ]})
  const job=call('build.create',{revision,requestKey:'build'})
  const result=call('job.wait',{job:job.id,timeoutMs:120000})
  assert.equal(result.state,'succeeded',JSON.stringify(result))
  call('export.web',{build:result.result.build,path:'dist/web',requestKey:'export'})
  server=await serve(join(project,'dist/web'))
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:640,height:400}})
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.goto(server.url)
  await opened(page)
  await page.evaluate(async()=>{window.report=(await import(document.querySelector('script[type=module]').src)).inspect})
  const wait=async(fn,arg)=>{await page.waitForFunction(fn,arg,{timeout:30000})}
  async function click(id){
    await wait(id=>report().ui.semantics.some(n=>n.id===id&&n.interactive),id)
    const b=await page.evaluate(id=>report().ui.semantics.find(n=>n.id===id).bounds,id)
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
  }
  async function check(seen,after=0,moves=0){
    await wait(t=>report().phase==='playing'&&report().tick>=t+5,after)
    const r=await page.evaluate(()=>report())
    assert.deepEqual(r.errors,[])
    assert.deepEqual(r.hud.play.seen,seen)
    assert.equal(r.hud.play.moves,moves,'stale movement or fire after transition')
  }
  async function saveWhilePaused(){
    await click('pause')
    await click('settings')
    // Require a separate UI packet before resume, restart or exit.
    await wait(()=>report().ui.semantics.some(n=>n.id==='settings'&&n.name==='Saved'))
  }
  await click('start')
  await check([['start',1]])
  // A browser build has 4 MiB of stack below its data, and running out of it
  // stops the game while it loads. The memory starts as zeros, so the lowest
  // byte that is not zero shows how deep the start went.
  const depths=await Promise.all(page.workers().map(w=>w.evaluate(async()=>{
    if(!location.pathname.endsWith('/runtime.mjs'))return null
    const {memory}=(await (await import(new URL('./player.js',location.href))).default())
    const stack=new Uint8Array(memory.buffer,0,4<<20)
    const lowest=stack.findIndex(b=>b)
    return lowest<0?0:stack.length-lowest
  })))
  const depth=depths.find(d=>d)
  console.log('Stack used by the start',Math.round(depth/1024),'KiB')
  assert(depth>0&&depth<=1024*1024,`the start used ${depth} bytes of the 4 MiB stack`)
  // Pause with the movement key still down. The level and the uncommitted
  // fire pulse should be cleared even though the settings must survive.
  await page.keyboard.down('KeyD')
  await wait(()=>report().hud.play.moves>0)
  await saveWhilePaused()
  const [paused,moves]=await page.evaluate(()=>[report().tick,report().hud.play.moves])
  await click('resume')
  await check([['start',1],['settings',paused+1],['apply',paused+1]],paused,moves)
  await page.keyboard.up('KeyD')
  await saveWhilePaused()
  await click('restart')
  await check([['restart',1]])
  await saveWhilePaused()
  await click('exit')
  await click('start')
  await check([['start',1]])
  await click('pause')
  await click('exit')
  await click('fresh')
  await check([['fresh',1]])
  const chosen=await page.evaluate(()=>report().hud.play.seed)
  assert(Number.isInteger(chosen)&&chosen>0&&chosen<=0xffffffff)
  assert.equal(await page.evaluate(()=>report().hud.seed),chosen)
  await click('pause')
  await click('restart')
  await check([['restart',1]])
  assert.equal(await page.evaluate(()=>report().hud.play.seed),chosen)
  // The first click opens the audio output, and a mute can arrive before it
  // is ready. Turning sound on later must not wait for another key or click.
  for(const paused of [false,true]){
    await page.reload()
    await opened(page)
    await page.evaluate(async()=>{window.report=(await import(document.querySelector('script[type=module]').src)).inspect})
    await click('quiet')
    await wait(()=>report().phase==='playing'&&report().tick>=30)
    assert.equal((await page.evaluate(()=>report().audio)).running,false)
    if(paused){
      await click('pause')
      // Both screens have a sound button. Wait for the paused one.
      await wait(()=>report().ui.semantics.some(n=>n.id==='resume'))
    }
    await click('sound')
    await wait(()=>report().audio.state==='running')
    if(paused)await click('resume')
    await wait(()=>report().audio.running&&report().audio.peak>0)
  }
  assert.deepEqual(errors,[])
  console.log('Portable UI start, paused settings, resume, restart and return to menu passed')
}finally{
  await browser?.close()
  await server?.close()
  if(session)call('session.close',{requestKey:'close'})
  rmSync(work,{recursive:true,force:true})
}
