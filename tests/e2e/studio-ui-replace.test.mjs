// Exercise the production portable interface and its command queue on the
// real Wasm session. GPU presentation is covered by studio-parity.test.mjs.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {initSync, Renderer, InputRules} from '../../web/player.mjs'

const wasm = process.env.PLAYER_WASM || new URL('../../target/client/player_bg.wasm', import.meta.url)
const font = readFileSync(new URL('../../assets/fonts/Ubuntu-Light.ttf', import.meta.url))
const {exports: e} = initSync({module: new WebAssembly.Module(readFileSync(wasm))})

test('late feedback cannot release the replacement painter’s mapped readback slot', () => {
  const handle = e.pe_gpu_open(320, 180)
  assert.notEqual(handle, 0n)
  const pending = []
  const answers = []
  class Observer extends Renderer {
    _hearPainterReadback(exports, request, bytes) {
      answers.push([request, ...bytes])
      super._hearPainterReadback(exports, request, bytes)
    }
  }
  const r = new Observer(handle, {pumpPainterReadbacks: deliver => pending.push(deliver), close(){}}, null)
  try {
    r._pumpPainterReadbacks()
    // An explicit level reset installs a new painter, then waits for its
    // pipelines before publishing the new generation. Old worker messages
    // can arrive in that interval, including an empty mapped buffer.
    r._admittingLevel=true
    assert.throws(()=>r._handle,/level admission is in progress/)
    pending[0](40, Uint8Array.of(9))
    pending[0](41, new Uint8Array(0))
    assert.deepEqual(answers, [])
    r.cellGeneration++
    r._admittingLevel=false
    r._pumpPainterReadbacks()
    pending[0](40, Uint8Array.of(1))
    pending[0](41, new Uint8Array(0))
    assert.deepEqual(answers, [])
    pending[1](40, Uint8Array.of(2))
    pending[1](41, new Uint8Array(0))
    assert.deepEqual(answers, [[40, 2], [41]])
    r.free()
    pending[1](40, Uint8Array.of(3))
    pending[1](41, new Uint8Array(0))
    assert.deepEqual(answers, [[40, 2], [41]])
  } finally {
    r.free()
  }
})

const record = data => {
  const body = Buffer.from(data)
  const n = Buffer.alloc(4)
  n.writeUInt32LE(body.length)
  return Buffer.concat([n, body])
}
function pack(code, initial = {n: 0}, version = 1) {
  const meta = JSON.stringify({
    version, css: 'button { width: 120px; height: 36px }', fonts: ['system'], images: [],
    initial, locale: 'en', theme: 'dark',
  })
  return Buffer.concat([Buffer.from('PUI0001\n'),record(meta),record(code),record(font)])
}

const view = `
function view(u) {
  const id = u.state.n % 2 ? 'odd' : 'even'
  return __jsx('screen', {}, [
    __jsx('button', {id, onPress:'step', autofocus:true}, [id], 'button'),
  ], 'root')
}
`
const first = pack(view+`
function handle(event, state) {
  if (event.action === 'step') {
    state.n++
    command('test', {n: state.n})
  }
}`)
const press = node => ({type:'activate', node})

