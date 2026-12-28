// Exercise the built player on the same WebAssembly path as the browser.
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import assert from 'node:assert/strict'
import * as worker from '../../web/presentation.mjs'
import {connectDisplay} from '../../web/resolution.mjs'

// CI can point this at a custom player's output or the app directory of a
// sealed release. Its compiled interfaces must be complete even without the
// stock plugin set.
const client = process.env.PE_DISPLAY_PLAYER
  ? pathToFileURL(resolve(process.env.PE_DISPLAY_PLAYER) + '/')
  : new URL('../../target/client/', import.meta.url)
export const bindings = await import(new URL('player.js', client))
bindings.initSync({module: readFileSync(new URL('player_bg.wasm', client))})
for (const name of ['delay','materials','connection','recover','second','later','hold']) {
  assert.equal(typeof bindings.GpuPolicy?.[name], 'function', 'Missing compiled GpuPolicy.' + name)
}
import {connect} from '../../web/input.mjs'
connect(bindings)
connectDisplay(bindings)
export const FrameClock = worker.FrameClock.bind(null,bindings)
export const StreamPolicy = worker.StreamPolicy.bind(null,bindings)
export const GpuPolicy = bindings.GpuPolicy
export const InputRules = bindings.InputRules
