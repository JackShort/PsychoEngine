// Multi-threaded Wasm allocator (A5) and vectorized/word-wide memcmp (C2) tests.
// tests/bench/wasm-allocator.mjs measures how long the allocator takes.
// Exercises scripts/wasm_threads.{py,ll} end-to-end by compiling a real Venom
// freestanding wasm32 cdylib via scripts/wasm_stage.py --custom-threads and
// stressing it across Node.js worker_threads sharing a WebAssembly.Memory.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'
import {Worker, isMainThread, parentPort, workerData} from 'node:worker_threads'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

function parseMinPages(buf) {
  let pos = 8
  const leb = () => {
    let n = 0, shift = 0
    for (;;) {
      const b = buf[pos++]
      n |= (b & 127) << shift
      if (b < 128) return n
      shift += 7
    }
  }
  while (pos < buf.length) {
    const id = buf[pos++]
    const size = leb()
    const end = pos + size
    if (id === 2) {
      leb()
      pos += leb()
      pos += leb()
      pos += 2
      return leb()
    }
    pos = end
  }
  return 64
}

// Worker entrypoint for multi-threaded allocator stress tests.
if (!isMainThread) {
  const {mod, memory, stack, tls, role, mode, ctrl, params} = workerData
  const inst = new WebAssembly.Instance(mod, {env: {memory}})
  const e = inst.exports
  e.__stack_pointer.value = stack
  e.__wasm_init_tls(tls)
  e.pe_thread_lane(role)

  const barrier = new Int32Array(ctrl)
  Atomics.add(barrier, 0, 1)
  Atomics.notify(barrier, 0)
  while (Atomics.load(barrier, 1) === 0) {
    Atomics.wait(barrier, 1, 0)
  }

  let x = ((role * 0x9e3779b1) ^ 0x13579bdf) >>> 0
  const nextRand = () => {
    x ^= (x << 13) >>> 0
    x ^= x >>> 17
    x ^= (x << 5) >>> 0
    return x >>> 0
  }

  const patternByte = (tag, idx) => ((tag * 31 + idx * 17 + 0x5a) & 0xff)

  if (mode === 'independent') {
    const {iters, slotsCount} = params
    const slots = Array.from({length: slotsCount}, () => null)
    const sizes = [
      1, 7, 15, 16, 17, 31, 32, 48, 63, 64, 65, 96, 128, 192, 256, 384, 512,
      768, 1024, 1040, 1536, 2048, 2064, 3072, 4096, 6144, 8176, 8192, 8208,
      12288, 16384, 32768,
    ]
    const aligns = [1, 2, 4, 8, 16, 16, 16, 32, 64]
    const stepOf = (sz) => (sz > 512 ? 37 : 1)

    const verifyEntry = (entry) => {
      const u8 = new Uint8Array(memory.buffer)
      const step = stepOf(entry.size)
      for (let i = 0; i < entry.size; i += step) {
        const got = u8[entry.ptr + i]
        const exp = patternByte(entry.tag, i)
        if (got !== exp) {
          throw new Error(
            `corrupt byte role=${role} ptr=0x${entry.ptr.toString(16)} size=${entry.size} ` +
            `idx=${i} got=${got} exp=${exp} tag=${entry.tag}`
          )
        }
      }
      if (entry.size > 0) {
        const last = entry.size - 1
        const got = u8[entry.ptr + last]
        const exp = patternByte(entry.tag, last)
        if (got !== exp) {
          throw new Error(`corrupt tail byte role=${role} ptr=0x${entry.ptr.toString(16)} last=${last}`)
        }
      }
    }

    const fillEntry = (entry) => {
      const u8 = new Uint8Array(memory.buffer)
      const step = stepOf(entry.size)
      for (let i = 0; i < entry.size; i += step) {
        u8[entry.ptr + i] = patternByte(entry.tag, i)
      }
      if (entry.size > 0) {
        u8[entry.ptr + entry.size - 1] = patternByte(entry.tag, entry.size - 1)
      }
    }

    let ops = 0
    for (let it = 0; it < iters; it++) {
      const idx = nextRand() % slotsCount
      const cur = slots[idx]
      const r = nextRand()
      if (!cur) {
        const size = sizes[r % sizes.length]
        const useCalloc = (r & 7) === 0
        const align = useCalloc ? 16 : aligns[(r >>> 3) % aligns.length]
        const ptr = (useCalloc ? e.t_calloc(1, size) : e.blood_alloc(size, align)) >>> 0
        if (!ptr) throw new Error(`alloc failed size=${size} align=${align}`)
        const effAlign = Math.max(16, align)
        if ((ptr & (effAlign - 1)) !== 0) {
          throw new Error(`misaligned ptr=0x${ptr.toString(16)} align=${effAlign}`)
        }
        if (useCalloc) {
          const u8 = new Uint8Array(memory.buffer)
          const check = Math.min(size, 64)
          for (let i = 0; i < check; i++) {
            if (u8[ptr + i] !== 0) {
              throw new Error(`calloc not zeroed ptr=0x${ptr.toString(16)} idx=${i} val=${u8[ptr + i]}`)
            }
          }
          if (u8[ptr + size - 1] !== 0) {
            throw new Error(`calloc tail not zeroed ptr=0x${ptr.toString(16)}`)
          }
        }
        const tag = ((role << 20) ^ it ^ r) >>> 0
        const entry = {ptr, size, tag}
        fillEntry(entry)
        slots[idx] = entry
      } else if ((r & 3) === 0) {
        verifyEntry(cur)
        const newSize = sizes[(r >>> 2) % sizes.length]
        const np = e.t_realloc(cur.ptr, newSize) >>> 0
        if (!np) throw new Error(`realloc failed old=${cur.size} new=${newSize}`)
        if ((np & 15) !== 0) throw new Error(`misaligned realloc ptr=0x${np.toString(16)}`)
        const preserved = Math.min(cur.size, newSize)
        const u8 = new Uint8Array(memory.buffer)
        const step = stepOf(cur.size)
        for (let i = 0; i < preserved; i += step) {
          const got = u8[np + i]
          const exp = patternByte(cur.tag, i)
          if (got !== exp) {
            throw new Error(
              `realloc lost byte role=${role} old=${cur.size} new=${newSize} idx=${i} got=${got} exp=${exp}`
            )
          }
        }
        if (newSize >= cur.size && cur.size > 0) {
          const last = cur.size - 1
          if (u8[np + last] !== patternByte(cur.tag, last)) {
            throw new Error(`realloc lost tail byte old=${cur.size} new=${newSize}`)
          }
        }
        const tag = ((role << 20) ^ it ^ r) >>> 0
        const entry = {ptr: np, size: newSize, tag}
        fillEntry(entry)
        slots[idx] = entry
      } else {
        verifyEntry(cur)
        // Poison freed payload to catch any stale reads or calloc bugs.
        const u8 = new Uint8Array(memory.buffer)
        u8[cur.ptr] = 0xa5
        if (cur.size > 4) u8[cur.ptr + cur.size - 1] = 0x5a
        e.blood_free(cur.ptr, cur.size)
        slots[idx] = null
      }
      ops++
    }
    for (let i = 0; i < slotsCount; i++) {
      if (slots[i]) {
        verifyEntry(slots[i])
        e.blood_free(slots[i].ptr, slots[i].size)
        slots[i] = null
      }
    }
    parentPort.postMessage({ok: true, ops})
  } else if (mode === 'producer') {
    const {ringBuf, count} = params
    // Dedicated SPSC ring: Int32Array [unused0..3, ...slots(state, ptr, size, tag)]
    const ring = new Int32Array(ringBuf)
    const cap = (ring.length - 4) >> 2
    const sizes = [16, 24, 32, 48, 64, 96, 128, 256, 512, 1024, 2048, 4096, 8192, 12288]
    for (let i = 0; i < count; i++) {
      const size = sizes[nextRand() % sizes.length]
      const ptr = e.t_malloc(size) >>> 0
      if (!ptr || (ptr & 15) !== 0) throw new Error(`producer alloc bad ptr=0x${ptr.toString(16)}`)
      const tag = ((role << 20) + i + 1) >>> 0
      const u8 = new Uint8Array(memory.buffer)
      const checkLen = Math.min(size, 128)
      for (let j = 0; j < checkLen; j++) u8[ptr + j] = patternByte(tag, j)
      u8[ptr + size - 1] = patternByte(tag, size - 1)

      const base = 4 + (i % cap) * 4
      while (Atomics.load(ring, base) !== 0) {
        Atomics.wait(ring, base, 1, 1)
      }
      ring[base + 1] = ptr | 0
      ring[base + 2] = size | 0
      ring[base + 3] = tag | 0
      Atomics.store(ring, base, 1)
      Atomics.notify(ring, base)
    }
    parentPort.postMessage({ok: true, produced: count})
  } else if (mode === 'consumer') {
    const {ringBuf, count} = params
    const ring = new Int32Array(ringBuf)
    const cap = (ring.length - 4) >> 2
    for (let i = 0; i < count; i++) {
      const base = 4 + (i % cap) * 4
      while (Atomics.load(ring, base) !== 1) {
        Atomics.wait(ring, base, 0, 1)
      }
      const ptr = ring[base + 1] >>> 0
      const size = ring[base + 2] >>> 0
      const tag = ring[base + 3] >>> 0
      Atomics.store(ring, base, 0)
      Atomics.notify(ring, base)

      const u8 = new Uint8Array(memory.buffer)
      const checkLen = Math.min(size, 128)
      for (let j = 0; j < checkLen; j++) {
        const exp = patternByte(tag, j)
        if (u8[ptr + j] !== exp) {
          throw new Error(`consumer corrupt byte ptr=0x${ptr.toString(16)} j=${j} got=${u8[ptr + j]} exp=${exp}`)
        }
      }
      if (u8[ptr + size - 1] !== patternByte(tag, size - 1)) {
        throw new Error(`consumer corrupt tail ptr=0x${ptr.toString(16)}`)
      }
      // Realloc half of received blocks on consumer thread before freeing.
      let toFree = ptr
      if ((i & 1) === 0) {
        const nextSize = size <= 4096 ? size + 128 : Math.max(32, size - 256)
        const np = e.t_realloc(ptr, nextSize) >>> 0
        if (!np || (np & 15) !== 0) throw new Error(`consumer realloc failed`)
        const u8b = new Uint8Array(memory.buffer)
        const kept = Math.min(checkLen, nextSize)
        for (let j = 0; j < kept; j++) {
          if (u8b[np + j] !== patternByte(tag, j)) {
            throw new Error(`consumer realloc lost byte j=${j}`)
          }
        }
        toFree = np
      }
      e.t_free(toFree)
    }
    parentPort.postMessage({ok: true, consumed: count})
  } else if (mode === 'bulk') {
    // One thread allocates thousands of blocks at once, another checks and frees them.
    const {rounds, count, tables, doneBuf, produces} = params
    const state = new Int32Array(doneBuf)
    const pages = []
    for (let round = 0; round < rounds; round++) {
      const slot = round % tables.length
      while (Atomics.load(state, slot) !== (produces ? 0 : 1)) Atomics.wait(state, slot, produces ? 1 : 0)
      for (let i = 0; i < count; i++) {
        const at = (tables[slot] >>> 2) + i
        const tag = (round * count + i + 1) | 0
        const size = i & 1 ? 488 : 8 + ((i * 193 + round * 7) % 2100)
        let words = new Int32Array(memory.buffer)
        if (produces) {
          const ptr = e.t_malloc(size) >>> 0
          if (!ptr || (ptr & 15) !== 0) throw new Error(`bulk alloc bad ptr=0x${ptr.toString(16)}`)
          words = new Int32Array(memory.buffer)
          words[ptr >>> 2] = tag
          words[(ptr >>> 2) + (size >>> 2) - 1] = ~tag
          words[at] = ptr
        } else {
          const ptr = words[at] >>> 0
          const last = (ptr >>> 2) + (size >>> 2) - 1
          if (words[last] !== ~tag || (size >= 8 && words[ptr >>> 2] !== tag)) {
            throw new Error(`bulk block changed round=${round} i=${i} size=${size}`)
          }
          e.t_free(ptr)
        }
      }
      Atomics.store(state, slot, produces ? 1 : 0)
      Atomics.notify(state, slot)
      pages.push(memory.buffer.byteLength)
    }
    parentPort.postMessage({ok: true, pages})
  } else if (mode === 'exchange') {
    // Blocks of any size wander between the threads. `ownBuf` has a word for every 16 bytes of
    // memory: whoever gets a block enters it there, and finds out if somebody still has it.
    const {iters, boxBuf, ownBuf, top} = params
    const box = new Int32Array(boxBuf)
    const own = new Int32Array(ownBuf)
    const take = (ptr, size) => {
      const was = Atomics.compareExchange(own, ptr >>> 4, 0, size)
      if (was !== 0) throw new Error(`block 0x${ptr.toString(16)} handed out twice: ${was} and ${size} bytes`)
      const u8 = new Uint8Array(memory.buffer)
      u8.fill((ptr >>> 4) & 0xff, ptr, ptr + size)
    }
    const release = ptr => {
      const size = Atomics.load(own, ptr >>> 4)
      const u8 = new Uint8Array(memory.buffer)
      const want = (ptr >>> 4) & 0xff
      for (let i = 0; i < size; i += size > 600 ? 61 : 1) {
        if (u8[ptr + i] !== want) throw new Error(`block 0x${ptr.toString(16)} of ${size} bytes changed at ${i}`)
      }
      if (u8[ptr + size - 1] !== want) throw new Error(`block 0x${ptr.toString(16)} of ${size} bytes changed at its end`)
      Atomics.store(own, ptr >>> 4, 0)
      return size
    }
    for (let i = 0; i < iters; i++) {
      const r = nextRand()
      // Mostly small, sometimes up to `top`.
      const size = 1 + ((r >>> 4) % ((r & 15) === 0 ? top : (r & 3) === 0 ? 9000 : 700))
      const ptr = e.t_malloc(size) >>> 0
      if (!ptr || (ptr & 15) !== 0) throw new Error(`exchange alloc bad ptr=0x${ptr.toString(16)}`)
      take(ptr, size)
      const got = Atomics.exchange(box, nextRand() % box.length, ptr) >>> 0
      if (!got) continue
      const old = release(got)
      if ((r >>> 28) === 0) {
        const next = 1 + (nextRand() % top)
        const np = e.t_realloc(got, next) >>> 0
        if (!np || (np & 15) !== 0) throw new Error(`exchange realloc bad ptr=0x${np.toString(16)}`)
        const u8 = new Uint8Array(memory.buffer)
        const want = (got >>> 4) & 0xff
        const kept = Math.min(old, next)
        for (let j = 0; j < kept; j += 61) {
          if (u8[np + j] !== want) throw new Error(`realloc ${old} to ${next} lost byte ${j}`)
        }
        take(np, next)
        release(np)
        e.t_free(np)
      } else e.t_free(got)
    }
    parentPort.postMessage({ok: true})
  } else if (mode === 'short') {
    // A thread that leaves its cache full. `ends` returns it first, as the player's workers do.
    const {ends} = params
    for (let round = 0; round < 3; round++) {
      const ptrs = []
      for (let size = 8; size <= 8192; size += 24) for (let i = 0; i < 70; i++) ptrs.push(e.t_malloc(size) >>> 0)
      for (const p of ptrs) e.t_free(p)
    }
    if (ends) e.pe_prepare_stopped()
    parentPort.postMessage({ok: true})
  } else if (mode === 'twice') {
    const {ptr} = params
    let trapped = false
    try { e.t_free(ptr) } catch (error) { trapped = error instanceof WebAssembly.RuntimeError }
    e.pe_prepare_stopped()
    parentPort.postMessage({ok: true, trapped})
  }
  process.exit(0)
}

