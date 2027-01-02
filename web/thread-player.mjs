
// Appended only to the isolated, atomics-enabled build. The default player
// retains its zero-import contract and creates no CPU workers.
function pe_thread_module(input, supplied) {
  const info = inspectWasmModule(input)
  const first = info.imports[0]
  if (info.importCount !== 1 || first.kind !== 'memory' || first.module !== 'env' ||
      first.name !== 'memory' || info.bindgenSymbols.length ||
      !info.exportNames.includes('pe_thread_control')) {
    throw new Error('Expected the shared Venom player with only env.memory')
  }
  const memory = supplied || new WebAssembly.Memory({initial: PE_SHARED_MIN, maximum: 65536, shared: true})
  if (typeof SharedArrayBuffer === 'undefined' || !(memory.buffer instanceof SharedArrayBuffer)) {
    throw new Error('The threaded player needs a cross-origin isolated page and shared memory')
  }
  return {info, imports: {env: {memory}}}
}

function pe_thread_init(e, opts) {
  const entry = opts.thread
  if (entry) {
    if (!opts.memory || !entry.stack || !entry.tls || ![1, 2, 3, 4, 5].includes(entry.role)) {
      throw new Error('Invalid WebAssembly worker stack')
    }
    e.__stack_pointer.value = entry.stack
    e.__wasm_init_tls(entry.tls)
    e.pe_thread_lane(entry.role)
  } else {
    e.__wasm_call_ctors?.()
    e.pe_thread_lane(0)
  }
}

// Stack and TLS storage are reserved by the owning instance. A worker must
// establish its stack before it can call even the runtime's allocator.
export function pe_thread_stack(role) {
  const e = requireWasm().exports
  const size = 2097152
  const base = e.blood_alloc(size, 16) >>> 0
  const tls = e.blood_alloc(e.__tls_size.value, Math.max(16, e.__tls_align.value)) >>> 0
  if (!base || !tls) throw new Error('Unable to reserve WebAssembly worker storage')
  return {role, stack: base + size, tls}
}

let peControlBuf = null
let peControlPtr = 0
let peControlView = null
function pe_control(e) {
  const buf = e.memory.buffer
  const ptr = e.pe_thread_control()
  if (peControlView && peControlBuf === buf && peControlPtr === ptr) return peControlView
  peControlBuf = buf
  peControlPtr = ptr
  peControlView = new Int32Array(buf, ptr, 224)
  return peControlView
}

export function pe_prepare_stopped() {
  activeWasm?.exports.pe_prepare_stopped()
}

export function pe_prepare_run() {
  const e = requireWasm().exports
  const cpu = pe_control(e)
  Atomics.add(cpu, 1, 1)
  try {
    for (;;) {
      const pulse = Atomics.load(cpu, 0)
      if (Atomics.load(cpu, 2)) return
      if (!e.pe_prepare_help()) Atomics.wait(cpu, 0, pulse)
    }
  } finally {
    e.pe_prepare_stopped()
    Atomics.sub(cpu, 1, 1)
  }
}

// The crew of the simulation takes the jobs of SimPool, such as the islands of the physics. They
// can be long, so the draw helpers leave them alone. The simulation waits for what the crew has
// begun, and the drawing thread never waits for the crew.
const PE_CREW = {pulse:192, ready:193, most:194, parked:195}

export function pe_crew_run() {
  const e = requireWasm().exports
  const cpu = pe_control(e)
  Atomics.add(cpu, PE_CREW.ready, 1)
  try {
    for (;;) {
      const pulse = Atomics.load(cpu, PE_CREW.pulse)
      if (Atomics.load(cpu, 2)) return
      e.pe_crew_help()
      Atomics.add(cpu, PE_CREW.parked, 1)
      Atomics.wait(cpu, PE_CREW.pulse, pulse)
      Atomics.sub(cpu, PE_CREW.parked, 1)
    }
  } finally {
    Atomics.sub(cpu, PE_CREW.ready, 1)
    e.pe_prepare_stopped()
  }
}

// Most threads that the simulation uses from its next parallel phase on, itself included. 0 takes
// all there are. Only the time depends on it, never the result.
export function pe_crew_limit(threads) {
  Atomics.store(pe_control(requireWasm().exports), PE_CREW.most, threads >>> 0)
}

