// Exercise web/platform.mjs's actual composition, accessibility, keydown, blur
// and deferred timer adapter against the compiled entry/key surface protocol.
// Compiled Rust and Venom state machines are tested in:
//   crates/render/src/input/surface/entry.rs
//   targets/player-web/src/surface_entry.blood
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {keyFlags,pointerFlags} from '../../web/input.mjs'

const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
const block=(a,b)=>{
  const start=host.indexOf(a)
  assert.notEqual(start,-1,'missing anchor '+a)
  const end=host.indexOf(b,start)
  assert.notEqual(end,-1,'missing end anchor '+b)
  return host.slice(start,end)
}

// Reference model matching the compiled Surface::request ("entry" & "key")
// state machine so the real web/platform.mjs adapter can be exercised with
// deterministic timer ordering without needing a prebuilt Wasm artifact.
function compiledSurfaceRules(){
  const calls=[]
  let editor='',composing=false,nextCommit=0,pendingEcho=null
  const MODIFIERS=new Set(['ShiftLeft','ShiftRight','ControlLeft','ControlRight','AltLeft','AltRight','MetaLeft','MetaRight'])
  return {
    calls,
    surfaceIntent(raw){
      const q=JSON.parse(raw)
      calls.push(q)
      if(q.kind==='actions')return JSON.stringify({})
      if(q.kind==='key'){
        if(!q.listening&&!q.isComposing&&!composing&&(q.editing||editor!=='')&&!MODIFIERS.has(q.code)&&q.character!=='Process'){
          pendingEcho=null
        }
        if(q.editing&&q.editor&&q.code==='Backspace')return JSON.stringify({prevent:true,editor:'Backspace',control:false})
        return JSON.stringify({})
      }
      if(q.kind==='entry'){
        switch(q.mode){
          case 'editor':{
            const next=typeof q.editor==='string'?q.editor:''
            if(editor!==next){editor=next;composing=false;pendingEcho=null}
            return JSON.stringify({composing})
          }
          case 'blur':
            composing=false;pendingEcho=null
            return JSON.stringify({composing:false})
          case 'compositionstart':
            composing=editor!==''
            pendingEcho=null
            return JSON.stringify({composing})
          case 'compositionupdate':
            if(!composing||editor==='')return JSON.stringify({composing:false})
            return JSON.stringify({composing:true,route:{type:'composition',text:typeof q.text==='string'?q.text:'',node:editor}})
          case 'compositionend':{
            if(!composing||editor==='')return JSON.stringify({composing:false})
            composing=false
            const data=typeof q.text==='string'?q.text:''
            const event={type:'compositionend',text:data,node:editor}
            if(data===''){pendingEcho=null;return JSON.stringify({composing:false,route:event})}
            const token=++nextCommit
            pendingEcho={token,text:data}
            return JSON.stringify({composing:false,route:event,expire:token})
          }
          case 'expire':
            if(Number.isInteger(q.token)&&q.token>0&&pendingEcho&&pendingEcho.token===q.token)pendingEcho=null
            return JSON.stringify({composing})
          case 'paste':{
            if(composing||editor==='')return JSON.stringify({composing})
            const data=typeof q.text==='string'?q.text:''
            if(data==='')return JSON.stringify({composing:false})
            pendingEcho=null
            return JSON.stringify({composing:false,route:{type:'paste',text:data,node:editor}})
          }
          case 'input':{
            if(q.isComposing||composing||editor==='')return JSON.stringify({composing})
            const key=q.inputType==='deleteContentBackward'?'Backspace'
              :(q.inputType==='deleteContentForward'||q.inputType==='deleteByCut')?'Delete'
              :q.inputType==='insertLineBreak'?'Enter':null
            if(key){pendingEcho=null;return JSON.stringify({composing:false,route:{type:'key',key,node:editor}})}
            const data=typeof q.text==='string'?q.text:''
            if(data==='')return JSON.stringify({composing:false})
            const prev=pendingEcho
            pendingEcho=null
            if(prev&&prev.text===data)return JSON.stringify({composing:false})
            return JSON.stringify({composing:false,route:{type:'text',text:data,node:editor}})
          }
        }
      }
      return JSON.stringify({})
    }
  }
}

