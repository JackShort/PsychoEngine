// Browser <video> / WebCodecs -> WebGPU importExternalTexture runtime video manager.
// Zero third-party dependencies, zero FFmpeg bloat. Synchronizes pre-rendered cutscenes
// and in-world/UI runtime videos to deterministic simulation ticks and cleanly closes
// every WebCodecs VideoFrame to prevent GPU handle leaks.

const NS_PER_SEC = 1_000_000_000n
const US_PER_SEC = 1_000_000

/**
 * Deterministic integer tick -> presentation timestamp in nanoseconds.
 * Matches `world.CutscenePlaybackState.target_pts_ns` and native Dawn C ABI.
 */
export function tickToPtsNs(tick, tickRateHz = 60) {
  const safeTick = Math.max(0, Math.trunc(Number(tick) || 0))
  const safeRate = Math.max(1, Math.trunc(Number(tickRateHz) || 60))
  return (BigInt(safeTick) * NS_PER_SEC) / BigInt(safeRate)
}

/**
 * Deterministic tick -> seconds for HTMLVideoElement / WebCodecs timestamp sync.
 */
export function tickToPtsSeconds(tick, tickRateHz = 60) {
  const safeTick = Math.max(0, Math.trunc(Number(tick) || 0))
  const safeRate = Math.max(1, Math.trunc(Number(tickRateHz) || 60))
  return safeTick / safeRate
}

/**
 * Computes aspect-preserving normalized [x0, y0, width, height] letterbox/pillarbox
 * rectangle inside the destination viewport.
 */
export function computeLetterboxRect(videoWidth, videoHeight, targetWidth, targetHeight) {
  if (!(videoWidth > 0 && videoHeight > 0 && targetWidth > 0 && targetHeight > 0)) {
    return [0, 0, 1, 1]
  }
  const videoAspect = videoWidth / videoHeight
  const targetAspect = targetWidth / targetHeight
  if (Math.abs(videoAspect - targetAspect) < 1e-4) {
    return [0, 0, 1, 1]
  }
  if (targetAspect > videoAspect) {
    const w = videoAspect / targetAspect
    return [(1 - w) * 0.5, 0, w, 1]
  }
  const h = targetAspect / videoAspect
  return [0, (1 - h) * 0.5, 1, h]
}

function safeCloseFrame(frame) {
  if (frame && typeof frame.close === 'function') {
    try {
      frame.close()
    } catch {
      // Already closed.
    }
  }
}

export class VideoSurfaceManager {
  /**
   * @param {{ defaultDriftToleranceSec?: number, maxQueuedFrames?: number }} [options]
   */
  constructor(options = {}) {
    this._entries = new Map()
    this._defaultDriftToleranceSec =
      typeof options.defaultDriftToleranceSec === 'number' && options.defaultDriftToleranceSec > 0
        ? options.defaultDriftToleranceSec
        : 0.045
    this._maxQueuedFrames =
      typeof options.maxQueuedFrames === 'number' && options.maxQueuedFrames >= 2
        ? Math.trunc(options.maxQueuedFrames)
        : 8
  }

  get size() {
    return this._entries.size
  }

  has(id) {
    return this._entries.has(id)
  }

  ids() {
    return Array.from(this._entries.keys())
  }

  /**
   * Synchronizes every registered video surface to the deterministic cutscene tick.
   */
  syncAllToTick(tick, tickRateHz = 60, paused = false, skipped = false) {
    const results = []
    for (const id of this._entries.keys()) {
      const r = this.syncToTick(id, tick, tickRateHz, paused, skipped)
      if (r) results.push({ id, ...r })
    }
    return results
  }

