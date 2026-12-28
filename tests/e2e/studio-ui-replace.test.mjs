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
  const r = new Observer(handle, {pumpPainterReadbacks: deliver => pending.push(deliver)}, null)
  try {
    r._pumpPainterReadbacks()
    r.cellGeneration++
    r._pumpPainterReadbacks()
    pending[0](40, Uint8Array.of(1))
    pending[0](41, new Uint8Array(0))
    assert.deepEqual(answers, [])
    pending[1](40, Uint8Array.of(2))
    pending[1](41, new Uint8Array(0))
    assert.deepEqual(answers, [[40, 2], [41]])
  } finally {
    e.pe_gpu_close(handle)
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
    assert.equal(rolled.rollback.reason,'late edit failure')
    assert.equal(rolled.rollback.restored,digest)
    assert.equal(rolled.rollback.rejected,change.after)
    assert.equal(rolled.rollback.trigger.node,'even')
    assert.deepEqual(rolled.errors,['late edit failure'])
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
