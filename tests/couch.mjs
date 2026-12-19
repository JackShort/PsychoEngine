// Two virtual controllers on a sealed export of tests/fixtures/couch.psy.
// REPORT names the folder scripts/author.py wrote.
import {exercise} from './device.mjs'
await exercise(async({page,click,wait,phase,check,tick,inspect})=>{
  await page.evaluate(()=>{
    const pad=(index,id)=>({connected:true,id,index,mapping:'standard',effects:[],
      buttons:Array.from({length:17},()=>({pressed:false,value:0})),axes:[0,0,0,0],
      vibrationActuator:{effects:[],playEffect(kind,options){this.effects.push([kind,options]);return Promise.resolve('complete')},
        reset(){this.effects.push(['reset']);return Promise.resolve('complete')}}})
    window.pads=[pad(0,'virtual A'),pad(2,'virtual B')]
    window.plugged=[false,false]
    Object.defineProperty(navigator,'getGamepads',{configurable:true,
      value:()=>[window.plugged[0]?window.pads[0]:null,null,window.plugged[1]?window.pads[1]:null]})
    window.press=(k,down)=>{window.pads[k].buttons[0]={pressed:down,value:+down}}
    window.stick=(k,x)=>{window.pads[k].axes[0]=x}
    window.plug=(k,on)=>{
      window.plugged[k]=on;window.pads[k].connected=on
      dispatchEvent(Object.assign(new Event(on?'gamepadconnected':'gamepaddisconnected'),{gamepad:window.pads[k]}))
    }
  })
  const set=(fn,...a)=>page.evaluate(([fn,a])=>window[fn](...a),[fn,a])
  const effects=k=>page.evaluate(k=>window.pads[k].vibrationActuator.effects,k)
  async function until(rule,what){
    for(let i=0;i<400;i++){if(await rule())return;await page.waitForTimeout(20)}
    throw Error(what)
  }
  await click('begin')
  await phase('playing')
  await set('plug',0,true)
  await set('plug',1,true)
  const both=await wait(s=>s.input.pads.pads.length===2,'two controllers listed')
  check.deepEqual(both.input.pads.pads.map(p=>[p.index,p.used]),[[0,false],[2,false]])
  // Neither pad has been touched, so a keyboard thump must not shake either.
  await page.keyboard.press('Space')
  await wait(s=>s.hud.play.stats?.[0]?.value===1,'keyboard thump')
  const quiet=await wait(s=>s.input.haptics.delivered===1,'haptic event delivered')
  check.equal(quiet.input.haptics.last.reached,0)
  check.deepEqual([await effects(0),await effects(1)],[[],[]])
  // The second controller plays. Its motors run and the first stays still.
  await set('stick',1,1)
  await wait(s=>s.input.levels.moveX===1,'second pad stick')
  await set('press',1,true)
  const hit=await wait(s=>s.hud.play.stats?.[0]?.value===2,'second pad thump')
  await until(async()=>(await effects(1)).length===1,'second pad rumble')
  const [[kind,cue]]=await effects(1)
  check.deepEqual([kind,cue.startDelay,cue.duration],['dual-rumble',0,200])
  check(Math.abs(cue.strongMagnitude-.6)<1e-6&&Math.abs(cue.weakMagnitude-.3)<1e-6)
  check.deepEqual(await effects(0),[])
  // Larger deflection wins when both sticks move; buttons combine.
  await set('stick',0,-.5)
  await tick((await inspect()).tick+4)
  check.equal((await inspect()).input.levels.moveX,1)
  await set('stick',1,0)
  const axis=await wait(s=>s.input.levels.moveX<0,'first pad takes the axis')
  check(axis.input.levels.moveX>-.5,'the radial deadzone still applies')
  // Unplugging the pad that holds the button releases it; the other keeps working.
  await set('plug',1,false)
  const gone=await wait(s=>s.input.pads.pads.length===1&&!s.input.levels.fire,'unplug releases its button')
  check.equal(gone.input.levels.moveX,axis.input.levels.moveX)
  check.equal(gone.phase,'playing')
  await set('press',0,true)
  await wait(s=>s.hud.play.stats?.[0]?.value===3,'first pad thump')
  await until(async()=>(await effects(0)).some(e=>e[0]==='dual-rumble'),'first pad rumble')
  await set('press',0,false)
  await set('stick',0,0)
  // Pausing stops the motors and later cues stay silent while paused.
  await page.keyboard.press('Escape')
  await phase('paused')
  await until(async()=>(await effects(0)).at(-1)?.[0]==='reset','pause stops the motors')
  await click('resume')
  await phase('playing')
  const last=await inspect()
  check.equal(last.input.haptics.invalid,0)
  return {hit:hit.tick,gone:gone.tick,haptics:last.input.haptics,pads:last.input.pads}
})
