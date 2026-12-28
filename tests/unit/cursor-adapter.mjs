// Test stale grant, rapid mode changes and ownership without browser privileges.
import assert from 'node:assert/strict'
import {PlayCursor} from '../../web/input.mjs'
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
const d=new PlayCursor(surface,{lost(){d.release()}})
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
d.release()
console.log('Held viewport drag, unbounded motion and restoration passed')
