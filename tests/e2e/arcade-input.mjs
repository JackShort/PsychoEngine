// Exercise the actual Wasm controls with DOM-free device records.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {connect,bindings,pageRules} from '../../web/input.mjs'
import {clock,project,rows} from '../../web/hud.mjs'
const base=process.argv[2]||'target/client'
const player=await import(pathToFileURL(resolve(base,'player.js')))
const module=await WebAssembly.compile(readFileSync(resolve(base,'player_bg.wasm')))
player.initSync({module})
connect(player)

const mapping=bindings({look:true,actions:[{id:'jump',key:'Space'}],axes:[{id:'vertical',positive:'KeyQ',negative:'KeyE'}]})
const forward=mapping.find(b=>b.ref==='moveY+')
assert.deepEqual(forward.keys,['KeyW'])
assert.equal(mapping.find(b=>b.keys.includes('ArrowUp')).id,'lookY')
assert.equal(mapping.find(b=>b.keys.includes('KeyE')).sign,-1)
assert.equal(bindings({move:false,actions:[]}).length,0)
assert.equal(bindings({}, {'moveX+':'KeyJ'}).find(b=>b.ref==='moveX+').keys[0],'KeyJ')
assert.equal(clock(59.1),'1:00')
assert.equal(clock(-.1),'0:00')
const stats=rows([{id:'count',label:'Pulses'},{id:'time',value:55}],{count:0,time:null,range:{label:'Range',value:9}})
assert.deepEqual(stats,[{id:'count',label:'Pulses',value:0},{id:'range',label:'Range',value:9}])
assert.deepEqual(rows([{id:'goal',color:'#aabbcc'}],{goal:[1,2,3]},'position'),[{id:'goal',position:[1,2,3],color:'#aabbcc'}])
const matrix=[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
const pos=v=>project(matrix,v,1000,600)
assert.deepEqual(pos([.5,.5,0]),{x:750,y:150,offscreen:false,angle:0})
assert.equal(pos([3,0,0]).x,968)
assert.ok(Math.abs(pos([-.3,4,0]).y-66)<1e-8)
assert.equal(pos([NaN,0,0]),null)
matrix[15]=-1
assert.equal(pos([1,0,0]).x,968)
assert.equal(pos([0,0,0]).y,546)

const rules=new player.InputRules()
const ask=(mode,fields)=>pageRules('arcade',mode,fields,rules)
const config=ask('configure',{controls:{look:true,actions:[{id:'jump',key:'Ctrl+KeyX'}]}})
assert.equal(config.bindings.length,9)
assert.equal(ask('remap',{ref:'lookX+',code:'ControlLeft+KeyX'}),'L Ctrl+X is assigned to jump.')
assert.equal(ask('remap',{ref:'lookX+',code:'Escape'}),'Choose a key, modifier or combination.')
assert.deepEqual(ask('mouse',{buttons:7}),[[0,true],[1,true],[2,true]])
assert.deepEqual(ask('mouse',{buttons:6}),[[0,false]])
assert.deepEqual(ask('mouse',{buttons:6}),[])
const peek=()=>ask('sample',{elapsed:.1,sensitivity:1})
const poll=(x,b,active=true)=>ask('poll',{active,pads:[{index:1,buttons:[b],axes:[x,0]}]})
assert(poll(1,true).changed)
poll(1,true)
assert.equal(peek().moveX,undefined)
poll(0,false)
assert.equal(poll(1,true).actions[0][2],true)
assert.equal(peek().moveX,1)
ask('drag',{width:720,x:320,y:-30})
assert.deepEqual(peek(),peek())
assert.equal(peek().lookX,1)
ask('commit')
assert.equal(peek().lookX,1)
ask('commit')
assert(Math.abs(peek().lookX-.2)<1e-9)
poll(0,false,false)
assert.equal(poll(0,true,false).menu,'activate')
assert(ask('poll',{active:true,pads:[]}).disconnect)
const hud=(request,fields)=>ask('dashboard',{request,...fields})
const theme=hud('theme',{ui:{style:'noir',direction:'rtl'}})
assert.equal(theme.palette.align,'right')
assert.equal(theme.colors.accent,'#f59481')
const view=hud('state',{baseStats:[{id:'count',max:8},{id:'time',style:'clock'}],stats:{time:59.9,count:4},
  meter:{value:2,max:4,zone:[1,2]},markers:[{position:[0,0,0],label:'A'},{position:[0,0,0],label:'B'}],flash:2,motion:true})
assert.equal(view.meter.spoken,'50% · In range')
assert.equal(view.stats[0].row.fill,.5)
assert.equal(view.stats[1].row.display,'1:00')
assert.equal(view.strength,.08)
matrix[15]=1
const {marks}=hud('draw',{width:1000,height:600,matrix,widths:[20,20],markers:view.markers})
assert(marks[0].record.rect)
assert(!marks[1].record.rect)
for(const [value,decimals]of [[.15,1],[-2.55,1],[2.675,2],[1.125,2],[9.999,2]]){
  const row=hud('state',{stats:[{value,decimals}]}).stats[0].row
  assert.equal(row.display,value.toFixed(decimals))
}
const plan=(request,fields)=>ask('shell',{request,...fields})
const boot=plan('boot',{env:{width:1280,height:780,cores:4,dpr:2,motion:true},saved:{volume:.35,motion:42}})
assert.equal(boot.display.quality,'compact')
assert.equal(boot.display.width,1182)
assert.equal(boot.prefs.volume,.35)
assert(boot.prefs.motion)
const frame={phase:'menu',now:100,deadline:100,camera:{eye:[1,2,3],target:[0,0,0],fov:90},portrait:true}
assert.equal(plan('frame',frame).camera.fov,105)
assert.equal(plan('frame',{...frame,now:99}),null)
assert.equal(plan('frame',{phase:'replay',tick:49,end:50,stamp:10,now:200}).elapsed,1/60)
assert.equal(plan('navigate',{input:'accept',phase:'menu',saved:true}),'resume')
assert.equal(plan('navigate',{input:'back',phase:'starting',opening:true}),'leave')
assert.equal(plan('turnBack',{opening:true,pointer:true,since:100}),false)
assert.equal(plan('turnBack',{opening:true,pointer:true,since:400}),true)
assert.equal(plan('turnBack',{opening:true,pointer:false,since:0}),true)
assert.equal(plan('turnBack',{opening:false,pointer:false,since:0}),false)
const items=[{slot:'last',date:9},{slot:'auto',date:1},{slot:'manual',date:8}]
assert.equal(plan('records',{items}).resume.index,2)
assert.deepEqual(plan('records',{foreign:[{slot:'auto',date:2},{slot:'manual',date:9}]}).resume,
  {foreign:true,index:1})
const brushes=hud('brushes',{})
assert.equal(brushes.paths.bracket.copies,4)
assert.equal(brushes.paths.arrow.turn,true)
assert.equal(brushes.paths.dot.arc,.32)
assert(brushes.focus.stroke>brushes.normal.stroke)
const receipt={expected:8,sequence:8,run:2,owner:2,phase:'playing',input:true,elapsed:1/60,tick:9,last:8,changed:true}
const reply=extra=>plan('receipt',{...receipt,...extra})
assert.deepEqual(reply(),{current:true,release:false,commit:true,trace:true,first:false,draw:true})
assert.equal(reply({sequence:7}),null)
assert(!reply({owner:1}).current)
assert(!reply({busy:true}).commit)
assert(!reply({tick:8}).commit)
assert(!reply({elapsed:0}).commit)
assert(!reply({neutral:true}).commit)
assert(reply({neutral:true}).release)
assert(reply({phase:'loading'}).first)
assert(reply({phase:'replay'}).draw)
assert(!reply({phase:'replay'}).commit)
assert.equal(plan('seeked',{id:'old',pending:'new'}),'')
assert.equal(plan('seeked',{id:'new',pending:'new',desired:9,tick:8}),'again')
assert.equal(plan('seeked',{id:'new',pending:'new',desired:9,tick:9}),'play')
assert.equal(plan('return',{phase:'paused'}),'paused')
assert.equal(plan('return',{phase:'playing'}),'menu')
assert.equal(plan('controller',{menu:'activate',interactive:true}).action,'click')
assert.equal(plan('controller',{menu:'activate',interactive:false}).action,'accept')
assert.equal(plan('controller',{adjust:-1,range:true}).action,'lower')
assert.equal(plan('controller',{adjust:1,select:true}).action,'select')
assert.deepEqual(plan('controller',{cycle:1,adjust:-1,select:true}),{action:'cycle',direction:1})
// A live page no longer awaiting restore must let that worker discard its slices.
const page=readFileSync(new URL('../../web/arcade.mjs',import.meta.url),'utf8')
const cut=(a,b)=>page.slice(page.indexOf(a),page.indexOf(b,page.indexOf(a)))
const check=(operation,press)=>{
  const posted=[]
  const run=Function('plan','operation','post','screen','show','phase','tellForeign','comeBack','now',`
    let replay,cut,left,shown=0
    ${cut('function menu(){','function pause(){')}
    ${cut('function turnBack(e){','function comeBack(')}
    if(${press===null})menu()
    else turnBack(${press==='escape'?'undefined':'{}'})
    return operation
  `)
  const current=run(plan,operation,msg=>posted.push(msg),()=>({}),()=>{},()=>{},()=>{},()=>{},()=>press)
  return {current,posted}
}
const save={id:'open-1',item:{record:''},previous:'menu'}
assert.deepEqual(check(save,null),{current:null,posted:['leaveSave']})
assert.deepEqual(check({id:'new'},null),{current:null,posted:[]})
assert.deepEqual(check(save,100),{current:save,posted:[]})
assert.deepEqual(check(save,400),{current:null,posted:['leaveSave']})
assert.deepEqual(check(save,'escape'),{current:null,posted:['leaveSave']})
rules.free()
console.log('PASS single-seat bindings, analog motion, menu buttons and HUD')