  /**
   * Registers an HTMLVideoElement source (URL string or pre-created video element)
   * usable for zero-copy `device.importExternalTexture({ source })` or 2D texture copies.
   *
   * @param {string} id
   * @param {string | HTMLVideoElement} urlOrElement
   * @param {{
   *   targetMode?: 'fullscreen' | 'ui_panel' | 'world_surface',
   *   widgetId?: string,
   *   entityId?: string,
   *   materialSlot?: number,
   *   loop?: boolean,
   *   muted?: boolean,
   *   volume?: number,
   *   startTick?: number,
   *   driftToleranceSec?: number,
   *   crossOrigin?: string,
   * }} [options]
   */
  openVideoElement(id, urlOrElement, options = {}) {
    this.close(id)
    let video = null
    let ownedElement = false
    if (typeof urlOrElement === 'string') {
      if (typeof document === 'undefined' || typeof document.createElement !== 'function') {
        throw new Error('VideoSurfaceManager.openVideoElement(url) requires DOM document.createElement')
      }
      video = document.createElement('video')
      video.crossOrigin = options.crossOrigin ?? 'anonymous'
      video.playsInline = true
      video.preload = 'auto'
      video.loop = Boolean(options.loop)
      video.muted = Boolean(options.muted)
      if (typeof options.volume === 'number') {
        video.volume = Math.min(1, Math.max(0, options.volume))
      }
      video.src = urlOrElement
      ownedElement = true
    } else if (urlOrElement && typeof urlOrElement === 'object') {
      video = urlOrElement
      if ('playsInline' in video) video.playsInline = true
      if (options.loop !== undefined) video.loop = Boolean(options.loop)
      if (options.muted !== undefined) video.muted = Boolean(options.muted)
      if (typeof options.volume === 'number') {
        video.volume = Math.min(1, Math.max(0, options.volume))
      }
    } else {
      throw new Error('VideoSurfaceManager.openVideoElement requires a URL or video element')
    }

    const entry = {
      id,
      kind: 'video',
      video,
      ownedElement,
      decoder: null,
      activeFrame: null,
      pendingFrames: [],
      closedFrames: 0,
      targetMode: options.targetMode ?? 'fullscreen',
      widgetId: options.widgetId ?? '',
      entityId: options.entityId ?? '',
      materialSlot: options.materialSlot ?? 0,
      targetTextureId: options.targetTextureId ?? 0,
      loop: Boolean(options.loop),
      startTick: Math.max(0, Math.trunc(Number(options.startTick) || 0)),
      driftToleranceSec: options.driftToleranceSec ?? this._defaultDriftToleranceSec,
      autoplayMuted: Boolean(video.muted),
      paused: true,
      skipped: false,
      ended: false,
      lastTick: 0,
      lastPtsNs: 0n,
      externalImports: 0,
      textureCopies: 0,
      lastError: null,
    }
    this._entries.set(id, entry)
    return entry
  }

  /**
   * Opens a hardware-accelerated WebCodecs `VideoDecoder` pipeline producing `VideoFrame`s
   * for zero-copy `device.importExternalTexture({ source: frame })` or 2D texture uploads.
   *
   * @param {string} id
   * @param {VideoDecoderConfig} config
   * @param {{
   *   targetMode?: 'fullscreen' | 'ui_panel' | 'world_surface',
   *   widgetId?: string,
   *   entityId?: string,
   *   materialSlot?: number,
   *   loop?: boolean,
   *   startTick?: number,
   *   maxQueuedFrames?: number,
   *   VideoDecoderCtor?: typeof VideoDecoder,
   * }} [options]
   */
  openWebCodecs(id, config, options = {}) {
    this.close(id)
    const DecoderCtor = options.VideoDecoderCtor ?? globalThis.VideoDecoder
    if (typeof DecoderCtor !== 'function') {
      throw new Error('WebCodecs VideoDecoder is not available in this environment')
    }

    const maxQueued =
      typeof options.maxQueuedFrames === 'number' && options.maxQueuedFrames >= 2
        ? Math.trunc(options.maxQueuedFrames)
        : this._maxQueuedFrames

    const entry = {
      id,
      kind: 'webcodecs',
      video: null,
      ownedElement: false,
      decoder: null,
      activeFrame: null,
      pendingFrames: [],
      maxQueuedFrames: maxQueued,
      closedFrames: 0,
      targetMode: options.targetMode ?? 'fullscreen',
      widgetId: options.widgetId ?? '',
      entityId: options.entityId ?? '',
      materialSlot: options.materialSlot ?? 0,
      targetTextureId: options.targetTextureId ?? 0,
      loop: Boolean(options.loop),
      startTick: Math.max(0, Math.trunc(Number(options.startTick) || 0)),
      driftToleranceSec: this._defaultDriftToleranceSec,
      autoplayMuted: true,
      paused: false,
      skipped: false,
      ended: false,
      lastTick: 0,
      lastPtsNs: 0n,
      externalImports: 0,
      textureCopies: 0,
      lastError: null,
    }

    const decoder = new DecoderCtor({
      output: (frame) => {
        if (!this._entries.has(id) || entry.skipped) {
          safeCloseFrame(frame)
          entry.closedFrames += 1
          return
        }
        this._pushWebCodecsFrame(entry, frame)
      },
      error: (err) => {
        entry.lastError = err instanceof Error ? err.message : String(err)
      },
    })

    decoder.configure({
      hardwareAcceleration: 'prefer-hardware',
      ...config,
    })
    entry.decoder = decoder
    this._entries.set(id, entry)
    return entry
  }

