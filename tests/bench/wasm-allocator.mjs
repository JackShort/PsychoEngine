// What one allocation and its free cost in the threaded browser player, in nanoseconds.
//
//   scripts/with-env node tests/bench/wasm-allocator.mjs [--against <git revision>]... [--runs 3] [--case <words>]
//
// Builds the module below with scripts/wasm_threads.{py,ll} of this checkout, and once more with
// those of every revision named. The builds take turns, and the table shows the median of the
// runs. Eight threads take part, so the machine should have nothing else to do. One run of a
// build takes about two seconds.
import {execFileSync} from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {parseArgs} from 'node:util'
import {Worker, isMainThread, parentPort, workerData} from 'node:worker_threads'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

let x = 0x2545f491
const random = n => {
  x ^= x << 13; x ^= x >>> 17; x ^= x << 5
  return (x >>> 0) % n
}
// A tick of a large battle: about a thousand blocks of 488 bytes, and as many of other sizes.
const TICK = Array.from({length: 2000}, (_, i) =>
  i & 1 ? 488 : random(10) < 6 ? 100 + random(1400) : 8 + random(92))
const SMALL = Array.from({length: 256}, () => random(10) < 6 ? 8 + random(120) : 128 + random(1400))
const LARGE = Array.from({length: 64}, () => 8200 + random(57000))
const TABLES = 4

// Every case runs on its threads at the same time. `run` returns the blocks it allocated and
// freed, and the milliseconds it took.
const CASES = {
  'one thread, mixed sizes': {threads: 1, run: t => churn(t, SMALL, 6e6)},
  '8 threads, mixed sizes, each its own': {threads: 8, run: t => churn(t, SMALL, 3e6)},
  '8 threads, 2,000 blocks at once, each its own': {threads: 8, run: t => bulk(t, 400)},
  'one allocates 2,000 at once, another frees them': {threads: 2, run: t => handOver(t, 1500)},
  'the same beside 6 threads with their own': {
    threads: 8, run: t => t.role <= 2 ? handOver(t, 1500) : churn(t, SMALL, 3e6), split: 2},
  '8 threads, lists that double up to 64 KiB': {threads: 8, run: t => grow(t, 60)},
  '8 threads, 40,000 blocks alive at once, each its own': {threads: 8, run: t => pile(t, 6)},
  'one thread, blocks of 8 to 64 KiB': {threads: 1, run: t => churn(t, LARGE, 5e5)},
  'one thread, lists that double up to 64 KiB': {threads: 1, run: t => grow(t, 60)},
  '8 threads, blocks of 8 to 64 KiB': {threads: 8, run: t => churn(t, LARGE, 5e5)},
}

function churn({e, table, sizes}, list, steps) {
  const from = performance.now()
  e.t_churn(table, 1024, sizes(list), list.length, steps, 77)
  const ms = performance.now() - from
  e.t_drain(table, 1024)
  return {blocks: steps / 2, ms}
}
function bulk({e, table, sizes}, rounds) {
  const at = sizes(TICK)
  const from = performance.now()
  for (let i = 0; i < rounds; i++) {
    e.t_fill(table, TICK.length, at, TICK.length)
    e.t_drain(table, TICK.length)
  }
  return {blocks: rounds * TICK.length, ms: performance.now() - from}
}
function pile({e, table, sizes}, rounds) {
  const at = sizes(TICK)
  const from = performance.now()
  for (let i = 0; i < rounds; i++) {
    e.t_fill(table, 40000, at, TICK.length)
    e.t_drain(table, 40000)
  }
  return {blocks: rounds * 40000, ms: performance.now() - from}
}
function grow({e, table}, rounds) {
  const from = performance.now()
  for (let i = 0; i < rounds; i++) e.t_grow(table, 64, 32, 65536)
  return {blocks: rounds * 64 * 12, ms: performance.now() - from}
}
// Waiting for the other thread does not count, only the time inside the allocator's calls.
function handOver({e, role, shared, sizes, state}, rounds) {
  const at = sizes(TICK)
  const mine = role === 1 ? 0 : 1
  let ms = 0
  for (let i = 0; i < rounds; i++) {
    const n = i % TABLES
    while (Atomics.load(state, 4 + n) !== mine) Atomics.wait(state, 4 + n, 1 - mine)
    const from = performance.now()
    if (mine) e.t_drain(shared[n], TICK.length)
    else e.t_fill(shared[n], TICK.length, at, TICK.length)
    ms += performance.now() - from
    Atomics.store(state, 4 + n, 1 - mine)
    Atomics.notify(state, 4 + n)
  }
  return {blocks: rounds * TICK.length, ms}
}

