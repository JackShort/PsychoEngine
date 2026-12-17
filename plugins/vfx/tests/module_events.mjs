// Replay the exported WebAssembly player in Node. No renderer or authoring host.
import fs from "node:fs"
import path from "node:path"
import assert from "node:assert/strict"
import {pathToFileURL} from "node:url"

const root=path.resolve(process.argv[2])
const read=file=>JSON.parse(fs.readFileSync(path.join(root,file)))
const native=read("native.json"), author=read("author.json")
const app=path.join(author.export,author.client)
const asset=file=>fs.readFileSync(path.join(app,file))
const {Game,initSync}=await import(pathToFileURL(path.join(app,"player.js")))
initSync({module:asset("player_bg.wasm")})
const game=new Game(asset("world.json").toString(),asset("orders.psbc"))
const snapshots=new Map()
const measured=[]
try {
  game.reset(native.seed,0)
  for(const [phase,start] of [["play",0],["restore pending",17],["restore paused",18]]){
    if(start)game.restore(snapshots.get(start))
    for(const {tick,digest} of native.commits){
      if(tick<start)continue
      if(tick>start)game.advance(tick-game.tick())
      assert.equal(game.tick(),tick)
      assert.equal(game.digest(),digest,phase+" at tick "+tick)
      if(!start&&(tick===17||tick===18))snapshots.set(tick,game.save())
      measured.push({phase,tick,digest})
    }
  }
} finally {game.free()}
fs.writeFileSync(path.join(root,"player-replay.json"),JSON.stringify({build:author.build,measured},null,2))
console.log("Matched",measured.length,"exported player checkpoints")