test('compiled UI replacement validates mounting and rolls back the complete previous state after a late handler failure', () => {
  const handle = e.pe_gpu_open(320, 180)
  assert.notEqual(handle, 0n)
  const r = new Renderer(handle, null, null)
  const run = events => {
    r.interface_frame({viewport:{size:[320,180]}, timeMs:12, model:{tick:57,level:4}, events})
    r._flushInterfaceFrame()
    return JSON.parse(r.interface_feedback())
  }
  const state = () => JSON.parse(r.interface_snapshot()).state
  try {
    const {digest} = JSON.parse(r.interface_load(first))
    assert.ok(digest)
    run([])
    const batch = run([press('even'),press('odd')])
    assert.deepEqual(batch.input,[true,true])
    assert.deepEqual(batch.commands.map(c=>c.data.n),[1,2])
    assert.deepEqual(state(),{n:2})
    const save = JSON.parse(r.interface_snapshot())
    assert.equal(save.version,1)
    assert.equal(save.serial>=0,true)
    assert.deepEqual(save.view.size,[320,180])
    assert.equal(save.timeMs,12)
    assert.equal(save.model.tick,57)
    assert.equal(save.model.level,4)
    assert.equal(save.projection,null)
    assert.ok(save.interaction && save.focusStack)
    assert.throws(()=>r.interface_restore({...save,version:2}),/incompatible UI state version/)
    assert.throws(()=>r.interface_restore({...save,view:{scale:12}}),/viewport/)
    assert.throws(()=>r.interface_load(pack(view,{n:1},2)),/incompatible UI state version/)
    assert.deepEqual(state(),{n:2})
    assert.throws(()=>r.interface_load(pack('function view(')),SyntaxError)
    assert.deepEqual(state(),{n:2})
    assert.throws(()=>r.interface_load(pack(`function view(){ command('save'); return [] }`)), /commands during mounting/)
    assert.deepEqual(state(),{n:2})
    const change = JSON.parse(r.interface_load(pack(view+`
      function handle(event, state) {
        if (event.action === 'step') {
          state.n = 999
          command('quit')
          throw Error('late edit failure')
        }
      }`,{n:88})))
    assert.equal(change.stateRetained,true)
    assert.equal(change.before,digest)
    assert.equal(change.revision,2)
    assert.notEqual(change.after,digest)
    assert.deepEqual(state(),{n:2})
    // A second edit can fail while the last accepted edit still has a
    // rollback target. Its rejection cannot consume that target.
    assert.throws(()=>r.interface_load(pack('function view(')),SyntaxError)
    assert.deepEqual(state(),{n:2})
    const rolled = run([press('even'),press('odd')])
    assert.equal(rolled.rollback.reason,'ui/game.jsx:13: late edit failure')
    assert.equal(rolled.rollback.restored,digest)
    assert.equal(rolled.rollback.rejected,change.after)
    assert.equal(rolled.rollback.trigger.node,'even')
    assert.deepEqual(rolled.errors,['ui/game.jsx:13: late edit failure'])
    assert.deepEqual(rolled.input,[true,true])
    assert.deepEqual(rolled.commands,[])
    assert.deepEqual(state(),{n:2})
    const again = run([press('even')])
    assert.equal(again.rollback,undefined)
    assert.deepEqual(state(),{n:3})
    r.interface_restore(save)
    assert.deepEqual(state(),{n:2})
    assert.equal(run([press('even')]).commands[0].data.n,3)
  } finally {
    e.pe_gpu_close(handle)
  }
})


test('the live UI and input queue preserve ordered records through device resets until one committed tick', () => {
  const handle = e.pe_gpu_open(320,180)
  assert.notEqual(handle,0n)
  const r = new Renderer(handle,null,null)
  const rules = new InputRules()
  try {
    r.interface_load(pack(view+`
      function handle(event,state,u) {
        if(event.action !== 'step') return
        send({kind:'selection', id:event.id})
        emit('fire')
        send({kind:'position', pointer:u.pointer, rtl:u.rtl, reduced:u.reducedMotion})
      }
    `))
    const run = events => {
      r.interface_frame({viewport:{size:[320,180],locale:'ar',reducedMotion:true},model:{tick:57},events})
      r._flushInterfaceFrame()
      return JSON.parse(r.interface_feedback())
    }
    run([])
    const changes = run([press('even')])
    assert.deepEqual(changes.commands.map(c=>c.kind),['event','input','event'])
    for(const command of changes.commands) {
      if(command.kind==='input') rules.menuInput(command.name,JSON.stringify(command.value))
      else rules.menuEvent(JSON.stringify(command.event))
    }
    const offered = () => JSON.parse(rules.sample() || '{}').pulse
    const firstPulse = offered()
    assert.equal(firstPulse.fire,1)
    const [selection,position] = firstPulse.uiEvents
    assert.deepEqual(selection,{kind:'selection',id:'even'})
    assert.equal(position.pointer.length,2)
    assert.equal(position.rtl,true)
    assert.equal(position.reduced,true)
    rules.reset()
    rules.reset()
    assert.deepEqual(offered(),{uiEvents:firstPulse.uiEvents})
    assert.deepEqual(offered(),{uiEvents:firstPulse.uiEvents})
    rules.commit()
    assert.equal(offered(),undefined)
    rules.menuInput('uiEvents',[{kind:'one'}])
    rules.menuEvent({kind:'two'})
    assert.deepEqual(offered(),{uiEvents:[{kind:'one'},{kind:'two'}]})
    rules.clearMenu()
    assert.equal(offered(),undefined)
  } finally {
    rules.free()
    e.pe_gpu_close(handle)
  }
})