  /**
   * Feeds an `EncodedVideoChunk` into a WebCodecs decoder entry.
   */
  decodeChunk(id, chunk) {
    const entry = this._entries.get(id)
    if (!entry || entry.kind !== 'webcodecs' || !entry.decoder) return false
    if (entry.decoder.state === 'closed') return false
    entry.decoder.decode(chunk)
    return true
  }

  /**
   * Directly ingests an externally created `VideoFrame` (useful for tests or demuxer workers).
   * Takes ownership and guarantees `.close()` on replacement, eviction, or teardown.
   */
  ingestVideoFrame(id, frame) {
    const entry = this._entries.get(id)
    if (!entry || entry.kind !== 'webcodecs') {
      safeCloseFrame(frame)
      return false
    }
    this._pushWebCodecsFrame(entry, frame)
    return true
  }

  _pushWebCodecsFrame(entry, frame) {
    const queue = entry.pendingFrames
    const ts = Number(frame?.timestamp ?? 0)
    // Keep queue sorted ascending by timestamp (microseconds).
    let insertAt = queue.length
    while (insertAt > 0 && Number(queue[insertAt - 1]?.timestamp ?? 0) > ts) {
      insertAt -= 1
    }
    queue.splice(insertAt, 0, frame)
    // Bound queue size strictly so GPU VideoFrame handles never accumulate unboundedly.
    while (queue.length > entry.maxQueuedFrames) {
      const dropped = queue.shift()
      safeCloseFrame(dropped)
      entry.closedFrames += 1
    }
    if (!entry.activeFrame && queue.length > 0) {
      entry.activeFrame = queue.shift()
    }
  }

  async _tryPlayVideo(entry) {
    const video = entry.video
    if (!video || typeof video.play !== 'function') return
    try {
      const res = video.play()
      if (res && typeof res.then === 'function') {
        await res
      }
    } catch (err) {
      const name = err && typeof err === 'object' ? err.name : ''
      if (name === 'NotAllowedError' || !video.muted) {
        // Browser autoplay policy blocked unmuted playback: fall back cleanly to muted playback.
        video.muted = true
        entry.autoplayMuted = true
        try {
          const retry = video.play()
          if (retry && typeof retry.then === 'function') {
            await retry
          }
        } catch (retryErr) {
          entry.lastError = retryErr instanceof Error ? retryErr.message : String(retryErr)
        }
      } else {
        entry.lastError = err instanceof Error ? err.message : String(err)
      }
    }
  }

