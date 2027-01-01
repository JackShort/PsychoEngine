// Exercise the exported player's public save, restore and seek APIs with the
// same ledger and hashes as the native CLI. No device or animation clock needed.
import fs from "node:fs"
import assert from "node:assert/strict"
import {exported} from "./exported_game.mjs"

const [base,input,hashes]=process.argv.slice(2)
const expected=JSON.parse(hashes)
const source=JSON.parse(fs.readFileSync(input,"utf8"))
const game=await (await exported(base)).open()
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
