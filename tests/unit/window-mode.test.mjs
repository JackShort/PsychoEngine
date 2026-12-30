import {GpuPolicy,InputRules} from '../runtime/display-player.mjs'
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {Resolution,ANTI_ALIASING_MODES,GRAPHICS_OPTIONS,QUALITY_MODES,GraphicsSettings,Cadence,displayPreferences,startupPreferences,deviceProfile,sceneSize} from '../../web/resolution.mjs'
import {keyFlags,pointerFlags,systemKey} from '../../web/input.mjs'

// Exercise the stock host's actual route → worker feedback → platform command
// round trip, with stand-ins for DOM input, browser activation and the worker.
const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
const block=(a,b)=>host.slice(host.indexOf(a),host.indexOf(b,host.indexOf(a)))
const settled=()=>new Promise(resolve=>setImmediate(resolve))

// The browser host's saved settings, viewport, and platform command handler.
function graphics(store){
  const ctx={deviceProfile,sceneSize,displayPreferences,startupPreferences,ANTI_ALIASING_MODES,GRAPHICS_OPTIONS,QUALITY_MODES,GraphicsSettings,Cadence,Resolution,
    phone:()=>false,navigator:{hardwareConcurrency:4},presented:[],
    localStorage:store,innerWidth:960,innerHeight:600,devicePixelRatio:2,currentFrame:()=>0,stereo:null,
    settings:{scale:1},resetPresentation(){},getComputedStyle:()=>({}),document:{querySelector:()=>null},byId(){},
    sample:(items,msg)=>items.push(msg),errors:[]}
  const api=vm.runInNewContext([
    block('function preference(','export function setShadowCacheBudget('),'restoreDisplay()',
    block('function size()','// Drop device state'),block('function intent(','function pollDevices('),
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
    GpuPolicy,output:{},g:{},scenery:{},base:null,manifest:{renderer:'spatial'},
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
  const api=vm.runInNewContext([block('let graphics=null','function queueMaterials('),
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
  const ctx={ready:true,phase:'menu',startupGate:null,firstView:null,events:[],focused:true,document:doc,
    navigator:{userActivation:activation},surface:target,entry:target,addEventListener:bind,
    composing:false,axes:[],bindingState:{},cursor:{arm:noop,point:noop},feedback:{},rules:new InputRules(),now:()=>320,releasedAt:0,lastEditor:null,lastTickTimeMs:0,
    input:null,inGame:()=>false,keyFlags,pointerFlags,systemKey,
    sound:noop,cursorSync:noop,consumeXrGesture:noop,device:noop,accessibility:noop,
    resetPresentation:noop,size:()=>({}),watchViewport:noop,view:{},cut:false}
  const {read,feedback}=vm.runInNewContext([
    block('const windowGestures=','function change('),block('function intent(','function pollDevices('),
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
    block('function intent(','function pollDevices('),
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

test('platform host accepts all five quality tiers, lifted speed, Reverse-Z clip planes, and high-res WebXR',()=>{
  for(const tier of ['mobile','compact','standard','high','ultra']){
    const ctx={
      localStorage:{getItem:k=>k==='game.renderer.profile'?tier:null,setItem(){}},
      phone:()=>false,innerWidth:3840,innerHeight:2160,devicePixelRatio:1,navigator:{hardwareConcurrency:8},
      deviceProfile,sceneSize,displayPreferences,startupPreferences,ANTI_ALIASING_MODES,GRAPHICS_OPTIONS,QUALITY_MODES,GraphicsSettings,Cadence,Resolution,currentFrame:()=>0,stereo:null,
      settings:{scale:1},resetPresentation(){},getComputedStyle:()=>({}),document:{querySelector:()=>null},byId(){},
      rules:new InputRules(),sample:(items,msg)=>items.push(msg),errors:[],speed:1,camera:null,baseCamera:null,cameras:{},cut:false
    }
    const api=vm.runInNewContext([
      block('function preference(','export function setShadowCacheBudget('),'restoreDisplay()',
      block('function size()','// Drop device state'),
      block('function intent(','function pollDevices('),
      block('function headsetShape(','function settleStereo('),
      `let view=size()
      renderFeatures={spatial:true,antiAliasing:true}
      ;({profile,view,headsetShape,set:(name,data)=>command({kind:'platform',name,data}),
        get speed(){return speed},get camera(){return camera}})`
    ].join('\n'),ctx)
    assert.equal(api.profile,tier)
    const low=tier==='compact'||tier==='mobile'
    assert.deepEqual([api.view.resolveWidth,api.view.resolveHeight],low?[1280,720]:[3840,2160],tier)
    // WebXR stereo budget: 16e6 for standard/high/ultra (Vision Pro / Quest 3 / PCVR), 1.3e6 for compact/mobile.
    const vr=api.headsetShape([4128,2208])
    assert.deepEqual([vr.width,vr.height],[4128,2208])
    if(low)assert(vr.resolveWidth*vr.resolveHeight<=1.35e6)
    else assert.deepEqual([vr.resolveWidth,vr.resolveHeight],[4128,2208],tier+' Quest 3 stereo unblurred')
    const vp=api.headsetShape([7320,3200])
    assert.deepEqual([vp.width,vp.height],[7320,3200])
    if(!low)assert(vp.resolveWidth*vp.resolveHeight>=15.5e6,tier+' Vision Pro uses 16e6 pixel budget')
    // Lifted playback speed up to 16x.
    api.set('speed',{rate:16})
    assert.equal(api.speed,16)
    api.set('speed',{rate:32})
    assert.equal(api.speed,16)
    // Use the shared live camera bounds, including the 1e9 far/near ratio.
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:0.01,farMeters:1e7}})
    assert.equal(api.camera.nearMeters,0.01)
    assert.equal(api.camera.farMeters,1e7)
    assert.equal(ctx.errors.length,0)
    // A close pair is valid when it has enough positive separation.
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:0.01,farMeters:0.01002}})
    assert.equal(api.camera.nearMeters,0.01)
    assert.equal(api.camera.farMeters,0.01002)
    assert.equal(ctx.errors.length,0)
    const accepted=api.camera
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:0.001,farMeters:1e7}})
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:0.0005,farMeters:100}})
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:0.01,farMeters:1.1e7}})
    api.set('camera',{lens:{eye:[0,0,0],target:[0,0,-1],fov:60,nearMeters:1,farMeters:1}})
    assert.equal(ctx.errors.length,4)
    assert.ok(ctx.errors.every(reason=>reason==='Invalid camera lens'))
    assert.equal(api.camera,accepted,'invalid requests must preserve the active camera')
  }
})

