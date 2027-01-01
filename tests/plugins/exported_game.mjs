// Open the game of an exported folder as its page does: with its compiled script, without which no rule runs.
import {existsSync, readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

export async function exported(base) {
  const read = name => readFileSync(resolve(base, name))
  const {initSync, Game, instantiateGameWasm} = await import(pathToFileURL(resolve(base, 'player.js')).href)
  initSync({module: read('player_bg.wasm')})
  const rules = existsSync(resolve(base, 'manifest.json')) ? JSON.parse(read('manifest.json')).gameWasm : null
  const open = async () => {
    const game = new Game(read('world.json').toString(), read('orders.venom'))
    if (rules) game.attachGameWasm(await instantiateGameWasm(read(rules)))
    return game
  }
  return {read, open}
}