function makeElement(tagName='DIV'){
  const attrs=new Map(),listeners=new Map()
  return {
    tagName,hidden:false,dir:'ltr',value:'',textContent:'',dataset:{},
    selectionStart:0,selectionEnd:0,selectionDirection:'forward',
    children:[],
    setAttribute(k,v){attrs.set(k,String(v))},
    getAttribute(k){return attrs.get(k)??null},
    removeAttribute(k){attrs.delete(k)},
    focus(){},
    setSelectionRange(lo,hi,dir){this.selectionStart=lo;this.selectionEnd=hi;this.selectionDirection=dir},
    replaceChildren(...els){this.children=els},
    addEventListener(type,fn){listeners.set(type,fn)},
    fire(type,event={}){listeners.get(type)?.(event)},
  }
}

function harness(){
  const winListeners=new Map(),docListeners=new Map()
  const entry=makeElement('TEXTAREA'),surface=makeElement('CANVAS'),mirror=makeElement('DIV')
  const timers=[],routed=[]
  const rules=compiledSurfaceRules()
  const noop=()=>{}
  const doc={
    documentElement:{lang:''},
    activeElement:null,
    hidden:false,
    createElement:tag=>makeElement(tag.toUpperCase()),
    addEventListener:(type,fn)=>docListeners.set(type,fn),
  }
  const ctx={
    document:doc,entry,surface,mirror,
    addEventListener:(type,fn)=>winListeners.set(type,fn),
    setTimeout:(fn,ms)=>{timers.push({fn,ms});return timers.length},
    ready:true,focused:true,phase:'menu',feedback:{editing:false},semantics:[],
    rules,bindingState:{},cursor:{locked:false,arm:noop,release:noop,lossPolicy:()=>({})},
    haptics:{stop:noop},pads:{drop:()=>false},events:[],
    inGame:()=>false,now:()=>100,lastTickTimeMs:0,releasedAt:-Infinity,
    keyFlags,pointerFlags,sound:noop,device:noop,resetInput:noop,deviceState:()=>({}),
    change:noop,consumeXrGesture:noop,watchViewport:noop,resetPresentation:noop,size:()=>({}),
    view:{},cut:false,windowError:null,closeQuietOutput:noop,progress:null,audio:null,loadUnseen:noop,
    input:{keyUp:noop,report:noop,modifiers:()=>0},
    route:e=>routed.push({...e}),
  }
  const api=vm.runInNewContext([
    block('let composing=','// Keep the actual recording'),
    block('function intent(','function command('),
    block('function actions()','// A hidden tab draws no loading screen'),
    'actions();({accessibility,get composing(){return composing},get lastEditor(){return lastEditor}})'
  ].join('\n'),ctx)
  const focusField=(id,value='')=>{
    ctx.feedback={editing:!!id,focus:id||null}
    api.accessibility({
      editing:!!id,
      focus:id||null,
      semantics:id?[{id,role:'textbox',name:id,value}]:[],
    })
  }
  const fireWin=(type,event={})=>winListeners.get(type)?.(event)
  const runTimer=index=>{
    const item=timers[index]
    assert.ok(item,'missing timer '+index)
    timers[index]=null
    item.fn()
  }
  return {api,ctx,entry,rules,timers,routed,focusField,fireWin,runTimer}
}

test('web/platform.mjs delegates composition echo lifetime to compiled surfaceIntent without JS justCommitted state',()=>{
  assert.doesNotMatch(host,/\bjustCommitted\b/)
  assert.match(host,/entryEvent\('expire',\{token:action\.expire\}\)/)
})

