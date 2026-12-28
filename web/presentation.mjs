// Marshal browser records for the compiled player. Only the scalar inputs and
// scheduling metadata cross the boundary. Asset buffers stay transferable.

export class FrameClock {
  constructor(bindings) {
    this.clock = new bindings.WebFrameClock()
    this.viewsBuffer = new Float64Array()
  }
  free() {
    this.clock?.free()
    this.clock = null
  }
  feedback(game, refresh, all) {
    const raw = this.clock.feedback(game, refresh, all)
    return raw ? JSON.parse(raw) : undefined
  }
  reset(cutsOnly = false) {
    this.clock.reset(cutsOnly)
  }
  begin(data, tick, ended, hold, levels, timeline, play, workers, asynchronous) {
    const [rate, steps, seconds, predict, pipeline, deferred, controls, pulse, cancelHold] =
      this.clock.begin(tick, Number(data.elapsed) || 0, Number(data.speed) || 0,
        data.stopAtTick !== undefined, data.stopAtTick, !!hold, !!levels, !!timeline,
        !!data.menu, !!data.stereo, !!ended, !!workers, !!workers?.publish_live, !!asynchronous,
        !!play, data.input !== undefined, !!data.pulse, !!workers?.advance_live)
    return {rate, steps, seconds, predict, pipeline, deferred, controls, pulse, cancelHold}
  }
  commit(tick, ended, level) {
    return this.clock.commit(tick, !!ended, level?.advanced, !!level?.resetCarry)
  }
  inputTick(accepted, recorded) {
    return this.clock.input_tick(accepted, recorded)
  }
  release(first) {
    const [release, count] = this.clock.release(first)
    return {release, count}
  }
  present(data, inputTick, held, sample) {
    const [alpha, seconds] = this.clock.present(inputTick,
      Number(data.pulse?.lookDX) || 0, Number(data.pulse?.lookDY) || 0, !!held, data.time,
      sample?.alpha ?? NaN, sample?.seconds ?? NaN, Number(data.fovScale ?? 1) || 0, !!data.reducedMotion)
    return {alpha, seconds}
  }
  camera(data, lens, missed, refresh, sample, stereo, views) {
    const lp = data.lookPreview
    const [cut, fov, resetRoll, preview, yaw, pitch, maxPitchDeg, viewmodel] =
      this.clock.camera(!!lens?.cut, !!missed?.camera, !!(data.cut || refresh),
        !!sample, !!data.camera, !!stereo, !!views.length, lens?.fov, !!lp,
        lp?.yawRad ?? NaN, lp?.pitchRad ?? NaN, lp?.maxPitchDeg ?? NaN, lp?.viewmodel !== false)
    if (lens && Number.isFinite(fov)) lens.fov = fov
    if (lens && resetRoll) lens.roll = 0
    return {cut: !!cut, ...(preview && {lookPreview: {yaw, pitch, maxPitchDeg, viewmodel: !!viewmodel}})}
  }
  views(group, missed, keys) {
    const n = keys ? keys.length : group.length
    if (!n) return group
    if (this.viewsBuffer.length < n * 4) this.viewsBuffer = new Float64Array(n * 4)
    const rows = this.viewsBuffer.subarray(0, n * 4)
    for (let i = 0; i < n; i++) {
      const id = keys ? keys[i] : i, camera = group[id]
      rows[i * 4] = +!!camera.cut
      rows[i * 4 + 1] = +!!missed?.includes(id)
      rows[i * 4 + 2] = Number(camera.fov) || 0
    }
    if (!this.clock.views(!!keys, rows)) throw Error('Could not read view histories')
    for (let i = 0; i < n; i++) {
      const camera = group[keys ? keys[i] : i]
      camera.cut = !!rows[i * 4]
      if (!keys) {
        camera.fov = rows[i * 4 + 2]
        if (rows[i * 4 + 3]) camera.roll = 0
      }
    }
    return group
  }
}