const PE_TICK_PULSE = 6
const PE_TICK_READY = 7
const PE_TICK_READ = 8
const PE_TICK_WRITE = 9
const PE_TICK_COUNT = 10
const PE_SLOT = i => 40 + (i & 3) * 6
const PE_FREE = 0, PE_QUEUED = 1, PE_READY = 2, PE_CANCEL = 3, PE_LAST = 4, PE_BATCH = 5

function pe_store_handle(a, i, key) {
  a[i] = Number(key & 0xffffffffn)
  a[i + 1] = Number(key >> 32n)
}
function pe_load_handle(a, i) {
  return BigInt(a[i] >>> 0) | (BigInt(a[i + 1] >>> 0) << 32n)
}

export function pe_cpu_async() {
  return Atomics.load(pe_control(requireWasm().exports), PE_TICK_READY) === 1
}

// No renderer pointers or live input tapes are borrowed by this worker.
// QUEUED -> READY transfers a finished tick. QUEUED -> CANCEL or LAST tells
// the worker to release it locally, including when the owner stops mid-tick.
export function pe_cpu_run() {
  const e = requireWasm().exports
  bindProfileClock(e)
  const cpu = pe_control(e)
  if (Atomics.compareExchange(cpu, PE_TICK_READY, 0, 1) !== 0) {
    throw new Error('Only one simulation worker may own this player')
  }
  try {
    for (;;) {
      const pulse = Atomics.load(cpu, PE_TICK_PULSE)
      const read = Atomics.load(cpu, PE_TICK_READ)
      if (read === Atomics.load(cpu, PE_TICK_WRITE)) {
        if (Atomics.load(cpu, 2)) return
        Atomics.wait(cpu, PE_TICK_PULSE, pulse)
        continue
      }
      const slot = PE_SLOT(read)
      const state = Atomics.load(cpu, slot)
      const job = pe_load_handle(cpu, slot + 1)
      const row = pe_load_handle(cpu, slot + 3)
      if (state === PE_BATCH) {
        try {
          Atomics.add(cpu, PE_TICK_COUNT, e.pe_batch_run(job))
        } finally {
          Atomics.store(cpu, slot, PE_READY)
          Atomics.add(cpu, PE_TICK_READ, 1)
          Atomics.notify(cpu, slot)
        }
        continue
      }
      if (state === PE_QUEUED) {
        if (!e.pe_tick_calculate(job, row)) throw new Error('Expired simulation mailbox')
        Atomics.add(cpu, PE_TICK_COUNT, 1)
      }
      const old = Atomics.compareExchange(cpu, slot, PE_QUEUED, PE_READY)
      if (old !== PE_QUEUED) {
        e.pe_tick_drop(row)
        if (old === PE_LAST) e.pe_tick_close(job)
        Atomics.store(cpu, slot, PE_FREE)
      }
      Atomics.add(cpu, PE_TICK_READ, 1)
      Atomics.notify(cpu, slot)
    }
  } finally {
    e.pe_prepare_stopped()
    Atomics.store(cpu, PE_TICK_READY, 0)
  }
}

export class PendingTick {
  constructor() {
    this.e = requireWasm().exports
    this.cpu = pe_control(this.e)
    this.outstanding = []
    this.job = 0n
    this.game = null
    this.tick = 0
    this.blocked = null
    this.unretired = 0
  }

  // Dispatch a single-owner batch only after the submitted picture has
  // released every reference to the game. Return ownership before yielding
  // to another callback, including if WebGPU submission fails.
  batch(owner, clock, game) {
    const e = this.e, cpu = this.cpu
    pe_retire_handle(owner)
    game?._configureProfile(true)
    const mail = e.pe_batch_open(owner, clock._handle)
    if (!mail) {
      game?._configureProfile(false)
      throw new Error('Cannot transfer the active game to the simulation worker')
    }
    const slot = PE_SLOT(Atomics.load(cpu, PE_TICK_WRITE))
    const worker = pe_cpu_async() && Atomics.load(cpu, slot) === PE_FREE
    if (worker) {
      pe_store_handle(cpu, slot + 1, mail)
      Atomics.store(cpu, slot, PE_BATCH)
      Atomics.add(cpu, PE_TICK_WRITE, 1)
      Atomics.add(cpu, PE_TICK_PULSE, 1)
      Atomics.notify(cpu, PE_TICK_PULSE)
    } else e.pe_batch_run(mail)
    return () => {
      if (worker) {
        while (Atomics.load(cpu, slot) === PE_BATCH) {
          const status = Atomics.wait(cpu, slot, PE_BATCH, 1000)
          if (status === 'timed-out' && !pe_cpu_async() &&
              Atomics.compareExchange(cpu, slot, PE_BATCH, PE_READY) === PE_BATCH) {
            Atomics.add(cpu, PE_TICK_READ, 1)
            e.pe_batch_run(mail)
          }
        }
        Atomics.store(cpu, slot, PE_FREE)
      }
      const ok = e.pe_batch_close(mail)
      game?._configureProfile(false)
      if (!ok) throw new Error(readSessionError(e, 'pe_game_last_error', owner, 'Simulation worker failed'))
      pe_retire_handle(owner)
    }
  }

