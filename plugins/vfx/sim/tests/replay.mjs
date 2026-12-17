// Run the sealed player without a renderer, compare its committed digest
// with the native project and verify that repeated views never advance it.
import fs from "node:fs"
import path from "node:path"
import assert from "node:assert/strict"
import {pathToFileURL} from "node:url"
const [base,digest]=process.argv.slice(2)
const read=file=>fs.readFileSync(path.resolve(base,file))
const {Game,initSync}=await import(pathToFileURL(path.resolve(base,"player.js")).href)
initSync({module:read("player_bg.wasm")})
const world=read("world.json").toString()
const game=new Game(world,read("orders.psbc"))
try{
  game.reset(JSON.parse(world).game.seed,0)
  assert.equal(game.advance(76),76)
  const save=game.save()
  game.advance(44)
  assert.equal(game.tick(),120)
  assert.equal(game.digest(),digest)
  const ledger=game.ledger()
  const ext=JSON.parse(ledger).play.extensions.vfx
  const size=k=>Buffer.from(ext.channels[k].data,"base64").length
  assert.equal(size("particles"),4*size("extras"))
  assert.equal(size("veils"),96)
  const data=Buffer.from(ext.channels.veils.data,"base64")
  assert.equal(data.readFloatLE(12),160)
  assert(data.readFloatLE(60)>-1&&data.readFloatLE(60)<1)
  game.restore(save)
  assert.equal(game.tick(),76)
  game.advance(44)
  assert(ledger===game.ledger())
  game.seek(58)
  assert.equal(game.tick(),58)
  game.advance(62)
  assert(ledger===game.ledger())
  console.log(JSON.stringify({case:"coreWaterExport",live:size("particles")/64,digest,restore:76,seek:58,tick:120}))
}finally{game.free()}