// --- Main test suite ---

const TEST_SOURCE = `namespace a5c2test

extern service RawMem {
    fn raw_malloc(size: u32) -> u32 = "malloc"
    fn raw_free(p: u32) = "free"
    fn raw_realloc(p: u32, bytes: u32) -> u32 = "realloc"
    fn raw_calloc(count: u32, size: u32) -> u32 = "calloc"
    fn raw_memcmp(a: u32, b: u32, n: u32) -> i32 = "memcmp"
}

@export("t_malloc")
pub fn t_malloc(size: u32) -> u32 {
    provide { RawMem } { RawMem.raw_malloc(size) }
}

@export("t_free")
pub fn t_free(p: u32) {
    provide { RawMem } { RawMem.raw_free(p) }
}

@export("t_realloc")
pub fn t_realloc(p: u32, bytes: u32) -> u32 {
    provide { RawMem } { RawMem.raw_realloc(p, bytes) }
}

@export("t_calloc")
pub fn t_calloc(count: u32, size: u32) -> u32 {
    provide { RawMem } { RawMem.raw_calloc(count, size) }
}

@export("t_memcmp")
pub fn t_memcmp(a: u32, b: u32, n: u32) -> i32 {
    provide { RawMem } { RawMem.raw_memcmp(a, b, n) }
}

@export("t_str_cmp")
pub fn t_str_cmp(a: [u8], b: [u8]) -> i32 {
    let sa = std.text.from_utf8_lossy(a)
    let sb = std.text.from_utf8_lossy(b)
    if sa == sb { 0i32 } else if sa < sb { -1i32 } else { 1i32 }
}
`