  can_predict(g) {
    return this.e.pe_tick_commands(g._handle, g.tick() + 1) !== -1n
  }

  _valid(g, curTick = g.tick()) {
    const first = this.outstanding[0]
    if (!this.job || this.game !== g || this.tick !== curTick) return false
    const commands = this.e.pe_tick_commands(g._handle, this.tick + 1)
    return first ? first.commands === commands : this.epoch === (commands >> 32n)
  }

  // How many ticks in a row are finished and wait to be published
  spare() {
    let n = 0
    while (n < this.outstanding.length && Atomics.load(this.cpu, this.outstanding[n].slot) === PE_READY) n++
    return n
  }

  _begun(g) {
    const curTick = g.tick()
    return this._valid(g, curTick) ? this.tick + this.outstanding.length : curTick
  }

  has_live(g) { return this._begun(g) > g.tick() }
  get drained() { return !this.outstanding.length }

  start(g, count) {
    pe_retire(g)
    this.unretired = 0
    const curTick = g.tick()
    if (g.ended() || !pe_cpu_async() || !this._valid(g, curTick)) this.stop()
    if (g.ended() || !pe_cpu_async()) return false
    if (!this.job) {
      // Fork the same phase clock as advance_profiled. The detached
      // batch keeps its setting while ordinary calls stay unobserved.
      g._configureProfile(true)
      try {
        this.job = this.e.pe_tick_begin(g._handle)
      } finally {
        g._configureProfile(false)
      }
      if (!this.job) return false
      this.game = g
      this.tick = curTick
      this.epoch = this.e.pe_tick_commands(g._handle, this.tick + 1) >> 32n
    }
    const rows = this.outstanding
    const cpu = this.cpu
    const limit = Math.min(4, Math.max(1, count | 0))
    let pushed = 0
    while (rows.length < limit) {
      const write = Atomics.load(cpu, PE_TICK_WRITE)
      const slot = PE_SLOT(write)
      if (Atomics.load(cpu, slot) !== PE_FREE) break
      const at = this.tick + rows.length + 1
      const row = this.e.pe_tick_record(g._handle, at)
      if (!row) break
      const commands = this.e.pe_tick_commands(g._handle, at)
      rows.push({slot, row, commands})
      pe_store_handle(cpu, slot + 1, this.job)
      pe_store_handle(cpu, slot + 3, row)
      Atomics.store(cpu, slot, PE_QUEUED)
      Atomics.add(cpu, PE_TICK_WRITE, 1)
      pushed++
      if (pushed === 1) {
        Atomics.add(cpu, PE_TICK_PULSE, 1)
        Atomics.notify(cpu, PE_TICK_PULSE)
      }
    }
    if (pushed > 1) {
      Atomics.add(cpu, PE_TICK_PULSE, 1)
      Atomics.notify(cpu, PE_TICK_PULSE)
    }
    if (!rows.length) this.stop()
    return rows.length > 0
  }

  stop() {
    const rows = this.outstanding
    const cpu = this.cpu
    for (let i = 0; i < rows.length; i++) {
      const {slot, row} = rows[i]
      const last = i + 1 === rows.length
      const old = Atomics.compareExchange(cpu, slot, PE_QUEUED, last ? PE_LAST : PE_CANCEL)
      if (old === PE_READY) {
        this.e.pe_tick_drop(row)
        Atomics.store(cpu, slot, PE_FREE)
      } else if (last) {
        // Only the worker knows when its callback stack no longer owns these.
        this.job = 0n
      }
    }
    if (this.job) this.e.pe_tick_close(this.job)
    this.job = 0n
    rows.length = 0
    this.game = null
    this.blocked = null
    this.unretired = 0
  }

