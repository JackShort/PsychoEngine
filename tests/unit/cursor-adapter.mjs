import '../runtime/display-player.mjs'
// Test stale grant, rapid mode changes and ownership without browser privileges.
import assert from 'node:assert/strict'
import {PlayCursor,lookUnderMouse} from '../../web/input.mjs'
const doc=Object.assign(new EventTarget(),{
  defaultView:{navigator:{userActivation:{isActive:true}}},
  pointerLockElement:null,
  exitPointerLock(){
    ++released
    this.pointerLockElement=null
    this.dispatchEvent(new Event('pointerlockchange'))
  }
})
const surface={ownerDocument:doc,style:{cursor:''},requestPointerLock(){++tried}}
const acquire=()=>{
  doc.pointerLockElement=surface
  doc.dispatchEvent(new Event('pointerlockchange'))
}
const event={type:'pointerdown',isTrusted:true,pointerType:'mouse'}
const abort=new AbortController()
let tried=0,released=0,lost=0
const c=new PlayCursor(surface,{signal:abort.signal,lost:()=>{lost++;c.release()}})
assert(!c.set('anything'))
assert(c.set('captured'))
for(const other of [{...event,isTrusted:false},{...event,pointerType:'touch'},
  {type:'keydown',code:'Escape',isTrusted:true},{...event,repeat:true}]){
  c.arm(other);c.sync(true)
}
assert.equal(tried,0)
assert.equal(c.read().actual,'hidden')
// What the interface has under the mouse counts only while the cursor can be seen.
c.point('pointer')
assert.equal(surface.style.cursor,'none')
c.set('visible')
assert.equal(surface.style.cursor,'pointer')
c.point()
assert.equal(surface.style.cursor,'')
c.set('captured')
doc.defaultView.navigator.userActivation.isActive=false
c.arm(event);c.sync(true)
doc.defaultView.navigator.userActivation.isActive=true
c.sync(true)
assert.equal(tried,0)
doc.pointerLockElement={}
c.arm(event);c.sync(true);c.release()
assert.equal(tried+released,0)
doc.pointerLockElement=null
c.arm(event);c.sync(true);c.sync(true)
assert.equal(tried,1)
assert(c.read().pending)
c.release()
acquire()
assert.equal(released,1)
assert.equal(lost,0)
assert.equal(surface.style.cursor,'')
c.arm(event);c.sync(true);acquire()
assert(c.locked)
assert.equal(c.read().actual,'captured')
c.set('hidden')
assert.equal(lost,0)
assert.equal(released,2)
assert.equal(c.read().actual,'hidden')
c.set('visible')
assert.equal(surface.style.cursor,'')
c.set('captured')
c.arm(event);c.sync(true);acquire()
doc.exitPointerLock()
assert.equal(lost,1)
assert.equal(c.read().actual,'visible')
c.arm(event);c.sync(true)
doc.dispatchEvent(new Event('pointerlockerror'))
c.sync(true)
assert.equal(c.read().error,'denied')
assert.equal(tried,4)
c.release()
c.arm(event);c.sync(true);acquire()
assert(c.locked)
abort.abort()
assert.equal(released,4)
assert.equal(lost,1)
assert.equal(surface.style.cursor,'')
console.log('Pointer policy, activation, ownership, loss, denial and cancellation passed')

// A deferred UI response to a quick tap must not grab an idle cursor.
const dragSession=new AbortController()
const d=new PlayCursor(surface,{signal:dragSession.signal,lost(){d.release()}})
const down={...event,pointerId:7,button:2,clientX:11,clientY:21}
d.sync(true)
d.press(down);d.arm(down)
d.press({...down,type:'pointerup'});d.drag(2)
assert.equal(d.read().mode,'visible')
assert.equal(d.pending,null)
// Without transient activation the cursor policy must remain unchanged.
d.release();d.sync(true);d.press(down);d.drag(2)
assert.equal(d.read().actual,'visible')
d.endDrag(2)
// Motion that arrived before capture establishes the virtual origin.
d.press(down);d.arm(down)
d.press({...down,type:'pointermove',clientX:12})
d.drag(1)
assert.equal(d.read().mode,'visible')
d.drag(2);acquire()
assert(d.locked)
assert.deepEqual(d.dragBy(-800,19),{id:7,button:2,x:-788,y:40})
assert.equal(d.endDrag(1),undefined)
assert(d.locked)
assert.deepEqual(d.endDrag(2),{id:7,button:2,x:-788,y:40})
assert.equal(d.read().actual,'visible')
assert.equal(d.read().mode,'visible')
assert.equal(d.dragBy(10,10),undefined)
// Pending lock, loss, denial and pause all restore the prior policy.
for(const reason of ['cancel','denied','lost','paused']){
  d.set('hidden')
  d.press(down);d.arm(down);d.drag(2)
  if(reason==='cancel'){d.press({...down,type:'pointercancel'});acquire()}
  if(reason==='denied')doc.dispatchEvent(new Event('pointerlockerror'))
  if(reason==='lost'){acquire();doc.exitPointerLock()}
  if(reason==='paused'){acquire();d.sync(false)}
  assert.equal(d.read().mode,'hidden',reason)
  assert.equal(d.read().pending,false)
  assert(!d.locked)
  d.sync(true)
  assert(!d.locked)
}
// A temporary lease must never change the next request's loss policy.
d.set('visible')
d.sync(true)
d.press(down);d.arm(down);d.drag(2,true);acquire()
assert.equal(d.restore.cancelOnLoss,true)
doc.exitPointerLock()
assert.equal(d.restore,null)
assert.equal(d.read().mode,'visible')
d.sync(true)
d.press(down);d.arm(down);d.drag(2);acquire()
assert.equal(d.restore.cancelOnLoss,false)
d.endDrag(2)
d.release()
dragSession.abort()
console.log('Held viewport drag, unbounded motion and restoration passed')

