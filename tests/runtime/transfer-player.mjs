import {readFileSync} from 'node:fs'
import {pathToFileURL} from 'node:url'
import {bindTransfer} from '../../web/transfer.mjs'

const client = process.env.PE_TRANSFER_PLAYER ?? process.env.PE_LEVEL_PLAYER
const base = client ? pathToFileURL(client+'/') : new URL('../../target/client/',import.meta.url)
export const decoderBytes = readFileSync(new URL('transfer.wasm',base))
export const unpack = bindTransfer(new WebAssembly.Module(decoderBytes))
