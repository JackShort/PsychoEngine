// Use the exported player's own save/restore interface without WebGPU.
// Rewind first to a pending event, then to a paused one with an edited input.
import fs from "node:fs"
import path from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"

const out=path.resolve(process.argv[2])
const read=file=>JSON.parse(fs.readFileSync(path.join(out,file)))
const native=read("native.json"),author=read("author.json")
const app=path.join(author.export,author.client)
const asset=file=>fs.readFileSync(path.join(app,file))
const {Game,initSync}=await import(pathToFileURL(path.join(app,"player.js")))
initSync({module:asset("player_bg.wasm")})
const game=new Game(asset("world.json").toString(),asset("orders.psbc"))
const saved=new Map(),measurements=[]
try {
  game.reset(native.seed,0)
  for(const start of [0,11,13]){
    if(start)game.restore(saved.get(start))
    for(const {tick,digest} of native.commits){
      if(tick<start)continue
      if(tick>start)game.advance(tick-game.tick())
      assert.equal(game.tick(),tick)
      assert.equal(game.digest(),digest,"restored "+start+" at "+tick)
      if(!start&&(tick===11||tick===13))saved.set(tick,game.save())
      measurements.push({start,tick,digest})
    }
  }
}finally{game.free()}
fs.writeFileSync(path.join(out,"player-replay.json"),JSON.stringify({build:author.build,measurements},null,2))
console.log("Matched",measurements.length,"exported player checkpoints")