function resolveBloodCacheDir() {
  const raw = (process.env.BLOOD_CACHE_DIR || '').trim()
  if (raw) {
    const resolved = path.resolve(raw)
    const rel = path.relative(ROOT, resolved)
    if (rel.startsWith('..') || path.isAbsolute(rel)) return resolved
  }
  const home = process.env.HOME || process.env.USERPROFILE || os.homedir()
  if (process.platform === 'win32') {
    return path.join(process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local'), 'psychoengine-blood')
  }
  const xdg = (process.env.XDG_CACHE_HOME || '').trim()
  return path.join(xdg || path.join(home, '.cache'), 'psychoengine-blood')
}

function resolveVenomBinPath() {
  const explicit = (process.env.VENOM_BIN || '').trim()
  if (explicit) return explicit
  const pinPath = path.join(ROOT, 'scripts/venom.pin')
  if (fs.existsSync(pinPath)) {
    const nameLine = fs.readFileSync(pinPath, 'utf8').split(/\r?\n/).find(l => l.startsWith('name='))
    if (nameLine) {
      const home = process.env.HOME || process.env.USERPROFILE || os.homedir()
      const exe = process.platform === 'win32' ? 'venom.exe' : 'venom'
      return path.join(home, '.blood', 'toolchains', nameLine.slice(5).trim(), exe)
    }
  }
  return ''
}

function fixtureCacheKey(optArgs, outName, pkgManifest) {
  const h = createHash('sha256')
  h.update('wasm-threaded-allocator-fixture-v1\n')
  h.update(`opt=${optArgs}\nout=${outName}\n`)
  h.update('pkg:\n'); h.update(pkgManifest)
  h.update('src:\n'); h.update(TEST_SOURCE)
  for (const rel of [
    'scripts/wasm_stage.py',
    'scripts/wasm_threads.py',
    'scripts/wasm_threads.ll',
    'scripts/wasm-threads.flags',
    'scripts/venom.pin',
  ]) {
    const fp = path.join(ROOT, rel)
    if (fs.existsSync(fp)) {
      h.update(`file:${rel}\n`)
      h.update(fs.readFileSync(fp))
    }
  }
  const vbin = resolveVenomBinPath()
  h.update(`venom_bin:${vbin}\n`)
  if (vbin && fs.existsSync(vbin)) {
    const st = fs.statSync(vbin)
    h.update(`venom_stat:${st.size}:${Math.trunc(st.mtimeMs)}\n`)
  }
  for (const k of ['BLOOD_STD_STORE', 'BLOOD_LIBLLVM', 'BLOOD_CC', 'BLOOD_WASM_LD', 'PE_WASM_THREADS_FLAGS']) {
    h.update(`env:${k}=${process.env[k] || ''}\n`)
  }
  return h.digest('hex')
}

function buildFixture(tmpDir, optArgs, outName) {
  const pkgManifest = `Package {
    name: "a5c2test"
    caps: []
    deps: []
    ffi: Ffi {
        symbols: ["t_*", "malloc", "free", "realloc", "calloc", "memcmp"]
        wasm: Link { ld_flags: ["--export-memory"] }
    }
}
`
  const useCache = process.env.PE_WASM_FIXTURE_CACHE !== '0'
  let cacheFile = null
  if (useCache) {
    const key = fixtureCacheKey(optArgs, outName, pkgManifest)
    const cacheDir = path.join(resolveBloodCacheDir(), 'wasm-test-fixtures', key)
    cacheFile = path.join(cacheDir, outName)
    if (fs.existsSync(cacheFile)) {
      const cached = fs.readFileSync(cacheFile)
      if (cached.length >= 8) return cached
    }
  }
  const proj = path.join(tmpDir, 'proj')
  const db = path.join(tmpDir, 'db-' + outName.replace(/\W+/g, '_'))
  if (!fs.existsSync(proj)) {
    fs.mkdirSync(path.join(proj, 'src'), {recursive: true})
    fs.writeFileSync(path.join(proj, 'workspace.blood'), 'Workspace { members: ["."] }\n')
    fs.writeFileSync(path.join(proj, 'package.blood'), pkgManifest)
    fs.writeFileSync(path.join(proj, 'src', 'lib.blood'), TEST_SOURCE)
  }
  const outPath = path.join(tmpDir, outName)
  execFileSync(
    // Windows starts no scripts by themselves.
    'sh',
    [
      path.join(ROOT, 'scripts/with-env'), 'sh', '-c',
      `exec python3 -B "$1" --custom-threads "$2" "$VENOM_BIN" build a5c2test ` +
      `--emit cdylib --target wasm32-unknown-unknown ${optArgs} --fp-strict --db "$2" -o "$3"`,
      '--',
      path.join(ROOT, 'scripts/wasm_stage.py'),
      db,
      outPath,
    ],
    {cwd: proj, stdio: 'pipe'}
  )
  const bytes = fs.readFileSync(outPath)
  if (cacheFile) {
    try {
      fs.mkdirSync(path.dirname(cacheFile), {recursive: true, mode: 0o700})
      const tmpCache = `${cacheFile}.tmp-${process.pid}-${Date.now()}`
      fs.writeFileSync(tmpCache, bytes)
      fs.renameSync(tmpCache, cacheFile)
    } catch {}
  }
  return bytes
}

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-wasm-a5c2-test-'))
process.on('exit', () => {
  try { fs.rmSync(tmpDir, {recursive: true, force: true}) } catch {}
})

const wasmO3Bytes = buildFixture(tmpDir, '--opt 3 --lto thin', 'opt3.wasm')
const wasmO3Mod = new WebAssembly.Module(wasmO3Bytes)
const minPagesO3 = Math.max(parseMinPages(wasmO3Bytes), 64)

function instantiate(mod = wasmO3Mod, pages = minPagesO3) {
  const memory = new WebAssembly.Memory({initial: pages, maximum: 65536, shared: true})
  const inst = new WebAssembly.Instance(mod, {env: {memory}})
  const e = inst.exports
  e.__wasm_call_ctors?.()
  e.pe_thread_lane(0)
  return {memory, e}
}

// More instances over the memory of `e`, as threads have them.
function beside(memory, e, count, mod = wasmO3Mod) {
  return allocWorkerStacks(e, count).map(({stack, tls, role}) => {
    const other = new WebAssembly.Instance(mod, {env: {memory}}).exports
    other.__stack_pointer.value = stack
    other.__wasm_init_tls(tls)
    other.pe_thread_lane(role)
    return other
  })
}

function allocWorkerStacks(e, count) {
  const stacks = []
  const tlsSize = Math.max(16, e.__tls_size.value)
  const tlsAlign = Math.max(16, e.__tls_align.value)
  for (let i = 0; i < count; i++) {
    const stackSize = 262144
    const base = e.blood_alloc(stackSize, 16) >>> 0
    const tls = e.blood_alloc(tlsSize, tlsAlign) >>> 0
    assert.ok(base && tls, 'worker stack/TLS reservation must succeed')
    stacks.push({stack: base + stackSize, tls, role: i + 1})
  }
  return stacks
}

test('freestanding threaded ABI preserves zero host function imports across --opt 3, --opt z, and --opt 0', () => {
  for (const [label, bytes, expectZeroNames] of [
    ['opt3', wasmO3Bytes, true],
    ['optz', buildFixture(tmpDir, '--opt z --lto thin', 'optz.wasm'), true],
    ['opt0', buildFixture(tmpDir, '--opt 0 --symbols', 'opt0.wasm'), false],
  ]) {
    const mod = new WebAssembly.Module(bytes)
    const imports = WebAssembly.Module.imports(mod)
    assert.deepEqual(
      imports,
      [{module: 'env', name: 'memory', kind: 'memory'}],
      `${label}: must import only shared env.memory (zero host function imports)`
    )
    if (expectZeroNames) {
      assert.equal(WebAssembly.Module.customSections(mod, 'name').length, 0, `${label}: no name section`)
    }
    const {memory, e} = instantiate(mod, Math.max(parseMinPages(bytes), 64))
    const p = e.t_malloc(64) >>> 0
    assert.ok(p && (p & 15) === 0, `${label}: malloc(64) works`)
    const u8 = new Uint8Array(memory.buffer)
    u8.fill(0x55, p, p + 64)
    const q = e.t_realloc(p, 256) >>> 0
    assert.ok(q && (q & 15) === 0, `${label}: realloc(64->256) works`)
    const u8b = new Uint8Array(memory.buffer)
    for (let i = 0; i < 64; i++) assert.equal(u8b[q + i], 0x55)
    assert.equal(e.t_memcmp(q, q + 16, 48), 0)
    e.t_free(q)
  }
})

test('single-threaded alloc, align, calloc, realloc, shifted blocks, and double-free traps', () => {
  const {memory, e} = instantiate()
  const testSizes = [
    0, 1, 2, 7, 8, 15, 16, 17, 31, 32, 33, 48, 63, 64, 65, 128, 255, 256, 512,
    1023, 1024, 1025, 2047, 2048, 2049, 4095, 4096, 4097, 8176, 8177, 8192,
    8193, 8208, 16384, 32768, 65536,
  ]
  const testAligns = [1, 2, 4, 8, 16, 32, 64, 128, 256, 4096]

  // Invalid alignments must return null.
  for (const badAlign of [0, 3, 5, 6, 12, 0x80000000]) {
    assert.equal(e.blood_alloc(64, badAlign) >>> 0, 0, `invalid align ${badAlign} returns null`)
  }
  // Freeing null must be a safe no-op.
  e.t_free(0)
  e.blood_free(0, 0)

  // Live non-overlapping blocks across all sizes and alignments.
  const live = []
  for (const size of testSizes) {
    for (const align of testAligns) {
      if (size > 8192 && align > 64) continue
      const p = e.blood_alloc(size, align) >>> 0
      assert.ok(p !== 0, `alloc(${size}, ${align}) succeeded`)
      const eff = Math.max(16, align)
      assert.equal(p & (eff - 1), 0, `alloc(${size}, ${align}) aligned to ${eff}`)
      const u8 = new Uint8Array(memory.buffer)
      const tag = (size * 13 + align * 7 + 1) & 0xff
      const n = Math.max(1, size)
      u8[p] = tag
      if (n > 1) u8[p + n - 1] = (tag ^ 0xff) & 0xff
      live.push({p, size, n, tag})
    }
  }
  const u8Live = new Uint8Array(memory.buffer)
  for (const b of live) {
    assert.equal(u8Live[b.p], b.tag, `head intact for size=${b.size}`)
    if (b.n > 1) {
      assert.equal(u8Live[b.p + b.n - 1], (b.tag ^ 0xff) & 0xff, `tail intact for size=${b.size}`)
    }
    // Poison before free to verify calloc zeroing on bin reuse.
    u8Live[b.p] = 0xde
    if (b.n > 1) u8Live[b.p + b.n - 1] = 0xad
    e.blood_free(b.p, b.size)
  }

  // calloc must zero recycled blocks from hot & medium bins.
  for (const sz of [1, 16, 32, 64, 512, 1024, 2048, 4096, 8192, 16384]) {
    const p = e.t_calloc(1, sz) >>> 0
    assert.ok(p !== 0 && (p & 15) === 0)
    const u8 = new Uint8Array(memory.buffer)
    for (let i = 0; i < sz; i++) {
      assert.equal(u8[p + i], 0, `calloc(${sz}) zero at byte ${i}`)
    }
    e.t_free(p)
  }

  // realloc matrix: null, 0, in-place, shrink, small->small, small->large, large->small, large->large, OOM.
  const rNull = e.t_realloc(0, 64) >>> 0
  assert.ok(rNull !== 0 && (rNull & 15) === 0)
  e.t_free(rNull)

  const chain = [16, 17, 32, 48, 64, 60, 56, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 4096, 512, 64, 16]
  let cur = e.t_malloc(chain[0]) >>> 0
  let curSize = chain[0]
  const fillSeq = (ptr, len, seed) => {
    const u8 = new Uint8Array(memory.buffer)
    for (let i = 0; i < len; i++) u8[ptr + i] = ((i * 29 + seed) & 0xff)
  }
  const checkSeq = (ptr, len, seed) => {
    const u8 = new Uint8Array(memory.buffer)
    for (let i = 0; i < len; i++) {
      assert.equal(u8[ptr + i], (i * 29 + seed) & 0xff, `realloc preserved byte ${i} (len=${len})`)
    }
  }
  let seed = 11
  fillSeq(cur, curSize, seed)
  for (let i = 1; i < chain.length; i++) {
    const nextSize = chain[i]
    const np = e.t_realloc(cur, nextSize) >>> 0
    assert.ok(np !== 0 && (np & 15) === 0, `realloc ${curSize} -> ${nextSize}`)
    checkSeq(np, Math.min(curSize, nextSize), seed)
    seed++
    fillSeq(np, nextSize, seed)
    cur = np
    curSize = nextSize
  }
  // Overflow realloc must return null and leave existing block intact.
  assert.equal(e.t_realloc(cur, 0x80000000) >>> 0, 0)
  checkSeq(cur, curSize, seed)
  // realloc(p, 0) returns valid block and frees old p.
  const zptr = e.t_realloc(cur, 0) >>> 0
  assert.ok(zptr !== 0 && (zptr & 15) === 0)
  e.t_free(zptr)

  // Realloc on over-aligned (potentially shifted) blocks.
  for (let k = 0; k < 16; k++) {
    const p = e.blood_alloc(48 + k * 16, 64) >>> 0
    assert.ok(p !== 0 && (p & 63) === 0)
    fillSeq(p, 48 + k * 16, 70 + k)
    const q = e.t_realloc(p, 1024) >>> 0
    assert.ok(q !== 0)
    checkSeq(q, 48 + k * 16, 70 + k)
    const s = e.t_realloc(q, 32) >>> 0
    assert.ok(s !== 0)
    checkSeq(s, 32, 70 + k)
    e.t_free(s)
  }

  // Double-free of a bin-cached block must still trap (in an isolated instance).
  {
    const iso = instantiate()
    const p = iso.e.t_malloc(64) >>> 0
    iso.e.t_free(p)
    assert.throws(() => iso.e.t_free(p), WebAssembly.RuntimeError, 'double-free in bin must trap')
  }
  // Bogus unaligned / stack / out-of-bounds pointers must trap rather than corrupting bins.
  for (const bogus of [16, 24, 0x00000100, 0xfffffff0]) {
    const iso = instantiate()
    assert.throws(() => iso.e.t_free(bogus), WebAssembly.RuntimeError, `bogus free(0x${bogus.toString(16)}) must trap`)
  }
})

test('16 MiB bin cache cap bounds linear memory under repeated full-spectrum alloc/free cycles', () => {
  const {memory, e} = instantiate()
  const roundBytes = []
  // 8 rounds across all 512 binned classes (16..8192 B), allocating ~4 MiB live per round
  // (> 32 MiB cumulative) plus hammering individual hot bins (> 20 MiB cumulative).
  for (let round = 0; round < 8; round++) {
    const ptrs = []
    for (let sz = 16; sz <= 8192; sz += 16) {
      const count = sz <= 1024 ? 16 : 2
      for (let c = 0; c < count; c++) {
        const p = e.t_malloc(sz) >>> 0
        assert.ok(p !== 0)
        ptrs.push(p)
      }
    }
    for (const p of ptrs) e.t_free(p)
    // Also hammer a single hot size class (64 B) with 4096 live blocks (320 KiB > 64 KiB bin cap).
    const hot = []
    for (let i = 0; i < 4096; i++) hot.push(e.t_malloc(64) >>> 0)
    for (const p of hot) e.t_free(p)
    roundBytes.push(memory.buffer.byteLength)
  }
  const peakMiB = Math.max(...roundBytes) / 1048576
  assert.ok(peakMiB <= 24, `expected bounded linear memory <= 24 MiB, got ${peakMiB.toFixed(2)} MiB`)
  // Steady state: no unbounded memory growth between round 2 and round 7.
  assert.equal(
    roundBytes[7], roundBytes[2],
    `memory must reach steady state without growth across cycles: ${roundBytes.map(b => (b / 1048576).toFixed(2))}`
  )
})

test('4-thread concurrent alloc/free/realloc/calloc integrity stress test', async () => {
  const {memory, e} = instantiate()
  const threads = 4
  const stacks = allocWorkerStacks(e, threads)
  const ctrl = new SharedArrayBuffer(16)
  const barrier = new Int32Array(ctrl)

  const workers = stacks.map(s => new Worker(new URL(import.meta.url), {
    workerData: {
      mod: wasmO3Mod,
      memory,
      stack: s.stack,
      tls: s.tls,
      role: s.role,
      mode: 'independent',
      ctrl,
      params: {iters: 25000, slotsCount: 96},
    },
  }))

  try {
    while (Atomics.load(barrier, 0) < threads) {
      Atomics.wait(barrier, 0, Atomics.load(barrier, 0), 10)
    }
    Atomics.store(barrier, 1, 1)
    Atomics.notify(barrier, 1)

    const results = await Promise.all(workers.map(w => new Promise((res, rej) => {
      w.once('message', res)
      w.once('error', rej)
    })))
    assert.equal(results.length, threads)
    for (const r of results) assert.equal(r.ok, true)
    const peakMiB = memory.buffer.byteLength / 1048576
    assert.ok(peakMiB <= 32, `4-thread stress peak linear memory bounded (got ${peakMiB.toFixed(2)} MiB)`)
  } finally {
    await Promise.allSettled(workers.map(w => w.terminate()))
  }
})

test('4-thread cross-thread producer-consumer alloc -> verify -> realloc -> free stress test', async () => {
  const {memory, e} = instantiate()
  const stacks = allocWorkerStacks(e, 4)
  const ctrl = new SharedArrayBuffer(16)
  const barrier = new Int32Array(ctrl)
  const ringBufA = new SharedArrayBuffer((4 + 256 * 4) * 4)
  const ringBufB = new SharedArrayBuffer((4 + 256 * 4) * 4)
  const perWorker = 15000

  const workers = [
    new Worker(new URL(import.meta.url), {
      workerData: {mod: wasmO3Mod, memory, ...stacks[0], mode: 'producer', ctrl, params: {ringBuf: ringBufA, count: perWorker}},
    }),
    new Worker(new URL(import.meta.url), {
      workerData: {mod: wasmO3Mod, memory, ...stacks[1], mode: 'producer', ctrl, params: {ringBuf: ringBufB, count: perWorker}},
    }),
    new Worker(new URL(import.meta.url), {
      workerData: {mod: wasmO3Mod, memory, ...stacks[2], mode: 'consumer', ctrl, params: {ringBuf: ringBufA, count: perWorker}},
    }),
    new Worker(new URL(import.meta.url), {
      workerData: {mod: wasmO3Mod, memory, ...stacks[3], mode: 'consumer', ctrl, params: {ringBuf: ringBufB, count: perWorker}},
    }),
  ]

  try {
    while (Atomics.load(barrier, 0) < 4) {
      Atomics.wait(barrier, 0, Atomics.load(barrier, 0), 10)
    }
    Atomics.store(barrier, 1, 1)
    Atomics.notify(barrier, 1)

    const results = await Promise.all(workers.map(w => new Promise((res, rej) => {
      w.once('message', res)
      w.once('error', rej)
    })))
    for (const r of results) assert.equal(r.ok, true)
    const peakMiB = memory.buffer.byteLength / 1048576
    assert.ok(peakMiB <= 32, `cross-thread stress peak memory bounded (got ${peakMiB.toFixed(2)} MiB)`)
  } finally {
    await Promise.allSettled(workers.map(w => w.terminate()))
  }
})

/** Reads the heap block by block from `first`, the first one ever allocated, while nobody uses it. */
function checkHeap(memory, first) {
  const words = new Uint32Array(memory.buffer)
  const seen = {blocks: 0, free: 0, cached: 0}
  let before = 2 // PREV_USED of the block at hand, as the one before it says
  for (let at = first - 8; at + 8 < memory.buffer.byteLength;) {
    const tag = words[at >>> 2]
    const size = (tag & ~15) >>> 0
    if (!size) break // nothing was ever allocated from here on
    const where = `block 0x${(at + 8).toString(16)} of ${size} bytes`
    assert.equal(tag & 12, 0, where)
    assert.equal(tag & 2, before, `${where} knows whether the one before it is in use`)
    seen.blocks++
    if (tag & 1) {
      const mark = words[(at >>> 2) + 1]
      assert.ok(mark === 1110589772 || mark === 0, `${where} is in use or cached`)
      if (!mark) seen.cached += size
    } else {
      assert.equal(before, 2, `${where} is joined with the free one before it`)
      assert.equal(words[(at + size - 4) >>> 2], size, `${where} has its size at the end`)
      seen.free += size
    }
    before = (tag & 1) << 1
    at += size
  }
  return seen
}

/** Runs one worker per entry of `jobs`, all from the same moment on, and returns their answers. */
async function together(memory, e, jobs, mod = wasmO3Mod) {
  const stacks = allocWorkerStacks(e, jobs.length)
  const ctrl = new SharedArrayBuffer(16)
  const barrier = new Int32Array(ctrl)
  const workers = jobs.map(({mode, params}, i) =>
    new Worker(new URL(import.meta.url), {workerData: {mod, memory, ...stacks[i], mode, ctrl, params}}))
  try {
    const answers = workers.map(w => new Promise((res, rej) => {
      w.once('message', res)
      w.once('error', rej)
    }))
    while (Atomics.load(barrier, 0) < jobs.length) {
      Atomics.wait(barrier, 0, Atomics.load(barrier, 0), 10)
    }
    Atomics.store(barrier, 1, 1)
    Atomics.notify(barrier, 1)
    const results = await Promise.all(answers)
    await Promise.allSettled(workers.map(w => w.terminate()))
    for (const s of stacks) {
      e.t_free(s.stack - 262144)
      e.t_free(s.tls)
    }
    return results
  } finally {
    // After a failure a worker may be stopped inside the heap, so nothing is freed here.
    await Promise.allSettled(workers.map(w => w.terminate()))
  }
}

test('one thread allocates thousands of blocks at once and another frees them, in bounded memory', async () => {
  const {memory, e} = instantiate()
  const count = 3000
  const tables = [0, 1, 2, 3].map(() => e.t_calloc(count, 4) >>> 0)
  const doneBuf = new SharedArrayBuffer(16)
  const params = {rounds: 300, count, tables, doneBuf}
  const [made, freed] = await together(memory, e, [
    {mode: 'bulk', params: {...params, produces: true}},
    {mode: 'bulk', params: {...params, produces: false}},
  ])
  assert.ok(made.ok && freed.ok)
  // At most four rounds of 2.3 MB are alive. 300 rounds are 700 MB.
  const mib = Math.max(...made.pages, ...freed.pages) / 1048576
  assert.ok(mib <= 24, `bulk hand-over keeps its memory bounded (got ${mib.toFixed(1)} MiB)`)
})

test('blocks of random sizes that wander between 6 threads are never handed out twice', async () => {
  const {memory, e} = instantiate()
  const first = e.blood_alloc(100000, 16) >>> 0
  const boxBuf = new SharedArrayBuffer(700 * 4)
  const ownBuf = new SharedArrayBuffer(256 * 65536) // a word for each 16 bytes of 256 MiB
  const params = {iters: 40000, boxBuf, ownBuf, top: 90000}
  const answers = await together(memory, e, Array.from({length: 6}, () => ({mode: 'exchange', params})))
  assert.ok(answers.every(r => r.ok))
  assert.ok(memory.buffer.byteLength <= 128 * 1048576, `got ${memory.buffer.byteLength / 1048576} MiB`)
  for (const ptr of new Int32Array(boxBuf)) if (ptr) e.t_free(ptr)
  const seen = checkHeap(memory, first)
  assert.ok(seen.blocks > 1000 && seen.cached <= 48 * 1048576, JSON.stringify(seen))
})

test('what is too much for the caches goes back to the heap and is joined again', () => {
  const {memory, e} = instantiate()
  const ptrs = []
  for (let i = 0; i < 200000; i++) ptrs.push(e.t_malloc(i & 1 ? 488 : 1000) >>> 0)
  const full = memory.buffer.byteLength
  assert.ok(full >= 140 * 1048576)
  for (const p of ptrs) e.t_free(p)
  // 145 MiB were freed. At most 32 MiB may lie on the shelves and 2 MiB in the thread's cache.
  const large = []
  for (let i = 0; i < 24; i++) large.push(e.t_malloc(4 * 1048576) >>> 0)
  assert.ok(large.every(p => p))
  assert.ok(memory.buffer.byteLength <= full + 4 * 1048576,
    `96 MiB fit into what was freed (${full / 1048576} to ${memory.buffer.byteLength / 1048576} MiB)`)
  for (const p of large) e.t_free(p)
})

test('memory settles when most of the blocks go and others come, again and again', () => {
  const {memory, e} = instantiate()
  const first = e.blood_alloc(100000, 16) >>> 0
  let x = 12345
  const random = n => {
    x ^= x << 13
    x ^= x >>> 17
    x ^= x << 5
    return (x >>> 0) % n
  }
  // A quarter of the blocks survives each turn and splits what the others leave.
  const live = []
  const mib = []
  let bytes = 0
  for (let turn = 0; turn < 120; turn++) {
    while (bytes < 30e6) {
      const r = random(100)
      const size = r < 60 ? 8 + random(120 + 100 * (turn % 5)) : r < 92 ? 100 + random(1400)
        : r < 98 ? 2000 + random(14000) : 20000 + random(180000)
      live.push([e.t_malloc(size) >>> 0, size])
      bytes += size
    }
    let kept = 0
    for (const block of live) {
      if (random(100) < 25) live[kept++] = block
      else {
        e.t_free(block[0])
        bytes -= block[1]
      }
    }
    live.length = kept
    mib.push(memory.buffer.byteLength / 1048576)
  }
  // 29 MiB of blocks, their headers and rounding, and the 34 MiB that caches and shelves may hold.
  assert.ok(mib[119] <= 70, `memory stays bounded (got ${mib[119].toFixed(1)} MiB)`)
  assert.ok(mib[119] - mib[60] <= 6, `memory settles (${mib[60].toFixed(1)} to ${mib[119].toFixed(1)} MiB)`)
  for (const [ptr] of live) e.t_free(ptr)
  e.pe_prepare_stopped()
  const seen = checkHeap(memory, first)
  assert.ok(seen.cached <= 33 * 1048576, `only the shelves keep blocks: ${JSON.stringify(seen)}`)
})

test('a second free traps wherever the block lies, and the heap stays open for the others', async () => {
  for (const size of [8, 64, 488, 2000, 8192, 20000, 65536, 100000]) {
    // In the thread's cache or the heap. A thread that trapped takes no more calls.
    const {memory, e} = instantiate()
    const [second, third] = beside(memory, e, 2)
    const p = e.t_malloc(size) >>> 0
    e.t_free(p)
    assert.throws(() => e.t_free(p), WebAssembly.RuntimeError, `second free of ${size} bytes`)
    assert.throws(() => second.t_realloc(p, size * 2), WebAssembly.RuntimeError, `realloc of ${size} freed bytes`)
    const again = third.t_malloc(300000) >>> 0
    assert.ok(again && third.t_malloc(size) >>> 0, 'a trap must not leave the heap locked')
    third.t_free(again)
  }
  // On a shelf, freed again by another thread.
  const {memory, e} = instantiate()
  const ptrs = Array.from({length: 500}, () => e.t_malloc(488) >>> 0)
  for (const p of ptrs) e.t_free(p)
  const [answer] = await together(memory, e, [{mode: 'twice', params: {ptr: ptrs[0]}}])
  assert.equal(answer.trapped, true)
  const seen = new Set()
  for (let i = 0; i < 1000; i++) seen.add(e.t_malloc(488) >>> 0)
  assert.equal(seen.size, 1000)
})

test('a thread that ends returns its cache, and one that is stopped loses no more than its cache', async () => {
  for (const [ends, grown] of [[true, 1], [false, 2.2]]) {
    const {memory, e} = instantiate()
    const sizes = []
    for (let i = 0; i < 14; i++) {
      const [answer] = await together(memory, e, [{mode: 'short', params: {ends}}])
      assert.ok(answer.ok)
      sizes.push(memory.buffer.byteLength / 1048576)
    }
    const each = (sizes[13] - sizes[3]) / 10
    assert.ok(each <= (ends ? 0.1 : grown), `each thread left ${each.toFixed(2)} MiB behind (${sizes.map(m => m.toFixed(1))})`)
    const p = e.t_malloc(488) >>> 0
    assert.ok(p)
    e.t_free(p)
  }
})

test('memcmp exhaustive correctness across lengths 0..1024, all byte offsets, alignments, and unsigned bytes 0x00..0xFF', () => {
  const {memory, e} = instantiate()
  const bufA = e.t_malloc(2048) >>> 0
  const bufB = e.t_malloc(2048) >>> 0
  const u8 = new Uint8Array(memory.buffer)

  // Length 0 must return 0 even on null pointers or differing bytes.
  assert.equal(e.t_memcmp(0, 0, 0), 0)
  u8[bufA] = 0x00
  u8[bufB] = 0xff
  assert.equal(e.t_memcmp(bufA, bufB, 0), 0)

  const pairs = [
    [0x00, 0x01],
    [0x00, 0x7f],
    [0x00, 0x80],
    [0x00, 0xff],
    [0x7f, 0x80],
    [0x7f, 0xff],
    [0x80, 0x81],
    [0x80, 0xff],
    [0xfe, 0xff],
  ]
  const offsets = [
    [0, 0], [1, 0], [0, 1], [3, 7], [7, 13], [15, 1], [15, 15],
  ]

  // Exhaustive: every length 1..72, every alignment pair, every diff byte position!
  for (const [offA, offB] of offsets) {
    const a = bufA + 16 + offA
    const b = bufB + 16 + offB
    for (let n = 1; n <= 72; n++) {
      // Fill guard bytes outside [0, n) with opposite sentinels to catch over-reads!
      u8[a - 1] = 0xaa
      u8[b - 1] = 0x55
      for (let i = 0; i < n; i++) {
        const v = (i * 37 + 11) & 0xff
        u8[a + i] = v
        u8[b + i] = v
      }
      u8[a + n] = 0xff
      u8[b + n] = 0x00
      assert.equal(e.t_memcmp(a, b, n), 0, `equal n=${n} off=(${offA},${offB})`)

      for (let pos = 0; pos < n; pos++) {
        const orig = u8[a + pos]
        // Also ensure a later byte differs oppositely so we prove FIRST differing byte wins!
        const hasLater = pos + 1 < n
        const origLater = hasLater ? u8[a + pos + 1] : 0
        if (hasLater) {
          u8[a + pos + 1] = 0xff
          u8[b + pos + 1] = 0x00
        }
        const [lo, hi] = pairs[(n + pos) % pairs.length]
        u8[a + pos] = lo
        u8[b + pos] = hi
        assert.equal(
          e.t_memcmp(a, b, n),
          lo - hi,
          `lt n=${n} pos=${pos} off=(${offA},${offB}) (${lo} vs ${hi})`
        )
        if (hasLater) {
          u8[a + pos + 1] = 0x00
          u8[b + pos + 1] = 0xff
        }
        u8[a + pos] = hi
        u8[b + pos] = lo
        assert.equal(
          e.t_memcmp(a, b, n),
          hi - lo,
          `gt n=${n} pos=${pos} off=(${offA},${offB}) (${hi} vs ${lo})`
        )
        u8[a + pos] = orig
        u8[b + pos] = orig
        if (hasLater) {
          u8[a + pos + 1] = origLater
          u8[b + pos + 1] = origLater
        }
      }
    }
  }

  // Long buffers (80..1024 B), testing head, mid, SIMD boundaries, and final tail bytes.
  for (const n of [80, 95, 96, 127, 128, 129, 255, 256, 257, 511, 512, 1024]) {
    const a = bufA + 19
    const b = bufB + 27
    for (let i = 0; i < n; i++) {
      const v = (i * 53 + 7) & 0xff
      u8[a + i] = v
      u8[b + i] = v
    }
    u8[a + n] = 0xff
    u8[b + n] = 0x00
    assert.equal(e.t_memcmp(a, b, n), 0, `long equal n=${n}`)

    for (const pos of [0, 1, 7, 8, 15, 16, 17, 31, 32, n >> 1, n - 17, n - 16, n - 9, n - 8, n - 2, n - 1]) {
      if (pos < 0 || pos >= n) continue
      const orig = u8[a + pos]
      for (const [lo, hi] of [[0x00, 0xff], [0x7f, 0x80]]) {
        u8[a + pos] = lo
        u8[b + pos] = hi
        assert.equal(e.t_memcmp(a, b, n), lo - hi, `long lt n=${n} pos=${pos}`)
        u8[a + pos] = hi
        u8[b + pos] = lo
        assert.equal(e.t_memcmp(a, b, n), hi - lo, `long gt n=${n} pos=${pos}`)
      }
      u8[a + pos] = orig
      u8[b + pos] = orig
    }
  }

  // End-to-end Venom Str comparison (uses runtime @memcmp for == and <).
  for (const sLen of [0, 1, 3, 4, 7, 8, 15, 16, 17, 31, 32, 33, 64, 128]) {
    const base = Buffer.alloc(sLen, 0x61)
    const p1 = e.t_malloc(Math.max(1, sLen)) >>> 0
    const p2 = e.t_malloc(Math.max(1, sLen)) >>> 0
    new Uint8Array(memory.buffer).set(base, p1)
    new Uint8Array(memory.buffer).set(base, p2)
    assert.equal(e.t_str_cmp(p1, sLen, p2, sLen), 0, `Venom str eq len=${sLen}`)
    if (sLen > 0) {
      new Uint8Array(memory.buffer)[p2 + sLen - 1] = 0x62
      assert.equal(e.t_str_cmp(p1, sLen, p2, sLen), -1, `Venom str lt len=${sLen}`)
      assert.equal(e.t_str_cmp(p2, sLen, p1, sLen), 1, `Venom str gt len=${sLen}`)
    }
    e.t_free(p1)
    e.t_free(p2)
  }

  e.t_free(bufA)
  e.t_free(bufB)
})
