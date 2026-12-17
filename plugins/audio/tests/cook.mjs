// Isolated offline authoring ABI probe, one fresh module per packet.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'

const module = new WebAssembly.Module(readFileSync(process.argv[2]))
assert.deepEqual(WebAssembly.Module.imports(module), [])
const {memory,alloc,cook} = new WebAssembly.Instance(module).exports
const request = readFileSync(0)
const ptr = alloc(request.length)
new Uint8Array(memory.buffer,ptr,request.length).set(request)
const packet = cook(ptr,request.length)
const address = Number(packet & 0xffffffffn)
const size = Number(packet >> 32n)
assert(size>4 && size<=32*1024*1024 && memory.buffer.byteLength<=256*1024*1024)
process.stdout.write(Buffer.from(memory.buffer,address,size))

