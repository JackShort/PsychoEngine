// Paired with cutscene_players.py. Plays an exported game in its own browser module, without a page, and says at
// each of the given ticks where the camera and the gate are. `restored` is the digest of a second game that went on
// from a save in the middle of the cutscene.
import {readFileSync} from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'

const root=path.resolve(process.argv[2])
const ticks=JSON.parse(process.argv[3])
const {build}=JSON.parse(readFileSync(path.join(root,'manifest.json'),'utf8'))
const file=name=>path.join(root,'app-'+build,name)
const {Game,initSync}=await import(pathToFileURL(file('player.js')))
initSync({module:readFileSync(file('player_bg.wasm'))})
const world=readFileSync(file('world.json'),'utf8')
const open=()=>{
  const game=new Game(world,readFileSync(file('orders.venom')))
  game.reset(JSON.parse(world).game.seed,0)
  return game
}
const json=value=>typeof value==='string'?JSON.parse(value):value
const game=open(), other=open()
let at=0, saved=false
const rows=ticks.map(tick=>{
  game.advance(tick-at)
  if(!saved&&tick>20){
    other.restore(game.save())
    saved=true
  }else other.advance(tick-at)
  at=tick
  const {camera,actors}=json(game.motion_sample(['gate'],1))
  return {tick,digest:game.digest(),restored:other.digest(),camera,gate:actors.gate.translation}
})
console.log(JSON.stringify(rows))
game.free()
other.free()
