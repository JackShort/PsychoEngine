// Optional host for the shipped local player. No globals or work on import.
const profiles = ['mobile', 'compact', 'standard', 'high', 'ultra']
function profile(value) {
  if (!profiles.includes(value)) throw new TypeError('Expected mobile, compact, standard, high or ultra quality')
  return value
}

function playbackSpeed(value) {
  if (!Number.isFinite(value) || value < 0 || value > 16) throw new RangeError('Expected speed in [0, 16]')
  return value
}

function json(value) {
  return JSON.stringify(value, (_, item) => {
    if (typeof item === 'number' && !Number.isFinite(item)) throw new TypeError('Expected a finite number')
    if (typeof item === 'undefined' || typeof item === 'function' || typeof item === 'symbol')
      throw new TypeError('Expected a JSON value')
    return item
  })
}

// Same async facade for hosts running their own Game and the runtime worker.
// Only these operations cross the bridge. Wasm owns name/type checks and ticks.
function controls(call) {
  function named(method, name, value) {
    if (typeof name !== 'string' || !name.length) throw new TypeError('Expected a nonempty name')
    return call(method, [name, value])
  }
  return {
    async describeParams() { return call('describeParams', []) },
    async setParam(name, value) { return named('setParam', name, value) },
    async setParamPreview(name, value) { return named('setParamPreview', name, value) },
    async clearParamPreview(name = '') {
      if (typeof name !== 'string') throw new TypeError('Expected a parameter name')
      return call('clearParamPreview', [name])
    },
    async trigger(name, payload = null) { return named('trigger', name, payload) },
    async sequence(request) { return call('sequence', [request]) }
  }
}

function sequenceControl(invoke, request) {
  function number(key) {
    if (!Number.isFinite(request[key])) throw new TypeError('Expected finite ' + key)
    return request[key]
  }
  const read = (method, ...args) => JSON.parse(invoke(method, ...args))
  switch (request?.op) {
    case 'load': return read('load_sequence', json(request.sequence))
    case 'play': return read('sequence_play')
    case 'pause': return read('sequence_pause')
    case 'status': return read('sequence_status')
    case 'clear':
      invoke('sequence_clear')
      return read('sequence_status')
    case 'seek':
      if (('frame' in request) === ('seconds' in request))
        throw new TypeError('Provide exactly one of frame or seconds')
      return 'frame' in request ? read('sequence_seek_frame', number('frame'))
        : read('sequence_seek', number('seconds'))
    case 'speed': return read('sequence_set_speed', number('rate'))
    case 'loop':
      if (typeof request.looping !== 'boolean') throw new TypeError('Expected boolean looping')
      return read('sequence_set_looping', request.looping)
    case 'step': return read('sequence_step', number('seconds'))
    default: throw new TypeError('Unknown sequence operation')
  }
}

export function gameControls(game) {
  function invoke(method, ...args) {
    if (typeof game[method] !== 'function')
      throw new Error('Player does not support ' + method + '. Rebuild with a compatible WebAssembly player.')
    return game[method](...args)
  }
  return controls((method, args) => {
    switch (method) {
      case 'describeParams': return JSON.parse(invoke('describe_params'))
      case 'setParam': return invoke('set_param', args[0], json(args[1]))
      case 'setParamPreview': return invoke('set_param_preview', args[0], json(args[1]))
      case 'clearParamPreview': return invoke('clear_param_preview', args[0])
      case 'trigger': return invoke('trigger', args[0], json(args[1]))
      case 'sequence': return sequenceControl(invoke, args[0])
    }
  })
}

async function playerLocation(url, signal) {
  // Accept both the root of a static export and the app directory beside this module.
  const root = url === undefined ? new URL('.', import.meta.url) : new URL(url, document.baseURI)
  if (!root.pathname.endsWith('/')) root.pathname += '/'
  const response = await fetch(new URL('manifest.json', root), {signal})
  if (!response.ok) throw new Error('Game manifest request failed (' + response.status + ')')
  const {build, schema, kind, files} = await response.json()
  if (kind !== 'local-webgpu' || schema !== 1 || !/^[a-f0-9]{20}$/.test(build) ||
      files?.['runtime.mjs']?.path !== 'app-' + build + '/runtime.mjs')
    throw new Error('Invalid Psycho Engine web manifest')
  const worker = root.pathname.endsWith('/app-' + build + '/') ? 'runtime.mjs' : files['runtime.mjs'].path
  const file = files['world.json'], apart = file?.piece || file?.brotli?.only === 1
  return {build, world: apart ? 'listed' : undefined, worker: new URL(worker, root)}
}