test('session launches, camera selection and restoration use the compiled page rules',()=>{
  const rules=new InputRules()
  const ask=(mode,fields)=>JSON.parse(rules.surfaceIntent(JSON.stringify({op:'surface',kind:'lifecycle',mode,...fields})))
  const restart={request:{seed:'session'},restart:true,seed:93,seat:2}
  assert.deepEqual(ask('launch',restart),{draw:true})
  assert.deepEqual(ask('launch',{...restart,session:0}),{seed:1,seat:2,camera:null,speed:1,nextId:1})
  assert.deepEqual(ask('launch',{...restart,request:{seed:0,seat:0,camera:'tower'}}),
    {seed:0,seat:0,camera:'tower',speed:1,nextId:1})
  assert.deepEqual(ask('cameras',{names:['foyer','tower'],opening:'missing',camera:'tower'}),
    {opening:'foyer',camera:'tower'})
  assert.deepEqual(ask('bind',{cursor:'captured',stored:'unsupported'}),{normal:'captured',preference:null})
  assert.deepEqual(ask('restore',{operation:'replay',local:true}),
    {release:true,camera:false,replay:true,interface:false})
  assert.deepEqual(ask('restore',{operation:'load',local:false}),
    {release:false,camera:true,replay:false,interface:false})
  assert.deepEqual(ask('restored',{id:'replay',restored:true,camera:true,savedId:9,workerId:7,priorId:6}),
    {phase:'replay',nextId:9,speed:1,view:true})
  assert.equal(ask('recording',{size:128*1024*1024}),true)
  assert.equal(ask('recording',{size:128*1024*1024+1}),false)
  assert.equal(ask('transition',{phase:'playing',next:'paused'}).remember,true)
  assert.equal(ask('headset').comfort.snapAngleDeg,30)
  rules.free()
})

test('worker forwards small fixed scale changes once and keeps the scale across a bare resize',()=>{
  const runtime=readFileSync(new URL('../../web/runtime.mjs',import.meta.url),'utf8')
  const begin=runtime.indexOf('function configureTarget(')
  const code=runtime.slice(begin,runtime.indexOf('\n}',begin)+2)
  const sizes=[]
  const packet={width:1920,height:1080,resolveWidth:1920,resolveHeight:1080}
  const policy=new Resolution('standard',.5)
  const ctx={...packet,scale:policy.scale,renderer:{resize(...args){sizes.push(args)}}}
  vm.runInNewContext(code,ctx)
  assert.equal(ctx.scale,.5)
  assert.equal(policy.configure(.501),true)
  ctx.configureTarget({...packet,scale:policy.scale})
  ctx.configureTarget({...packet,scale:policy.scale})
  ctx.configureTarget({...packet,width:1921})
  assert.deepEqual(sizes,[[1920,1080,.501,1920,1080],[1921,1080,.501,1920,1080]])
  const wide={width:7680,height:4320,resolveWidth:7680,resolveHeight:4320}
  for(const scale of [.8,.801]){
    assert.equal(policy.configure(scale),true)
    ctx.configureTarget({...wide,scale:policy.scale})
  }
  assert.deepEqual(sizes.slice(-2),[[7680,4320,.8,7680,4320],[7680,4320,.801,7680,4320]])
})
