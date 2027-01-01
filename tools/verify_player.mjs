// Verify a self-contained public export. No authoring process or engine source.
import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { resolve } from "node:path"
import { pathToFileURL } from "node:url"

const [directory, expected, count, names, requiredSha] = process.argv.slice(2)
const read = name => readFileSync(resolve(directory, name))
const wasm = read("player_bg.wasm")
const sha = createHash("sha256").update(wasm).digest("hex")
if (requiredSha) assert.equal(sha, requiredSha, "unexpected portable player")
const world = read("world.json").toString()
const gameData = JSON.parse(world).game
const packages = names.split(",").sort()
assert.deepEqual(Object.keys(gameData.packageLock).sort(), packages)
assert.deepEqual(Object.keys(gameData.play.plugins).sort(), packages)

const { initSync, instantiateGameWasm, Game } = await import(pathToFileURL(resolve(directory,"player.js")).href)
initSync({ module: wasm })
const ticks = Number(count)
const orders = read("orders.venom")
const game = new Game(world, orders)
try {
  const { gameWasm } = JSON.parse(read("manifest.json"))
  if (gameWasm) game.attachGameWasm(await instantiateGameWasm(read(gameWasm)))
  game.advance(ticks)
  assert.equal(game.digest(), expected, "portable state disagrees with headless")
  const saved = game.save()
  game.seek(0)
  game.advance(ticks)
  assert.equal(game.digest(), expected, "seek disagrees with linear playback")
  game.restore(saved)
  assert.equal(game.digest(), expected, "restored save disagrees with linear playback")
  console.log(JSON.stringify({ playerSha256:sha, packages, ticks, digest:expected, seek:true, restore:true }))
} finally {
  game.free()
}
