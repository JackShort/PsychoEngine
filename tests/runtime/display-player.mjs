// Exercise the built player on the same WebAssembly path as the browser.
import {readFileSync} from 'node:fs'
import * as bindings from '../../target/client/player.js'
import {connectDisplay} from '../../web/resolution.mjs'

bindings.initSync({module: readFileSync(new URL('../../target/client/player_bg.wasm', import.meta.url))})
connectDisplay(bindings)
export const FrameClock = bindings.FrameClock
export const StreamPolicy = bindings.StreamPolicy
export const GpuPolicy = bindings.GpuPolicy
export const InputRules = bindings.InputRules