// Mount synchronously so a host can cancel even while fetching the manifest.
export function mount(container, options = {}) {
  // Without a limit from the host, a start fails once the runtime has been
  // silent for too long. It says that it is compiling after about 60 s, so the
  // limit after a message is longer than that. While it says so, it is given
  // as long as a first visit can take: every compiled shader is a new message.
  const silent = 60000, waiting = 75000, compiling = 600000
  let quality = profile(options.quality ?? 'standard')
  let speed = playbackSpeed(options.speed ?? 1)
  const scale = options.scale ?? 1
  if (!Number.isFinite(scale) || scale <= 0 || scale > 2) throw new RangeError('Expected scale in (0, 2]')
  const strictDetail = options.readyWhen === 'detail-strict' || Boolean(options.strictDetail)
  const waitDetail = options.readyWhen === 'detail' || options.readyWhen === 'detail-strict'
  if (options.readyWhen !== undefined && !waitDetail && options.readyWhen !== 'frame')
    throw new TypeError('Expected frame, detail or detail-strict readiness')
  const canvas = options.canvas ?? document.createElement('canvas')
  const abort = new AbortController()
  const pending = new Map()
  let worker, observer, info, build, busy = false, recovering = false, active = true
  let shown, support, videoModuleUrl
  let size, manual, previous, raf, sequence = 0, nextRequest = 0, cut = true
  let resolveReady, rejectReady, closed
  const ready = new Promise((resolve, reject) => { resolveReady = resolve; rejectReady = reject })
  const videoBridge = (() => {
    let mgr = null, loading = null
    const tracks = new Map()
    const loadMgr = () => {
      if (mgr) return Promise.resolve(mgr)
      if (!videoModuleUrl) return Promise.resolve(null)
      loading ??= import(videoModuleUrl)
        .then(m => m?.VideoSurfaceManager ? (mgr = new m.VideoSurfaceManager()) : null)
        .catch(() => null)
      return loading
    }
    const sendFrame = (trackId, video, ptsNs) => {
      const tr = tracks.get(trackId)
      if (!tr || closed || !worker || !video || video.readyState < 2 || !(video.videoWidth > 0 && video.videoHeight > 0)) return
      if (typeof VideoFrame === 'function') {
        try {
          const frame = new VideoFrame(video)
          worker.postMessage({ op: 'video', action: 'frame', trackId, frame, width: frame.displayWidth || video.videoWidth, height: frame.displayHeight || video.videoHeight, ptsNs }, [frame])
        } catch {}
        return
      }
      if (typeof createImageBitmap === 'function' && !tr.capturing) {
        tr.capturing = true
        createImageBitmap(video).then(bmp => {
          tr.capturing = false
          if (!closed && tracks.get(trackId) === tr && worker) {
            worker.postMessage({ op: 'video', action: 'frame', trackId, frame: bmp, width: bmp.width, height: bmp.height, ptsNs }, [bmp])
          } else { try { bmp.close?.() } catch {} }
        }, () => { tr.capturing = false })
      }
    }
    const syncFallback = (tr, tick, rate, paused, skipped) => {
      const video = tr.video
      const targetSec = Math.max(0, (Math.trunc(Number(tick) || 0) - tr.startTick)) / Math.max(1, Math.trunc(Number(rate) || 60))
      const dur = Number(video.duration), finite = Number.isFinite(dur) && dur > 0
      if (skipped) { video.pause?.(); if (finite) video.currentTime = dur; return }
      const clamped = finite ? (tr.loop ? (targetSec % dur) : Math.min(targetSec, dur)) : targetSec
      const drift = Math.abs((Number(video.currentTime) || 0) - clamped)
      if (paused || (finite && !tr.loop && targetSec >= dur)) {
        if (!video.paused) video.pause?.()
        if (drift > 0.004) video.currentTime = clamped
      } else {
        if (drift > 0.045) video.currentTime = clamped
        if (video.paused) video.play?.().catch(() => { video.muted = true; video.play?.().catch(() => {}) })
      }
    }
    const closeTrack = trackId => {
      const tr = tracks.get(trackId)
      if (!tr) return
      tracks.delete(trackId)
      if (tr.managed) mgr?.close(trackId)
      else if (tr.video) { try { tr.video.pause?.(); tr.video.removeAttribute?.('src'); tr.video.load?.() } catch {} }
    }
    return {
      handle(msg) {
        if (!msg || closed || typeof document === 'undefined') return
        const { action, trackId } = msg
        if (action === 'autoOpen' && trackId && msg.url) {
          closeTrack(trackId)
          const tr = { trackId, video: null, managed: false, capturing: false, startTick: Math.max(0, Math.trunc(Number(msg.startTick) || 0)), loop: Boolean(msg.loop), lastPtsNs: 0 }
          tracks.set(trackId, tr)
          loadMgr().then(m => {
            if (closed || tracks.get(trackId) !== tr) return
            let video = null
            if (m) {
              try {
                const entry = m.openVideoElement(trackId, msg.url, { targetMode: msg.targetMode, widgetId: msg.widgetId, entityId: msg.entityId, materialSlot: msg.materialSlot, targetTextureId: msg.targetTextureId, loop: msg.loop, startTick: msg.startTick })
                video = entry.video; tr.managed = true
              } catch {}
            }
            if (!video) {
              video = document.createElement('video')
              video.crossOrigin = 'anonymous'; video.playsInline = true; video.preload = 'auto'
              video.loop = Boolean(msg.loop); video.src = msg.url
            }
            tr.video = video
            video.addEventListener?.('loadeddata', () => sendFrame(trackId, video, tr.lastPtsNs), { once: true })
          })
        } else if (action === 'sync' && trackId) {
          const tr = tracks.get(trackId)
          if (!tr || !tr.video) return
          tr.lastPtsNs = Number(msg.ptsNs) || 0
          if (tr.managed && mgr) mgr.syncToTick(trackId, msg.tick, msg.tickRateHz || 60, Boolean(msg.paused), Boolean(msg.skipped))
          else syncFallback(tr, msg.tick, msg.tickRateHz || 60, Boolean(msg.paused), Boolean(msg.skipped))
          if (!msg.skipped) sendFrame(trackId, tr.video, tr.lastPtsNs)
        } else if (action === 'autoClose' && trackId) {
          closeTrack(trackId)
        } else if (action === 'dispose') {
          this.dispose()
        }
      },
      dispose() {
        for (const id of Array.from(tracks.keys())) closeTrack(id)
        mgr?.dispose()
      }
    }
  })()
  let timeout
  function allow(ms) {
    clearTimeout(timeout)
    timeout = setTimeout(() => fail('Timed out waiting for a rendered frame'), ms)
  }
  allow(options.timeout ?? silent)

  function destroy(error = new DOMException('Embedding destroyed', 'AbortError')) {
    if (closed) return
    closed = error
    clearTimeout(timeout)
    abort.abort()
    videoBridge.dispose()
    observer?.disconnect()
    if (raf !== undefined) cancelAnimationFrame(raf)
    worker?.terminate()
    shown?.remove()
    if (!options.canvas) canvas.remove()
    rejectReady(error)
    for (const {reject} of pending.values()) reject(error)
    pending.clear()
  }
  function fail(reason) {
    if (closed) return
    const error = reason instanceof Error ? reason : new Error(String(reason))
    destroy(error)
    options.onEvent?.({type: 'error', reason: error.message})
  }

  function resize(width, height) {
    if (closed) throw closed
    if (width !== undefined || height !== undefined) {
      if (![width, height].every(n => Number.isFinite(n) && n > 0)) throw new TypeError('Expected positive dimensions')
      manual = {width, height}
    } else manual = null
    const w = manual?.width ?? Math.max(1, container.clientWidth)
    const h = manual?.height ?? Math.max(1, container.clientHeight)
    const low = quality === 'compact' || quality === 'mobile'
    const ratio = Math.min(devicePixelRatio, (low ? 1366 : 16384) / w, (low ? 1280 : 16384) / h)
    size = {width: Math.max(1, Math.round(w * ratio)), height: Math.max(1, Math.round(h * ratio))}
    cut = true
    schedule()
    return {...size}
  }
  function schedule() {
    if (info && (active || resolveReady) && !closed && !recovering && !busy && raf === undefined)
      raf = requestAnimationFrame(draw)
  }
  function draw(now) {
    raf = undefined
    if ((!active && !resolveReady) || closed || recovering) return
    try {
      const elapsed = previous === undefined ? 0 : Math.min(.24, (now - previous) / 1000)
      previous = now
      const frame = options.frame?.({now, elapsed, ...size}) ?? {}
      busy = true
      worker.postMessage({
        op: 'frame', ...size, scale, speed: active ? speed : 0, elapsed, sequence: ++sequence,
        camera: frame.camera ?? options.camera, input: frame.input, pulse: frame.pulse,
        clip: frame.clip ?? options.clip,
        interface: frame.interface, reducedMotion: options.reducedMotion, cut: cut || frame.cut,
        menu: frame.time !== undefined, time: frame.time
      })
      cut = false
    } catch (e) { fail(e) }
  }
  // Asked for before a recovery and answered after it. The newest request is
  // still under way then.
  const stale = data => data.sequence !== undefined && data.sequence !== sequence
  async function request(op, data) {
    // Keep frame callback writes ahead of that frame's draw in the worker queue.
    if (resolveReady) await ready
    if (closed) throw closed
    if (info.embed !== 1) throw new Error('This runtime does not support embedding controls')
    const id = ++nextRequest
    return new Promise((resolve, reject) => {
      worker.postMessage({op, id, ...data})
      pending.set(id, {resolve, reject})
    })
  }
  function receive({data}) {
    if (closed) return
    if (resolveReady && options.timeout === undefined && (data.type === 'load' || data.type === 'ready'))
      allow(data.slow ? compiling : waiting)
    switch (data.type) {
      case 'canvas':
        renew().catch(fail)
        return
      case 'video':
        videoBridge.handle(data)
        return
      case 'acoustics':
        if (data.snapshot) {
          options.audio?.applyAcousticsSnapshot?.(data.snapshot)
          options.onAcoustics?.(data.snapshot)
        }
        break
      case 'ready':
        shown?.show()
        if (waitDetail && data.embed !== 1) return fail('Runtime cannot report detail readiness')
        info = data
        break
      case 'skip':
        busy = busy && stale(data)
        break
      case 'frame':
        busy = busy && stale(data)
        if (resolveReady && (!waitDetail || data.detail)) {
          const failedDetail = Array.isArray(data.failedDetail) ? data.failedDetail : []
          if (waitDetail && strictDetail && failedDetail.length > 0) {
            return fail('Detail readiness failed: ' + failedDetail.map(item => item.name || item.url || String(item.id)).join(', '))
          }
          clearTimeout(timeout)
          resolveReady({
            build, device: info.device, quality, frame: data.frame, tick: data.tick,
            ...(failedDetail.length ? {failedDetail} : {})
          })
          resolveReady = null
        }
        break
      case 'recovering':
        recovering = true
        busy = false
        previous = undefined
        options.onDeviceLost?.(data)
        break
      case 'recovered':
        shown?.show()
        recovering = false
        quality = data.quality
        resize(manual?.width, manual?.height)
        pending.get(data.id)?.resolve(quality)
        pending.delete(data.id)
        break
      case 'embedResult': {
        const job = pending.get(data.id)
        pending.delete(data.id)
        if (data.error !== undefined) job?.reject(new Error(data.error))
        else job?.resolve(data.value)
        return
      }
      case 'error': return fail(data.reason)
    }
    schedule()
    options.onEvent?.(data)
  }
  // The canvas is lost with its device. This module can be served from another
  // place than the player, so what replaces it comes from there.
  async function renew() {
    const {ShownCanvas} = await import(support)
    if (closed) return
    shown ??= new ShownCanvas(canvas)
    const surface = shown.renew()
    worker.postMessage({op: 'canvas', canvas: surface}, [surface])
  }
  async function start() {
    if (!canvas.transferControlToOffscreen) throw new Error('OffscreenCanvas unavailable')
    const location = await playerLocation(options.url, abort.signal)
    if (closed) return
    build = location.build
    support = new URL('support.mjs', location.worker).href
    videoModuleUrl = new URL('video.mjs', location.worker).href
    worker = new Worker(location.worker, {type: 'module', name: 'Psycho Engine'})
    worker.onmessage = receive
    worker.onerror = e => fail(e.message || 'Game worker failed')
    worker.onmessageerror = () => fail('Unreadable game worker message')
    if (!options.canvas) {
      Object.assign(canvas.style, {display: 'block', width: '100%', height: '100%'})
      container.append(canvas)
    }
    if (!manual) resize()
    observer = new ResizeObserver(() => { if (!closed && !manual) resize() })
    observer.observe(container)
    const surface = canvas.transferControlToOffscreen()
    worker.postMessage({op: 'init', build, world: location.world, canvas: surface, renews: true, quality, ...size, scale, keep: options.keep}, [surface])
  }

  start().catch(fail)
  return {
    canvas, ready, resize,
    get quality() { return quality },
    async setQuality(value) { return request('quality', {quality: profile(value)}) },
    async retryDetail() { return request('retryDetail', {}) },
    setSpeed(value) {
      if (closed) throw closed
      speed = playbackSpeed(value)
      previous = undefined
    },
    setActive(value) {
      if (closed) throw closed
      active = Boolean(value)
      previous = undefined
      schedule()
    },
    destroy: () => destroy(),
    ...controls((method, args) => request('embed', {method, args}))
  }
}