test('same-value double IME commit with interleaved first expiry suppresses second echo without a third edit (ER-256)',()=>{
  const h=harness()
  h.focusField('name')

  // Commit #1 ("明")
  h.entry.fire('compositionstart')
  h.entry.fire('compositionupdate',{data:'ming'})
  h.entry.fire('compositionend',{data:'明'})
  assert.equal(h.timers.length,1)

  // Commit #2 ("明") in the same field before timer #1 runs.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionupdate',{data:'ming'})
  h.entry.fire('compositionend',{data:'明'})
  assert.equal(h.timers.length,2)

  // Deliver timer #1 (stale expiry for Commit #1) BEFORE Commit #2's input echo.
  h.runTimer(0)
  h.entry.fire('input',{isComposing:false,inputType:'insertCompositionText',data:'明'})
  h.runTimer(1)

  const committed=h.routed.filter(e=>e.type==='compositionend'||e.type==='text')
  assert.deepEqual(committed,[
    {type:'compositionend',text:'明',node:'name'},
    {type:'compositionend',text:'明',node:'name'},
  ])
  const expires=h.rules.calls.filter(c=>c.kind==='entry'&&c.mode==='expire').map(c=>c.token)
  assert.deepEqual(expires,[1,2])
})

test('delayed events, field changes, focus loss and ordinary keystrokes preserve exact edit boundaries (ER-256)',()=>{
  const h=harness()
  h.focusField('first')

  // Delayed expiry during an active composition must keep composing=true and avoid clobbering entry.value.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'日'})
  h.entry.fire('compositionstart')
  h.entry.value='hon'
  h.runTimer(0)
  assert.equal(h.api.composing,true)
  h.focusField('first','日')
  assert.equal(h.entry.value,'hon')
  h.entry.fire('compositionend',{data:'本'})

  // Switching to a second field clears pending echo so typing the same value in the new field submits.
  h.focusField('second')
  h.entry.fire('input',{isComposing:false,inputType:'insertText',data:'本'})
  assert.deepEqual(h.routed.at(-1),{type:'text',text:'本',node:'second'})

  // Stale timer from field #1 cannot clear a fresh commit's echo in field #2.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'本'})
  h.runTimer(1)
  const beforeEcho=h.routed.length
  h.entry.fire('input',{isComposing:false,inputType:'insertFromComposition',data:'本'})
  assert.equal(h.routed.length,beforeEcho)
  h.runTimer(2)

  // Focus loss (blur) clears composition/echo while keeping the field editable on refocus.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'明'})
  h.fireWin('blur')
  assert.equal(h.api.composing,false)
  h.entry.fire('compositionend',{data:'late'})
  h.entry.fire('input',{isComposing:false,inputType:'insertText',data:'明'})
  assert.deepEqual(h.routed.at(-1),{type:'text',text:'明',node:'second'})
  h.runTimer(3)

  // Ordinary keystroke immediately following composition (before expiry) is never swallowed as an echo.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'a'})
  h.fireWin('keydown',{code:'KeyA',key:'a',isComposing:false,repeat:false,preventDefault(){}})
  h.entry.fire('input',{isComposing:false,inputType:'insertText',data:'a'})
  assert.deepEqual(h.routed.at(-1),{type:'text',text:'a',node:'second'})
  h.runTimer(4)

  // Bare modifier keydown does NOT retire a pending echo, while paste DOES retire it.
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'k'})
  h.fireWin('keydown',{code:'ShiftLeft',key:'Shift',isComposing:false,repeat:false,shiftKey:true,preventDefault(){}})
  const beforeK=h.routed.length
  h.entry.fire('input',{isComposing:false,inputType:'insertText',data:'k'})
  assert.equal(h.routed.length,beforeK)
  h.runTimer(5)

  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:'p'})
  h.entry.fire('paste',{preventDefault(){},clipboardData:{getData:()=>'p'}})
  assert.deepEqual(h.routed.at(-1),{type:'paste',text:'p',node:'second'})
  h.entry.fire('input',{isComposing:false,inputType:'insertText',data:'p'})
  assert.deepEqual(h.routed.at(-1),{type:'text',text:'p',node:'second'})
  h.runTimer(6)

  // Cancelled empty composition schedules no timer and preserves Backspace input.
  const timerCount=h.timers.length
  h.entry.fire('compositionstart')
  h.entry.fire('compositionend',{data:''})
  assert.equal(h.timers.length,timerCount)
  h.entry.fire('input',{isComposing:false,inputType:'deleteContentBackward',data:null})
  assert.deepEqual(h.routed.at(-1),{type:'key',key:'Backspace',node:'second'})

  // Blur before rules initialization is safe.
  h.ctx.rules=null
  assert.doesNotThrow(()=>h.fireWin('blur'))
  assert.equal(h.api.composing,false)
})
