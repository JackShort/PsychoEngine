import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {pathToFileURL} from 'node:url'

// Exercise the same compiled player used by web/runtime.mjs. The default
// release lives at target/client. A threaded build can be supplied by path.
const client=process.env.PE_LEVEL_PLAYER??process.env.PE_DISPLAY_PLAYER
const app=client?pathToFileURL(client+'/'):new URL('../../target/client/',import.meta.url)
const bindings=await import(new URL('player.js',app))
bindings.initSync({module:new WebAssembly.Module(readFileSync(new URL('player_bg.wasm',app)))})
export const Game=bindings.Game
export const policy=bindings.levelPolicy()
assert.equal(typeof policy.pe_level_observe,'function','build the current player with scripts/wasm.sh release')