if (!isMainThread) {
  const {mod, memory, thread, shared, state} = workerData
  const e = new WebAssembly.Instance(mod, {env: {memory}}).exports
  e.__stack_pointer.value = thread.stack
  e.__wasm_init_tls(thread.tls)
  e.pe_thread_lane(thread.role)
  const known = new Map()
  const sizes = list => {
    if (!known.has(list)) {
      const at = e.t_malloc(list.length * 4) >>> 0
      new Uint32Array(memory.buffer, at, list.length).set(list)
      known.set(list, at)
    }
    return known.get(list)
  }
  const table = e.t_calloc(40960, 4) >>> 0
  const job = {e, role: thread.role, table, shared, sizes, state}
  parentPort.on('message', ({name, round}) => {
    if (!name) process.exit(0)
    for (const list of [TICK, SMALL, LARGE]) sizes(list)
    Atomics.add(state, 0, 1)
    Atomics.notify(state, 0)
    while (Atomics.load(state, 1) !== round) Atomics.wait(state, 1, round - 1)
    parentPort.postMessage(CASES[name].run(job))
  })
}

const SOURCE = `namespace heapbench

extern service RawMem {
    fn raw_malloc(size: u32) -> u32 = "malloc"
    fn raw_free(p: u32) = "free"
    fn raw_realloc(p: u32, bytes: u32) -> u32 = "realloc"
    fn raw_calloc(count: u32, size: u32) -> u32 = "calloc"
    fn raw_memset(p: u32, value: i32, bytes: u32) -> u32 = "memset"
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

// One block for every place in \`at\`, of the sizes in turn. The first bytes are written, as a user would.
@export("t_fill")
pub fn t_fill(mut at: [u32], sizes: [u32]) {
    provide { RawMem } {
        let kinds = sizes.len()
        let kind = 0u64
        for i in 0u64..at.len() {
            let p = RawMem.raw_malloc(sizes[kind])
            RawMem.raw_memset(p, 1i32, 8u32)
            at[i] = p
            kind += 1u64
            if kind == kinds { kind = 0u64 }
        }
    }
}

@export("t_drain")
pub fn t_drain(mut at: [u32]) {
    provide { RawMem } {
        for i in 0u64..at.len() {
            RawMem.raw_free(at[i])
            at[i] = 0u32
        }
    }
}

// Frees or fills a random place in every step. All places have to be 0 or a block.
@export("t_churn")
pub fn t_churn(mut at: [u32], sizes: [u32], steps: u32, seed: u32) {
    provide { RawMem } {
        let x = seed
        let kinds = sizes.len().to_u32()
        let places = at.len().to_u32()
        for i in 0u32..steps {
            x = x ^ (x << 13u32)
            x = x ^ (x >> 17u32)
            x = x ^ (x << 5u32)
            let place = (x % places).to_u64()
            if at[place] != 0u32 {
                RawMem.raw_free(at[place])
                at[place] = 0u32
            } else {
                let p = RawMem.raw_malloc(sizes[((x >> 8u32) % kinds).to_u64()])
                RawMem.raw_memset(p, 1i32, 8u32)
                at[place] = p
            }
        }
    }
}

// Lists that grow by doubling, all of them in turn, as while a tick fills them.
@export("t_grow")
pub fn t_grow(mut at: [u32], first: u32, last: u32) {
    provide { RawMem } {
        for i in 0u64..at.len() { at[i] = RawMem.raw_malloc(first) }
        let size = first * 2u32
        while size <= last {
            for i in 0u64..at.len() {
                at[i] = RawMem.raw_realloc(at[i], size)
                RawMem.raw_memset(at[i], 1i32, 8u32)
            }
            size *= 2u32
        }
        for i in 0u64..at.len() { RawMem.raw_free(at[i]) }
    }
}
`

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
    const id = buf[pos++], size = leb(), end = pos + size
    if (id === 2) {
      leb(); pos += leb(); pos += leb(); pos += 2
      return leb()
    }
    pos = end
  }
  return 64
}

