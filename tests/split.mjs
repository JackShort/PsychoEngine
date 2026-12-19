// Two local players on a sealed export of tests/fixtures/split.psy, with the
// keyboard as player one and a virtual controller as player two.
// REPORT names the folder scripts/author.py wrote.
import {exercise} from './device.mjs'
await exercise(async({page,click,wait,phase,check,tick,inspect,capture,down,up})=>{
  await page.evaluate(()=>{
    const pad=(index,id)=>({connected:true,id,index,mapping:'standard',
      buttons:Array.from({length:17},()=>({pressed:false,value:0})),axes:[0,0,0,0],
      vibrationActuator:{effects:[],playEffect(kind,options){this.effects.push([kind,options]);return Promise.resolve('complete')},
        reset(){this.effects.push(['reset']);return Promise.resolve('complete')}}})
    window.pads=[pad(0,'virtual A'),pad(1,'virtual B')]
    window.plugged=[false,false]
    Object.defineProperty(navigator,'getGamepads',{configurable:true,value:()=>window.pads.map((p,k)=>window.plugged[k]?p:null)})
    window.press=(k,down)=>{window.pads[k].buttons[0]={pressed:down,value:+down}}
    window.stick=(k,x)=>{window.pads[k].axes[0]=x}
    window.plug=(k,on)=>{
      window.plugged[k]=on;window.pads[k].connected=on
      dispatchEvent(Object.assign(new Event(on?'gamepadconnected':'gamepaddisconnected'),{gamepad:window.pads[k]}))
    }
  })
  const set=(fn,...a)=>page.evaluate(([fn,a])=>window[fn](...a),[fn,a])
  const effects=k=>page.evaluate(k=>window.pads[k].vibrationActuator.effects.filter(e=>e[0]==='dual-rumble'),k)
  async function until(rule,what){
    for(let i=0;i<400;i++){if(await rule())return;await page.waitForTimeout(20)}
    throw Error(what)
  }
  const thumps=s=>(s.hud.play.stats||[]).map(v=>v.value)
  await click('begin')
  const start=await phase('playing')
  // The game returns one camera per player, drawn side by side.
  const split=await wait(s=>s.metrics.presented?.views?.length===2,'two views presented')
  const [[x0,y0,w0,h0],[x1,y1,w1,h1]]=split.metrics.presented.views
  check.deepEqual([x0,y0,y1,x1,h1],[0,0,0,w0,h0])
  check(Math.abs(w0-w1)<=1&&w0>h0/2,'two halves of a landscape display: '+JSON.stringify(split.metrics.presented.views))
  check.deepEqual(start.input.pads.seats,2)
  await capture('split')
  // A controller joins on its first press after it rests. Plugging in alone does not join.
  await set('plug',1,true)
  const listed=await wait(s=>s.input.pads.pads.length===1,'controller listed')
  check.equal(listed.input.pads.pads[0].seat,null)
  await set('press',1,true)
  const joined=await wait(s=>s.input.pads.pads[0]?.seat===1,'controller takes seat two')
  check.deepEqual(joined.input.pads.changes.map(c=>c.kind),['connect','join'])
  check.equal(thumps(joined)[1],0,'the joining press is not input')
  await set('press',1,false)
  // Player two's stick and button reach the game under the P2 names only.
  await set('stick',1,1)
  await wait(s=>s.input.levels.moveXP2===1&&s.input.levels.moveX===undefined,'player two stick')
  await set('stick',1,0)
  await set('press',1,true)
  const hit=await wait(s=>thumps(s)[1]===1,'player two thump')
  check.equal(thumps(hit)[0],0)
  await set('press',1,false)
  // The rumble cue names seat 1, which only controller B holds.
  await until(async()=>(await effects(1)).length===1,'player two rumble')
  // The keyboard stays player one, with plain action names.
  await down('Space')
  const one=await wait(s=>thumps(s)[0]===1,'player one thump')
  await up('Space')
  check.equal(thumps(one)[1],1)
  check.equal(one.input.haptics.last.seat,0)
  check.equal(one.input.haptics.last.reached,0,'no controller holds seat one')
  check.equal((await effects(1)).length,1)
  // Unplugging reserves seat two for the same controller, which resumes it without a press.
  await set('plug',1,false)
  const gone=await wait(s=>s.input.pads.pads.length===0&&s.input.pads.reserved[1]==='virtual B','seat reserved')
  check.equal(gone.phase,'playing')
  await set('plug',1,true)
  await wait(s=>s.input.pads.pads[0]?.seat===1,'rejoin seat two')
  // A second controller then shares seat one with the keyboard.
  await set('plug',0,true)
  await wait(s=>s.input.pads.pads.length===2,'controller A listed at rest')
  await page.waitForTimeout(60)
  await set('press',0,true)
  const both=await wait(s=>s.input.pads.pads.length===2&&s.input.pads.pads.find(p=>p.index===0)?.seat===0,'controller A joins seat one')
  await set('press',0,false)
  await page.waitForTimeout(100)
  await set('press',0,true)
  await wait(s=>thumps(s)[0]===2,'controller A thumps for player one')
  await set('press',0,false)
  await until(async()=>(await effects(0)).length===1,'player one rumble on controller A')
  check.equal((await effects(1)).length,1)
  await tick((await inspect()).tick+6)
  await capture('split-after')
  const last=await inspect()
  check.deepEqual(last.metrics.presented.views.length,2)
  return {views:last.metrics.presented.views,pads:last.input.pads,haptics:last.input.haptics,joined:joined.tick,hit:hit.tick,both:both.tick}
})