  /**
   * Synchronizes playback to the deterministic simulation cutscene tick.
   * Handles pause, skip-voting cut-to-end, rollback/scrub seeking, and drift clamping.
   *
   * @param {string} id
   * @param {number} tick
   * @param {number} [tickRateHz=60]
   * @param {boolean} [paused=false]
   * @param {boolean} [skipped=false]
   */
  syncToTick(id, tick, tickRateHz = 60, paused = false, skipped = false) {
    const entry = this._entries.get(id)
    if (!entry) return null

    const relTick = Math.max(0, Math.trunc(Number(tick) || 0) - entry.startTick)
    const rate = Math.max(1, Math.trunc(Number(tickRateHz) || 60))
    const targetSec = tickToPtsSeconds(relTick, rate)
    const targetNs = tickToPtsNs(relTick, rate)

    entry.lastTick = relTick
    entry.lastPtsNs = targetNs
    entry.paused = Boolean(paused)
    entry.skipped = Boolean(skipped)

    if (entry.kind === 'video') {
      const video = entry.video
      const duration = Number(video.duration)
      const hasFiniteDur = Number.isFinite(duration) && duration > 0

      if (entry.skipped) {
        if (typeof video.pause === 'function') video.pause()
        if (hasFiniteDur) {
          video.currentTime = duration
        }
        entry.ended = true
        return { ptsNs: targetNs, ptsSec: hasFiniteDur ? duration : targetSec, ended: true }
      }

      let clampedSec = targetSec
      if (hasFiniteDur) {
        if (entry.loop) {
          clampedSec = targetSec % duration
          entry.ended = false
        } else if (targetSec >= duration) {
          clampedSec = duration
          entry.ended = true
        } else {
          entry.ended = false
        }
      }

      const cur = Number(video.currentTime) || 0
      const drift = Math.abs(cur - clampedSec)
      if (entry.paused || entry.ended) {
        if (typeof video.pause === 'function' && !video.paused) {
          video.pause()
        }
        if (drift > 0.004) {
          video.currentTime = clampedSec
        }
      } else {
        if (drift > entry.driftToleranceSec) {
          video.currentTime = clampedSec
        }
        if (video.paused) {
          void this._tryPlayVideo(entry)
        }
      }

      return { ptsNs: targetNs, ptsSec: clampedSec, ended: entry.ended }
    }

    // WebCodecs path: select the latest decoded VideoFrame whose timestamp <= targetUs.
    if (entry.skipped) {
      if (entry.activeFrame) {
        safeCloseFrame(entry.activeFrame)
        entry.activeFrame = null
        entry.closedFrames += 1
      }
      while (entry.pendingFrames.length > 0) {
        safeCloseFrame(entry.pendingFrames.shift())
        entry.closedFrames += 1
      }
      entry.ended = true
      return { ptsNs: targetNs, ptsSec: targetSec, ended: true }
    }

    const targetUs = targetSec * US_PER_SEC
    while (
      entry.pendingFrames.length > 0 &&
      Number(entry.pendingFrames[0]?.timestamp ?? 0) <= targetUs + 1500
    ) {
      const next = entry.pendingFrames.shift()
      if (entry.activeFrame) {
        safeCloseFrame(entry.activeFrame)
        entry.closedFrames += 1
      }
      entry.activeFrame = next
    }
    return { ptsNs: targetNs, ptsSec: targetSec, ended: entry.ended }
  }

  /**
   * Acquires a zero-copy `GPUExternalTexture` via `device.importExternalTexture`
   * for fullscreen/custom video shader bindings. Valid for the current JS microtask/frame.
   */
  acquireExternalTexture(id, device) {
    const entry = this._entries.get(id)
    if (!entry || !device || typeof device.importExternalTexture !== 'function') return null

    if (entry.kind === 'video') {
      const video = entry.video
      if (!video || (typeof video.readyState === 'number' && video.readyState < 2)) {
        return null
      }
      const ext = device.importExternalTexture({ source: video })
      entry.externalImports += 1
      return ext
    }

    if (entry.kind === 'webcodecs') {
      if (!entry.activeFrame) return null
      const ext = device.importExternalTexture({ source: entry.activeFrame })
      entry.externalImports += 1
      return ext
    }
    return null
  }

