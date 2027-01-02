// scripts/with-env node tests/e2e/modifier-input.mjs
// DESKTOP_PLAYER additionally exercises the native window with the same game.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join,resolve} from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile,observe,openGPU,serve,opened} from '../runtime/harness.mjs'

const root=fileURLToPath(new URL('../..',import.meta.url))
const work=mkdtempSync(join(tmpdir(),'pe-modifier-input-'))
const project=join(work,'game'),content=join(project,'dist/web')
const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:join(work,'state')}
delete env.ENGINE_SESSION
delete env.ENGINE_SOCKET
let session,server,browser
function call(op,data={}){
  const input=JSON.stringify({session,byHand:true,...data})
  try{return JSON.parse(execFileSync(process.env.ENGINE_BIN||engineFile(root),[op,'-'],{cwd:root,input,env,encoding:'utf8'}))}
  catch(e){throw Error(op+' '+(e.stdout||e.message))}
}
const controls={move:false,actions:[
  {id:'click',key:null,mouse:0},{id:'altClick',key:'Option+Mouse0'},{id:'combo',key:'Alt+Shift+Mouse0'},
  {id:'control',key:'Control'},{id:'shift',key:'Shift'},{id:'alt',key:['AltLeft','AltRight']},{id:'meta',key:'CommandLeft'},
  {id:'chord',key:'Control+Shift+KeyJ'},{id:'plain',key:'KeyQ'},{id:'bind',key:'KeyR'}
]}
const play={sdk:{version:1},state:{click:0,altClick:0,combo:0,chord:0,plain:0},controls}
const script=`@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let click = cs.u64_or("click", 0u64) catch { _ => 0u64 }
    let alt_click = cs.u64_or("altClick", 0u64) catch { _ => 0u64 }
    let combo = cs.u64_or("combo", 0u64) catch { _ => 0u64 }
    let chord = cs.u64_or("chord", 0u64) catch { _ => 0u64 }
    let plain = cs.u64_or("plain", 0u64) catch { _ => 0u64 }
    let flags_raw = std.text.from_utf8_lossy(cs.field("flags").raw() catch { _ => "null" })
    let inp = ci.field("input") catch { _ => std.json.Cursor.new("{}") }
    let pr = inp.field("pressed") catch { _ => std.json.Cursor.new("[]") }
    while (pr.next_elem() catch { _ => .None }) is .Some(ev) {
        let name = ev.as_str() catch { _ => "" }
        if name == "click" { click += 1u64 }
        else if name == "altClick" { alt_click += 1u64 }
        else if name == "combo" { combo += 1u64 }
        else if name == "chord" { chord += 1u64 }
        else if name == "plain" { plain += 1u64 }
    }
    let ui_it = ci.field("uiEvents") catch { _ => std.json.Cursor.new("[]") }
    while (ui_it.next_elem() catch { _ => .None }) is .Some(ev) {
        let kind = ev.str_or("kind", "") catch { _ => "" }
        if kind == "pointer" {
            flags_raw = std.text.from_utf8_lossy(ev.field("flags").raw() catch { _ => "null" })
        }
    }
    let st = "{\\"click\\":\${click},\\"altClick\\":\${alt_click},\\"combo\\":\${combo},\\"chord\\":\${chord},\\"plain\\":\${plain},\\"flags\\":\${flags_raw}}"
    .Ok("{\\"state\\":\${st},\\"ui\\":\${st}}")
}
`
const ui={
  css:'screen{padding:12px;gap:8px}button{width:140px;height:40px;background:#283644;color:white}',
  jsx:`
function view(u){
  if(u.game.phase==='menu')return <screen>
    <button id="start" onPress="start">Start</button>
    <button id="bind" onPress="bind">Bind</button>
  </screen>
  return <screen><button id="tile" onPointerDown="pointer">Tile</button></screen>
}
function handle(e){
  if(e.action==='start')command('start')
  if(e.action==='bind')command('rebind',{ref:'bind+',listen:true})
  if(e.action==='pointer'){
    const d=e.detail
    send({kind:'pointer',flags:[d.shift,d.ctrl,d.alt,d.meta,d.control]})
  }
}`
}
function check(report){
  assert.deepEqual(report.errors,[])
  const h=report.hud.play
  assert.deepEqual([h.click,h.altClick,h.combo,h.chord,h.plain],[1,2,1,1,0])
  assert.deepEqual(h.flags,[true,false,true,true,true])
  assert.deepEqual(report.input.levels,{})
}
function desktop(binary){
  const steps=[
    {wait:{node:'bind'},press:'bind'},{wait:{frames:4},tap:'AltRight'},
    {wait:{frames:4},inspect:'conflict.json'},{press:'bind'},
    {wait:{frames:4},tap:'MetaRight'},{wait:{frames:4},inspect:'side.json'},{press:'bind'},
    {wait:{frames:4},tap:'KeyM',control:true},{wait:{frames:4},inspect:'remap.json'},{press:'bind'},
    {wait:{frames:4},pointer:'pointerdown',x:400,y:200,button:2,alt:true},
    {pointer:'pointerup',x:400,y:200,button:2,alt:true},{wait:{frames:4},inspect:'pointer.json'},
    {press:'start'},{wait:{phase:'playing',tick:3},click:[400,200]},
    {wait:{frames:4},key:'AltLeft'},{click:[400,200]},{key:'AltLeft',down:false},
    {wait:{frames:4},key:'AltRight'},{click:[400,200]},
    {wait:{frames:4},key:'ShiftLeft'},{click:[400,200]},{key:'AltRight',down:false},
    {wait:{frames:4},key:'ControlRight'},{tap:'KeyJ'},{key:'ShiftLeft',down:false},{key:'ControlRight',down:false},
    {wait:{frames:4},tap:'KeyQ',meta:true},{press:'tile',shift:true,alt:true,meta:true},
    {wait:{frames:5},key:'AltRight'},{wait:{frames:4},focus:false},{focus:true},
    {wait:{frames:5},inspect:'end.json'}
  ]
  const file=join(work,'input.json')
  writeFileSync(file,JSON.stringify(steps))
  execFileSync(resolve(binary),[content,'--size','640x400','--audio','null','--data',join(work,'data'),'--script',file],
    {cwd:work,timeout:180000,stdio:['ignore','pipe','inherit']})
  const read=name=>JSON.parse(readFileSync(join(work,name+'.json')))
  assert.match(read('conflict').input.error,/both/)
  assert.equal(read('side').input.remap['bind+'],'MetaRight')
  assert.equal(read('remap').input.remap['bind+'],'Control+KeyM')
  assert.equal(read('pointer').input.remap['bind+'],'Alt+Mouse2')
  check(read('end'))
  console.log('PASS desktop modifier input, remap, UI pointer and focus loss')
}
try{
  call('project.create',{path:project,template:'blank',id:'modifier-input',requestKey:'create'})
  const first=call('session.open',{project,branch:'main',requestKey:'open'})
  session=first.session
  const {revision}=call('scene.patch',{base:first.revision,requestKey:'setup',ops:[
    {op:'game.set',field:'play',value:play},{op:'game.set',field:'rules',value:'game'},
    {op:'script.set',id:'game',source:script},{op:'ui.set',source:ui}
  ]})
  const validation=call('project.validate',{revision})
  assert.equal(validation.verdict,'pass',JSON.stringify(validation.issues))
  const {modifiers}=call('ui.schema')
  assert.deepEqual(modifiers.keys,['Control','Shift','Alt','Meta'])
  assert.equal(modifiers.aliases.Option,'Alt')
  assert.equal(modifiers.aliases.Command,'Meta')
  const layout=call('ui.bindings',{revision})
  assert.deepEqual(layout.bindings[1].keys,['Alt+Mouse0'])
  const job=call('build.create',{revision,requestKey:'build'})
  let result=call('job.wait',{job:job.id,timeoutMs:180000})
  if(result.state==='running')result=call('job.wait',{job:job.id,timeoutMs:180000})
  assert.equal(result.state,'succeeded',JSON.stringify(result))
  call('export.web',{build:result.result.build,path:'dist/web',requestKey:'export'})
  if(process.env.DESKTOP_PLAYER)desktop(process.env.DESKTOP_PLAYER)
  server=await serve(content)
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:640,height:400}})
  const errors=observe(page)
  await page.goto(server.url)
  await opened(page)
  await page.evaluate(async()=>{window.report=(await import(document.querySelector('script[type=module]').src)).inspect})
  const wait=(fn,arg)=>page.waitForFunction(fn,arg,{timeout:30000})
  const down=key=>page.keyboard.down(key),up=key=>page.keyboard.up(key)
  async function click(id){
    await wait(id=>report().ui.semantics.some(n=>n.id===id&&n.interactive),id)
    const b=await page.evaluate(id=>report().ui.semantics.find(n=>n.id===id).bounds,id)
    await page.mouse.click(b.x+b.width/2,b.y+b.height/2)
  }
  async function listen(){
    await click('bind')
    await wait(()=>report().input.listening==='bind+')
  }
  await listen()
  await page.keyboard.press('AltRight')
  await wait(()=>report().input.error?.includes('both'))
  await listen()
  await page.keyboard.press('MetaRight')
  await wait(()=>report().input.remap?.['bind+']==='MetaRight')
  await listen()
  await down('ControlLeft')
  await page.keyboard.press('KeyM')
  await up('ControlLeft')
  await wait(()=>report().input.remap?.['bind+']==='Control+KeyM')
  await listen()
  await down('AltLeft')
  await page.mouse.click(400,200,{button:'right'})
  await up('AltLeft')
  await wait(()=>report().input.remap?.['bind+']==='Alt+Mouse2')
  await click('start')
  await wait(()=>report().phase==='playing'&&report().tick>2)
  await page.mouse.click(400,200)
  await wait(()=>report().hud.play.click===1)
  for(const [i,key] of ['AltLeft','AltRight'].entries()){
    await down(key)
    await page.mouse.click(400,200)
    await up(key)
    await wait(n=>report().hud.play.altClick===n,i+1)
  }
  await down('AltRight')
  await down('ShiftLeft')
  await page.mouse.down()
  await wait(()=>report().input.levels.combo===1)
  await up('AltRight')
  await wait(()=>!report().input.levels.combo)
  await page.mouse.up()
  await down('ControlRight')
  await page.keyboard.press('KeyJ')
  await up('ControlRight')
  await up('ShiftLeft')
  await wait(()=>report().hud.play.chord===1)
  // A synthetic shortcut checks default handling without quitting the browser.
  assert.equal(await page.evaluate(()=>dispatchEvent(new KeyboardEvent('keydown',{code:'KeyQ',key:'q',metaKey:true,cancelable:true}))),true)
  await down('MetaLeft')
  await down('ShiftRight')
  await down('AltLeft')
  await click('tile')
  await wait(()=>report().hud.play.flags?.[2]===true)
  await page.evaluate(()=>dispatchEvent(new Event('blur')))
  await page.evaluate(()=>dispatchEvent(new Event('focus')))
  await wait(()=>!Object.keys(report().input.levels).length)
  await up('MetaLeft')
  await up('ShiftRight')
  await up('AltLeft')
  check(await page.evaluate(()=>report()))
  assert.deepEqual(errors,[])
  console.log('PASS browser modifier input, remap, UI pointer, shortcuts and focus loss')
}finally{
  await browser?.close()
  await server?.close()
  if(session)call('session.close',{requestKey:'close'})
  rmSync(work,{recursive:true,force:true})
}
