import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {Resolution,ANTI_ALIASING_MODES,outputPreference,sceneSize} from '../../web/resolution.mjs'
import {keyFlags,pointerFlags,systemKey} from '../../web/input.mjs'

// Exercise the stock host's actual route → worker feedback → platform command
// round trip, with stand-ins for DOM input, browser activation and the worker.
const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
const block=(a,b)=>host.slice(host.indexOf(a),host.indexOf(b,host.indexOf(a)))
const settled=()=>new Promise(resolve=>setImmediate(resolve))

// The browser host's saved settings, viewport, and platform command handler.
function graphics(store){
  const ctx={sceneSize,outputPreference,ANTI_ALIASING_MODES,profile:'compact',Resolution,
    localStorage:store,innerWidth:960,innerHeight:600,devicePixelRatio:2,currentFrame:()=>0,stereo:null,
    settings:{scale:1},resetPresentation(){},getComputedStyle:()=>({}),byId(){},
    sample:(items,msg)=>items.push(msg),errors:[]}
  const api=vm.runInNewContext([
    block('function preference(','const preferred='),block('const resolution=new Resolution','const shadowKey='),
    block('function size()','// Drop device state'),block('function command(','function pollDevices('),
    `let view=size()
    renderFeatures={spatial:true,antiAliasing:true}
    ;({get view(){return view},read:graphicsDisplay,set:(name,data)=>command({kind:'platform',name,data}),
      resize:()=>{view=size()},support:flags=>{renderFeatures=flags}})`
  ].join('\n'),ctx)
  return {api,ctx}
}
test('three independent graphics choices survive resize and relaunch with stable UI layout',()=>{
  const saved=new Map(),storage={getItem:k=>saved.get(k),setItem:(k,v)=>saved.set(k,v)}
  const {api,ctx}=graphics(storage)
  assert.equal(api.read().antiAliasing,'tsr')
  assert.deepEqual([...api.read().outputSize],[1280,800])
  const viewport=api.view.viewport
  api.set('resolution',{scale:.5})
  api.set('outputResolution',{mode:'900p'})
  api.set('antiAliasing',{mode:'fxaa'})
  assert.deepEqual([...api.read().outputSize],[1440,900])
  assert.deepEqual(api.view.viewport,viewport)
  assert.equal(api.view.scale,.5)
  assert.equal(api.read().antiAliasing,'fxaa')
  assert.equal(ctx.errors.length,0)
  ctx.innerHeight=300;ctx.innerWidth=480;api.resize()
  assert.deepEqual([...api.read().outputSize],[960,600])
  assert.equal(api.read().outputResolution,'900p')
  assert.deepEqual([...api.read().outputResolutions],['auto','540p','900p','native'])
  const reboot=graphics(storage).api,restored=reboot.read()
  assert.equal(reboot.view.scale,.5)
  assert.equal(restored.outputResolution,'900p')
  assert.deepEqual([...restored.outputSize],[1440,900])
  assert.equal(restored.antiAliasing,'fxaa')
})

test('a browser cannot quit and says so',()=>{
  const {api,ctx}=graphics({getItem:()=>null,setItem(){}})
  api.set('quit',{})
  assert.deepEqual([...ctx.errors],['Quit is not available in a browser'])
  assert.match(host,/quit:\{supported:false,requested:false\}/)
})

test('graphics selections require a supported renderer and work without storage',()=>{
  const fail=()=>{throw Error('Browser storage blocked')}
  const {api,ctx}=graphics({setItem:fail,getItem:fail})
  assert.equal(api.read().outputResolution,'auto')
  assert.equal(api.read().antiAliasing,'tsr')
  api.set('antiAliasing',{mode:'off'})
  api.set('outputResolution',{mode:'native'})
  api.set('antiAliasing',{mode:'unknown'})
  api.set('outputResolution',{mode:'2160p'})
  assert.equal(ctx.errors.length,2)
  assert.equal(api.read().antiAliasing,'off')
  assert.equal(api.read().outputResolution,'native')
  ctx.stereo={}
  assert.equal(api.read().outputResolutions,undefined)
  ctx.stereo=null
  api.support({spatial:true,antiAliasing:false})
  assert.equal(api.read().antiAliasingModes,undefined)
  assert(api.read().outputResolutions.includes('native'))
  api.support({spatial:false})
  assert.equal(api.read().outputResolutions,undefined)
  api.set('outputResolution',{mode:'720p'})
  assert.equal(ctx.errors.length,3)
})

test('the worker applies choices on connect, changes only requested targets, and restores after reconnect',async()=>{
  const runtime=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
  const block=(a,b)=>runtime.slice(runtime.indexOf(a),runtime.indexOf(b,runtime.indexOf(a)))
  const calls=[],ctx={
    output:{},g:{},scenery:{},base:null,manifest:{renderer:'spatial'},
    reduced:()=>false,fixedProducts:true,connectOptions(){},pipelineBatch(){},loadGeneration:1,nextGeneration:()=>1,
    held:new Set(),failed:new Set(),interfacePack:null,skyMap:null,coarseMaterials:null,
    queueMaterials(){},discardArm(){},width:1920,height:1200,scale:.5,resolveWidth:1440,resolveHeight:900,
    renderer:null,antiAliasing:'fxaa',now:()=>0,setInterval,clearInterval,
    Renderer:{connect:async(...args)=>{
      calls.push(['connect',...args.slice(5,8),...args.slice(9,11)])
      return {free(){},resize(...args){calls.push(['resize',...args])},
        setAntiAliasing(mode){calls.push(['aa',mode]);return true}}
    }}
  }
  const api=vm.runInNewContext([block('// The device of the newest connection','function queueMaterials('),
    block('function configureTarget(','async function render('),';({connect,configureTarget})'].join('\n'),ctx)
  await api.connect()
  const frame={width:1920,height:1200,scale:.5,resolveWidth:1440,resolveHeight:900,antiAliasing:'fxaa'}
  api.configureTarget(frame)
  api.configureTarget({...frame,antiAliasing:'off'})
  api.configureTarget({...frame,antiAliasing:'off',resolveWidth:1152,resolveHeight:720})
  await api.connect()
  assert.deepEqual(calls,[['connect',1920,1200,.5,1440,900],['aa','fxaa'],['aa','off'],
    ['resize',1920,1200,.5,1152,720],['connect',1920,1200,.5,1152,720],['aa','off']])
})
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
    composing:false,axes:[],bindingState:{},cursor:{arm:noop},feedback:{},rules:null,
    input:null,inGame:()=>false,keyFlags,pointerFlags,systemKey,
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

test('sound turned on by a game waits for a gesture and a visible page',()=>{
  const calls=[],ctx={prefs:{sound:true},document:{hidden:false},
    audio:{settings:()=>calls.push('settings'),unlock:()=>calls.push('unlock')}}
  const {audio,gesture}=vm.runInNewContext([block('let quietOutput,','let composing='),
    block('function command(','function pollDevices('),
    ";({gesture:()=>sound(),audio:data=>command({kind:'platform',name:'audio',data})})"].join('\n'),ctx)
  const set=data=>{calls.length=0;audio(data);return calls.join()}
  assert.equal(set({sound:true}),'settings')
  assert.equal(set({sound:false}),'settings')
  calls.length=0
  gesture()
  assert.deepEqual(calls,[],'a gesture opened audio for a muted game')
  ctx.document.hidden=true
  assert.equal(set({sound:true}),'settings')
  ctx.document.hidden=false
  assert.equal(set({sound:true}),'settings,unlock')
  ctx.audio.ctx={state:'running'}
  assert.equal(set({volume:.5}),'settings')
})