  free() { this.stop() }

  queue_live(g, text, recorded) {
    const after = Math.max(this._begun(g), recorded >>> 0)
    const next = Number(withU8(this.e, text, (p, n) => this.e.pe_tick_queue(g._handle, after, p, n)))
    if (next < 0) throw new Error(readSessionError(this.e, 'pe_game_last_error', g._handle, 'queue_live failed'))
    return next
  }

  publish_live(g, n) {
    const begun = this._begun(g) - g.tick()
    const target = Math.min(4, Math.max(1, Math.ceil(Number(n) || 0) + 1))
    return this._advance(g, Math.min(n, begun || 1), true, target)
  }

  advance_live(g, n, lookahead) {
    const target = Math.min(4, Math.max(1, Math.ceil(Number(lookahead ?? n) || 0) + 1))
    return this._advance(g, n, true, target)
  }
  advance(g, n) { return this._advance(g, n, false, 1) }

  _advance(g, n, live, lookahead = 1) {
    let left = Math.min(30, Math.max(0, n | 0))
    let deadline = null
    const target = Math.min(4, Math.max(1, lookahead | 0))
    let curTick = g.tick()
    while (left && this._valid(g, curTick)) {
      if (!this.outstanding.length && !(live && this.start(g, Math.min(4, Math.max(target, left))))) break
      const record = this.outstanding[0]
      if (Atomics.load(this.cpu, record.slot) !== PE_READY) {
        const now = performance.now()
        if (live) {
          this.blocked ??= now
          if (now - this.blocked < 100 && pe_cpu_async()) return curTick
          break
        }
        // Bound the total wait for a catch-up batch. Cannot block the UI.
        deadline ??= now + (n > 1 ? 15 : 5)
        if (now >= deadline || typeof document !== 'undefined') break
        try {
          Atomics.wait(this.cpu, record.slot, PE_QUEUED, deadline - now)
        } catch { break }
        if (Atomics.load(this.cpu, record.slot) !== PE_READY) break
      }
      this.outstanding.shift()
      Atomics.store(this.cpu, record.slot, PE_FREE)
      const result = this.e.pe_tick_publish(g._handle, record.row)
      if (result < 0) {
        this.stop()
        throw new Error(readSessionError(this.e, 'pe_game_last_error', g._handle, 'speculative step failed'))
      }
      if (!result) break
      curTick++
      this.tick = curTick
      this.blocked = null
      this.unretired++
      if (this.unretired >= 4 || !this.outstanding.length) {
        pe_retire(g)
        this.unretired = 0
      }
      left--
    }
    if (!left || g.ended()) return curTick
    this.stop()
    return g.advance_profiled(left)
  }
}


// Each queue has one producer (the renderer) and one owner on the worker.
// The ready flag is transferred with Atomics. A handle is owned by exactly
// one side, even if a scene changes or the renderer cancels mid-decode.
const PE_PAGES = {pulse:64, ready:65, read:66, write:67, count:68, start:80, capacity:24}
const PE_DISCARD = {pulse:70, ready:71, read:72, write:73, count:74, start:176, capacity:4}
const pe_queue_slot = (queue, at) => queue.start + ((at >>> 0) % queue.capacity) * 4

function pe_worker_queue(queue, consume) {
  const e = requireWasm().exports
  const cpu = pe_control(e)
  if (Atomics.compareExchange(cpu, queue.ready, 0, 1)) return
  try {
    for (;;) {
      const pulse = Atomics.load(cpu, queue.pulse)
      const read = Atomics.load(cpu, queue.read)
      if (read === Atomics.load(cpu, queue.write)) {
        if (Atomics.load(cpu, 2)) return
        Atomics.wait(cpu, queue.pulse, pulse)
        continue
      }
      const slot = pe_queue_slot(queue, read)
      consume(e, cpu, slot, pe_load_handle(cpu, slot + 1))
      Atomics.add(cpu, queue.count, 1)
      Atomics.add(cpu, queue.read, 1)
    }
  } finally {
    Atomics.store(cpu, queue.ready, 0)
    // Returns the free memory that this worker has cached.
    e.pe_prepare_stopped()
  }
}