  /**
   * Copies the active `<video>` or `VideoFrame` into a regular WebGPU 2D `GPUTexture`
   * (`queue.copyExternalImageToTexture`) for standard UI quad atlases or in-world PBR
   * albedo/emissive material texture slots that bind `texture_2d<f32>`.
   */
  copyToTexture2D(id, device, targetTexture, options = {}) {
    const entry = this._entries.get(id)
    if (!entry || !device || !device.queue || typeof device.queue.copyExternalImageToTexture !== 'function') {
      return false
    }
    if (!targetTexture) return false

    let source = null
    let srcW = 0
    let srcH = 0
    if (entry.kind === 'video') {
      const video = entry.video
      if (!video || (typeof video.readyState === 'number' && video.readyState < 2)) {
        return false
      }
      source = video
      srcW = Number(video.videoWidth) || Number(targetTexture.width) || 0
      srcH = Number(video.videoHeight) || Number(targetTexture.height) || 0
    } else if (entry.kind === 'webcodecs') {
      const frame = entry.activeFrame
      if (!frame) return false
      source = frame
      srcW = Number(frame.displayWidth ?? frame.codedWidth) || Number(targetTexture.width) || 0
      srcH = Number(frame.displayHeight ?? frame.codedHeight) || Number(targetTexture.height) || 0
    }
    if (!source || srcW <= 0 || srcH <= 0) return false

    const copyW = Math.min(srcW, Number(targetTexture.width) || srcW)
    const copyH = Math.min(srcH, Number(targetTexture.height) || srcH)
    device.queue.copyExternalImageToTexture(
      { source, flipY: Boolean(options.flipY) },
      { texture: targetTexture, premultipliedAlpha: Boolean(options.premultipliedAlpha) },
      [copyW, copyH],
    )
    entry.textureCopies += 1
    return true
  }

  /**
   * Returns current dimensions and deterministic sync telemetry for a surface.
   */
  getStats(id) {
    const entry = this._entries.get(id)
    if (!entry) return null
    let width = 0
    let height = 0
    if (entry.kind === 'video' && entry.video) {
      width = Number(entry.video.videoWidth) || 0
      height = Number(entry.video.videoHeight) || 0
    } else if (entry.kind === 'webcodecs' && entry.activeFrame) {
      width = Number(entry.activeFrame.displayWidth ?? entry.activeFrame.codedWidth) || 0
      height = Number(entry.activeFrame.displayHeight ?? entry.activeFrame.codedHeight) || 0
    }
    return {
      id: entry.id,
      kind: entry.kind,
      targetMode: entry.targetMode,
      widgetId: entry.widgetId,
      entityId: entry.entityId,
      materialSlot: entry.materialSlot,
      targetTextureId: entry.targetTextureId ?? 0,
      width,
      height,
      lastTick: entry.lastTick,
      lastPtsNs: entry.lastPtsNs,
      paused: entry.paused,
      skipped: entry.skipped,
      ended: entry.ended,
      autoplayMuted: entry.autoplayMuted,
      externalImports: entry.externalImports,
      textureCopies: entry.textureCopies,
      queuedFrames: entry.pendingFrames.length,
      hasActiveFrame: entry.activeFrame !== null,
      closedFrames: entry.closedFrames,
      lastError: entry.lastError,
    }
  }

  /**
   * Releases a single video surface, guaranteeing every WebCodecs `VideoFrame`
   * is closed and every owned `<video>` element detaches cleanly.
   */
  close(id) {
    const entry = this._entries.get(id)
    if (!entry) return false
    this._entries.delete(id)

    if (entry.activeFrame) {
      safeCloseFrame(entry.activeFrame)
      entry.activeFrame = null
      entry.closedFrames += 1
    }
    while (entry.pendingFrames.length > 0) {
      safeCloseFrame(entry.pendingFrames.shift())
      entry.closedFrames += 1
    }
    if (entry.decoder && typeof entry.decoder.close === 'function') {
      try {
        if (entry.decoder.state !== 'closed') {
          entry.decoder.close()
        }
      } catch {
        // Ignore already-closed decoder.
      }
      entry.decoder = null
    }
    if (entry.video) {
      if (typeof entry.video.pause === 'function') {
        try {
          entry.video.pause()
        } catch {
          // Ignore pause errors on detached elements.
        }
      }
      if (entry.ownedElement) {
        try {
          entry.video.removeAttribute?.('src')
          entry.video.load?.()
        } catch {
          // Ignore teardown errors.
        }
      }
      entry.video = null
    }
    return true
  }

  /**
   * Disposes all active video surfaces with zero leaked GPU VideoFrames.
   */
  dispose() {
    for (const id of Array.from(this._entries.keys())) {
      this.close(id)
    }
  }
}

export default VideoSurfaceManager