// Match origin/main's live and owned rebind cases. The program's own counter
// makes actual view invocations observable independently of the host.
test('a mounted view only runs again for fields it observed, preserving JS enumeration order', () => {
  const one = {n:1,list:[1,2],deep:{x:1}}
  const runs = (show, states, on = '') => {
    const handle = e.pe_gpu_open(320,180)
    const r = new Renderer(handle,null,null)
    try {
      r.interface_load(pack(`
        let calls = 0
        function show(g){return ${show}}
        function handle(e,s,u){const g=u.game.state; ${on}}
        function view(u){
          const value = show(u.game.state)
          return __jsx('button',{id:'line',onPress:'sample'},[String(++calls),':',String(value)],'line')
        }
      `))
      let last = states[0], calls = 0
      return states.map((value, tick) => {
        const events = value === 'scroll' ? [press('line')] : []
        if (!events.length) last = value
        const model = {tick, state:structuredClone(last)}
        r.interface_frame({model,events,viewport:{size:[320,180]},timeMs:tick})
        r._flushInterfaceFrame()
        const reply = JSON.parse(r.interface_feedback())
        assert.deepEqual(reply.errors, [])
        assert.deepEqual(reply.input,events.map(()=>true))
        const line = reply.semantics.find(item=>item.id==='line')
        assert.ok(line)
        const count = Number(line.name.split(':')[0])
        const delta = count - calls
        calls = count
        return delta
      }).slice(1)
    } finally { e.pe_gpu_close(handle) }
  }
  const deep = {...one,deep:{x:2}}
  const changed = {...one,n:2}
  assert.deepEqual(runs('g.n+g.list.length', [one,deep,{...one,deep:null},changed,changed,one,one,{...one,list:[3]}]), [0,0,1,0,1,0,1])
  assert.deepEqual(runs('typeof g.later', [one,{...one,later:1},{...one,later:1},one]), [1,0,1])
  for (const show of ['JSON.stringify(g)','Object.values(g).length','({...g}).n','Object.entries(g).join()',
    'Object.assign({},g).n','(()=>{let t="";for(const k in g)t+=g[k];return t})()',
    'structuredClone(g).n','JSON.stringify(structuredClone(g))']) {
    assert.deepEqual(runs(show,[one,one,deep]), [0,1], show)
  }
  assert.deepEqual(runs('Object.keys(g).join()', [one,changed,{deep:one.deep,n:2,list:one.list}]), [0,1])
  assert.deepEqual(runs('(Object.freeze(g),g.n+g.n+g.list[1])',[one,deep,changed]), [0,1])
  assert.deepEqual(runs('JSON.stringify(g??null)', [null,null,one,[1],[1],4]), [0,1,1,0,1])
  assert.deepEqual(runs('typeof g.n', [{n:null},{n:'null'},{n:{}},{n:'{}'}]), [1,1,1])
  const a = {data:[{x:1,y:2}]}, b = {data:[{y:2,x:1}]}
  assert.deepEqual(runs('JSON.stringify(g.data)', [a,a,b]), [0,1])
  for (const on of ['void g.deep.x','void g','void Object.keys(g)']) {
    assert.deepEqual(runs('g.n',[one,'scroll',one,one],on), [0,0,0], on)
  }
  for (const on of ['g.n=5','g.n=g.n+1','g.more=1','delete g.deep','Object.freeze(g)','g.list.push(3)','s.kept=g.list']) {
    assert.deepEqual(runs('g.n',[one,'scroll',one,one],on), [1,1,0], on)
  }
})