function pe_offer(cpu, queue, slot, job) {
  pe_store_handle(cpu, slot + 1, job)
  Atomics.store(cpu, slot, PE_QUEUED)
  Atomics.add(cpu, queue.write, 1)
  Atomics.add(cpu, queue.pulse, 1)
  Atomics.notify(cpu, queue.pulse)
}

export function pe_page_run() {
  pe_worker_queue(PE_PAGES, (e, cpu, slot, job) => {
    if (Atomics.load(cpu, slot) === PE_QUEUED && !e.pe_page_decode(job)) {
      throw new Error('Geometry packet was no longer available to its reader')
    }
    if (Atomics.compareExchange(cpu, slot, PE_QUEUED, PE_READY) !== PE_QUEUED) {
      e.pe_page_drop(job)
      Atomics.store(cpu, slot, PE_FREE)
    }
  })
}

export class PendingPage {
  constructor(e, cpu, slot, job) {
    this.e = e
    this.cpu = cpu
    this.slot = slot
    this.job = job
  }
  free() {
    if (!this.job) return
    if (Atomics.compareExchange(this.cpu, this.slot, PE_QUEUED, PE_CANCEL) === PE_READY) {
      this.e.pe_page_drop(this.job)
      Atomics.store(this.cpu, this.slot, PE_FREE)
    }
    this.job = 0n
  }
}

Renderer.prototype.preparePage = function(id, bytes) {
  if (!this._scenePainter || !this._handle) return
  const e = requireWasm().exports
  const cpu = pe_control(e)
  if (!Atomics.load(cpu, PE_PAGES.ready)) return
  const slot = pe_queue_slot(PE_PAGES, Atomics.load(cpu, PE_PAGES.write))
  if (Atomics.load(cpu, slot) !== PE_FREE) return
  const job = withU8(e, toU8(bytes), (ptr, len) => e.pe_page_create(this._handle, id >>> 0, ptr, len))
  if (!job) return
  pe_offer(cpu, PE_PAGES, slot, job)
  return new PendingPage(e, cpu, slot, job)
}

Renderer.prototype.uploadPage = function(item) {
  if (!this._scenePainter || !this._handle || !item.job) throw Error('Geometry upload is no longer active')
  if (Atomics.load(item.cpu, item.slot) !== PE_READY) {
    if (!Atomics.load(item.cpu, PE_PAGES.ready)) throw Error('Page worker stopped')
    return false
  }
  this._driver.executeSessionFrame(this._handle, (h, ptr, words) => {
    const job = item.job
    item.job = 0n
    Atomics.store(item.cpu, item.slot, PE_FREE)
    return item.e.pe_page_upload(h, job, ptr, words)
  })
  return true
}

export function pe_discard_run() {
  pe_worker_queue(PE_DISCARD, (e, cpu, slot, batch) => {
    if (!e.pe_discard_release(batch)) throw Error('Simulation state has already been released')
    Atomics.store(cpu, slot, PE_FREE)
  })
}

function pe_retire(g) { pe_retire_handle(g._handle) }
function pe_retire_handle(owner) {
  if (!owner) return
  const e = requireWasm().exports
  const cpu = pe_control(e)
  let pushed = 0
  for (;;) {
    const ready = Atomics.load(cpu, PE_DISCARD.ready)
    const slot = pe_queue_slot(PE_DISCARD, Atomics.load(cpu, PE_DISCARD.write))
    const batch = e.pe_discard_take(owner, ready, Atomics.load(cpu, slot) === PE_FREE)
    if (!batch) break
    pe_store_handle(cpu, slot + 1, batch)
    Atomics.store(cpu, slot, PE_QUEUED)
    Atomics.add(cpu, PE_DISCARD.write, 1)
    pushed++
  }
  if (pushed > 0) {
    Atomics.add(cpu, PE_DISCARD.pulse, 1)
    Atomics.notify(cpu, PE_DISCARD.pulse)
  }
}

// Synchronous ticks and level changes can retire replay checkpoints too.
for (const method of ['advance', '_advanceProfiledLevels']) {
  const tick = Game.prototype[method]
  Game.prototype[method] = function(n) {
    pe_retire(this)
    const result = tick.call(this, n)
    pe_retire(this)
    return result
  }
}
