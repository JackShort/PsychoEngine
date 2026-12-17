// Compare animation registration costs using two existing exported worlds
// and two player builds. No project mutations, viewer, network or GPU calls.
import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { cpus } from "node:os"
import { resolve } from "node:path"
import { pathToFileURL } from "node:url"

const [before, after, plain, registered, seed, seat = "255"] = process.argv.slice(2)
assert(registered, "Pass before-client after-client plain-app registered-app [seed] [seat]")
const read = (base, file) => readFileSync(resolve(base, file))
const hash = bytes => createHash("sha256").update(bytes).digest("hex")

async function load(base) {
  const { Game, initSync } = await import(pathToFileURL(resolve(base, "player.js")))
  const module = read(base, "player_bg.wasm")
  initSync({ module })
  return { Game, sha256: hash(module) }
}
function summary(values) {
  const ordered = [...values].sort((a, b) => a - b)
  const q = p => ordered[Math.ceil(ordered.length * p) - 1]
  return { count: values.length, p50: q(.5), p95: q(.95), p99: q(.99) }
}

const builds = await Promise.all([load(before), load(after)])
const players = []
try {
  for (const app of [plain, registered]) {
    const world = read(app, "world.json").toString()
    const orders = read(app, "orders.psbc")
    const start = Number(seed ?? JSON.parse(world).game.seed)
    assert(Number.isInteger(start) && start >= 0 && start <= 0xffffffff)
    for (const { Game } of builds) {
      players.push({ game: new Game(world, orders), start, source: hash(world), times: [] })
    }
  }
  assert(players.every(p => p.start === players[0].start), "Use a common seed")
  assert(Number.isInteger(+seat) && +seat >= 0 && +seat <= 255)
  let digests
  for (let pass = 0; pass < 2; pass++) {
    for (const { game, start } of players) {
      game.reset(start, Number(seat))
      game.advance(45)
    }
    for (let j = 0; j < 300; j++) {
      // Rotate the starting player each tick and reverse the order on pass two.
      for (let k = 0; k < 4; k++) {
        const { game, times } = players[(j + (pass ? 3 - k : k)) % 4]
        const start = performance.now()
        const tick = game.advance(1)
        times.push(performance.now() - start)
        assert.equal(tick, 46 + j)
      }
    }
    const end = players.map(({ game }) => game.digest())
    assert.equal(end[0], end[1], "Plain world diverged across player builds")
    assert.equal(end[2], end[3], "Registered world diverged across player builds")
    if (pass) assert.deepEqual(end, digests)
    digests = end
  }
  const paired = (i, j) => players[j].times.map((v, t) => v - players[i].times[t])
  const change = paired(2, 3)
  console.log(JSON.stringify({
    runtime: process.version, cpu: cpus()[0].model, unit: "ms",
    seed: players[0].start, seat: Number(seat), warmup: 45, tick: 345,
    players: players.map(({ source, times }, i) => ({
      registered: i >= 2, wasm: builds[i % 2].sha256, world: source, digest: digests[i], ...summary(times)
    })),
    registrationBefore: summary(paired(0, 2)),
    registrationAfter: summary(paired(1, 3)),
    registeredChange: summary(change),
    faster: change.filter(v => v < 0).length
  }, null, 2))
} finally {
  for (const { game } of players) game.free()
}