// Exercise decisions that run during a queued click, without borrowing
// activation from another gesture or advancing the simulation.
const {pageRules}=await import('../../web/input.mjs')
const ask=(mode,fields)=>pageRules('actions',mode,fields)
const controls={phase:'playing',ready:true,focused:true,previous:30,time:380,speed:1,hz:60,eyes:true}
assert.equal(ask('session',controls).game,true)
const blocked=ask('session',{...controls,modal:true})
assert.equal(blocked.game,false)
assert.equal(blocked.panel,true)
assert.equal(blocked.elapsed,.2)
assert.equal(ask('session',{...controls,opening:true}).elapsed,0)
assert.equal(ask('session',{...controls,loss:'blur',capturing:true}).pause,true)
assert.equal(ask('session',{phase:'replay',loss:'hidden'}).pause,true)
const temporary=ask('cursor',{request:{mode:'captured',untilRelease:2,onLoss:'cancelDrag'}})
assert.deepEqual(temporary,{drag:2,cancelOnLoss:true})
for(const loss of ['pointer','blur','pad','hidden']){
  const plan=ask('session',{...controls,loss,capturing:true,...temporary})
  const cancel=['pointer','blur'].includes(loss)
  assert.equal(plan.cancelDrag,cancel)
  assert.equal(plan.pause,!cancel)
}
assert.match(ask('cursor',{request:{mode:'captured',onLoss:'cancelDrag'}}).error,/temporary/)
const dragPolicy={temporary:true,cancelOnLoss:true}
for(const loss of ['pointer','blur']){
  const fields={...controls,loss,capturing:true}
  assert.equal(ask('session',fields).pause,true)
  assert.equal(ask('session',{...fields,temporary:true}).pause,true)
  assert.equal(ask('session',{...fields,temporary:false,cancelOnLoss:true}).pause,true)
  assert.equal(ask('session',{...fields,...dragPolicy}).pause,false)
  assert.equal(ask('session',{...fields,...dragPolicy,hidden:true}).pause,true)
}
for(const loss of ['pad','hidden'])assert.equal(ask('session',{...controls,loss,...dragPolicy}).pause,true)
const losses=[]
const camera=new PlayCursor(surface,{lost(policy){losses.push(policy)}})
const request=temporary
assert.deepEqual(request,{drag:2,cancelOnLoss:true})
camera.sync(true)
for(const mode of ['visible','hidden']){
  camera.set(mode)
  camera.press(down);camera.arm(down);camera.drag(request.drag,request.cancelOnLoss);acquire()
  assert.deepEqual(camera.lossPolicy(),dragPolicy)
  assert(camera.locked)
  const attempts=camera.attempts
  doc.exitPointerLock()
  assert.deepEqual(losses.at(-1),dragPolicy)
  assert.equal(camera.read().actual,mode)
  assert.equal(camera.held,null)
  assert.equal(camera.endDrag(2),undefined)
  assert.equal(camera.dragBy(10,20),undefined)
  assert.deepEqual(camera.lossPolicy(),{temporary:false,cancelOnLoss:false})
  camera.arm({type:'keydown',code:'ShiftLeft',isTrusted:true})
  camera.drag(2,true);camera.sync(true)
  assert.equal(camera.attempts,attempts)
  assert.equal(camera.read().pending,false)
}
camera.press(down);camera.arm(down);camera.drag(2,true)
camera.release();acquire()
assert.equal(camera.owns,false)
assert.equal(losses.length,2)
camera.set('captured');camera.arm(down);camera.sync(true);acquire();doc.exitPointerLock()
assert.deepEqual(losses.at(-1),{temporary:false,cancelOnLoss:false})
camera.release()
assert.equal(ask('click',{phase:'playing',game:true,type:'pointerdown',consumed:true}),false)
assert.equal(ask('click',{phase:'playing',game:false,type:'pointerup',consumed:true}),true)
assert.equal(ask('click',{phase:'playing',type:'pointerup',device:'xr-left'}),false)
const button={ready:true,trusted:true,supported:true,type:'pointerup',x:3,y:1,
  nodes:[{interactive:true,id:'headset',bounds:{x:0,y:0,width:4,height:4}}],triggers:['headset']}
