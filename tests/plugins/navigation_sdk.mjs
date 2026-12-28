// Exercise the exported player's public save, restore and seek APIs with the
// same ledger and hashes as the native CLI. No device or animation clock needed.
import fs from "node:fs"
import path from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"

const [base,input,hashes]=process.argv.slice(2)
const expected=JSON.parse(hashes)
const source=JSON.parse(fs.readFileSync(input,"utf8"))
const read=name=>fs.readFileSync(path.join(base,name))
const {Game,initSync}=await import(pathToFileURL(path.resolve(base,"player.js")).href)
initSync({module:read("player_bg.wasm")})
const ordersFile=fs.existsSync(path.join(base,"orders.venom"))?"orders.venom":"orders.psbc"
const game=new Game(read("world.json").toString(),read(ordersFile))
game.reset(source.seed,source.seat)
for(const command of source.inputs)game.command(JSON.stringify(command))
const ticks=Object.keys(expected).map(Number).sort((a,b)=>a-b)
const marks=ticks.map(t=>{
  assert.equal(game.advance(t-game.tick()),t)
  assert.equal(game.digest(),expected[t])
  return {t,save:game.save(),ledger:game.ledger()}
})
const final=marks.at(-1)
assert.equal(final.t,source.ticks)
assert.equal(game.digest(),source.digest)
for(const {t,save,ledger} of marks.slice(0,-1)){
  game.restore(save)
  assert.equal(game.tick(),t)
  assert.equal(game.digest(),expected[t])
  assert.ok(game.ledger()===ledger,"restoring the player changed simulation state")
  assert.equal(game.advance(final.t-t),final.t)
  assert.ok(game.ledger()===final.ledger,"continued replay diverged")
}
for(const mark of marks){
  assert.equal(game.seek(mark.t),mark.t)
  assert.ok(game.ledger()===mark.ledger,"seek diverged")
}
console.log(JSON.stringify({restored:ticks.slice(0,-1),seek:ticks,digest:game.digest()}))
game.free()
