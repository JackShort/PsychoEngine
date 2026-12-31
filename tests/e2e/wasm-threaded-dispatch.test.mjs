// The two ways to hand work to idle workers in the threaded browser player: ranges that the caller
// joins (PreparePool.par_chunks_mut) and stages beside the caller's own (PreparePool.alongside).
// Compiles packages/pe-codec/src/web_prepare.blood through scripts/wasm_stage.py --custom-threads
// and runs it on Node.js worker_threads that share a WebAssembly.Memory.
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
const ACTIVE = 1, CLOSING = 2, SERVED = 4

function enter(mod, memory, thread) {
  const e = new WebAssembly.Instance(mod, {env: {memory}}).exports
  e.__stack_pointer.value = thread.stack
  e.__wasm_init_tls(thread.tls)
  e.pe_thread_lane(thread.role)
  return {e, cpu: new Int32Array(memory.buffer, e.pe_thread_control(), 192)}
}

if (!isMainThread) {
  const {mod, memory, thread, run} = workerData
  const {e, cpu} = enter(mod, memory, thread)
  if (run) {
    let failed = false
    let value = 0n
    try { value = e[run.name](...run.args) } catch { failed = true; e.pe_prepare_stopped() }
    parentPort.postMessage({failed, value})
  } else {
    Atomics.add(cpu, ACTIVE, 1)
    Atomics.notify(cpu, ACTIVE)
    let faults = 0
    while (!Atomics.load(cpu, CLOSING)) {
      const pulse = Atomics.load(cpu, 0)
      try {
        if (!e.pe_prepare_help()) Atomics.wait(cpu, 0, pulse)
      } catch {
        faults++
        e.pe_prepare_stopped()
      }
    }
    Atomics.sub(cpu, ACTIVE, 1)
    parentPort.postMessage({faults})
  }
}