assert.equal(ask('gesture',button).enter,true)
assert.equal(ask('gesture',{...button,x:4}).enter,false)
assert.equal(ask('gesture',{...button,x:4,age:4999}).pending,true)
assert.equal(ask('gesture',{...button,x:4,age:5000}).enter,false)
assert.deepEqual(ask('gesture',{...button,trusted:false,age:1}),{})
assert.equal(ask('motor',{reached:1,hand:'left'}),false)
assert.equal(ask('motor',{reached:0,hand:'left'}),true)
assert.equal(ask('motor',{reached:2,hand:'both'}),true)
assert.deepEqual(ask('cursor',{request:{mode:'captured',untilRelease:0}}),{drag:0})
assert.match(ask('cursor',{request:{mode:'captured',untilRelease:0,persist:true}}).error,/temporary/)
assert.equal(ask('paint',{pending:true,phase:'menu',waited:1499}).playable,false)
assert.equal(ask('paint',{pending:true,phase:'menu',waited:1500}).playable,true)
console.log('Modal input, temporary capture, XR intent, haptic routing and presentation passed')

// A button chord can release its first button without a pointerup. Retire
// the drag before UI feedback, identify the released button for the UI, and
// leave a different pointer's motion alone. Middle and right are not 1 << i.
{
  const ctrl=new AbortController()
  const own=Object.assign(new EventTarget(),{
    pointerLockElement:null,
    exitPointerLock(){this.pointerLockElement=null;this.dispatchEvent(new Event('pointerlockchange'))}
  })
  const requests=[]
  const canvas={ownerDocument:own,style:{cursor:''},requestPointerLock(){
    return new Promise((resolve,reject)=>requests.push({resolve,reject}))
  }}
  const lock=new PlayCursor(canvas,{signal:ctrl.signal,lost(){assert.fail('intentional release should not report loss')}})
  lock.sync(true)
  for(const [button,bits] of [[0,1],[1,4],[2,2],[3,8],[4,16]]){
    const other=button===0?2:1
    const initial={...down,button,buttons:bits}
    const move={...initial,type:'pointermove',buttons:other,clientX:52}
    lock.press(initial)
    lock.arm(initial)
    assert.equal(lock.press({...move,pointerId:9}),undefined)
    assert.equal(lock.press({...move,buttons:bits|other}),undefined)
    assert.deepEqual(lock.press(move),{button,id:7,x:52,y:21})
    lock.drag(button,true)
    assert.equal(lock.pending,null)
    assert.equal(lock.held,null)
  }
  assert.equal(requests.length,0)
  const start=()=>{lock.press(down);lock.arm(down);lock.drag(2,true)}
  start()
  lock.press({...down,type:'pointermove',buttons:1})
  assert.equal(lock.read().mode,'visible')
  start()
  own.dispatchEvent(new Event('pointerlockerror'))
  requests[0].reject(new Error('stale'))
  await Promise.resolve()
  assert(lock.pending)
  own.pointerLockElement=canvas
  requests[1].resolve()
  await Promise.resolve()
  assert(lock.locked)
  assert.deepEqual(lock.dragBy(5,-16),{button:2,id:7,x:16,y:5})
  assert.deepEqual(lock.endDrag(2),{button:2,id:7,x:16,y:5})
  assert.equal(lock.read().actual,'visible')
  assert.equal(own.pointerLockElement,null)
  ctrl.abort()
}
for(const [units,delta,want] of [[0,-0.25,-0.25],[1,2,200],[2,-1,-480]]){
  assert.equal(pageRules('wheel','',{units,delta,page:480}),want)
}
assert.equal(pageRules('mouseBinding','',{button:2}),null)
assert.deepEqual(pageRules('mouseBinding','',{button:2,shift:true}),{bind:'Shift+Mouse2'})
console.log('Deferred grants, mouse chords, modified bindings and wheel units passed')
// The first event of a mouse changes the hidden node once, and a finger never does.
{
  const page=new EventTarget(),sizes=[]
  const node={style:{set height(v){sizes.push(v)}}}
  const send=(type,pointerType)=>page.dispatchEvent(Object.assign(new Event(type),{pointerType}))
  lookUnderMouse(page,node)
  send('pointerdown','touch')
  assert.deepEqual(sizes,[])
  send('pointermove','mouse')
  send('pointerdown','mouse')
  assert.deepEqual(sizes,['2px'])
}
