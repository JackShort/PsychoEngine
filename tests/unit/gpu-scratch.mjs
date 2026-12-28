// Reproduce the moving city's upload sizes in the real Wasm allocator. Feed
// synthetic descriptors at the read boundary to keep this test GPU-independent.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {ABI_VERSION, HEADER_WORDS, createGpuDriver, initSync} from '../../web/player.mjs'

const wasm = initSync({module:readFileSync(new URL('../../target/client/player_bg.wasm',import.meta.url))})
const native = wasm.exports
const sizes = []
const blocks = new Map()
let requested = 0
let reject = false
wasm.exports = {
  ...native,
  blood_alloc(n,align) {
    if (reject) return 0
    const ptr = native.blood_alloc(n,align)
    assert(ptr)
    assert(!blocks.has(ptr))
    blocks.set(ptr,n)
    return ptr
  },
  blood_free(ptr,n) {
    assert.equal(blocks.get(ptr),n,'double free or wrong size')
    blocks.delete(ptr)
    native.blood_free(ptr,n)
  },
  pe_gpu_read_payload(handle,ptr,n) {
    assert.equal(blocks.get(ptr),n)
    assert(n >= requested)
    sizes.push(n)
    return requested
  }
}
const driver = createGpuDriver({})
function send(n) {
  requested = n
  new Uint32Array(native.memory.buffer,driver.headerPtr(),HEADER_WORDS).set([ABI_VERSION,0,n,0])
  assert(driver.replaySessionHeader(1n).ok)
}
send(1)
send(11726578)
send(19987095)
send(1244311)
assert.deepEqual(sizes,[256,11730944,19988480,19988480])
send(19988481)
assert.equal(sizes.at(-1),Math.ceil(19988480 * 1.25 / 65536) * 65536)
reject = true
assert.throws(()=>send(30000000),/returned null/)
reject = false
send(4096)
assert.equal(sizes.at(-1),4096)
driver.close()
assert.equal(blocks.size,0)
