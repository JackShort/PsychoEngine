import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {runInNewContext} from 'node:vm'
import {InputRules} from '../runtime/display-player.mjs'

// Exercise the real page commands, worker replies and submitted frame packets
// with the compiled input rules. Worker messages are processed in send order.
const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
function page(t,phase='menu',presentation={}){
  const sent=[],noop=()=>{},lens=z=>({id:'menu',eye:[0,3,z],target:[0,0,z-8]})
  let time=0
  const ctx={
    rules:new InputRules(),phase,ready:true,playable:true,focused:true,busy:false,
    events:[],feedback:{},windowGestures:new WeakSet(),document:{hidden:false},navigator:{},
    game:{seed:3},hud:{tick:0,seat:0},progress:{start:noop,begun:noop,failed:noop,model:noop},
    loads:{now:null,model:noop},savePlan:()=>({report:true}),leaveSave:noop,
    startupGate:null,firstView:null,cameras:{},menuCamera:null,camera:null,baseCamera:null,
    presentation:{openingCamera:'menu',...presentation},tick:0,sequence:0,previous:0,lastDisplay:0,
    view:{scale:1,width:1280,height:720,viewport:{size:[1280,720]}},speed:1,nextId:1,
    xrDiegeticConfig:{},xrPendingGesture:false,xr:{},pads:null,stereo:null,xrHandActors:[],
    bindingState:{},controls:{},cadence:{selected:60,due:()=>true,callback:noop},
    graphicsSettings:{compile:()=>({})},resolution:{relief:{}},windowDisplay:noop,graphicsDisplay:noop,
    prefs:{},settings:{},profile:{},telemetry:{},outputChoice:'sdr',otherSaves:[],persistence:{},saveView:{},errors:[],
    captionUntil:0,shadowLimit:0,antiAliasing:'tsr',reportDisplay:false,
    accessibility:noop,cursorSync:noop,resetInput:noop,resetPresentation:noop,buildXrHandsPreview:noop,
    actionTrace:[],deviceTrace:[],cursor:{point:noop,read:noop,set:noop,release:noop,sync:noop},
    cursorPreference:'visible',cursorDefault:'visible',audio:null,haptics:null,
    sample:noop,now:()=>time,pollDevices:()=>({values:{}}),
    send:(op,fields)=>sent.push(structuredClone({op,...fields})),
  }
  t.after(()=>ctx.rules.free())
  const block=(a,b)=>host.slice(host.indexOf(a),host.indexOf(b,host.indexOf(a)))
  const api=runInNewContext([
    block('function refreshCameras(','function openDevices('),
    block('function deviceState(','function inGame('),block('function route(','let quietOutput'),
    block('let launchSeed','function pollDevices('),
    block('function feedbackReceived(','function headsetShape('),
    ';({receive,route,step,change,feedbackReceived})',
  ].join('\n'),ctx)
  const reply=(type,id='menu')=>api.receive({data:{type,id}})
  const cameras=z=>api.receive({data:{type:'levelCameras',cameras:[lens(z)]}})
  cameras(0)
  return {
    sent,reply,cameras,route:api.route,change:api.change,step:()=>api.step(time+=34),
    // The worker has drawn the last frame that was asked for.
    drawn:()=>{ctx.busy=false},
    preview:(...levels)=>api.feedbackReceived({commands:levels.map(level=>({
      kind:'platform',name:'menu',data:{level}
    }))},[]),
    frames:()=>sent.filter(x=>x.op==='frame'),
  }
}

test('a menu change uses the new opening camera on its first frame and retains queued input',t=>{
  const p=page(t)
  p.preview('b')
  p.route({type:'pointerup',id:5,button:0})
  p.step()
  p.route({type:'key',key:'Enter'})
  p.cameras(600)
  p.step()
  p.reply('reset')
  p.step()
  const frames=p.frames()
  assert.equal(frames.length,1)
  assert.deepEqual(frames[0].camera.eye,[0,3,600])
  assert.equal(frames[0].cut,true)
  assert.deepEqual(frames[0].interface.events.map(e=>e.key??e.type),['pointerup','Enter'])
})

test('multiple preview replies must drain before the page takes input, including a rejected request',t=>{
  const p=page(t)
  p.preview('b','c')
  p.cameras(600)
  p.reply('reset')
  p.route({type:'key',key:'ArrowLeft'})
  assert.equal(p.step(),0)
  p.reply('invalid','other')
  assert.equal(p.step(),0)
  p.reply('invalid')
  assert.equal(p.step(),1)
  assert.deepEqual(p.sent.map(x=>x.op),['reset','reset','frame'])
  assert.deepEqual(p.frames()[0].camera.eye,[0,3,600])
  assert.equal(p.frames()[0].interface.events[0].key,'ArrowLeft')
})

test('a rejected menu change can immediately draw the existing course and keeps the release',t=>{
  const p=page(t)
  p.preview('bad')
  p.route({type:'pointerup',id:3,button:0})
  assert.equal(p.step(),0)
  p.reply('invalid')
  assert.equal(p.step(),1)
  assert.deepEqual(p.frames()[0].camera.eye,[0,3,0])
  assert.equal(p.frames()[0].interface.events[0].id,3)
})
test('a paused same-level return unlocks on acknowledgement without another camera packet',t=>{
  const p=page(t,'paused')
  p.preview('a')
  p.route({type:'key',key:'ArrowRight'})
  assert.equal(p.step(),0)
  p.reply('reset')
  assert.equal(p.step(),1)
  const frame=p.frames()[0]
  assert.equal(frame.menu,true)
  assert.equal(frame.interface.model.phase,'menu')
  assert.equal(frame.interface.events[0].key,'ArrowRight')
})

test('a pause goes on with the picture as it is, and leaving the game starts it afresh',t=>{
  const p=page(t,'playing')
  p.step()
  for(const phase of ['paused','playing','paused','menu']){p.drawn();p.change(phase);p.step()}
  const frames=p.frames()
  assert.deepEqual(frames.map(f=>f.menu),[false,false,false,false,true])
  assert.deepEqual(frames.slice(1).map(f=>!!f.cut),[false,false,false,true])
})

test('an ordinary menu frame is immediately available without a pending request',t=>{
  const p=page(t)
  assert.equal(p.step(),1)
  assert.equal(p.step(),0)
  assert.equal(p.frames().length,1)
})

test('a project can have the level behind its start screen stand still',t=>{
  const frame=(phase,presentation)=>{const p=page(t,phase,presentation);p.step();return p.frames()[0]}
  assert.equal(frame('menu',{}).resting,undefined)
  assert.equal(frame('menu',{openingMotion:true}).resting,undefined)
  assert.equal(frame('menu',{openingMotion:false}).resting,true)
  // The game itself moves all the same.
  assert.equal(frame('playing',{openingMotion:false}).resting,undefined)
})
