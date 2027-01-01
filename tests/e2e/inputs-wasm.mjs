// Drive the packaged player directly, including the device state shared by DOM input and XR.
import assert from 'node:assert/strict'
import {existsSync,readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const app = resolve(process.argv[2] || 'target/client')
const {Game,InputRules,bindingCode,bindingSlots,buttonNames,rumbleEffect,initSync} =
  await import(pathToFileURL(resolve(app,'player.js')))
initSync({module:readFileSync(resolve(app,'player_bg.wasm'))})
const orders = resolve(app,'orders.venom')
const project = existsSync(orders) ? JSON.parse(readFileSync(resolve(app,'world.json'),'utf8')) : {
  game:{schema:1,id:'controls',name:'Controls',scene:'main',seed:1,tickLimit:4000,terrain:{form:'flat',water:'dry'},
    environment:{},rules:'game',play:{state:{},physics:{}}},
  scene:{schema:1,scene:'main',entities:[
    {id:'eye',name:'Eye',components:{Transform:{translation:[0,2,6]},Camera:{target:[0,2,0],fov:45}}}
  ]},
  scripts:{game:''},assets:{}
}
const game = new Game(JSON.stringify(project),existsSync(orders) ? readFileSync(orders) : new Uint8Array())
const input = new InputRules()
const parse = text => text == null ? undefined : JSON.parse(text)
const sample = (captured=false) => parse(input.sample(true,false,true,captured,captured))
const layout = {
  move:false,look:true,lookDelta:true,lookPreview:{pitchRad:1.8,maxPitchDeg:66,viewmodel:false},players:3,
  actions:[
    {id:'fire',key:['Space','Control+KeyQ'],button:0,mouse:1},
    {id:'alt',key:'Control+Mouse2',button:19},
  ]
}
const proposal = (source,remap={}) => parse(game.bindings(JSON.stringify(source),JSON.stringify(remap)))
const pad = (index,pressed=[],axis=0,rumble=true) => {
  const buttons = new Float64Array(20)
  for (const button of pressed) buttons[button] = 1
  input.pad(index,index===1?'Xbox':'054c-0ce6-DualSense',buttons,0,0,axis,0,rumble)
}
const pads = () => parse(input.inspectPads())
const digest = game.digest()
try {
  assert.equal(bindingCode('Cmd+Shift+KeyJ'),'Shift+Meta+KeyJ')
  assert.deepEqual(bindingSlots('Mouse1'),['mouse 1'])
  assert.deepEqual(bindingSlots('Alt+Mouse1'),['key AltLeft+Mouse1','key AltRight+Mouse1'])
  assert.equal(bindingSlots('Control+Alt+Shift+Meta+KeyK').length,16)
  assert.equal(parse(buttonNames('054c-0ce6-DualSense')).buttons[8],'Create')
  assert.equal(parse(buttonNames('Sony DualShock')).buttons[8],'Share')
  assert.equal(parse(buttonNames('Gamepad (Vendor: 057e Product: 0337)')).family,'nintendo')
  assert.deepEqual([...rumbleEffect(2,-1,0)],[1,0,17])
  assert.deepEqual([...rumbleEffect(1,.5,500)],[1,.5,5000])
  assert.deepEqual(proposal(null).bindings,[])
  assert.equal(proposal({}).bindings.length,4)
  assert.deepEqual(proposal({...layout,players:16}).players.at(-1),'P16')
  assert.throws(() => proposal({...layout,players:17}))
  assert.throws(() => proposal(layout,{'fire+':'Ctrl+Mouse2'}),/both/)
  assert.throws(() => proposal(layout,{'fire+':{button:32}}))
  assert.throws(() => proposal(layout,{'fire+':{unknown:true}}))
  assert.throws(() => proposal(layout,{'missing+':null}))
  const fire = change => proposal(layout,{'fire+':change}).bindings.find(b=>b.id==='fire')
  assert.deepEqual(fire('KeyF').keys,['KeyF','Control+KeyQ'])
  assert.deepEqual(fire(null).keys,['Space','Control+KeyQ'])
  assert.deepEqual(fire({keys:null,mouse:null,button:null}),
    {id:'fire',ref:'fire+',sign:1,label:'fire',keys:[],touch:true,action:true})
  const mapping = proposal(layout)
  assert.deepEqual(mapping.players,['','P2','P3'])
  assert.equal(mapping.bindings[0].axis,2)
  assert.deepEqual(mapping.lookPreview,{pitchRad:1.8,maxPitchDeg:66,viewmodel:false,yawRad:1})
  const config = JSON.stringify(mapping)
  assert.equal(input.bind('{}'),false)
  assert.equal(input.bind(config),true)
  assert.equal(input.bind(config),false)
  assert.deepEqual(parse(input.lookPreviewConfig()),mapping.lookPreview)
  assert.deepEqual(sample(),{values:{voters:[0]}})

  input.key('ControlRight',true)
  assert.equal(input.bound('KeyQ'),true)
  assert.equal(input.boundWith('KeyQ',0),false)
  input.setSubtick(.76255)
  input.key('KeyQ',true)
  input.button(2,'9',true)
  assert.deepEqual(parse(input.source('point9-2')),{action:true,id:'alt',ref:'alt+',sign:1})
  input.key('ControlRight',false)
  assert.deepEqual(input.sources(),[])
  const tap = {values:{alt:1,fire:1,voters:[0]},pulse:{subtick:{alt:.763,fire:.763}}}
  assert.deepEqual(sample(),tap)
  assert.deepEqual(sample(),tap)
  assert.deepEqual(parse(input.changes()),[
    ['keyKeyQ','fire+','fire',true,1],['point9-2','alt+','alt',true,1],
    ['keyKeyQ','fire+','fire',false,-0],['point9-2','alt+','alt',false,-0],
  ])
  assert.equal(input.changes(),undefined)
  input.commit()
  assert.deepEqual(sample(),{values:{voters:[0]}})
  input.commit()
  input.setSubtick(null)
  input.land(12,1,1,true)
  input.land(22,5,5,false)
  input.slide(12,500,300,true,false)
  input.slide(22,1,7,true,false)
  assert.deepEqual(parse(input.inspectFingers()),[{control:true},{control:false}])
  assert.deepEqual(sample(),{values:{lookX:-.236,lookY:-.118,voters:[0]}})
  input.lift(12)
  assert.deepEqual(parse(input.inspectFingers()),[{control:false}])
  input.look(3.5,6.5,true)
  assert.deepEqual([...input.lookPreviewDelta(true)],[.004,-.007])
  assert.deepEqual([...input.lookPreviewDelta(false)],[0,0])
  assert.deepEqual(sample(true).pulse,{lookDX:.004,lookDY:-.007})
  input.look(21,3,true)
  input.commit()
  assert.deepEqual(sample(true).pulse,{lookDX:.021,lookDY:-.003})
  input.commit()
  input.menuEvent('{"x":1}')
  input.menuInput('fire','1')
  assert.equal(input.sample(false,true,false,false,false),undefined)
  input.commit()
  assert.deepEqual(parse(input.sample(true,true,false,false,false)),{values:{},pulse:{fire:1,uiEvents:[{x:1}]}})
  input.reset()
  assert.deepEqual(sample().pulse,{uiEvents:[{x:1}]})
  input.commit()
  input.set('hand','axe','axe+',1,true,true)
  input.controls('{}')
  assert.equal(sample().values.axe,1)
  input.clearQueue()
  input.bind(config)
  for(let i=0;i<55;i++) input.set('hand','axe','axe+',1,true,i%2===0)
  assert.equal(input.dropped,32)
  assert.equal(parse(input.changes()).length,56)
  input.reset()
  input.raise('moveX',.4)
  input.raise('moveX',-.8)
  assert.deepEqual(parse(input.levels()),{moveX:-.8})
  assert.equal(sample().values.moveX,-.8)
  assert.deepEqual(parse(input.levels()),{})

  pad(5,[0],.8); pad(1)
  assert.equal(input.poll(false),undefined)
  assert.equal(input.connected,true)
  assert.deepEqual(pads().pads.map(p=>[p.index,p.seat]),[[5,null],[1,null]])
  pad(5); pad(1); input.poll(false)
  pad(5,[0]); pad(1,[0]); pad(1,[19]); input.poll(false)
  assert.deepEqual(sample(),{values:{voters:[0,1,2]}})
  assert.deepEqual(pads().pads.map(p=>[p.index,p.seat]),[[5,1],[1,2]])
  pad(5); pad(1); input.poll(false)
  pad(5,[19],1); pad(1,[0]); input.poll(false)
  assert.deepEqual(sample().values,{altP2:1,fireP3:1,lookXP2:1,voters:[0,1,2]})
  assert.deepEqual([...input.rumble(undefined,1.4,-.3,20)],[5,1,0,333,1,1,0,333])
  assert.deepEqual([...input.rumble(2,.8,.6,600)],[1,.8,.6,5000])
  input.rumbleRefused()
  assert.deepEqual([pads().played,pads().unsupported],[2,1])
  assert.equal(input.dropPad(1),true)
  assert.equal(input.dropPad(1),false)
  assert.deepEqual(pads().reserved,{'2':'Xbox'})
  pad(5); pad(1); input.poll(false)
  assert.equal(pads().pads.find(p=>p.index===1).seat,2)
  input.poll(false)
  assert.equal(input.connected,false)
  assert.deepEqual(sample().values.voters,[0])

  const batch = [
    {kind:'haptic',tick:85,detail:{ticks:10}},
    {kind:'haptic',tick:88,detail:JSON.stringify({ticks:2,strong:.6,seat:2})},
    {kind:'haptic',tick:97,detail:{ticks:2,seat:9}},
    {kind:'haptic',tick:100,detail:{ticks:9,hand:'bad'}},
    {kind:'haptic',tick:99,detail:{ticks:5,hand:'left',seat:0,weak:.3}},
  ]
  const accept = (events,live=true,all=false) => parse(input.acceptHaptics(JSON.stringify(events),100,live,all))
  assert.deepEqual(accept(batch),[{ticks:2,strong:.6,seat:2},batch[4].detail])
  assert.deepEqual(accept(batch),[])
  assert.deepEqual(accept([{...batch[4],id:'seek'}],true,true),[])
  assert.deepEqual(accept([{...batch[4],id:'muted'}],false),[])
  input.hapticsReached(3)
  assert.deepEqual(parse(input.inspectHaptics()),{enabled:true,delivered:2,invalid:2,late:1,muted:2,
    last:{tick:99,...batch[4].detail,reached:3}})
  const many = Array.from({length:258},(_,i)=>({kind:'haptic',id:'request'+i,tick:100,detail:{ticks:2}}))
  assert.equal(accept(many).length,258)
  assert.equal(accept([many[0]]).length,1)
  assert.equal(game.digest(),digest)
  console.log('Input proposals, queue, touch, look, seats, rumble and haptic timing passed')
} finally {
  input.free()
  game.free()
}