const SOURCE = `namespace threadtest

priv struct Lent { values: Vec<u64>, sum: u64 = 0u64 }

priv fn ranges(n: u64) -> u64 {
    let items = Vec.filled<u64>(n, 1u64)
    pe_codec.PreparePool.par_chunks_mut<u64>(mut items.items.slice_mut(0u64, n), 16u64, |at: u64, mut part: [u64]| {
        for i in 0u64..part.len() { part[i] += at }
    })
    let sum = 0u64
    for v in items { sum += v }
    sum
}

priv fn lent() -> Vec<Lent> {
    let side: Vec<Lent> = []
    for i in 0u64..5u64 { side.push(Lent { values: [i] }) }
    side
}

// A stage may allocate, and may ask for ranges although it has one thread to itself.
priv fn Lent.work(mut one: Lent, at: u64, upto: u64) {
    for i in 0u64..upto { one.values.push(i * (at + 1u64)) }
    one.sum = ranges(upto)
    for v in one.values { one.sum += v }
}

priv fn inner(upto: u64) -> u64 {
    let side = lent()
    let out = pe_codec.PreparePool.alongside<Lent, u64>(mut side.items.slice_mut(0u64, 5u64),
        |at: u64, mut one: [Lent]| { one[0u64].work(at, upto) }, || ranges(upto))
    for one in side { out += one.sum }
    out
}

priv fn stages(nested: bool, upto: u64) -> u64 {
    let side = lent()
    let own = 0u64
    let out = pe_codec.PreparePool.alongside<Lent, u64>(mut side.items.slice_mut(0u64, 5u64),
        |at: u64, mut one: [Lent]| { one[0u64].work(at, upto) }, || {
        for i in 0u64..4u64 { own += ranges(upto + i) }
        if nested { own += inner(upto) }
        own
    })
    assert own == out
    for one in side { out += one.sum }
    out
}

@export("t_stages")
pub fn t_stages(rounds: u64, upto: u64) -> u64 {
    let sum = 0u64
    for i in 0u64..rounds { sum += stages(i % 3u64 == 1u64, upto) }
    sum
}

@export("t_fault")
pub fn t_fault(beside: u64) -> u64 {
    let side: Vec<u64> = [0u64, 1u64, 2u64]
    let blank: Vec<u64> = []
    pe_codec.PreparePool.alongside<u64, u64>(mut side.items.slice_mut(0u64, 3u64), |at: u64, mut one: [u64]| {
        one[0u64] = ranges(4096u64)
        if beside == at { one[0u64] = blank[at] }
    }, || {
        let sum = ranges(4096u64)
        if beside == 9u64 { sum += blank[0u64] }
        sum
    })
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

function dispatchCacheKey(webPrepareText) {
  const h = createHash('sha256')
  h.update('wasm-threaded-dispatch-fixture-v1\n')
  h.update('src:\n'); h.update(SOURCE)
  h.update('web_prepare:\n'); h.update(webPrepareText)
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

const dir = isMainThread ? fs.mkdtempSync(path.join(os.tmpdir(), 'pe-wasm-dispatch-')) : ''
function build() {
  const webPrepareText = fs.readFileSync(path.join(ROOT, 'packages/pe-codec/src/web_prepare.blood'), 'utf8')
  const useCache = process.env.PE_WASM_FIXTURE_CACHE !== '0'
  let cacheFile = null
  if (useCache) {
    const key = dispatchCacheKey(webPrepareText)
    const cacheDir = path.join(resolveBloodCacheDir(), 'wasm-test-fixtures', key)
    cacheFile = path.join(cacheDir, 'dispatch.wasm')
    if (fs.existsSync(cacheFile)) {
      const cached = fs.readFileSync(cacheFile)
      if (cached.length >= 8) return new WebAssembly.Module(cached)
    }
  }
  for (const [name, deps, file, text] of [
    ['pe-codec', '[]', 'web_prepare.blood', webPrepareText],
    ['threadtest', '[Dep { name: "pe-codec", caps: [] }]', 'lib.blood', SOURCE],
  ]) {
    fs.mkdirSync(path.join(dir, name, 'src'), {recursive: true})
    fs.writeFileSync(path.join(dir, name, 'package.blood'),
      `Package {\n    name: "${name}"\n    caps: []\n    deps: ${deps}\n${name === 'threadtest'
        ? '    ffi: Ffi { symbols: ["t_*"], wasm: Link { ld_flags: ["--export-memory"] } }\n' : ''}}\n`)
    fs.writeFileSync(path.join(dir, name, 'src', file), text)
  }
  fs.writeFileSync(path.join(dir, 'workspace.blood'), 'Workspace { members: ["pe-codec", "threadtest"] }\n')
  const out = path.join(dir, 'out.wasm')
  // Windows starts no scripts by themselves.
  execFileSync('sh', [path.join(ROOT, 'scripts/with-env'), 'sh', '-c',
    'exec python3 -B "$1" --custom-threads "$2" "$VENOM_BIN" build threadtest ' +
    '--emit cdylib --target wasm32-unknown-unknown --opt 3 --lto thin --fp-strict --db "$2" -o "$3"',
    '--', path.join(ROOT, 'scripts/wasm_stage.py'), path.join(dir, 'db'), out], {cwd: dir, stdio: ['ignore', 'pipe', 'inherit']})
  const bytes = fs.readFileSync(out)
  if (cacheFile) {
    try {
      fs.mkdirSync(path.dirname(cacheFile), {recursive: true, mode: 0o700})
      const tmpCache = `${cacheFile}.tmp-${process.pid}-${Date.now()}`
      fs.writeFileSync(tmpCache, bytes)
      fs.renameSync(tmpCache, cacheFile)
    } catch {}
  }
  return new WebAssembly.Module(bytes)
}

/** `helpers` idle workers, and one more that runs `name(...args)` as the drawing thread or the simulation. */
async function run(mod, helpers, role, name, args, {verifyAfter = false} = {}) {
  const memory = new WebAssembly.Memory({initial: 256, maximum: 65536, shared: true})
  const main = new WebAssembly.Instance(mod, {env: {memory}}).exports
  main.__wasm_call_ctors?.()
  main.pe_thread_lane(0)
  const thread = role => {
    const size = 1048576
    return {role, stack: (main.blood_alloc(size, 16) >>> 0) + size,
      tls: main.blood_alloc(Math.max(16, main.__tls_size.value), Math.max(16, main.__tls_align.value)) >>> 0}
  }
  const cpu = new Int32Array(memory.buffer, main.pe_thread_control(), 192)
  const start = data => {
    const w = new Worker(fileURLToPath(import.meta.url), {workerData: {mod, memory, ...data}})
    return new Promise((done, fail) => { w.once('message', done); w.once('error', fail) })
  }
  const crew = Array.from({length: helpers}, () => start({thread: thread(2)}))
  while (Atomics.load(cpu, ACTIVE) < helpers) await new Promise(r => setTimeout(r, 2))
  const told = await start({thread: thread(role), run: {name, args}})
  // In Venom v17, a thread whose export trapped keeps its per-thread entry lock set (`04adb4e03`)
  // and refuses further calls; verify on a fresh caller thread that the shared lanes and helper
  // workers still work cleanly afterwards.
  let after = 0n
  if (verifyAfter) {
    const followUp = await start({thread: thread(role), run: {name: 't_stages', args: [3n, 200n]}})
    assert.equal(followUp.failed, false, 'lanes must work again afterwards')
    after = followUp.value
  }
  const served = Atomics.load(cpu, SERVED)
  Atomics.store(cpu, CLOSING, 1)
  Atomics.add(cpu, 0, 1)
  Atomics.notify(cpu, 0)
  const faults = (await Promise.all(crew)).reduce((n, c) => n + c.faults, 0)
  return {...told, after, served, faults}
}

if (isMainThread) {
  const mod = build()
  process.on('exit', () => fs.rmSync(dir, {recursive: true, force: true}))

  test('stages and ranges give the same sums however many workers help', async () => {
    const alone = await run(mod, 0, 0, 't_stages', [60n, 300n])
    assert.equal(alone.failed, false)
    assert.equal(alone.served, 0)
    for (const [helpers, role] of [[1, 0], [4, 0], [4, 1], [7, 0]]) {
      const got = await run(mod, helpers, role, 't_stages', [60n, 300n])
      assert.equal(got.failed, false)
      assert.equal(got.value, alone.value, `${helpers} workers, role ${role}`)
      assert.ok(got.served > 0, 'the workers did something')
      assert.equal(got.faults, 0)
    }
  })

  test('a stage that fails, or its owner, leaves lanes that work again', async () => {
    const sound = (await run(mod, 0, 0, 't_stages', [3n, 200n])).value
    for (const helpers of [0, 1, 4]) {
      for (const beside of [0n, 2n, 9n]) {
        const got = await run(mod, helpers, 0, 't_fault', [beside], {verifyAfter: true})
        assert.equal(got.failed, true, `${helpers} workers, fault ${beside}`)
        assert.equal(got.after, sound, `${helpers} workers after fault ${beside}`)
      }
      assert.equal((await run(mod, helpers, 0, 't_fault', [7n], {verifyAfter: true})).failed, false)
    }
  })
}
