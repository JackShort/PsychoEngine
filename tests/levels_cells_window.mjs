// Inspect the actual sealed Wasm level headers and sub-tick camera samples.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const [base]=process.argv.slice(2)
const read=name=>readFileSync(resolve(base,name))
const {initSync,Game}=await import(pathToFileURL(resolve(base,'player.js')).href)
initSync({module:read('player_bg.wasm')})
const game=new Game(read('world.json').toString(),read('orders.psbc'))
try{
  const header=()=>JSON.parse(game.levelHeader())
  const lens=alpha=>JSON.parse(game.game_camera(alpha))
  game.advance(63)
  const h=header()
  assert.deepEqual(h.standins,['gate'])
  assert.ok(h.ids.includes('pier')&&!h.ids.includes('gate'))
  const before=lens(1)
  game.advance(1)
  const crossing=header()
  assert.deepEqual(crossing.standins,['pier'])
  assert.ok(crossing.ids.includes('gate')&&!crossing.ids.includes('pier'))
  const lock=game.digest()
  const samples=[0,.25,.5,.75,1].map(alpha=>{
    const camera=lens(alpha)
    assert.equal(camera.cut,false)
    const x=camera.eye[0]+32
    assert.equal(x,before.eye[0]+alpha/16)
    assert.equal(camera.target[0]+32,before.target[0]+alpha/16)
    return x
  })
  game.advance(96)
  assert.equal(lens(.5).cut,true)
  assert.deepEqual(header().standins,[])
  game.seek(63)
  game.advance(1)
  assert.equal(game.digest(),lock)
  assert.deepEqual(header(),crossing)
  assert.equal(lens(.5).eye[0]+32,samples[2])
  console.log(JSON.stringify({samples,standins:[h.standins,crossing.standins],lock}))
}finally{game.free()}