test('a skipped JSX view still binds the latest live state and responds to clicks, rewind and resize', () => {
  const handle = e.pe_gpu_open(320,180)
  const r = new Renderer(handle,null,null)
  let tick = 0, state = {score:5,other:4}
  const frame = (events=[], width=320) => {
    const model = {tick, outcome:null, hud:{ready:true},camera:{distance:4},state}
    r.interface_frame({viewport:{size:[width,180]}, timeMs:tick,events,model})
    r._flushInterfaceFrame()
    const f = JSON.parse(r.interface_feedback())
    const line = f.semantics.find(b=>b.id==='line')
    assert.ok(line)
    return {text:line.name, commands:f.commands}
  }
  try {
    r.interface_load(pack(`
      let calls = 0
      function handle(e,s,u){ if(e.action==='log') command('log',{n:u.game.state.other}) }
      function view(u) {
        return __jsx('screen',{},[
          __jsx('button',{id:'line',onPress:'log'},[String(++calls)+':'+String(u.game.state?.score)],'line')
        ],'root')
      }
    `))
    assert.equal(frame().text,'1:5')
    tick = 1
    state.other = 10
    assert.equal(frame().text,'1:5')
    const save = JSON.parse(r.interface_snapshot())
    assert.deepEqual(save.model.state,{score:5,other:10})
    assert.equal(save.model.tick,1)
    state.other = 20
    assert.deepEqual(JSON.parse(r.interface_snapshot()).model,save.model)
    const clicked = frame([press('line')])
    assert.equal(clicked.text,'1:5')
    assert.deepEqual(clicked.commands.map(c=>c.data.n),[20])
    assert.deepEqual(frame().commands,[])
    state.score = 8
    assert.equal(frame().text,'2:8')
    assert.equal(frame([],480).text,'3:8')
    state = null
    assert.equal(frame().text,'4:undefined')
    assert.equal(JSON.parse(r.interface_snapshot()).model.state,null)
    r.interface_restore(save)
    assert.deepEqual(JSON.parse(r.interface_snapshot()).model,save.model)
    assert.equal(frame().text,'6:undefined')
  } finally { e.pe_gpu_close(handle) }
})

test('save progress is shown once and the opening click cannot cancel a new load', () => {
  const handle = e.pe_gpu_open(320,180)
  const r = new Renderer(handle,null,null)
  const frame = (timeMs,events=[]) => {
    r.interface_frame({viewport:{size:[320,180]}, timeMs,events, model:{opening:{kind:'replay',tick:2,ticks:8}}})
    r._flushInterfaceFrame()
    return JSON.parse(r.interface_feedback())
  }
  try {
    r.interface_load(pack(view))
    assert.equal(r._uiInfo.retainedPieces,true)
    const panel = frame(1).semantics
    assert.ok(panel.some(item=>item.id==='engine-opening-cancel'))
    assert.deepEqual(panel.filter(item=>item.role==='progressbar').map(item=>[
      item.name, item.value, item.min, item.max
    ]), [['Opening the replay',25,0,100]])
    assert.deepEqual(frame(25,[press('engine-opening-cancel')]).commands,[])
    assert.deepEqual(frame(520,[press('engine-opening-cancel')]).commands.map(c=>c.name),['cancelLoad'])
  } finally { e.pe_gpu_close(handle) }

  const customHandle = e.pe_gpu_open(320,180)
  const custom = new Renderer(customHandle,null,null)
  try {
    custom.interface_load(pack(`
      function view(u) {
        return __jsx('screen',{},[
          __jsx('button',{id:'stop',onPress:'stop'},[u.game.opening?.kind],'stop')
        ],'root')
      }
      function handle(e) { if(e.action === 'stop') command('cancelLoad') }
    `))
    const click = (timeMs,events=[]) => {
      custom.interface_frame({viewport:{size:[320,180]},timeMs,events,model:{opening:{kind:'load',tick:5,ticks:12}}})
      custom._flushInterfaceFrame()
      return JSON.parse(custom.interface_feedback())
    }
    const first = click(10)
    assert.equal(first.semantics.some(b=>b.id==='engine-opening-cancel'),false)
    assert.equal(first.semantics.find(b=>b.id==='stop').name,'load')
    assert.deepEqual(click(90,[press('stop')]).commands,[])
    assert.deepEqual(click(420,[press('stop')]).commands.map(c=>c.name),['cancelLoad'])
  } finally { e.pe_gpu_close(customHandle) }
})