export class StreamPolicy {
  constructor(bindings) {
    this.e = bindings
    this.buffer = new ArrayBuffer(0)
    this.display = JSON.parse(bindings.pe_display_catalog())
  }
  streamBook(limit) { return new this.e.StreamBook(BigInt(limit)) }
  rows(n, Type = Float64Array) {
    const bytes = n * Type.BYTES_PER_ELEMENT
    if (this.buffer.byteLength < bytes) this.buffer = new ArrayBuffer(bytes)
    return new Type(this.buffer, 0, n)
  }
  catalogue(layers, resident, low) {
    const n = layers.length
    if (!n) return []
    const input = this.rows(n * 10)
    for (let i = 0; i < n; i++) {
      const l = layers[i], at = i * 4
      input[at] = l.slot
      input[at + 1] = l.reliefMap ?? -1
      input[at + 2] = l.detailEdge || 0
      input[at + 3] = resident?.[l.slot] || 0
    }
    const count = this.e.pe_stream_catalogue(low, input)
    if (count < 0) throw Error('Invalid stream catalogue')
    const out = input, queue = []
    for (let i = 0; i < count; i++) {
      const at = n * 4 + i * 3, l = layers[out[at]]
      queue.push({slot:l.slot, edge:out[at+1], extra:!!out[at+2], flags:l.flags, early:l.loadEarly})
    }
    return queue
  }
  material(queue, demand, allow, reading, bases, visibleOnly) {
    if (!queue.length) return -1
    const rows = this.rows(queue.length * 6)
    for (let i = 0; i < queue.length; i++) {
      const l = queue[i], at = i * 6
      rows[at] = l.slot
      rows[at+1] = l.flags || 0
      rows[at+2] = +!!l.early
      rows[at+3] = +!!l.extra
      rows[at+4] = demand?.[l.slot] || 0
      rows[at+5] = +!!bases?.includes(l.slot)
    }
    return this.e.pe_stream_material(allow, reading, visibleOnly, rows)
  }
  goals(queue, layers, goals, jobs, failed) {
    const n = queue.length, total = n + layers.length
    if (!total) return queue
    const input = this.rows(total * 5)
    for (let i = 0; i < total; i++) {
      const l = i < n ? queue[i] : layers[i-n], at = i * 5
      input[at] = l.slot
      input[at+1] = +!!l.extra
      input[at+2] = goals[l.slot] || 0
      input[at+3] = l.detailEdge || 0
      input[at+4] = +(jobs.has(l.slot) || failed.has('mat:'+l.slot+'-'+l.detailEdge))
    }
    const ok = this.e.pe_stream_goals(n, input)
    if (!ok) throw Error('Invalid material goals')
    const out = input, next = []
    for (let i = 0; i < total; i++) {
      if (!out[i*5+4]) continue
      const edge = out[i*5+2]
      if (i < n) {
        const l = queue[i]
        if (l.extra) { l.file ??= l.edge; l.edge = edge }
        next.push(l)
      } else {
        const l = layers[i-n]
        next.push({slot:l.slot,edge,file:l.detailEdge,extra:true,flags:l.flags,early:l.loadEarly})
      }
    }
    return next
  }
  readiness(low, layers, resident, goals, failed) {
    if (!layers.length) return {ready:0,total:0}
    const input = this.rows(layers.length * 6)
    for (let i = 0; i < layers.length; i++) {
      const l = layers[i], at = i * 6
      input[at] = +!!l.loadEarly
      input[at+1] = l.detailEdge || 0
      input[at+2] = resident?.[l.slot] || 0
      input[at+3] = goals?.[l.slot] || 0
      input[at+4] = +failed.has('mat:'+l.slot+'-256')
      input[at+5] = +failed.has('mat:'+l.slot+'-'+(l.detailEdge || 512))
    }
    const ok = this.e.pe_stream_ready(low, !!goals?.length, input)
    if (!ok) throw Error('Invalid opening material state')
    const [ready,total,count] = input
    return {ready,total,...(count && {failed:count})}
  }
  opening(active, queue, reading, complete) {
    const n = reading.length + complete.length
    const input = this.rows(n + queue.length * 3)
    let i = 0
    for (const l of reading) input[i++] = l.edge
    for (const l of complete) input[i++] = l.edge || 0
    for (const l of queue) {
      input[i++] = +!!l.early
      input[i++] = +!!l.extra
      input[i++] = l.edge
    }
    return this.e.pe_stream_opening(active, n, input)
  }
  pages(requests, capacity, held, failed, file) {
    const n = requests.length
    if (!n) return []
    const input = this.rows(n * 4, Uint32Array)
    for (let i = 0; i < n; i++) {
      const id = requests[i], at = i * 4
      input[at] = id
      input[at+1] = +held.has(id)
      input[at+2] = +failed.has(id)
      input[at+3] = +!!file(id)
    }
    const ok = this.e.pe_stream_pages(capacity, input)
    if (!ok) throw Error('Invalid page requests')
    const out = input, ids = []
    for (let i = 0; i < n; i++) if (out[i*4+3]) ids.push(out[i*4])
    return ids
  }
  evict(cache, cached, limit) {
    const sizes = this.rows(cache.size)
    let n = 0
    for (const bytes of cache.values()) sizes[n++] = bytes.byteLength
    return this.e.pe_stream_evict(cached, limit, sizes)
  }
}
