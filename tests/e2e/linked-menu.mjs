// Invoked by linked_menu.py with code generation from strings disabled.
// Read only exported assets. No dev host, guest compiler or JavaScript UI.
import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const [app, work, desktop] = process.argv.slice(2)
const file = name => readFileSync(join(app, name))
const { initSync, Game, Renderer } = await import(pathToFileURL(join(app, 'player.js')))
const { exports: e } = initSync({module: new WebAssembly.Module(file('player_bg.wasm'))})
const game = new Game(file('world.json').toString(), file('orders.venom'))
assert.ok(game._handle)
assert.deepEqual(JSON.parse(game.playState()),{steps:0,turns:0})
const handle = e.pe_gpu_open(480, 300)
assert.ok(handle)
const renderer = new Renderer(handle, null, null, {width:480,height:300})
const press = node => ({type:'activate',node})
let size = [480,300], time = 0
const frame = (phase, ...events) => {
  renderer.interface_frame({viewport:{size,scale:1},timeMs:time+=20,
    model:{phase,hasSave:true,settings:{captions:false}},events})
  renderer._flushInterfaceFrame(game)
  const feedback = JSON.parse(renderer.interface_feedback())
  assert.deepEqual(feedback.errors, [])
  return feedback
}
const status = () => JSON.parse(renderer.interface_snapshot())
const tree = () => JSON.parse(renderer.interface_tree())
const actions = () => status().state.actions
const checkGame = turns => {
  const state = JSON.parse(game.playState())
  assert.equal(state.turns, turns)
  assert.equal(state.steps, game.tick())
  assert.equal(JSON.parse(game.ledger()).play.camera.eye[0], turns)
}
try {
  renderer.interface_load(file('interface.pui'))
  frame('menu')
  assert.equal(renderer._uiInfo.program, true)
  assert.equal('code' in renderer._uiInfo, false)
  assert.equal(tree().focus, 'start')
  size = [960, 540]
  renderer.resize(...size, 1)
  assert.equal(frame('menu', {type:'key',key:'Enter'}).commands[0].name, 'start')
  assert.deepEqual(status().view.size, size)
  assert.equal(actions(), 1)
  frame('playing')
  const saved = status()
  const prefs = frame('playing',press('prefs')).commands
  assert.deepEqual(prefs,[{kind:'platform',name:'audio',data:{captions:true,volume:0.375}}])
  assert.equal(actions(),2)
  renderer.interface_restore(saved)
  frame('playing')
  assert.equal(actions(),1)
  const turn = frame('playing',press('turn')).commands
  assert.deepEqual(turn,[{kind:'event',event:{kind:'turn'}}])
  assert.equal(actions(),2)
  game.command(JSON.stringify({id:'ui', tick:1, action:'input', input:{uiEvents:[turn[0].event]}}))
  game.advance(6)
  checkGame(1)
  const recording = JSON.parse(game.save()), digest = game.digest()
  game.seek(0)
  assert.deepEqual(JSON.parse(game.playState()),{steps:0,turns:0})
  game.seek(6)
  checkGame(1)
  assert.equal(game.digest(),digest)
  game.restore(recording)
  assert.equal(game.digest(),digest)
  checkGame(1)
  writeFileSync(join(work,'route.json'), JSON.stringify({
    id:'linked',seed:recording.seed,seat:recording.seat,ticks:recording.ticks,recording
  }))
  writeFileSync(join(work,'browser.json'),JSON.stringify({digest,recording,state:JSON.parse(game.playState())}))
  if (desktop) {
    const {recording:tape,digest:expected} = JSON.parse(readFileSync(desktop))
    game.restore(tape)
    assert.equal(game.tick(),tape.ticks)
    checkGame(1)
    assert.equal(game.digest(),expected)
  }
  for (const name of ['pause','resume','save','load']) {
    const phase = name==='pause' ? 'playing' : 'paused'
    frame(phase)
    assert.equal(frame(phase,press(name)).commands[0].name,name)
  }
  console.log('Linked menu and game passed at tick',recording.ticks,'digest',digest)
} finally {
  e.pe_gpu_close(handle)
  game.free()
}