async function measure(bytes, only) {
  const mod = new WebAssembly.Module(bytes)
  const out = {}
  for (const [name, {threads, split}] of Object.entries(CASES)) {
    if (only && !name.includes(only)) continue
    const memory = new WebAssembly.Memory({initial: Math.max(256, parseMinPages(bytes)), maximum: 65536, shared: true})
    const e = new WebAssembly.Instance(mod, {env: {memory}}).exports
    e.__wasm_call_ctors?.()
    e.pe_thread_lane(0)
    const state = new Int32Array(new SharedArrayBuffer(64))
    const shared = Array.from({length: TABLES}, () => e.t_calloc(TICK.length, 4) >>> 0)
    const workers = Array.from({length: threads}, (_, i) => new Worker(new URL(import.meta.url), {workerData: {
      mod, memory, shared, state,
      thread: {
        role: i + 1, stack: (e.blood_alloc(262144, 16) >>> 0) + 262144,
        tls: e.blood_alloc(e.__tls_size.value, Math.max(16, e.__tls_align.value)) >>> 0,
      },
    }}))
    let results
    // The first round warms the code and the heap.
    for (let round = 1; round <= 2; round++) {
      Atomics.store(state, 0, 0)
      const answers = workers.map(w => new Promise((res, rej) => { w.once('message', res); w.once('error', rej) }))
      for (const w of workers) w.postMessage({name, round})
      while (Atomics.load(state, 0) < threads) await new Promise(r => setTimeout(r, 1))
      Atomics.store(state, 1, round)
      Atomics.notify(state, 1)
      results = await Promise.all(answers)
    }
    for (const w of workers) w.postMessage({})
    // A thread's time for its blocks. The two that hand over share theirs, so their times add up.
    const each = r => r.ms * 1e6 / r.blocks
    const mean = list => list.reduce((sum, r) => sum + each(r), 0) / list.length
    const row = {ns: name.startsWith('one allocates') ? each(results[0]) + each(results[1])
      : split ? each(results[0]) + each(results[1]) : mean(results)}
    if (split) row.others = mean(results.slice(split))
    row.mib = memory.buffer.byteLength / 1048576
    out[name] = row
  }
  return out
}

function build(dir, name, revision) {
  const root = path.join(dir, name)
  const project = path.join(root, 'project')
  fs.mkdirSync(path.join(project, 'src'), {recursive: true})
  fs.mkdirSync(path.join(root, 'scripts'))
  // The stage script takes the allocator from beside itself.
  for (const file of fs.readdirSync(path.join(ROOT, 'scripts'))) {
    if (file.endsWith('.py') || file.endsWith('.ll')) {
      fs.copyFileSync(path.join(ROOT, 'scripts', file), path.join(root, 'scripts', file))
    }
  }
  if (revision) {
    for (const file of ['wasm_threads.py', 'wasm_threads.ll']) {
      fs.writeFileSync(path.join(root, 'scripts', file),
        execFileSync('git', ['-C', ROOT, 'show', `${revision}:scripts/${file}`]))
    }
  }
  fs.writeFileSync(path.join(project, 'workspace.blood'), 'Workspace { members: ["."] }\n')
  fs.writeFileSync(path.join(project, 'package.blood'), `Package {
    name: "heapbench"
    caps: []
    deps: []
    ffi: Ffi {
        symbols: ["t_*", "malloc", "free", "realloc", "calloc", "memset"]
        wasm: Link { ld_flags: ["--export-memory"] }
    }
}
`)
  fs.writeFileSync(path.join(project, 'src', 'lib.blood'), SOURCE)
  const out = path.join(root, 'out.wasm')
  execFileSync('sh', [path.join(ROOT, 'scripts/with-env'), 'sh', '-c',
    'exec python3 -B "$1" --custom-threads "$2" "$VENOM_BIN" build heapbench ' +
    '--emit cdylib --target wasm32-unknown-unknown --opt 3 --lto thin --fp-strict --db "$2" -o "$3"',
    '--', path.join(root, 'scripts/wasm_stage.py'), path.join(root, 'db'), out],
    {cwd: project, stdio: ['ignore', 'ignore', 'inherit']})
  return fs.readFileSync(out)
}

const median = list => list.slice().sort((a, b) => a - b)[list.length >> 1]

if (isMainThread) {
  const {values} = parseArgs({options: {
    against: {type: 'string', multiple: true, default: []},
    runs: {type: 'string', default: '3'},
    case: {type: 'string', default: ''},
  }})
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pe-wasm-allocator-'))
  let builds
  try {
    builds = [...values.against.map((r, i) => [r, build(dir, 'before' + i, r)]), ['this checkout', build(dir, 'now')]]
  } finally {
    fs.rmSync(dir, {recursive: true, force: true})
  }
  const all = Object.fromEntries(builds.map(([n]) => [n, []]))
  for (let i = 0; i < +values.runs; i++) {
    for (const [name, bytes] of i & 1 ? builds.slice().reverse() : builds) {
      all[name].push(await measure(bytes, values.case))
    }
  }
  const pick = (name, c, k) => median(all[name].map(r => r[c][k]))
  const line = (title, cells) => console.log(title.padEnd(56), ...cells.map(c => c.padStart(20)))
  line('ns for one block, and the memory in use', builds.map(([n]) => n))
  for (const c of Object.keys(all['this checkout'][0])) {
    line(c, builds.map(([n]) => `${pick(n, c, 'ns').toFixed(1)} ns ${pick(n, c, 'mib').toFixed(0).padStart(4)} MiB`))
    if (CASES[c].split) line('  the 6 others', builds.map(([n]) => `${pick(n, c, 'others').toFixed(1)} ns         `))
  }
}
