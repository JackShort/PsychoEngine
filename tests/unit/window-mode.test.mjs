import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'

// Exercise the stock host's actual route → worker feedback → platform command
// round trip, with stand-ins for DOM input, browser activation and the worker.
const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
const block=(a,b)=>host.slice(host.indexOf(a),host.indexOf(b,host.indexOf(a)))
const settled=()=>new Promise(resolve=>setImmediate(resolve))
function player(){
  const listeners={},bind=(name,fn)=>{listeners[name]=fn}
  const root={requestFullscreen(){requests.push('enter');return transition}}
  const requests=[],doc={documentElement:root,fullscreenElement:null,fullscreenEnabled:true,
    exitFullscreen(){requests.push('leave');return transition},addEventListener:bind}
  let resolve,reject
  const transition=new Promise((ok,fail)=>{resolve=ok;reject=fail})
  const noop=()=>{},target={addEventListener:bind},activation={isActive:true}
  const ctx={ready:true,phase:'menu',startupGate:null,events:[],focused:true,document:doc,
    navigator:{userActivation:activation},surface:target,entry:target,addEventListener:bind,
    composing:false,axes:[],bindingState:{},cursor:{arm:noop},feedback:{},fingers:new Map(),
    sound:noop,cursorSync:noop,consumeXrGesture:noop,device:noop,accessibility:noop,
    resetPresentation:noop,size:()=>({}),watchViewport:noop,view:{},cut:false}
  const {read,feedback}=vm.runInNewContext([
    block('const windowGestures=','function change('),block('function command(','function pollDevices('),
    block('function actions()','function receive('),
    'actions();({read:windowDisplay,feedback:feedbackReceived})'
  ].join('\n'),ctx)
  const click=(trusted=true)=>listeners.pointerup({type:'pointerup',pointerType:'mouse',button:0,isTrusted:trusted})
  const key=()=>listeners.keydown({code:'ArrowLeft',key:'ArrowLeft',isTrusted:true,preventDefault:noop})
  const set=mode=>feedback({commands:[{kind:'platform',name:'windowMode',data:{mode}}]},ctx.events.splice(0))
  const change=active=>{doc.fullscreenElement=active?root:null;listeners.fullscreenchange()}
  return {read,click,key,set,change,requests,doc,activation,ctx,resolve,reject}
}

test('browser displays supported modes and follows actual transitions and Escape',async()=>{
  const p=player()
  assert.deepEqual([...p.read().windowModes],['windowed','fullscreen'])
  p.click()
  p.set('fullscreen')
  assert.equal(p.read().windowMode,'windowed')
  assert(p.read().windowPending)
  p.click()
  p.set('fullscreen')
  assert.deepEqual(p.requests,['enter'])
  p.change(true)
  p.resolve()
  await settled()
  assert.equal(p.read().windowMode,'fullscreen')
  assert.equal(p.read().windowPending,false)
  p.change(false)
  assert.equal(p.read().windowMode,'windowed')
  assert.equal(p.ctx.cut,true)
  assert.equal(p.read().windowError,null)
  p.change(true)
  p.key()
  p.set('windowed')
  assert.deepEqual(p.requests,['enter','leave'])
  p.change(false)
  await settled()
  assert.equal(p.read().windowPending,false)
})

test('the gesture belongs only to its own batch and must retain browser activation',()=>{
  const p=player()
  p.click()
  p.set('windowed')
  p.set('fullscreen')
  p.click(false)
  p.set('fullscreen')
  p.activation.isActive=false
  p.key()
  p.set('fullscreen')
  p.activation.isActive=true
  p.set('fullscreen')
  assert.deepEqual(p.requests,[])
  assert(p.read().windowError)
  assert.equal(p.read().windowPending,false)
})

test('unsupported and embedded hosts do not offer or take over fullscreen',()=>{
  const p=player()
  p.click()
  p.set('borderless')
  assert(p.read().windowError)
  for(const overrides of [{fullscreenEnabled:false},{fullscreenEnabled:true,fullscreenElement:{}},
    {fullscreenElement:null,exitFullscreen:undefined}]){
    Object.assign(p.doc,overrides)
    assert.deepEqual([...p.read().windowModes],['windowed'])
    p.click()
    p.set('fullscreen')
    assert(p.read().windowError)
  }
  assert.deepEqual(p.requests,[])
})

test('denied requests release pending state without changing reported mode',async()=>{
  const p=player()
  p.click()
  p.set('fullscreen')
  p.reject(Error('denied'))
  await settled()
  assert.equal(p.read().windowMode,'windowed')
  assert(p.read().windowError)
  assert(!p.read().windowPending)
  p.doc.documentElement.requestFullscreen=()=>{throw Error('not available')}
  p.key()
  p.set('fullscreen')
  assert(p.read().windowError)
  assert(!p.read().windowPending)
})