test('portable menu stays in WebAssembly and responds to keyboard focus after resizing', () => {
  const handle = e.pe_gpu_open(320, 180)
  assert.notEqual(handle, 0n)
  const r = new Renderer(handle,null,null,{width:320,height:180})
  try {
    r.interface_load(first)
    const run = (width,height,events=[]) => {
      r.interface_frame({viewport:{size:[width,height],scale:1}, timeMs:30, model:{phase:'menu'},events})
      r._flushInterfaceFrame()
      return JSON.parse(r.interface_feedback())
    }
    run(320,180)
    assert.equal(r._uiInfo.program,true)
    assert.equal('code' in r._uiInfo,false)
    assert.equal(JSON.parse(r.interface_tree()).focus,'even')
    r.resize(960,540,1)
    const key = run(960,540,[{type:'key',key:'Enter'}])
    assert.deepEqual(key.errors,[])
    assert.deepEqual(key.input,[true])
    assert.deepEqual(key.commands.map(c=>c.data.n),[1])
    const snapshot = JSON.parse(r.interface_snapshot())
    assert.deepEqual(snapshot.view.size,[960,540])
    assert.equal(snapshot.state.n,1)
    assert.equal(JSON.parse(r.interface_tree()).focus,'odd')
  } finally {
    e.pe_gpu_close(handle)
  }
})

test('right-button details and handler annotations survive forwarding and a saved view', () => {
  const handle = e.pe_gpu_open(320,180)
  const r = new Renderer(handle,null,null)
  try {
    r.interface_load(pack(`
      function annotate(e) {
        const detail = e.detail
        detail.side = detail['button'] === 2 ? 'right' : 'left'
        e.kind = 'look'
        e.x = detail.point[0]
      }
      function handle(e,s) {
        if (e.action !== 'aim') return
        annotate(e)
        const msg = {type:e.kind}
        for (const k of ['side','button','point']) msg[k] = e.detail[k]
        msg.x = e.x
        s.last = msg
        send(msg)
      }
      function view(u) {
        return __jsx('screen', {}, [
          __jsx('button', {id:'flight',onPointerDown:'aim'}, ['Flight'], 'panel')
        ], 'root')
      }
    `))
    const frame = (events=[],width=320) => {
      r.interface_frame({viewport:{size:[width,180]},timeMs:32,model:{phase:'playing'},events})
      r._flushInterfaceFrame()
      const out = JSON.parse(r.interface_feedback())
      assert.deepEqual(out.errors, [])
      return out
    }
    frame()
    const click = (button,x) => ['pointerdown','pointerup'].map(type => ({
      type,device:'mouse',id:1,button,x,y:18,
    }))
    const right = {type:'look',side:'right',button:2,point:[32,18],x:32}
    assert.deepEqual(frame(click(2,32)).commands,[{kind:'event',event:right}])
    const snapshot = JSON.parse(r.interface_snapshot())
    assert.deepEqual(snapshot.state.last,right)
    frame(click(0,28))
    r.interface_restore(snapshot)
    frame([{type:'cancel'}],640)
    assert.deepEqual(JSON.parse(r.interface_snapshot()).state.last,right)
    assert.deepEqual(frame(click(0,44),640).commands,[{
      kind:'event',event:{type:'look',side:'left',button:0,point:[44,18],x:44}
    }])
  } finally {
    e.pe_gpu_close(handle)
  }
})
