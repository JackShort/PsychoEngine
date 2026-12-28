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
rules.free()
console.log('PASS single-seat bindings, analog motion, menu buttons and HUD')
