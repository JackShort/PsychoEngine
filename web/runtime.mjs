// One local player per worker. No socket or authoring transport.
let Renderer, PlanarRenderer, pipelineBatch, compileLater, completing=null
let fixedProducts=true
let videoSurfaces = null
let videoSurfacesPromise = null
const autoVideoTracks = new Map()
let videoPaused = false
let videoSkipped = false
let videoTickRateHz = 60
let enhancedInputHandle = 0n
let lastEnhancedInput = null
let speakerHandle = 0n
let lastAcousticsJson = ''
const utf8Enc = new TextEncoder()

class BridgedVideoStore {
  constructor() { this._entries = new Map() }
  get size() { return this._entries.size }
  has(id) { return this._entries.has(id) }
  ids() { return Array.from(this._entries.keys()) }
  register(id, meta = {}) {
    const prev = this._entries.get(id)
    if (prev) {
      if (meta.targetMode !== undefined) prev.targetMode = meta.targetMode
      if (meta.targetTextureId !== undefined) prev.targetTextureId = meta.targetTextureId >>> 0
      if (meta.widgetId !== undefined) prev.widgetId = meta.widgetId
      if (meta.entityId !== undefined) prev.entityId = meta.entityId
      if (meta.materialSlot !== undefined) prev.materialSlot = meta.materialSlot >>> 0
      if (meta.width > 0) prev.width = meta.width
      if (meta.height > 0) prev.height = meta.height
      if (meta.skipped !== undefined) prev.skipped = Boolean(meta.skipped)
      return prev
    }
    const entry = {
      id,
      kind: 'webcodecs',
      activeFrame: null,
      dirty: false,
      targetMode: meta.targetMode || 'fullscreen',
      targetTextureId: (meta.targetTextureId || 0) >>> 0,
      widgetId: meta.widgetId || '',
      entityId: meta.entityId || '',
      materialSlot: (meta.materialSlot || 0) >>> 0,
      width: meta.width || 0,
      height: meta.height || 0,
      ptsNs: 0n,
      skipped: Boolean(meta.skipped),
    }
    this._entries.set(id, entry)
    return entry
  }
  ingestFrame(id, frame, width = 0, height = 0, ptsNs = 0) {
    const entry = this._entries.get(id)
    if (!entry) {
      if (frame && typeof frame.close === 'function') { try { frame.close() } catch {} }
      return false
    }
    if (entry.activeFrame && entry.activeFrame !== frame && typeof entry.activeFrame.close === 'function') {
      try { entry.activeFrame.close() } catch {}
    }
    entry.activeFrame = frame
    entry.dirty = true
    if (width > 0) entry.width = width
    if (height > 0) entry.height = height
    entry.ptsNs = BigInt(Math.max(0, Math.trunc(Number(ptsNs) || 0)))
    return true
  }
  getStats(id) {
    const e = this._entries.get(id)
    if (!e) return null
    const f = e.activeFrame
    const w = Number(f?.displayWidth ?? f?.codedWidth ?? f?.width) || e.width || 0
    const h = Number(f?.displayHeight ?? f?.codedHeight ?? f?.height) || e.height || 0
    return {
      id: e.id,
      kind: e.kind,
      targetMode: e.targetMode,
      widgetId: e.widgetId,
      entityId: e.entityId,
      materialSlot: e.materialSlot,
      targetTextureId: e.targetTextureId,
      width: w,
      height: h,
      skipped: e.skipped,
      hasActiveFrame: f !== null,
      dirty: e.dirty,
      lastPtsNs: e.ptsNs,
    }
  }
  acquireExternalTexture(id, device) {
    const e = this._entries.get(id)
    if (!e || !e.activeFrame || !device || typeof device.importExternalTexture !== 'function') return null
    if (typeof ImageBitmap !== 'undefined' && e.activeFrame instanceof ImageBitmap) return null
    try { return device.importExternalTexture({ source: e.activeFrame }) } catch { return null }
  }
  copyToTexture2D(id, device, targetTexture, options = {}) {
    const e = this._entries.get(id)
    const src = e?.activeFrame
    if (!src || !targetTexture || !device?.queue || typeof device.queue.copyExternalImageToTexture !== 'function') return false
    const srcW = Number(src.displayWidth ?? src.codedWidth ?? src.width) || Number(targetTexture.width) || 0
    const srcH = Number(src.displayHeight ?? src.codedHeight ?? src.height) || Number(targetTexture.height) || 0
    if (srcW <= 0 || srcH <= 0) return false
    const copyW = Math.min(srcW, Number(targetTexture.width) || srcW)
    const copyH = Math.min(srcH, Number(targetTexture.height) || srcH)
    device.queue.copyExternalImageToTexture(
      { source: src, flipY: Boolean(options.flipY) },
      { texture: targetTexture, premultipliedAlpha: Boolean(options.premultipliedAlpha) },
      [copyW, copyH],
    )
    e.dirty = false
    return true
  }
  takeTransferableFrame(id) {
    const e = this._entries.get(id)
    const f = e?.activeFrame
    if (!f) return null
    const w = Number(f.displayWidth ?? f.codedWidth ?? f.width) || e.width || 0
    const h = Number(f.displayHeight ?? f.codedHeight ?? f.height) || e.height || 0
    if (typeof f.clone === 'function') {
      e.dirty = false
      return { source: f.clone(), transfer: true, owned: true, width: w, height: h }
    }
    e.activeFrame = null
    e.dirty = false
    const isTransferable = (typeof ImageBitmap !== 'undefined' && f instanceof ImageBitmap) ||
      (typeof VideoFrame !== 'undefined' && f instanceof VideoFrame)
    return { source: f, transfer: isTransferable, owned: true, width: w, height: h }
  }
  close(id) {
    const e = this._entries.get(id)
    if (!e) return false
    this._entries.delete(id)
    if (e.activeFrame && typeof e.activeFrame.close === 'function') {
      try { e.activeFrame.close() } catch {}
    }
    e.activeFrame = null
    return true
  }
  dispose() {
    for (const id of Array.from(this._entries.keys())) this.close(id)
  }
}

const bridgedVideos = new BridgedVideoStore()

async function ensureVideoSurfaces() {
  if (videoSurfaces) return videoSurfaces
  videoSurfacesPromise ??= import(new URL('./video.mjs', import.meta.url).href)
    .then((mod) => {
      if (mod?.VideoSurfaceManager) videoSurfaces = new mod.VideoSurfaceManager()
      return videoSurfaces
    })
    .catch(() => null)
  return videoSurfacesPromise
}

function wasmExports() {
  return wasm?.exports ?? wasm ?? null
}

function withWasmBytes(ex, value, fn) {
  const bytes = typeof value === 'string' ? utf8Enc.encode(value) : value
  if (!bytes || bytes.byteLength === 0) return fn(0, 0)
  if (typeof ex?.blood_alloc !== 'function' || typeof ex?.blood_free !== 'function' || !ex?.memory) {
    return fn(0, 0)
  }
  const len = bytes.byteLength
  const ptr = ex.blood_alloc(len, 16) >>> 0
  if (!ptr) return fn(0, 0)
  try {
    new Uint8Array(ex.memory.buffer, ptr, len).set(bytes)
    return fn(ptr, len)
  } finally {
    ex.blood_free(ptr, len)
  }
}

function readWasmOutString(ex, fnName, readOutName, handle, initCap = 2048) {
  if (!ex || typeof ex[fnName] !== 'function' || !handle) return null
  if (typeof ex.blood_alloc !== 'function' || typeof ex.blood_free !== 'function' || !ex.memory) return null
  const slot = ex.blood_alloc(initCap, 16) >>> 0
  if (!slot) return null
  try {
    const need = Number(ex[fnName](handle, slot, initCap)) >>> 0
    if (need === 0) return ''
    if (need <= initCap) {
      return text(new Uint8Array(ex.memory.buffer, slot, need))
    }
    if (readOutName && typeof ex[readOutName] === 'function') {
      const big = ex.blood_alloc(need, 16) >>> 0
      if (!big) return null
      try {
        const got = Number(ex[readOutName](handle, big, need)) >>> 0
        return text(new Uint8Array(ex.memory.buffer, big, Math.min(got, need)))
      } finally {
        ex.blood_free(big, need)
      }
    }
    return null
  } finally {
    ex.blood_free(slot, initCap)
  }
}

function disposeAutoVideos() {
  const ex = wasmExports()
  const gpuHandle = renderer?._handle ?? 0n
  let hadBridged = false
  for (const [trackId, meta] of Array.from(autoVideoTracks.entries())) {
    videoSurfaces?.close(trackId)
    bridgedVideos.close(trackId)
    if (!meta.domOpened) hadBridged = true
    if (ex && typeof ex.pe_gpu_video_unregister === 'function' && gpuHandle) {
      try {
        withWasmBytes(ex, trackId, (p, n) => ex.pe_gpu_video_unregister(gpuHandle, p, n))
      } catch {}
    }
    autoVideoTracks.delete(trackId)
  }
  bridgedVideos.dispose()
  if (hadBridged) {
    send('video', { action: 'dispose' })
  }
}

function presentVideoManagerTargets(mgr, { onlyTextures = false, onlyFullscreen = false, onlyIds = null } = {}) {
  if (!mgr || mgr.size === 0 || !renderer) return 0
  const exec = renderer._driver?.executor ?? renderer._driver
  if (!exec) return 0
  let count = 0
  for (const id of mgr.ids()) {
    if (onlyIds && !onlyIds.has(id)) continue
    const st = mgr.getStats(id)
    if (!st || st.skipped) continue
    if (st.targetTextureId) {
      if (onlyFullscreen) continue
      const meta = autoVideoTracks.get(id)
      if (meta && !meta.gpuCreated) continue
      if (exec.copyVideoToTextureId?.(mgr, id, st.targetTextureId)) count++
    } else if (st.targetMode === 'fullscreen') {
      if (onlyTextures) continue
      if (exec.presentExternalVideo?.(mgr, id, { clear: true })) count++
    }
  }
  return count
}

function syncArcadeVideosBeforeDraw(pictureTick, data = {}) {
  const ex = wasmExports()
  const gameHandle = g?._handle ?? 0n
  const gpuHandle = renderer?._handle ?? 0n
  if (ex && typeof ex.pe_game_active_videos_json === 'function' && gameHandle) {
    const raw = readWasmOutString(ex, 'pe_game_active_videos_json', 'pe_game_read_out', gameHandle, 2048)
    let activeList = []
    if (raw && raw !== '[]') {
      try {
        const parsed = JSON.parse(raw)
        if (Array.isArray(parsed)) activeList = parsed
      } catch {}
    }
    const seenIds = new Set()
    for (const tr of activeList) {
      if (!tr || !tr.trackId) continue
      const trackId = String(tr.trackId)
      seenIds.add(trackId)
      const tickRate = Number(tr.tickRateHz) || Number(data.videoTickRateHz) || videoTickRateHz
      const paused = Boolean(tr.paused || data.videoPaused || videoPaused)
      const skipped = Boolean(tr.skipped || data.videoSkipped || videoSkipped)
      const ptsNs = Math.max(0, Math.trunc(Number(tr.ptsNs) || 0))
      let meta = autoVideoTracks.get(trackId)
      if (!meta) {
        let targetTextureId = 0
        if (typeof ex.pe_gpu_video_register === 'function' && gpuHandle) {
          const targetKind = Number(tr.targetKind) || (tr.targetMode === 'ui_panel' ? 1 : tr.targetMode === 'world_surface' ? 2 : 0)
          const targetId = tr.targetMode === 'ui_panel' ? String(tr.widgetId || '') : tr.targetMode === 'world_surface' ? String(tr.entityId || '') : ''
          try {
            targetTextureId = withWasmBytes(ex, trackId, (tp, tl) =>
              withWasmBytes(ex, targetId, (dp, dl) =>
                ex.pe_gpu_video_register(
                  gpuHandle, tp, tl,
                  Math.max(1, Number(tr.width) || 1920) >>> 0,
                  Math.max(1, Number(tr.height) || 1080) >>> 0,
                  targetKind >>> 0, dp, dl,
                  (Number(tr.materialSlot) || 0) >>> 0,
                  tr.letterbox === false ? 0 : 1,
                ) >>> 0
              )
            )
          } catch {}
        }
        let resolvedUrl = String(tr.assetPath || '')
        if (resolvedUrl && !/^[a-z]+:/i.test(resolvedUrl)) {
          try {
            resolvedUrl = new URL(levelPrefix + resolvedUrl, import.meta.url).href
          } catch {}
        }
        const openOpts = {
          targetMode: tr.targetMode || 'fullscreen',
          widgetId: tr.widgetId || '',
          entityId: tr.entityId || '',
          materialSlot: Number(tr.materialSlot) || 0,
          targetTextureId,
          loop: Boolean(tr.looping),
          startTick: Number(tr.startTick) || 0,
        }
        let domOpened = false
        if (resolvedUrl && videoSurfaces && typeof document !== 'undefined' && typeof document.createElement === 'function') {
          try {
            videoSurfaces.openVideoElement(trackId, resolvedUrl, openOpts)
            domOpened = true
          } catch {}
        }
        if (!domOpened) {
          bridgedVideos.register(trackId, {
            ...openOpts,
            width: Number(tr.width) || 1920,
            height: Number(tr.height) || 1080,
            skipped,
          })
          send('video', {
            action: 'autoOpen',
            trackId,
            url: resolvedUrl,
            width: Number(tr.width) || 1920,
            height: Number(tr.height) || 1080,
            tickRateHz: tickRate,
            ...openOpts,
          })
        }
        meta = {
          targetTextureId,
          domOpened,
          gpuCreated: targetTextureId === 0,
          hasFrame: false,
          lastSyncTick: -1,
          lastPaused: paused,
          lastSkipped: skipped,
        }
        autoVideoTracks.set(trackId, meta)
      }
      if (meta.domOpened && videoSurfaces?.has(trackId)) {
        videoSurfaces.syncToTick(trackId, pictureTick, tickRate, paused, skipped)
      } else {
        bridgedVideos.register(trackId, { targetTextureId: meta.targetTextureId, skipped })
        const needsSync = !meta.hasFrame || meta.lastSyncTick !== pictureTick ||
          meta.lastPaused !== paused || meta.lastSkipped !== skipped
        if (needsSync) {
          meta.lastSyncTick = pictureTick
          meta.lastPaused = paused
          meta.lastSkipped = skipped
          send('video', {
            action: 'sync',
            trackId,
            tick: pictureTick,
            tickRateHz: tickRate,
            paused,
            skipped,
            ptsNs,
          })
        }
      }
      if (typeof ex.pe_gpu_video_note_frame === 'function' && gpuHandle) {
        try {
          withWasmBytes(ex, trackId, (tp, tl) =>
            ex.pe_gpu_video_note_frame(gpuHandle, tp, tl, BigInt(ptsNs))
          )
        } catch {}
      }
    }
    for (const [trackId, meta] of Array.from(autoVideoTracks.entries())) {
      if (seenIds.has(trackId)) continue
      videoSurfaces?.close(trackId)
      bridgedVideos.close(trackId)
      if (typeof ex.pe_gpu_video_unregister === 'function' && gpuHandle) {
        try {
          withWasmBytes(ex, trackId, (tp, tl) => ex.pe_gpu_video_unregister(gpuHandle, tp, tl))
        } catch {}
      }
      if (!meta.domOpened) {
        send('video', { action: 'autoClose', trackId })
      }
      autoVideoTracks.delete(trackId)
    }
  }
  if (videoSurfaces && videoSurfaces.size > 0) {
    const tickRate = Number(data.videoTickRateHz) || videoTickRateHz
    for (const tid of videoSurfaces.ids()) {
      if (!autoVideoTracks.has(tid)) {
        videoSurfaces.syncToTick(tid, pictureTick, tickRate, Boolean(data.videoPaused ?? videoPaused), Boolean(data.videoSkipped ?? videoSkipped))
      }
    }
    presentVideoManagerTargets(videoSurfaces, { onlyTextures: true })
  }
  if (bridgedVideos.size > 0) {
    presentVideoManagerTargets(bridgedVideos, { onlyTextures: true })
  }
}

function syncArcadeVideosAfterDraw(_pictureTick, _data = {}) {
  let newlyCreated = null
  for (const [trackId, meta] of autoVideoTracks.entries()) {
    if (!meta.gpuCreated) {
      meta.gpuCreated = true
      newlyCreated ??= new Set()
      newlyCreated.add(trackId)
    }
  }
  if (newlyCreated) {
    if (videoSurfaces && videoSurfaces.size > 0) {
      presentVideoManagerTargets(videoSurfaces, { onlyTextures: true, onlyIds: newlyCreated })
    }
    if (bridgedVideos.size > 0) {
      presentVideoManagerTargets(bridgedVideos, { onlyTextures: true, onlyIds: newlyCreated })
    }
  }
  // Only present directly to swapchain for standalone/planar fullscreen tracks
  // that do NOT own a registered WebScenePainter `targetTextureId` (never clear over UI!).
  if (videoSurfaces && videoSurfaces.size > 0) {
    presentVideoManagerTargets(videoSurfaces, { onlyFullscreen: true })
  }
  if (bridgedVideos.size > 0) {
    presentVideoManagerTargets(bridgedVideos, { onlyFullscreen: true })
  }
}

function closeEnhancedInput() {
  const ex = wasmExports()
  if (enhancedInputHandle && ex && typeof ex.pe_input_rules_close === 'function') {
    try { ex.pe_input_rules_close(enhancedInputHandle) } catch {}
  }
  enhancedInputHandle = 0n
  lastEnhancedInput = null
}

function hasAuthoredInputContexts(contexts) {
  if (Array.isArray(contexts)) return contexts.length > 0
  return Boolean(contexts && typeof contexts === 'object' && Object.keys(contexts).length > 0)
}

function initEnhancedInput() {
  closeEnhancedInput()
  const contexts = source?.game?.inputContexts
  if (!hasAuthoredInputContexts(contexts)) return
  const ex = wasmExports()
  if (!ex || typeof ex.pe_input_rules_open !== 'function' || typeof ex.pe_input_bind_enhanced_json !== 'function') return
  try {
    const h = ex.pe_input_rules_open()
    if (!h) return
    const ok = withWasmBytes(ex, JSON.stringify(contexts), (p, n) => ex.pe_input_bind_enhanced_json(h, p, n) >>> 0)
    if (ok) {
      enhancedInputHandle = h
    } else if (typeof ex.pe_input_rules_close === 'function') {
      ex.pe_input_rules_close(h)
    }
  } catch {}
}

function stepEnhancedInputOnce(ex, payload, tick) {
  if (typeof ex.blood_alloc !== 'function' || typeof ex.blood_free !== 'function' || !ex.memory) return null
  const cap = 2048
  const slot = ex.blood_alloc(cap, 16) >>> 0
  if (!slot) return null
  try {
    const rawLen = withWasmBytes(ex, payload, (p, n) =>
      Number(ex.pe_input_step_enhanced_json(enhancedInputHandle, p, n, tick >>> 0, slot, cap))
    )
    if (rawLen <= 0) return null
    let json = ''
    if (rawLen <= cap) {
      json = text(new Uint8Array(ex.memory.buffer, slot, rawLen))
    } else if (typeof ex.pe_input_rules_read_out === 'function') {
      const big = ex.blood_alloc(rawLen, 16) >>> 0
      if (!big) return null
      try {
        const got = Number(ex.pe_input_rules_read_out(enhancedInputHandle, big, rawLen)) >>> 0
        json = text(new Uint8Array(ex.memory.buffer, big, Math.min(got, rawLen)))
      } finally {
        ex.blood_free(big, rawLen)
      }
    }
    return json ? JSON.parse(json) : null
  } catch {
    return null
  } finally {
    ex.blood_free(slot, cap)
  }
}

function stepEnhancedInput(data, startTick, steps = 1) {
  if (!enhancedInputHandle || data?.input === undefined || steps <= 0) return null
  const ex = wasmExports()
  if (!ex || typeof ex.pe_input_step_enhanced_json !== 'function') return null
  const basePayload = JSON.stringify(data.input)
  const pulsePayload = data.pulse ? JSON.stringify({ ...data.input, ...data.pulse }) : basePayload
  let latest = null
  const triggered = []
  for (let i = 0; i < steps; i++) {
    const t = (startTick + i + 1) >>> 0
    const evaluated = stepEnhancedInputOnce(ex, i === 0 ? pulsePayload : basePayload, t)
    if (!evaluated) continue
    latest = evaluated
    if (Array.isArray(evaluated.seats)) {
      for (const s of evaluated.seats) {
        if (!Array.isArray(s?.events)) continue
        for (const ev of s.events) {
          if (ev?.triggered) triggered.push({ tick: t, seat: s.seat, ...ev })
        }
      }
    }
  }
  if (latest) {
    lastEnhancedInput = triggered.length ? { ...latest, triggered } : latest
    return lastEnhancedInput
  }
  return null
}

function syncSpeakerGameAcoustics() {
  const ex = wasmExports()
  const gameHandle = g?._handle ?? 0n
  if (!gameHandle) return
  // Direct same-WASM-instance fast path when a host explicitly shares a Speaker handle.
  if (speakerHandle) {
    if (typeof wasm?.pe_speaker_sync_game_acoustics === 'function') {
      try { wasm.pe_speaker_sync_game_acoustics(speakerHandle, gameHandle) } catch {}
    } else if (typeof ex?.pe_speaker_sync_game_acoustics === 'function') {
      try { ex.pe_speaker_sync_game_acoustics(speakerHandle, gameHandle) } catch {}
    }
  }
  // Cross-worker JSON bridge: 0 allocations / 0 traffic when RayAcoustics is inactive or unchanged!
  if (ex && typeof ex.pe_game_acoustics_snapshot_json === 'function') {
    const snap = readWasmOutString(ex, 'pe_game_acoustics_snapshot_json', 'pe_game_read_out', gameHandle, 2048)
    if (snap && snap !== lastAcousticsJson) {
      lastAcousticsJson = snap
      send('acoustics', { snapshot: snap })
    }
  }
}

const send = (type, data = {}, transfer = []) => postMessage({type, ...data}, transfer)
let g, renderer, output, wasm, source, manifest, scenery, base, width, height, resolveWidth, resolveHeight, quality, scale
// Optional host overrides forwarded to Renderer.connect, such as {textures:'astc'}.
let rendererOptions
let antiAliasing='tsr'
let timeline=null
let coarseMaterials, skyMap, materialRequests=[]
let frameClock, streamPolicy, controlKey=null, shownTick=-1, interfacePack=null, lastUiStatic=null, layout=null, remap={}
let levelCatalog=null,levelTerrain=null,levels=null,cellFeed=null,levelPrefix='',streamAbort=new AbortController(),rebuildLevel=false,levelHeld=false
let nextTile=0,program
let CameraController
let SoundProbe,occlusion=null
let armController=null, armFoundation=null, armActive=false

function discardArm(){
  armController?.free()
  armController=null
  armFoundation=null
  armActive=false
}
// Cameras of the game that were cut in a tick since the last picture and that
// no picture has shown, for frames that follow several ticks.
function missedCuts(){return JSON.parse(g.missed_cuts?.(shownTick)||'null')}
// One camera per local player when the game returns `views`, each with its
// screen area. A view's history restarts once per tick, like `camera.cut`.
function seatViews(data,sample,alpha,missed){
  // The planar renderer draws one camera.
  if(sample||data.camera||data.menu||!source.game.play||!g.game_views||!renderer.viewLayout)return []
  const views=JSON.parse(g.game_views(alpha,width,height))
  return frameClock.views(views,missed?.views)
}
function renderTargetViews(alpha,missed){
  if(!source.game.play||typeof g.game_render_targets!=='function'||!renderer.viewLayout)return null
  const rtt=JSON.parse(g.game_render_targets(alpha))
  const keys=Object.keys(rtt)
  if(!keys.length)return null
  return frameClock.views(rtt,missed?.targets,keys)
}
// Headset eyes for this frame, or null. The planar renderer draws one camera.
let stereoRefused=false,stereoCopy=null
function headset(data){
  if(!data.stereo)return null
  if(renderer.viewLayout)return data.stereo
  if(!stereoRefused)send('notice',{reason:'A headset needs the spatial renderer.'})
  stereoRefused=true
  return null
}
function copyEyes(){
  if(renderer?.usesSubmitThread){
    const bmp=renderer.copyPresentedBitmap?.()
    if(bmp)return bmp
  }
  stereoCopy??=new OffscreenCanvas(output.width,output.height)
  if(stereoCopy.width!==output.width||stereoCopy.height!==output.height){stereoCopy.width=output.width;stereoCopy.height=output.height}
  stereoCopy.getContext('2d',{alpha:false}).drawImage(output,0,0)
  return stereoCopy.transferToImageBitmap()
}
function resolveArm(lens,opts,menu){
  if(!lens?.arm||menu){armActive=false;return}
  delete opts.arm
  const requested={...lens,fov:normal(lens.fov,5,155)}
  if(opts.clip!==undefined)requested.clip=opts.clip
  if(manifest.renderer==='planar'){
    armActive=false
    return {status:'unsupported',requested,reason:'A spring arm requires a spatial camera'}
  }
  try{
    const begin=now()
    if(armController&&armFoundation!==base)discardArm()
    const cold=!armController
    // The verified foundation is already resident. Never request detail
    // pages, extra modules, a physics tick or a renderer readback here.
    armController??=new CameraController(g,renderer,
        base.byteLength<=CameraController.foundationLimit()?base:new Uint8Array())
    armFoundation=base
    const report=JSON.parse(armController.solve(g,renderer,JSON.stringify(requested),
        opts.seconds,opts.cut||!armActive))
    armActive=true
    opts.eye=report.resolved.eye
    opts.fov=report.resolved.fov
    delete opts.referenceAspect // The arm returns a fully resolved lens.
    return {...report,requested,cold,cpuMs:now()-begin}
  }catch(e){
    armActive=false
    return {status:'unavailable',requested,reason:message(e)}
  }
}

// Workers that decode maps, each with the jobs it has. The second starts once
// the first is busy. Compact and Mobile keep to one.
const decoders=[]
function stopDecoder(decoder){
   decoder.worker.terminate()
   const i=decoders.indexOf(decoder)
   if(i>=0)decoders.splice(i,1)
}
function startDecoder(){
   const worker=new Worker(new URL('./materials.mjs',import.meta.url),{type:'module'})
   const decoder={worker,jobs:new Map(),bytes:0}
   decoders.push(decoder)
   worker.onmessage=({data})=>{
     const job=decoder.jobs.get(data.id)
     if(!job)return
     decoder.jobs.delete(data.id)
     if(job.restore && data.source)job.restore(data.source)
     if(data.error)job.reject(Error(data.error))
     else{decoder.bytes=data.bytes;job.resolve(data.tile)}
   }
   worker.onerror=event=>{
     for(const job of decoder.jobs.values())job.reject(Error('Material decode unavailable'))
     decoder.jobs.clear();stopDecoder(decoder)
     event.preventDefault()
   }
   try{worker.postMessage({module:program})}catch(e){stopDecoder(decoder);throw e}
   return decoder
}
// `virtual` asks for the tiles of a virtual page named by its mask, in the
// renderer's block format. Background and virtual work need the decoder.
// `edge` drops the levels finer than it from a material packet.
function maxDecoders(){
   return streamPolicy.e.pe_stream_decoders(reduced(),globalThis.navigator?.hardwareConcurrency||4)
}
function prepare(bytes,background=false,virtual=null,edge=undefined,restore=undefined,format=0){
   let decoder=decoders.find(d=>!d.jobs.size)
   if(!decoder&&decoders.length<maxDecoders()){
      try{decoder=startDecoder()}
      catch(e){if(!decoders.length){if(background||virtual)throw e;return bytes}}
   }
   decoder??=decoders.reduce((a,b)=>b.jobs.size<a.jobs.size?b:a)
   return new Promise((resolve,reject)=>{
      const id=++nextTile
      decoder.jobs.set(id,{resolve,reject,restore})
      try{
        decoder.worker.postMessage({id,bytes,background,virtual,edge,format,borrowed:!!restore},[bytes.buffer])
      }catch(e){decoder.jobs.delete(id);reject(e)}
   })
}
// Virtual material pages. The renderer names the pages its tile feedback
// wants, most urgent first, each with a mask of the tiles it lacks. Fetch at
// most `fetches` pages at once and decode `decodes()`, only the masked tiles. Recent
// compressed pages stay for a camera that turns back, up to `limit` bytes.
// A request that disappears before its turn is simply not served.
class VirtualPages{
  constructor({fetch,decode,limit=128*1024*1024,fetches=2,decodes=()=>1,idle=120}){
    Object.assign(this,{fetch,decode,limit,fetches,decodes,idleFrames:idle})
    this.reset()
    this.stats={requested:0,fetched:0,fetchedBytes:0,decoded:0,decodeMs:0,hits:0,failed:0,applied:0,peakCached:0}
  }
  reset(){
    this.book?.free()
    this.book=null
    this.files=new Map();this.names=[]
    this.cache=new Map();this.arrivals=new Map();this.ready=[]
  }
  static file(slot,level,x,y){return 'materials/'+slot+'-v'+level+'-'+x+'-'+y+'.mat'}
  get busy(){return this.book?.busy(this.idleFrames)??false}
  get cached(){return Number(this.book?.cached()??0)}
  get loading(){return this.book?.loading()??0}
  retry(){return this.book?.retry()??0}
  pump(requests,format){
    const book=this.book??=streamPolicy.streamBook(this.limit)
    book.frame(!!requests?.length)
    const decoders=this.decodes()
    for(let i=0;requests&&i+4<requests.length;i+=5){
      const slot=requests[i],mask=requests[i+4]
      const name=VirtualPages.file(slot,requests[i+1],requests[i+2],requests[i+3])
      let id=this.files.get(name)
      if(!id){id=book.register();this.files.set(name,id);this.names[id]=name}
      const action=book.tile(id,this.fetches,decoders)
      if(action===1)this.read(book,id)
      if(action===2||action===3){
        const resident=action===2
        if(resident)this.stats.hits++
        const bytes=resident?this.cache.get(name):this.arrivals.get(id)
        this.arrivals.delete(id)
        // Transfer a dedicated buffer directly. A subarray may share a
        // backing allocation with unrelated assets, which must stay live.
        const payload=bytes.byteLength===bytes.buffer.byteLength?bytes:bytes.slice()
        this.prepare(book,id,slot,mask,format,payload,resident)
      }
    }
    // The compiled owner alone decides which unstarted jobs are obsolete.
    for(let id;this.arrivals.size&&(id=book.withdraw());)this.arrivals.delete(id)
  }
  async read(book,id){
    this.stats.requested++
    const name=this.names[id]
    try{
      const bytes=await this.fetch(name)
      if(book!==this.book)return
      this.stats.fetched++;this.stats.fetchedBytes+=bytes.byteLength
      const action=book.fetched(id,bytes.byteLength)
      // The first consumer retains a reference independent of cache
      // admission. Eviction cannot orphan a completed read.
      if(action)this.arrivals.set(id,bytes)
      if(action===1){
        this.cache.set(name,bytes)
        for(let old;(old=book.evicted());)this.cache.delete(this.names[old])
        this.stats.peakCached=Math.max(this.stats.peakCached,Number(book.cached()))
      }
    }catch{if(book===this.book){book.reject(id);this.stats.failed++}}
  }
  async prepare(book,id,slot,mask,format,bytes,borrowed=false){
    const start=performance.now()
    try{
      let packet
      try{
        packet=await (borrowed ? this.decode(bytes,mask,format,source=>{bytes=source})
          : this.decode(bytes,mask,format))
      }finally{
        // On worker loss the transferred buffer is detached. The book
        // decides whether these bytes still belong to the active cache.
        if(borrowed && book===this.book){
          const name=this.names[id]
          if(book.reclaim(id,bytes.byteLength))this.cache.set(name,bytes)
          else this.cache.delete(name)
        }
      }
      if(book!==this.book||!book.queue(id))return
      this.stats.decoded++;this.stats.decodeMs+=performance.now()-start
      this.ready.push({slot,id,name:this.names[id],packet})
    }catch{if(book===this.book){book.reject(id);this.stats.failed++}}
  }
  take(){
    const item=this.ready.shift()
    if(!item)return null
    this.book.finish(item.id)
    this.stats.applied++
    return item
  }
  uploadFailed(item){
    this.book.reject(item.id)
    this.stats.applied--;this.stats.failed++
  }
  report(){return {...this.stats,cachedBytes:this.cached,cachedPages:this.cache.size,limit:this.limit,
    loading:this.loading,waiting:this.arrivals.size,decoding:this.book?.decoding()??0,ready:this.ready.length,failedPages:this.book?.failed()??0}}
}
// End of VirtualPages.
const virtualPages=new VirtualPages({
  fetch:name=>asset(levelPrefix+name,false,streamAbort.signal),
  // A decoder that cannot start rejects rather than throwing into the frame.
  decode:(bytes,mask,format,restore)=>Promise.resolve().then(()=>prepare(bytes,false,{mask,format},undefined,restore)),
  // After a jump of the camera many are wanted at once. One per decoder.
  fetches:8,decodes:()=>maxDecoders(),
})
// A save on its way to being the game. Without a state of this build it opens by a replay, which can
// take a minute. That goes on in slices between two messages, so pictures come and whoever turns back
// is heard. A tick is never cut. One with a state is there within the first slice.
class SaveOpening {
  constructor({begin,finish,tell,fail,later,first=50,slice=24}){
    Object.assign(this,{begin,finish,tell,fail,later,first,slice});this.replay=null
  }
  async start(request){
    this.leave()
    try{this.replay=this.begin(request)}catch(e){return this.fail(request,e)}
    return this.step(request,this.first)
  }
  async step(request,ms){
    const replay=this.replay
    try{
      if(!replay.advance(ms)){
        this.tell(request,replay.tick(),replay.ticks())
        this.later(()=>{if(this.replay===replay)return this.step(request,this.slice)})
        return
      }
    }catch(e){this.leave();return this.fail(request,e)}
    this.replay=null
    return this.finish(request,replay)
  }
  leave(){this.replay?.free();this.replay=null}
}
// End of SaveOpening.
// Keep the untouched recording and the full replay verification. A linked
// seek rebuilds from the opening, so run that prefix on the private cursor in
// the same cancellable slices. No live controls or renderer enter these steps.
function beginSave(data){
  const save=g.beginSave(data.record,data.state??new Uint8Array(),manifest.build)
  const skip=(data.restoredView?.fromTick??1)-1
  if(!skip)return save
  const until=save.ticks()
  let next,started
  return {
    until,
    get prepared(){return next},
    advance(budget){
      if(!next){
        if(!data.rewind||!data.restoredView.fixedStep||!Number.isSafeInteger(skip)||skip<0||skip>=until)
          throw Error('Invalid fixed replay window')
        if(!save.advance(budget))return false
        next=g.navigationCopy()
        next.finishSave(save)
        if(next.tick()!==until)throw Error('Recording ended before the requested tick')
        started=now()
        if(next.seek(0)!==0)throw Error('Could not rewind the verified recording')
        return false
      }
      const count=Math.min(budget,skip-next.tick())
      const target=next.tick()+count
      if(next.advance(count)!==target)throw Error('Replay stopped during seek')
      if(target!==skip)return false
      data.restoredView.seekMs=now()-started
      return true
    },
    tick:()=>next?until+next.tick():save.tick(),
    ticks:()=>until+skip,
    free(){next?.free();save.free()}
  }
}
const saveOpening=new SaveOpening({
  begin:beginSave,
  finish:openSave,
  tell:({request},tick,ticks)=>send('opening',{request,tick,ticks}),
  fail:({id,request},e)=>send('invalid',{id,request,reason:message(e)}),
  // A message to itself is quicker, but the page's messages could wait behind all of them.
  later:step=>setTimeout(()=>turn(step)),
})
// The game goes on with the run of a replay that is at its end.
async function openSave(data,replay){
  const {id,request}=data
  let mine=true
  try {
    let until
    await navigate(next=>{
      mine=false
      if(replay.prepared){until=replay.until;return}
      next.finishSave(replay)
      until=next.tick()
      if(data.rewind)next.seek(0)
    },()=>{
      if(data.interface&&interfacePack){
        const prior=renderer.interface_snapshot()
        try{renderer.interface_restore(data.interface);lastUiStatic=null}
        catch(e){renderer.interface_restore(prior);lastUiStatic=null;throw e}
      }
    },undefined,replay.prepared)
    renderer?.seekTiles?.()
    hold=!renderer?.seekTiles||renderer.tilesFound()?null:{since:now(),draws:0}
    const nextId=data.restoredView?.external?JSON.parse(data.record).inputs.reduce((n,i)=>{
       const m=/^action-(\d+)$/.exec(i.id)
       return m?Math.max(n,Number(m[1])+1):n
    },1):undefined
    send('restored',{id,request,nextId,restoredView:data.restoredView?{...data.restoredView,until}:undefined})
  } catch(e) { send('invalid',{id,request,reason:message(e)}) }
  finally{if(mine)replay.free()}
}
let mustRefresh = true, suspended = false
// Whether the page answers `canvas` with a new one.
let renews = false
let opened = false // Whether `ready` was sent.
let recoveryCount = 0, lastLoss = -Infinity, activeLoads = 0, activePages = 0, loadGeneration = 0, backgroundRequest = false
// Slot and edge of the material maps among the active loads.
const reading = []
const held = new Set(), failed = new Set(), failedDetails = new Map(), complete = []
const now = () => performance.now()
// Browser decoders reject views of shared Wasm memory. Copy only the
// requested slice for worker strings, leaving ordinary asset bytes in place.
const utf8Reader = new TextDecoder()
const text = data => utf8Reader.decode(typeof SharedArrayBuffer !== 'undefined' &&
  data.buffer instanceof SharedArrayBuffer ? data.slice() : data)
const message = e => String(e?.message || e)
const progress = (amount, caption) => send('load', {amount, caption})
const normal = (v, lo, hi) => Math.max(lo,Math.min(hi,Number(v)||0))

let explicitTransfer
// Generated by art's transfer policy. The exporter verifies this declaration.
// These reads include the player itself and run in workers without a player.
const transferPolicy={"probe":[0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0,1,0,0,0,0],"open":[3,0,3,1,3,0,6,1,3,0,3,9,3,0,6,9,3,0,3,1,3,0,6,1,3,0,3,9,3,0,6,9,2,0,2,1,2,0,5,1,2,0,2,8,2,0,5,8,3,0,3,1,3,0,6,1,3,0,3,9,3,0,6,9],"read":[null,null,["","keep",3,3,0],["","default",4,4,0],["","reload",0,0,0],[".br","keep",6,3,0],[".br","default",7,4,0],[".br","reload",0,0,0],[".br","keep",9,9,1],[".br","default",10,10,1],[".br","reload",0,0,1]],"absent":[403,404,406],"max":536870912,"room":262144,"tail":65536,"overlap":262144,"decoder":1048576}
let brotliDecoder
let kept=null // The store of an earlier visit, see keep.mjs.
let ahead=null // What is read before it is asked for, see ReadAhead there.
// Bootstrapping must work without Content-Encoding or a running player.
// The helper always has a canonical raw route and never requests itself.
function hasTransfer(files) {
  const pin=files['transfer.wasm']
  return !!files['transfer.mjs'] && Number.isSafeInteger(pin?.bytes) &&
    pin.bytes>0 && pin.bytes<=transferPolicy.decoder &&
    pin.brotli?.only!==1 && pin.brotli?.direct!==1
}
function loadTransfer() {
  if (!hasTransfer(manifest.files)) return null
  return (brotliDecoder ??= Promise.all([
    import('./transfer.mjs'),
    asset('transfer.wasm',false,undefined,null,undefined,new Uint8Array(manifest.files['transfer.wasm'].bytes)),
  ]).then(async ([binding,bytes])=>binding.bindTransfer(await WebAssembly.compile(bytes)))
    .catch(()=>{brotliDecoder=null;explicitTransfer=undefined;return null}))
}
async function checked(name, bytes, pin) {
  if (bytes.byteLength !== pin.bytes) throw Error('Incomplete file • '+name)
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
  if ([...hash].map(n=>n.toString(16).padStart(2,'0')).join('') !== pin.sha256) throw Error('Content has changed • '+name)
}
// The platform only reports observations. The loader is chosen before
// WebAssembly instantiation without an additional probe request.
function transferFor(world) {
  const files=manifest.files, glue=files['player.js']
  const url=new URL('./player.js',import.meta.url)
  const timing=performance.getEntriesByName?.(url.href)?.at(-1)
  const observed=hasTransfer(files)
    | Object.values(files).some(f=>f.startup && f.brotli?.direct===1)<<1
    | (world?.headers.get('Content-Encoding')==='br'||timing?.contentEncoding==='br')<<2
    | !!(world && files['world.json']?.brotli)<<3
    | !!(glue?.brotli && timing && [glue.bytes,glue.transfer].includes(timing.encodedBodySize))<<4
  if(transferPolicy.probe[observed])return loadTransfer()
}
function readCommand(file,pending) {
  const observed=(file?.brotli?.only===1) | (file?.brotli?.direct===1)<<1
    | !!explicitTransfer<<2 | hasTransfer(manifest.files)<<3 | !!pending<<4 | !!kept<<5
  return transferPolicy.open[observed]
}
// A file over the limit of its host lies there in pieces, `<name>.0`, `<name>.1` and
// so on, all but the last `piece` bytes long. It comes as that many answers.
function endings(pin) {
  return pin.piece ? Array.from({length:Math.ceil(pin.bytes/pin.piece)},(_,i)=>'.'+i) : ['']
}
// Whether a file is there under its own name, neither in pieces nor compressed alone.
function liesWhole(file) { return !!file && !file.piece && file.brotli?.only!==1 }
// `into` has the room for it already. Otherwise it gets room of its own.
async function bodyBytes(name, answers, size, nearingEnd, into) {
  if (!Number.isSafeInteger(size) || size<=0 || size>transferPolicy.max || answers.some(answer=>!answer.body)) throw Error('Invalid transfer • '+name)
  const bytes = into || new Uint8Array(size)
  // Where the browser can, one small room is filled again and again. Otherwise every step
  // leaves its bytes behind until the browser clears them away.
  let room, written = 0, at = 0
  try {
    for (; at < answers.length; at++) {
      const body = answers[at].body
      let reader
      try { reader = body.getReader({mode:'byob'}); room ??= new ArrayBuffer(transferPolicy.room) }
      catch { reader = body.getReader(); room = null }
      try {
        for (;;) {
          const {value,done} = room ? await reader.read(new Uint8Array(room)) : await reader.read()
          if (value && room) room = value.buffer
          if (done) break
          if (value.byteLength > size-written) {
            await reader.cancel().catch(()=>{})
            throw Error('Oversized file • '+name)
          }
          bytes.set(value,written)
          written += value.byteLength
          if (size-written <= transferPolicy.tail) nearingEnd?.()
        }
      } finally { reader.releaseLock() }
    }
  } catch(e) { leave(answers.slice(at+1)); throw e }
  if (written !== size) throw Error('Incomplete file • '+name)
  return bytes
}
// What nobody reads any more need not go on arriving.
function leave(answers) { for (const {body} of answers) body?.cancel().catch(()=>{}) }
// What the browser has stored is taken in one go. Read in steps, such an answer
// can give all its bytes and then never say that it has ended.
async function wholeBytes(name,answers,size,into) {
  const parts = await Promise.all(answers.map(async answer=>new Uint8Array(await answer.arrayBuffer())))
  if (parts.reduce((sum,part)=>sum+part.byteLength,0) !== size) throw Error('Incomplete file • '+name)
  if (!into && parts.length === 1) return parts[0]
  into ??= new Uint8Array(size)
  let at = 0
  for (const part of parts) { into.set(part,at); at += part.byteLength }
  return into
}
// The bytes are in `into`, if it is given and they came unpacked.
async function asset(name, module = false, signal, pending, nearingEnd, into) {
  const file = manifest.files[name]
  if (!file) throw Error('Missing file in this build • '+name)
  const url = new URL(name, import.meta.url)
  if (url.origin !== self.location.origin) throw Error('Invalid content reference')
  let step=readCommand(file,pending)
  if(step===0)throw Error('Unsupported compressed file • '+name)
  if(step===1)throw Error('Missing Brotli decoder • '+name)
  const first=transferPolicy.read[step]
  const decoder=first[4] ? loadTransfer() : explicitTransfer
  const keep=first[1]==='keep' && kept
  let error
  while(step) {
    const [suffix,cache,retry,absent]=transferPolicy.read[step]
    step=retry
    const pin=suffix ? file.brotli : file, sum=pin.sha256, parts=endings(pin)
    try {
      const early=cache==='default' && pending ? await pending : null
      if(early?.error)throw early.error
      let stored=cache==='keep' ? await Promise.all(parts.map(part=>keep.read(sum+part))) : null
      if (stored && !stored.every(Boolean)) { leave(stored.filter(Boolean)); stored=null }
      signal?.throwIfAborted()
      if(cache==='keep' && !stored)continue
      const near=!stored && !pin.piece ? await ahead?.take(name,url.href+suffix) : null
      const answers=stored ?? (near ? [near] : early ? [early.response] : await Promise.all(parts.map(part=>fetch(url.href+suffix+part,{cache,signal}))))
      const bad=answers.find(answer=>!answer.ok)
      if(bad) {
        leave(answers)
        if(transferPolicy.absent.includes(bad.status))step=absent
        throw Error('Could not load '+name+' ('+bad.status+')')
      }
      const packed=suffix && answers[0].headers.get('Content-Encoding')!=='br'
      if (!packed) nearingEnd?.()
      const compiled = module && !packed && !pin.piece && WebAssembly.compileStreaming ? WebAssembly.compileStreaming(answers[0].clone()).catch(()=>null) : null
      const whole=stored||near
      if (whole) nearingEnd?.()
      let bytes = packed ? await (whole ? wholeBytes(name,answers,pin.bytes) : bodyBytes(name,answers,pin.bytes,nearingEnd)) :
        whole ? await wholeBytes(name,answers,file.bytes,into) :
        into && answers[0].body || pin.piece ? await bodyBytes(name,answers,file.bytes,undefined,into) : await answers[0].arrayBuffer()
      if (packed) {
        await checked(name+'.br',bytes,file.brotli)
        // A validly pinned but unsupported stream can still be read through
        // the canonical URL. Never bypass the original length or digest.
        try {
          const unpack = await decoder
          if (!unpack) throw Error('Missing Brotli decoder • '+name)
          bytes = unpack(bytes,file.bytes,into)
        } catch(e) { step=absent; throw e }
      }
      await checked(name,bytes,file)
      if (keep && !stored) answers.forEach((answer,i)=>keep.add(sum+parts[i],answer.url||url.href+suffix))
      if (module) return (await compiled) || WebAssembly.compile(bytes)
      return bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes)
    } catch(e) {
      nearingEnd?.(); if(signal?.aborted)throw e; error = e
      if (cache==='keep') for (const part of parts) keep.drop(sum+part)
    }
  }
  throw error
}

// Sets out the files that the export says the first picture needs: `view` during the start, and `later`,
// those of the first seconds of play, once the picture is complete.
async function readOpening(part){
  const names=manifest.opening?.[part]
  if(!names?.length)return
  try{
    const {ReadAhead,openingFiles}=await import('./keep.mjs')
    const list=await openingFiles({files:manifest.files,opening:{[part]:names}},part,import.meta.url,kept)
    if(!list.length)return
    // Few connections at once, as over HTTP/1, must keep room for the start itself.
    const own=performance.getEntriesByName(new URL('./player.js',import.meta.url).href).at(-1)
    const lanes=/^h[23]/.test(own?.nextHopProtocol??'')?12:2
    const pages=list.filter(([name])=>name.endsWith('.mesh'))
    if(pages.length){
      startReader(true)
      try{pageReader?.postMessage({files:[],ahead:pages,lanes,decoder:hasTransfer(manifest.files)&&manifest.files['transfer.wasm'],direct:!!explicitTransfer,store:!!kept})}
      catch{stopReader(true)}
    }
    ahead??=new ReadAhead(lanes)
    ahead.add(list.filter(([name])=>!name.endsWith('.mesh')))
  }catch(e){console.warn('Nothing is read ahead: '+message(e))}
}
function nextGeneration(){
  stopReader(false)
  streamAbort.abort()
  streamAbort=new AbortController()
  // Discard partial detail alongside completed jobs. Its GPU upload state
  // belongs to the previous material set and is never inherited.
  for(const item of complete)item.decode?.free()
  complete.length=0
  backgroundRequest=false
  virtualPages.reset()
  return ++loadGeneration
}
function selectLevel(game){
  const header=JSON.parse(game.levelHeader())
  source.scene={...source.scene,scene:header.scene,entities:header.ids.map(id=>levelCatalog.get(id))}
  // A streamed world's shell has no ground. The cell renderer draws it.
  const terrain=levels?.index.stream?{...levelTerrain,form:'void'}:source.game.play.levels.scenes[header.scene]?.terrain??levelTerrain
  source.game={...source.game,scene:header.scene,terrain,environment:header.environment}
}
// `kept` says that the renderer kept what it had loaded, as this is another
// place in the same streamed world. What is on its way goes on too.
function publishLevel(bundle,game,kept=false){
  discardArm()
  if(bundle){
    selectLevel(game)
    // Keep the interface's named lens list in step with resident scenery.
    send('levelCameras',{cameras:source.scene.entities.filter(e=>e.components.Camera).map(e=>({
      id:e.id,eye:e.components.Transform.translation,...e.components.Camera
    }))})
    if(!kept){
      nextGeneration()
      held.clear();held.add(0);failed.clear();if(typeof failedDetails!=='undefined')failedDetails.clear()
      levelPrefix=bundle.prefix
      scenery=bundle.scenery
      base=bundle.base
      coarseMaterials=bundle.materials
      skyMap=bundle.sky
      queueMaterials(renderer.residentMaterials?.())
    }
  }
  mustRefresh=true;rebuildLevel=true;levelHeld=false;frameClock.reset(true);shownTick=-1;controlKey=null
}
async function navigate(mutate,beforeCommit,restart,prepared){
  if(levels){
    // Only sealed explicit resets hold the renderer through admission.
    // A replay, live edit or scripted transition retains its separate probe.
    if(!restart||!levels.resetResident(g,restart)){
      const active=renderer
      try { g=await levels.navigate(g,active,mutate,beforeCommit,fixedProducts?restart?.level:null,prepared) }
      catch(error){
        // No bundle was published. Reconnect the original owner before
        // the next queued frame can observe a partially executed stream.
        if(error?.levelRendererRetired && active===renderer){
          try { await connect() }
          catch(failure){ await recover(failure,{op:'frame'}) }
        }
        throw error
      }
    }
  }else if(beforeCommit){
     const next=prepared??g.navigationCopy()
     try{mutate(next);beforeCommit()}catch(e){next.free();throw e}
     g.free();g=next
  }else mutate(g)
  // Only successful navigation replaces the current sequence.
  if(timeline){g.sequence_clear();timeline=null}
  changed()
}
// The device of the newest connection: `lost` says why it stopped, and `since`
// when. Null until there is a device.
let GpuPolicy
let graphics=null
// Why the worker that owned WebGPU is gone, until another canvas is in place.
let gpuEnded=null
// Whether this page has been offered an adapter.
let adapterSeen=false
// The engine decides whether a loss is recoverable, when a delayed device
// has failed and how long the last complete image should remain on screen.
const pause=ms=>new Promise(resolve=>setTimeout(resolve,ms))
let hold=null,restored=null
// WebGPU ignores calls on a lost device, so no picture would ever tell of it.
// The loss itself starts the next connection. One that is under way sees it on
// its own. A picture can have failed first, and then another device or the end
// has already followed.
function deviceLost(state,reason){
  if(!state||state.lost)return
  state.lost=reason
  state.since=now()
  work=work.then(()=>{
    if(renderer&&graphics===state&&!suspended)throw Error('device_lost: '+state.lost)
  }).catch(error=>recover(error,{op:'frame'}))
}
// Chrome throws from createBuffer when the GPU process has died and the buffer
// should start out mapped. The renderer cannot catch that, and it would stop
// the game's wasm instance for good. Give it memory of its own and a buffer on
// the dead device, so that it goes on until it sees the loss.
function watchDevices(adapter=self.GPUAdapter?.prototype,device=self.GPUDevice?.prototype){
  if(!adapter||!device)return
  const request=adapter.requestDevice,create=device.createBuffer
  adapter.requestDevice=async function(...args){
    adapterSeen=true
    const made=await request.apply(this,args),state={device:made,lost:null,since:0,failed:false}
    made.lost.then(info=>deviceLost(state,`${info.reason} ${info.message}`))
    return (graphics=state).device
  }
  device.createBuffer=function(desc){
    try{return create.call(this,desc)}
    catch(e){
      if(!desc.mappedAtCreation)throw e
      const buffer=create.call(this,{label:desc.label,size:desc.size,usage:desc.usage})
      buffer.getMappedRange=(offset=0,size=desc.size-offset)=>new ArrayBuffer(size)
      buffer.unmap=()=>{}
      if(graphics?.device===this)graphics.failed=true
      // Out of memory on a device that works is still the end.
      Promise.race([this.lost,pause(GpuPolicy.delay())]).then(info=>{if(!info)setTimeout(()=>{throw e})})
      return buffer
    }
  }
}
// The card opens and starts on the programs of this scene before the game takes
// this thread for a second or two. If that fails, the renderer does it all.
let cardOpen=false
async function openCard(bindings,programs){
  try{
    const options=connectOptions()
    cardOpen=!!await bindings.openGpuEarly?.(output,{options:options?JSON.parse(options):{},compact:reduced(),pages:scenery.pages,
      width,height,resolveWidth,resolveHeight,scale,programs})
  }catch(e){console.warn('The graphics could not be opened early: '+message(e))}
}
// Create a renderer. A device that is lost meanwhile rejects as `device_lost`,
// whatever the first call to fail said. Only a connection that has ended may
// be followed by another, so one that goes on without its device is `final`.
async function createRenderer(){
  if(!cardOpen||graphics?.lost)graphics=null
  cardOpen=false
  const batch=pipelineBatch(),begin=now()
  let watch,report=0,said
  const stuck=new Promise((_,reject)=>{
    watch=setInterval(()=>{
      const time=now(),age=time-begin
      const action=GpuPolicy.connection(age,graphics?.lost?time-graphics.since:-1,opened,report)
      if(action===-2)return reject(Object.assign(Error('device_lost: '+graphics.lost),{final:true}))
      if(action<0)return
      const {ready,total,waiting}=batch?.progress()??{ready:0,total:0,waiting:[]}
      const caption=waiting.length?`Still compiling shaders (${ready} of ${total}). A first visit can take several minutes.`:
        total?'Still preparing the graphics.':'Still waiting for the graphics processor.'
      if(caption!==said)send('load',{amount:.66,caption:said=caption,slow:true})
      if(action>0){
        report=action
        console.warn(`${caption} ${Math.round(age/1000)} s so far.${waiting.length?' Not compiled: '+waiting.join(', '):''}`)
      }
    },GpuPolicy.delay())
  })
  try{
    const next=await Promise.race([stuck,manifest.renderer==='planar'?
      PlanarRenderer.connect(output,reduced(),width,height):
      Renderer.connect(output,g,JSON.stringify(scenery),base,reduced(),width,height,scale,fixedProducts,resolveWidth,resolveHeight,connectOptions(),batch)])
    if(graphics?.failed&&!graphics.lost)await Promise.race([graphics.device.lost,pause(GpuPolicy.delay())])
    if(!graphics?.lost)return next
    next.free()
    throw Error('device_lost: '+graphics.lost)
  }catch(e){
    // Without a device the GPU process may have died before it could give one.
    if(!graphics)throw Object.assign(Error(message(e)),{unavailable:true})
    if(!graphics.lost)await Promise.race([graphics.device.lost,pause(GpuPolicy.delay())])
    if(!graphics.lost||e?.final)throw e
    throw Error('device_lost: '+graphics.lost)
  }finally{
    clearInterval(watch)
    // An attempt that failed half way must not keep the device's own calls.
    batch?.finish()
    if(said)send('load',{amount:.66,caption:'Preparing lighting',slow:false})
  }
}
async function connect(lost=!!graphics?.lost) {
  const generation = nextGeneration()
  held.clear()
  failed.clear()
  if(typeof failedDetails!=='undefined')failedDetails.clear()
  const restoreUI=interfacePack&&renderer?.interface_snapshot()
  if(typeof disposeAutoVideos==='function')disposeAutoVideos()
  discardArm()
  renderer?.free()
  renderer = null
  if(lost&&renews||gpuEnded)await renewCanvas()
  const next = await createRenderer()
  if (generation !== loadGeneration) { next.free(); return }
  // The display preference survives device loss and output/profile reconnects.
  next.setAntiAliasing?.(antiAliasing)
  // Debug draw is off unless this export's manifest opted in.
  if(manifest.debugDraw===true)next.set_debug_draw?.(true)
  if(interfacePack){
    next.interface_load(interfacePack)
    // A host drawing just the scene never submitted a UI model. Replaying
    // the empty snapshot would run the UI scripts against a null game.
    if(restoreUI&&JSON.parse(restoreUI).model!=null)next.interface_restore(restoreUI)
  }
  lastUiStatic=null
  if(skyMap)next.sky(skyMap)
  if(coarseMaterials)next.materials(coarseMaterials)
  // The coarse packet can already contain full Compact layers.
  queueMaterials(next.residentMaterials?.())
  renderer = next
  held.add(0)
  mustRefresh = true
  await openingModels(generation)
}
// The models of the cells around the player belong to the first picture. Later
// ones arrive while the cells still show their form from afar.
async function openingModels(generation){
  await Promise.all([...(renderer.cellPages?.(g)??[])].map(async id=>{
    const file=pageFile(id),url=levelPrefix+'scenery/'+file.name+'.mesh'
    held.add(id)
    try{
      const bytes=await asset(url)
      if(generation===loadGeneration)renderer.page(id,bytes)
    }catch(e){
      if(generation===loadGeneration)lostPage(id,file,url,e)
    }
  }))
}
function lostPage(id,file,url,e){
  failed.add(id)
  recordDetailFailure(`mesh:${id}`, {kind:'mesh', id, name:file.name+'.mesh', url, reason:message(e)}, 'Detail unavailable. Keeping distant scenery.')
}
function queueMaterials(resident){
  detailJobs.clear()
  backgroundRequest=!!streamPolicy.e.pe_stream_background(reduced(),!!(skyMap?.length&&scenery.backgroundWidth))
  materialRequests=streamPolicy.catalogue(scenery.materials||[],resident,reduced())
}
function nextMaterial(allowExtra=true,readingExtra=false,bases=[]){
  const index=streamPolicy.material(materialRequests,renderer.materialDemand?.(),allowExtra,readingExtra,bases,false)
  return index<0?null:materialRequests.splice(index,1)[0]
}
// Slots whose detail is being fetched, decoded or uploaded.
const detailJobs=new Set()
function followGoals(){
  const goals=renderer.materialGoals?.()
  if(goals?.length)materialRequests=streamPolicy.goals(materialRequests,scenery.materials||[],goals,detailJobs,failedDetails)
}
function earlyMaterials(){
  return streamPolicy.readiness(reduced(),scenery.materials||[],
    renderer.residentMaterials?.(),renderer.materialGoals?.(),failedDetails)
}
// What the picture behind the opening curtain lacks: pages of models (below
// zero while the card has not told), textures in sight that are on their way,
// and light. Files that failed are not waited for.
function openingView(){
  const lacks=renderer.viewLacks?.()??{known:true,light:false,pages:[]}
  const demand=renderer.materialDemand?.()??[],seen=slot=>demand[slot]>0
  const pages=lacks.pages.filter(id=>!failed.has(id)).length
  const maps=materialRequests.filter(l=>!l.extra&&seen(l.slot)).length+
    reading.filter(l=>l.edge<=512&&seen(l.slot)).length+
    complete.filter(i=>i.id<0&&i.edge<=512&&seen(-1-i.id)).length
  return {pages:lacks.known||pages?pages:-1,maps,light:lacks.light}
}
function awaitingVisibleBase(){
  return materialRequests.length>0&&streamPolicy.material(materialRequests,renderer.materialDemand?.(),false,false,null,true)>=0
}
// Streaming and the renderer follow the profile selected at boot. Arcade
// and custom players also carry this descriptor, without importing the page.
function reduced(){return !!streamPolicy.display.profiles[quality]?.low}
function connectOptions(){
  const tier=streamPolicy.display.qualityModes.indexOf(quality)
  const options=tier>0?{...rendererOptions,tier:quality}:rendererOptions
  return options&&JSON.stringify(options)
}
async function start(data) {
  if (!self.navigator.gpu) throw Error('WebGPU is unavailable in this browser.')
  if (!self.isSecureContext) throw Error('Open the game over HTTPS or localhost.')
  watchDevices()
  const start = now()
  output = data.canvas
  renews = !!data.renews
  width = data.width
  height = data.height
  resolveWidth = data.resolveWidth
  resolveHeight = data.resolveHeight
  quality = data.quality
  rendererOptions = data.renderer
  simulationThreads = data.simulationThreads
  antiAliasing = data.antiAliasing??'tsr'
  scale = data.scale
  // The required world response also detects gzip-only static hosting.
  // Verify its bytes against this build just like every other asset. A world that
  // lies compressed only or in pieces has no such file; the page says so beforehand.
  const pending = data.world === 'listed' ? null : fetch(new URL('./world.json',import.meta.url))
    .then(response=>({response}),error=>({error}))
  const [res, bindings, {LevelStream,CellFeed,readFoundation}, pipelines, store] = await Promise.all([
    fetch(new URL('./manifest.json',import.meta.url)), import('./player.js'), import('./levels.mjs'), import('./pipelines.mjs'),
    import('./keep.mjs').then(({openKept})=>openKept(data.keep,import.meta.url))
  ])
  const {default:init,initSync,Game}=bindings
  GpuPolicy=bindings.GpuPolicy
  Renderer=bindings.Renderer
  PlanarRenderer=bindings.PlanarRenderer
  ;({pipelineBatch,compileLater}=pipelines)
  CameraController=bindings.CameraController
  SoundProbe=bindings.SoundProbe
  if (!res.ok) throw Error('The game manifest is missing.')
  manifest = await res.json()
  if (manifest.schema !== 1 || manifest.build !== data.build) throw Error('Build mismatch. Reload this tab.')
  kept = store
  progress(.12,'Loading game files')
  const planar=manifest.renderer==='planar'
  const early = liesWhole(manifest.files['world.json']) ? pending : null
  explicitTransfer = transferFor((await early)?.response)
  // Overlap the non-streaming decoder and compilation with the final coarse
  // material bytes. The entire base set remains required for the first frame.
  const coarse = !planar && manifest.files['materials/coarse.mat']
  const wasmRead = transferPolicy.read[readCommand(manifest.files['player_bg.wasm'])]
  const overlap = wasmRead?.[0] && coarse?.transfer >= transferPolicy.overlap
  let nearingEnd
  const tail = overlap ? new Promise(resolve=>{nearingEnd=resolve}) : null
  const gameWasmKey = (typeof manifest.gameWasm === 'string' && manifest.files[manifest.gameWasm])
    ? manifest.gameWasm
    : (manifest.files['scripts/game.wasm'] ? 'scripts/game.wasm' : null)
  const programs = planar ? [] : Object.keys(manifest.files).filter(name=>/^programs\/[\w-]+\.list$/.test(name))
  const [module, world, code, meta, foundation, materials, skyData, uiData, levelIndex, walkTiles, gameWasmModule, ...lists] = await Promise.all([
    asset('player_bg.wasm',true,undefined,null,nearingEnd), asset('world.json',false,undefined,early),asset('orders.venom'),
    planar?null:asset('scenery.json'),planar?null:readFoundation(manifest.files,'',(key,into)=>asset(key,false,undefined,null,undefined,into)),
    !coarse ? null : tail ? tail.then(()=>asset('materials/coarse.mat')) : asset('materials/coarse.mat'),
    !planar&&manifest.files['world.sky']?asset('world.sky'):null,
    manifest.files['interface.pui']?asset('interface.pui'):null,
    manifest.files['levels.json']?asset('levels.json'):null,
    manifest.files['navigation.tiles']?asset('navigation.tiles'):null,
    gameWasmKey?asset(gameWasmKey,true):null,
    ...programs.map(name=>asset(name).catch(()=>null))
  ])
  const loaded = now()
  // The start computes for seconds from here on and leaves the connection idle
  if (!planar) readOpening('view')
  source = JSON.parse(text(world))
  scenery = planar ? {materials:[],pages:[]} : JSON.parse(text(meta))
  base = foundation
  skyMap=skyData
  interfacePack=uiData
  coarseMaterials=materials
  program=module
  if(bindings.pe_cpu_run && !self.crossOriginIsolated)
    throw Error('This threaded player requires cross-origin isolation. Serve it with COOP same-origin and COEP require-corp, or use a standard build.')
  virtualPages.reset()
  cellFeed?.free();cellFeed=null
  frameClock?.free()
  streamPolicy?.free()
  wasm = typeof init==='function' ? await init({module}) : initSync({module})
  frameClock=new bindings.FrameClock()
  streamPolicy=new bindings.StreamPolicy()
  if(data.displayInputs){
    const {bootDisplay}=await import('./resolution.mjs')
    const grid=bootDisplay(bindings,data.displayInputs,streamPolicy.display,manifest.presentation?.startup)
    ;({width,height,resolveWidth,resolveHeight,profile:quality,scale}=grid)
    antiAliasing=grid.antiAliasing??antiAliasing
    if(grid.traces!==undefined)rendererOptions={...rendererOptions,traces:grid.traces}
  }
  startTicks(bindings,module,wasm.memory)
  startGpuWorker(bindings)
  // The original single-seat interface needs its first display size before
  // the page can receive the worker's compiled module. Use the same rules.
  if(data.arcade){
    const rules=new bindings.InputRules()
    try{
      const request={op:'surface',kind:'arcade',mode:'shell',request:'boot',...data.arcade}
      const boot=JSON.parse(rules.surfaceIntent(JSON.stringify(request)))
      ;({quality,width,height,scale}=boot.display)
    }finally{rules.free()}
  }
  if(gpuWorker&&!planar)await openCard(bindings,Object.fromEntries(programs.map((name,i)=>[name.slice(9,-5),lists[i]])))
  g = walkTiles ? Game.with_navigation(text(world),code,walkTiles) : new Game(text(world),code)
  if(data.speakerHandle)speakerHandle=BigInt(data.speakerHandle)
  lastAcousticsJson=''
  initEnhancedInput()
  if(gameWasmModule && typeof bindings.instantiateGameWasm==='function'){
    const compiledGame = await bindings.instantiateGameWasm(gameWasmModule)
    g.attachGameWasm?.(compiledGame)
  }
  if(source.game.play?.levels){
    if(!levelIndex)throw Error('Missing level index')
    const policy=bindings.levelPolicy()
    levels=new LevelStream(JSON.parse(text(levelIndex)),manifest.files,{policy,
      asset,send,publish:publishLevel,now,
      sealed:fixedProducts&&navigator.deviceMemory>=8&&!navigator.userAgentData?.mobile?{meta,checked}:null,
      resident:()=>({prefix:levelPrefix,scenery,base,materials:coarseMaterials,sky:skyMap})
    })
    const catalog=source.game.play.levels,entries=Object.keys(catalog.scenes)
    const streamed=!!levels.index.stream
    if(levels.index.initial!==JSON.parse(g.levelStatus()).id ||
       (levels.index.cancelInput??null)!==(catalog.cancelInput??null) ||
       !streamed&&(entries.length!==Object.keys(levels.index.scenes).length ||
       entries.some(id=>!Object.hasOwn(levels.index.scenes,id))))throw Error('Level index mismatch')
    if(streamed)cellFeed=new CellFeed(manifest.files,asset,{policy})
    levelCatalog=new Map(source.scene.entities.map(e=>[e.id,e]))
    levelTerrain=source.game.terrain
    selectLevel(g)
  }
  const boot = now()
  progress(.48,'Preparing the world')
  const terrain = planar?new Float32Array():g.terrain()
  const initial = JSON.parse(g.hud(false))
  const landmarks = source.scene.entities.filter(e=>e.components.Prop || e.components.Collider || e.components.Camera)
  const audioModule=module
  const mapping=interfacePack?resolveControls({},true):undefined
  send('world',{game:source.game,mapping,presentation:manifest.presentation,player:module,audioModule,initial,terrain,landmarks,simulation:JSON.parse(g.status()).simulation},[terrain.buffer])
  progress(.66,planar?'Preparing sprites':'Preparing lighting')
  const retire=startSimulationWarmup(manifest,levels,gameWasmModule,module,world,code,walkTiles)
  try { await connect() }
  catch(e) { if(!await recover(e,data))return }
  finally { retire?.() }
  const ready = now()
  const report = JSON.parse(renderer.report())
  send('ready',{embed:1,build:manifest.build,device:report.device,profile:quality,roster:manifest.counts,
       renderFeatures:{spatial:!planar,antiAliasing:typeof renderer.setAntiAliasing==='function'},
       ...(interfacePack&&manifest.presentation?.startup?.waitForEarlyMaterials===true&&{earlyMaterials:earlyMaterials()}),
       metrics:{load:loaded-start,wasm:boot-loaded,graphics:ready-boot,total:ready-start,memory:wasm.memory.buffer.byteLength,...(recoveryCount&&{restarts:recoveryCount})}})
  opened = true
}
function backgroundError(e){
  recordDetailFailure('sky', {kind:'sky', id:'sky', name:'background.sky', url:levelPrefix+'background.sky', reason:message(e)}, 'Extra sky detail unavailable. Keeping the base sky.')
}
function recordDetailFailure(key, entry, text) {
  if (typeof failedDetails !== 'undefined') failedDetails.set(key, entry)
  send('notice', {text, reason: entry.reason, kind: entry.kind, id: entry.id, name: entry.name, url: entry.url})
}
// Zero when the graphics card takes no block format.
function blockFormat(){return renderer?.virtualFormat?.()??0}
// Whether the decoder made this packet, and whether it holds blocks.
const packetKind=bytes=>bytes[0]===77&&bytes[1]===76&&bytes[3]===49?bytes[2]:0
const prepared=bytes=>packetKind(bytes)===86||encoded(bytes) // MLV1, MLB1
const encoded=bytes=>packetKind(bytes)===66
// Page IDs can be sparse. Scanning a whole city for every request
// costs more than dispatching the reads. Opening and live swaps may
// retain different catalogues, each immutable for its own generation.
const pageFiles=new WeakMap()
function pageFile(id){
  const pages=scenery.pages
  let files=pageFiles.get(pages)
  if(!files){
    files=new Map()
    for(const file of pages)if(!files.has(file.id))files.set(file.id,file)
    pageFiles.set(pages,files)
  }
  return files.get(id)
}
// Hand the oldest finished read, or its next rows, to the renderer.
function upload() {
  if (!complete.length) return false
  const item = complete.shift()
  const {id,bytes,edge,extra,file=edge} = item
  try {
     if(item.background){
        item.offset=renderer.backgroundSlice(bytes,item.offset??0)
        if(item.offset)complete.push(item)
     }else if(id>=0){
       // Preserve completed read order. Only uploads touch GPU memory.
       if(item.decode){
         let released=true
         try{
           if(!pageWorker||streamPolicy.e.pe_stream_timeout(now()-item.sent))renderer.page(id,bytes)
           else if(!renderer.uploadPage(item.decode)){
             complete.unshift(item)
             released=false
             return false
           }
         }finally{if(released)item.decode.free()}
       }else renderer.page(id,bytes)
     }
     else if(edge>512 && renderer.materialSlice && prepared(bytes)){
        // From the decoder. Keep a single transferred packet and
        // yield to ready mesh pages between bounded whole-row uploads.
        item.offset=renderer.materialSlice(-1-id,edge,bytes,item.offset??0)
        // The renderer takes one map's rows at a time.
        if(item.offset)complete.some(i=>!i.background&&i.id<0&&i.edge>512)?complete.unshift(item):complete.push(item)
     }else renderer.materials(bytes) // Conventional maps or MAT1 fallback.
     if(extra&&!item.offset)detailJobs.delete(-1-id)
  } catch (e) {
     if(item.background)backgroundError(e)
     else{
       failed.add(id)
       if(extra)detailJobs.delete(-1-id)
       const page = id>=0 ? pageFile(id) : null
       const name = page ? page.name+'.mesh' : `material-${-1-id}-${file}`
       const url = page ? levelPrefix+'scenery/'+page.name+'.mesh' : levelPrefix+'materials/'+(-1-id)+'-'+file+'.mat'
       // Only the completion queue uses negative material IDs. Retrying
       // needs the original nonnegative slot, resolution and priority.
       const failure=id>=0 ? {kind:'mesh',id} : {kind:'material',id:-1-id,edge:file,extra}
       recordDetailFailure(id>=0 ? `mesh:${id}` : `mat:${-1-id}-${file}`, {...failure,name,url,reason:message(e)}, 'Detail unavailable. Keeping distant scenery.')
     }
  }
  return true
}
function loadMaterial({slot,edge,extra,file=edge}) {
  // Capture the device format on the stream tick. The network callback
  // can run during a level replacement, when the session is unavailable.
  // Virtual pages already carry a format, and skies don't need one.
  const job=loadGeneration,format=blockFormat()
  const map={slot,edge}
  activeLoads++;reading.push(map)
  if(extra)detailJobs.add(slot)
  const url=levelPrefix+'materials/'+slot+'-'+file+'.mat'
  asset(url,false,streamAbort.signal)
    .then(bytes=>job===loadGeneration?prepare(bytes,false,null,edge<file?edge:undefined,undefined,format):null)
    .then(bytes=>{if(job===loadGeneration)complete.push({id:-slot-1,edge,file,extra,bytes})})
    .catch(e=>{if(job===loadGeneration)detailJobs.delete(slot),recordDetailFailure(`mat:${slot}-${file}`,{kind:'material',id:slot,name:`${slot}-${file}.mat`,url,edge:file,extra:!!extra,reason:message(e)},extra?'Extra material detail unavailable. Keeping the resident maps.':'Using base material detail.')})
    .finally(()=>{activeLoads--;reading.splice(reading.indexOf(map),1)})
}
const isPage=item=>item.id>=0
function startEarly(){
  followGoals()
  while(materialRequests.length){
    const next=streamPolicy.opening(activeLoads,materialRequests,reading,complete)
    if(next<0)return
    loadMaterial(materialRequests.splice(next,1)[0])
  }
}
// Geometry reads can finish by the dozen between pictures. Keep network
// callbacks and the original integrity checks off the WebGPU worker. One
// bounded set of reads is shared by the local and background paths.
let pageReader, localReads=false
const pageReads=new Map()
function readLocal({id,file,url}) {
  const job=loadGeneration
  asset(url,false,streamAbort.signal)
    .then(bytes=>{ if(job===loadGeneration)complete.push({id,bytes}) })
    .catch(e=>{ if(job===loadGeneration)lostPage(id,file,url,e) })
    .finally(()=>activePages--)
}
function stopReader(retry){
  // With nothing to cancel it may stay, and with it what it has read ahead
  if(!retry&&!pageReads.size)return
  pageReader?.terminate()
  pageReader=null
  if(retry){
    localReads=true
    for(const item of pageReads.values())readLocal(item)
  }else activePages-=pageReads.size
  pageReads.clear()
}
function startReader(early){
  if(localReads||pageReader||!pageWorker&&!early)return
  try{
    const reader=pageReader=new Worker(readerURL,{type:'module',name:'PsychoEngine page reads'})
    reader.onerror=reader.onmessageerror=event=>{
      if(reader!==pageReader)return
      event.preventDefault?.()
      stopReader(true)
    }
    reader.onmessage=({data})=>{
      if(reader!==pageReader)return
      for(const {id,bytes,error,sum,url} of data){
        if(sum){kept?.add(sum,url);continue}
        const read=pageReads.get(id)
        if(!read)continue
        pageReads.delete(id)
        activePages--
        if(bytes)complete.push({id,bytes})
        else lostPage(id,read.file,read.url,Error(error))
      }
    }
  }catch{stopReader(true)}
}
function readPages(items){
  if(!items.length)return
  startReader()
  if(!pageReader){for(const item of items)readLocal(item);return}
  for(const item of items)pageReads.set(item.id,item)
  try{
    pageReader.postMessage({
      files:items.map(({id,url})=>({id,url,pin:manifest.files[url]})),
      decoder:hasTransfer(manifest.files) && manifest.files['transfer.wasm'],direct:!!explicitTransfer,store:!!kept,
    })
  }catch{stopReader(true)}
}
// This worker loads only the requested files. A change of scene terminates
// it, cancelling all pending reads before another generation can see them.
const replies=[]
function returnPage(row){
  replies.push(row)
  if(replies.length===1)setTimeout(()=>{
    const batch=replies.splice(0)
    postMessage(batch,batch.filter(r=>r.bytes).map(r=>r.bytes.buffer))
  },0)
}
let readerStore
async function fetchPages({files,decoder,direct,store,ahead:list,lanes}){
  if(list){
    const {ReadAhead}=await import('./keep.mjs')
    ahead??=new ReadAhead(lanes)
    ahead.add(list)
  }
  // A hosted build may use the cross-build store. Read its old responses
  // here. Keep the rate-limited writer and quota accounting on one worker.
  if(store){
    readerStore??=openPageStore().then(cache=>{
      if(cache)cache.add=(sum,url)=>returnPage({sum,url})
      return cache
    }).catch(()=>null)
    kept=await readerStore
  }
  manifest??={files:Object.create(null)}
  if(decoder){manifest.files['transfer.mjs']=true;manifest.files['transfer.wasm']=decoder}
  if(direct)explicitTransfer=loadTransfer()
  for(const {id,url,pin} of files){
    manifest.files[url]=pin
    asset(url).then(bytes=>returnPage({id,bytes}),e=>returnPage({id,error:message(e)}))
    delete manifest.files[url]
  }
}
// `opening` while the curtain is up. Nobody sees or plays the pictures behind
// it, so uploads need not leave room for them.
function stream(earlyOnly=false,opening=false) {
  // Leave bandwidth and memory to the maps the menu waits for, then use the
  // normal camera-driven stream.
  if(earlyOnly){
    const begin=now(),budget=streamPolicy.e.pe_stream_upload_ms(true,false)
    let more
    do{more=upload();startEarly()}while(more&&now()-begin<budget)
    return
  }
  if(!opening&&manifest.opening?.later){
    readOpening('later')
    delete manifest.opening.later
  }
  // One upload a frame, and more while the next is only a copy.
  const begin=now()
  if(renderer.preparePage&&pageWorker){
    // Bound the number of decoded pages and their total input. Leave very
    // large pages on the ordinary path rather than retaining a second copy.
    let count=0,bytes=0
    for(const item of complete){
      if(!isPage(item)||item.background)continue
      if(!streamPolicy.e.pe_stream_decode(++count,bytes+=item.bytes.byteLength))break
      if(!item.decode){
        item.decode=renderer.preparePage(item.id,item.bytes)
        item.sent=now()
        if(!item.decode)break
      }
    }
  }
  const copy=item=>opening||isPage(item)||!item.background&&encoded(item.bytes)
  const budget=streamPolicy.e.pe_stream_upload_ms(opening,!!(pageWorker&&complete.length&&isPage(complete[0])))
  while(upload()&&now()-begin<budget&&complete.length&&copy(complete[0]));
  followGoals()
  const blocks=blockFormat()!==0,staged=complete.filter(i=>!isPage(i)).length
  for(let started=0;materialRequests.length;started++){
    const detail=reading.filter(r=>r.edge>512).length
    const lane=streamPolicy.e.pe_stream_read(blocks,activeLoads,activePages,staged,complete.length,detail,started,opening)
    if(lane<0)break
    const bases=blocks?[...reading.filter(r=>r.edge<=512).map(r=>r.slot),
      ...complete.filter(i=>i.id<0&&i.edge<=512).map(i=>-1-i.id)]:[]
    const layer=nextMaterial(lane===1,detail>0,bases)
    if(!layer)break
    loadMaterial(layer)
  }
  if(backgroundRequest&&!materialRequests.length&&!activeLoads&&!activePages&&!complete.length){
    const job=loadGeneration
    backgroundRequest=false
    activeLoads++
    asset(levelPrefix+'background.sky',false,streamAbort.signal)
      .then(data=>job===loadGeneration?prepare(data,true):null)
      .then(bytes=>{if(job===loadGeneration)complete.push({background:true,bytes})})
      .catch(e=>{if(job===loadGeneration)backgroundError(e)})
      .finally(()=>activeLoads--)
  }
  // Virtual tiles follow the visible base maps, which stand in for them
  // meanwhile. Offscreen base maps and extra detail stream beside them.
  if(renderer.virtualRequests&&!awaitingVisibleBase()){
    // As many as the next upload has room for.
    let page
    while(renderer.virtualRoom()&&(page=virtualPages.take()))try{renderer.virtualTiles(page.slot,page.packet)}catch(e){
      virtualPages.uploadFailed(page)
      recordDetailFailure(`virtual:${page.slot}`,{kind:'virtual',id:page.slot,name:`virtual-${page.slot}`,url:'',reason:message(e)},'Virtual material tiles unavailable. Keeping the resident maps.')
    }
    virtualPages.pump(renderer.virtualRequests(),renderer.virtualFormat())
  }
  if(decoders.length&&!materialRequests.length&&!activeLoads&&!virtualPages.busy&&decoders.every(d=>!d.jobs.size))for(const d of decoders.slice())stopDecoder(d)
  if(kept&&!materialRequests.length)kept.write(manifest)
  // An evicted hierarchy page, or one refused room, may be fetched again.
  if (renderer.released) for (const id of renderer.released()) held.delete(id)
  const capacity=streamPolicy.e.pe_stream_capacity(activePages,complete.filter(isPage).length)
  if(!capacity)return
  const batch=[]
  for(const id of streamPolicy.pages(renderer.requests(),capacity,held,failed,pageFile)){
    const file=pageFile(id)
    held.add(id)
    activePages++
    batch.push({id,file,url:levelPrefix+'scenery/'+file.name+'.mesh'})
  }
  readPages(batch)
}
// Maps load with the frames, which stop while the tab is hidden. The ones the
// menu waits for go on loading here, at the loading screen's pace.
let unseen
function streamUnseen(request){
  clearTimeout(unseen)
  if(!request.on||suspended||!renderer)return
  stream(true)
  const {ready,total,failed=0}=earlyMaterials()
  const delay=GpuPolicy.materials(true,ready,total,failed,0,NaN)
  if(delay>0)unseen=setTimeout(()=>self.onmessage({data:request}),delay)
}
function sampleState(replace=false,listener) {
  const picture=frameClock.feedback(g,mustRefresh,replace)
  if(!picture)return
  const {hud,events,all,progress}=picture
  if(progress)send('progress',{write:progress})
  if(all)occlusion?.jump()
  const acoustics=occlusion?.measure(g,(listener||hud.play?.camera)?.eye,events)
  // Share the HUD's receipt object with the public receipts array.
  return {hud,events,all,receipts:hud.receipt?[hud.receipt]:[],...(listener&&{listener}),...(acoustics&&{acoustics})}
}
function state(all=false,listener) {
  const picture=sampleState(all,listener)
  if(picture)send('state',picture)
}
async function stepLevels(data,steps){
  const baseKey=data.input!==undefined?JSON.stringify(data.input):null
  const applyControls=pulse=>{
    if(data.input===undefined)return
    const key=pulse?JSON.stringify({...data.input,...pulse}):baseKey
    if(pulse||key!==controlKey)g.controls(key)
    controlKey=pulse?null:key
  }
  const {advanced,held,resetCarry}=await levels.step(g,renderer,steps,data.input,data.pulse,applyControls)
  levelHeld=held
  return {advanced,resetCarry}
}
// Wasm evaluates time, input replay, track values, and crossed events. Keep
// one status for paused redraws. Reading status must never repeat a cue.
function syncSequence(op,status){
  const prior=timeline
  timeline=status.loaded?status:null
  const sample=timeline?.sample
  if(op==='load'||op==='clear'||op==='seek'){
    frameClock.reset();queuedThrough=0;controlKey=null;shownTick=-1;mustRefresh=true
  }
  if(op!=='step'||!sample)return
  if(sample.shot!==prior?.sample.shot)mustRefresh=true
  const finished=!!prior?.playing&&!timeline.playing
  const {frame,seconds,cues,markers,triggers}=sample
  if(finished||cues.length||markers.length||triggers.length)
    send('sequence',{frame,seconds,cues,markers,triggers,finished})
}
function configureTarget(data) {
  if(data.antiAliasing!==undefined&&data.antiAliasing!==antiAliasing&&renderer.setAntiAliasing?.(data.antiAliasing)){
    antiAliasing=data.antiAliasing
  }
  // A small fixed-scale change can move the internal grid by several
  // pixels. Only the renderer knows when the final targets can be reused.
  const nextScale=data.scale??scale
  if (nextScale!==scale || width!==data.width || height!==data.height || resolveWidth!==data.resolveWidth || resolveHeight!==data.resolveHeight) {
    width=data.width; height=data.height; resolveWidth=data.resolveWidth; resolveHeight=data.resolveHeight; scale=nextScale
    renderer.resize(width,height,scale,resolveWidth,resolveHeight)
  }
}
// The first frame waited only for the pipelines this world draws with, and a
// new level can need more.
function completeLater(){
  if(completing===renderer||!GpuPolicy.later(renderer.frame_number())||renderer.laterPipeline?.()===undefined)return
  const owner=completing=renderer
  compileLater(owner,()=>owner===renderer,turn).then(()=>{if(completing===owner)completing=null},e=>console.warn('Later pipelines:',e))
}
// A pointer sample for a tick already computing would invalidate all
// outstanding work. Accept it exactly once at the first unsent tick, as on
// desktop. Carry held inputs into further catch-up steps, never the pulse.
function scheduleLive(data,owner=false){
  const held=JSON.stringify(data.input)
  let first=0
  if(data.pulse||controlKey!==held){
    const row=data.pulse?JSON.stringify({...data.input,...data.pulse}):held
    first=ticks.queue_live(g,row,queuedThrough)
    if(first)queuedThrough=first
    controlKey=data.pulse?null:held
  }
  // The owner may finish exactly on a pulse and immediately restart
  // speculation. Its release must already be on the tape for that tick.
  const {release:after,count}=owner
    ? {release:data.pulse&&first,count:0}
    : frameClock.release(first)
  if(after){
    if(!owner)ticks.start(g,after)
    const release=ticks.queue_live(g,held,queuedThrough)
    if(release){queuedThrough=release;controlKey=held}
  }
  if(!owner)ticks.start(g,count)
  return first
}

async function render(data) {
  // The page asked for this picture before it heard that the save is open.
  if (!renderer || suspended || data.opening&&!saveOpening.replay) { send('skip'); return }
  const before = now()
  frameClock.displayInterval?.(g,data)
  // After an interruption there is no submitted prefix to publish. Pay
  // the due ticks in full before resuming speculative playback. Keep
  // uninterrupted pointer sampling on the ordinary one-tick pipeline.
  // A run that has not begun owes nothing, and its first ticks may take long.
  const resume=ticks&&ticksRetired&&g.tick()>0
  const worker=ticks?.can_predict(g)&&!resume?ticks:null
  const tickBeforeStep=g.tick()
  const plan=frameClock.begin(data,tickBeforeStep,g.ended(),hold,levels,timeline,source.game.play,worker,tickRuntime?.pe_cpu_async?.())
  const {rate,steps,predict,pipeline}=plan
  if(steps)ticksRetired=false
  // A display interval shorter than one tick still needs the same
  // interpolation phase as its neighbors. A zero count starts no work.
  // A subtick key press is a one-tick pulse, followed by the held keys.
  // Sending both together keeps a press on the same interpolation phase
  // as the surrounding ride. Look deltas still use the owner preview.
  const edge=levels&&plan.pulse&&data.pulse?.subtick&&Object.keys(data.pulse).length===1
    ?JSON.stringify(data.input):undefined
  const batch=ticks&&renderer._scenePainter&&(!levels||
    (!resume&&!levelHeld&&!enhancedInputHandle&&levels.canOverlap(g)))?frameClock.overlap(g,edge):0
  let inputTick=0
  let sampled=false
  if(plan.cancelHold)hold=null
  if(!predict&&!plan.prepare)ticks?.stop()
  const advance=n=>predict?ticks.advance(g,n):g.advance_profiled(n)
  let level
  if(timeline){
    if(timeline.playing&&plan.seconds>0){
      g.sequence_step(plan.seconds)
      syncSequence('step',JSON.parse(g.sequence_status()))
    }
  }else if(steps){
    if(levels&&!batch)level=await stepLevels(data,steps)
    else if(pipeline){
      // A restarted queue cannot predict through an unreleased pulse.
      let left=controlKey===null&&ticks.has_live?.(g)===false?frameClock.unpublished(g.tick(),true):0
      if(!left){
        ticks.publish_live(g,steps)
        // An unfinished worker keeps its records and normal stall timer.
        if(ticks.drained&&!g.ended())left=frameClock.unpublished(g.tick(),false)
      }
      if(left){
        inputTick=scheduleLive(data,true)
        sampled=true
        advance(left)
      }
    }else if(resume&&plan.controls&&queuedThrough>g.tick()&&rate===1&&data.stopAtTick===undefined){
      // Commands recorded before a save still own their ticks. Append
      // this sample once and release pulses inside a long catch-up.
      inputTick=scheduleLive(data,true)
      if(!batch)advance(steps)
    }else {
      if(plan.pulse){
        const recorded=g.controls(JSON.stringify({...data.input,...data.pulse}))
        controlKey=null
        if(batch)inputTick=recorded
        else advance(1)
      }
      const remaining=steps-plan.pulse
      if(remaining&&!g.ended()&&!(batch&&plan.pulse)){
        if(plan.controls){
          const key=JSON.stringify(data.input)
          if(key!==controlKey){
            const recorded=g.controls(key)
            if(batch)inputTick=recorded
            controlKey=key
          }
        }
        if(!batch){
          if(plan.deferred)ticks.advance_live(g,remaining)
          else advance(remaining)
        }
      }
    }
  }
  const tickAfterStep=g.tick()
  const depth=frameClock.commit(tickAfterStep,g.ended(),level,ticks?.spare())
  const simSteps=Math.max(0,tickAfterStep-tickBeforeStep)
  const enhancedInput=simSteps>0?stepEnhancedInput(data,tickBeforeStep,simSteps):null
  if(steps>0||simSteps>0){
    syncSpeakerGameAcoustics()
  }
  if(depth){
    if(pipeline&&!sampled)inputTick=scheduleLive(data)
    else ticks.start(g,depth)
  }
  configureTarget(data)
  const drawn = now()
  const sample=timeline?.sample
  const clock=frameClock.present(data,inputTick,levelHeld,sample),alpha=clock.alpha
  // A project can have the level behind its start screen stand still.
  const seconds=data.resting?0:clock.seconds
  const lens=sample?.camera??data.camera??(source.game.play?JSON.parse(g.game_camera(alpha)):null)
  const missed=missedCuts()
  const stereo=headset(data)
  const views=stereo?[]:seatViews(data,sample,alpha,missed)
  const camera=frameClock.camera(data,lens,missed,mustRefresh,sample,stereo,views)
  const shading=data.shading||sample?.lighting?.shading?{...data.shading,...sample?.lighting?.shading}:undefined
  const opts={...lens,...sample?.lighting,...(shading&&{shading}),scale,alpha,seconds,
     ...camera,live:true}
  // Behind a menu the level stands still. The renderer averages many pictures
  // there, so that thin lights do not blink and edges stay smooth. Those behind
  // the curtain lack models and textures and would shine through the first ones.
  if(data.menu&&!data.curtain&&!sample&&!stereo)opts.still=true
  // No game has begun there, so what burns goes by the time of the picture.
  if(data.menu&&!sample)opts.waiting=true
  if(hold)opts.tilesOnly=true
  // Light comes to rest behind the curtain, with all the rays the card can take.
  if(data.curtain)opts.hurry=true
  // Only renderer preferences. Never put cache state into the simulation.
  if(data.clip!==undefined)opts.clip=data.clip
  if(Number.isFinite(data.clusterErrorScale))opts.clusterErrorScale=data.clusterErrorScale
  if(Number.isInteger(data.shadowCacheMiB))opts.shadowCacheMiB=data.shadowCacheMiB
  if(Number.isInteger(data.gpuBudgetMiB))opts.gpuBudgetMiB=data.gpuBudgetMiB
  if(data.shadowAttribution||data.liveEdit?.shadowAttribution)opts.shadowAttribution=true
  if(data.freezeShadowAttribution||data.liveEdit?.freezeShadowAttribution)opts.freezeShadowAttribution=true
  // Headset eyes sit at the game camera, after the spring arm has placed it.
  if(views.length)opts.views=views
  if(stereo){
    opts.stereo=stereo
    if(data.xrHands)opts.xrHands=data.xrHands
  }
  const renderTargets=renderTargetViews(alpha,missed)
  if(renderTargets)opts.renderTargets=renderTargets
  const cameraArm=views.length?undefined:resolveArm(lens,opts,data.menu)
  if(data.interface&&interfacePack){
    const ui=data.interface
    const staticKey=JSON.stringify([ui.model,ui.viewport,ui.diegetic??null])
    if(staticKey===lastUiStatic&&(!ui.events||!ui.events.length)&&typeof renderer.interface_tick==='function'){
      renderer.interface_tick(ui.timeMs)
    }else{
      renderer.interface_frame(JSON.stringify(ui))
      lastUiStatic=staticKey
    }
  }
  // Surface acquisition can fail after input has already advanced the game.
  // HUD, sound queries, collision and UI all see the submitted tick. No
  // callback can inspect the game during the synchronous worker handoff.
  const pictureTick=g.tick()
  // Keep HUD and listener records with the same presentation. Posting a
  // separate state message here exposes the new state during the previous draw.
  const pictureState=batch?sampleState(false,cameraArm?.resolved):undefined
  if(renderer.waitSubmitReady){
    const submitWait=renderer.waitSubmitReady()
    if(submitWait)await submitWait
  }
  syncArcadeVideosBeforeDraw(pictureTick,data)
  renderer.capturePassIntervals?.(data.measurePasses===true)
  if(stereo)renderer.armPresentedBitmap?.()
  const submittedFrame=renderer.draw(g,JSON.stringify(opts),batch?ticks:null,frameClock)
  // Only a second accepted tick restores the held state. A skipped
  // surface or a one-tick transition leaves it for the next sample.
  if(batch&&plan.pulse&&g.tick()>tickBeforeStep+1)controlKey=edge
  if(batch&&levels&&g.levelFlags()!==0)levels.observe(g,JSON.parse(g.levelStatus()))
  // The game has returned to the owner. A drawn picture can predate the
  // completed batch, and a skipped surface can follow synchronous steps.
  inputTick=frameClock.inputTick(g.tick(),inputTick)
  if (!submittedFrame) {
    send('skip',{sequence:data.sequence,tick:pictureTick,...(pictureState&&{pictureState}),...(inputTick&&{inputTick})})
    return
  }
  if(hold){
    stream()
    hold.draws++
    completeLater()
    const found=renderer.tilesFound(),ms=now()-hold.since
    hold.until=GpuPolicy.hold(found!==undefined,!!found,ms,hold.until??-2)
    if(hold.until===-1){restored={found:!!found,draws:hold.draws,ms:Math.round(ms)};hold=null}
    send('skip',{sequence:data.sequence,tick:g.tick(),...(inputTick&&{inputTick})});return
  }
  shownTick=pictureTick
  syncArcadeVideosAfterDraw(pictureTick,data)
  // The page copies the eyes into the headset layer. Chromium 147 crashes
  // uploading a WebGPU canvas bitmap to WebGL, so the eyes pass through a 2D
  // canvas. The page's own canvas keeps the frame as a mirror.
  const image=stereo?await copyEyes():null
  if(cellFeed){
    cellFeed.tick(renderer,g)
    if(cellFeed.frame%240===1)send('level',{phase:'cells',...cellFeed.report()})
  }
  if(cameraArm){cameraArm.tick=pictureTick;cameraArm.frame=renderer.frame_number()}
  const submitted=now()
  // Before opening controls are usable, only opted-in startup maps may load.
  // A completed upload affects the next draw. Sample before and after dispatch
  // so this frame cannot claim detail while applying or requesting more work.
  const settled=()=>!materialRequests.length&&!activeLoads&&!activePages&&!complete.length&&!backgroundRequest
  const detail=!data.deferDetail&&settled()
  if(!data.deferDetail)stream(data.earlyOnly,!!data.curtain)
  const streamed=now()
  if(!batch)state(false,cameraArm?.resolved)
  const refreshed=mustRefresh
  mustRefresh = false
  const matrix = renderer.matrix()
  const breakdown=renderer.cpu()
  // The first submitted frame of a resident world owns the new lighting,
  // geometry and memory figures. A skipped surface must retain the cut.
  const fullReport=rebuildLevel||refreshed||data.reportDisplay||data.liveEdit?.requestShadowSnapshot
  if(fullReport||(data.sequence&31)===0||data.auditReplay){
     rebuildLevel=false
     // The report reads the latest timestamp row without taking it, so it goes first.
     const snapshot=JSON.parse(!fullReport&&renderer.frameReport?renderer.frameReport():renderer.report())
     const cpu=g.timings(),gpu=renderer.timings()
     const budgets = typeof g.budgetTelemetry === 'function' ? JSON.parse(g.budgetTelemetry()) : undefined
     send('statistics',{gpu,cpu,level:levels?source.game.scene:null,inheritedMaterials:snapshot.inheritedMaterials,renderer:snapshot.mode==='planar'?'planar':'spatial',plane:snapshot.plane,interface:snapshot.interface,bytes:snapshot.memoryEstimate,memoryBudgetMiB:snapshot.tier?.gpuBudgetMiB,memoryPools:snapshot.memoryPools,scalableTargetBytes:snapshot.scalableTargetBytes,gi:snapshot.lighting.bytes,lights:snapshot.localLights,...(snapshot.omittedLights&&{omittedLights:snapshot.omittedLights}),pluginLights:snapshot.pluginLights,grade:snapshot.grade,optics:snapshot.optics,localShadows:snapshot.localShadows,localLightShadowModes:snapshot.localLightShadowModes,sunCascadeRefresh:snapshot.sunCascadeRefresh,sunShadows:snapshot.shading?.sunShadows,...(snapshot.sunShadowAttribution&&{sunShadowAttribution:snapshot.sunShadowAttribution}),opaqueTriangles:snapshot.opaqueTriangles,overdraw:snapshot.overdraw,timing:snapshot.timing,probes:snapshot.lighting,
        internal:snapshot.internal,upscaling:snapshot.shading?.upscaling,shading:snapshot.shading,jitter:snapshot.jitter,sky:snapshot.sky,terrainLayers:snapshot.terrainLayers,effects:snapshot.effects,programs:snapshot.graphics,atmosphere:snapshot.atmosphere,slots:snapshot.materials,visibility:snapshot.geometry,
        profile:snapshot.profile,device:snapshot.device,frame:snapshot.frame,tick:pictureTick,output:snapshot.output,
        ...(snapshot.gpuFault&&{gpuFault:snapshot.gpuFault}),
        ...(budgets&&{budgets}),
        ...(snapshot.virtualTexture?.enabled&&{virtualTexture:{...snapshot.virtualTexture,layers:undefined,transfer:virtualPages.report(),...(restored&&{restored})}})},[gpu.buffer,cpu.buffer])
  }
  const feedback=interfacePack?renderer.interface_feedback():null
  const failedDetail=failedDetails.size?[...failedDetails.values()]:[]
  const settledNow=detail&&settled()
  completeLater()
  send('frame',{matrix,...(pictureState&&{pictureState}),...(enhancedInput&&{enhancedInput}),frame:renderer.frame_number(),...(inputTick&&{inputTick}),alpha,interface:feedback?JSON.parse(feedback):null,tick:pictureTick,simulation:drawn-before,encode:submitted-drawn,stream:streamed-submitted,
      ...(data.earlyOnly&&{earlyMaterials:earlyMaterials()}),
      ...(data.curtain&&{view:openingView()}),
      ...(cameraArm&&{cameraArm}),...((views.length||image)&&{views:JSON.parse(renderer.viewLayout()).views.map(v=>v.port)}),...(image&&{stereo:image}),
      breakdown,worker:now()-before,memory:decoders.reduce((sum,d)=>sum+d.bytes,wasm.memory.buffer.byteLength),
      detail:settledNow,detailComplete:settledNow&&failedDetail.length===0,...(failedDetail.length&&{failedDetail}),
      complete:Math.max(1,held.size-activeLoads-activePages-complete.length),sequence:data.sequence},image?[matrix.buffer,image]:[matrix.buffer])
  // Read the state actually played, after posting the last frame so the
  // digest's cost is outside its receipt time.
  if(data.auditReplay&&pictureTick===data.stopAtTick)
    send('replayAudit',{tick:pictureTick,digest:g.digest(),camera:cameraArm?.resolved??lens,seconds,alpha})
}
function checkpoint(id) {
  if (!g) return
  // The state lets this build open the save at once. A recovery save does without: it is
  // written when something has failed, and asks the game for as little as possible.
  let kept,state
  if(id!=='recovery')try{kept=g.keep();state=kept.state(manifest.build)}catch{}
  const record=kept?.record()??g.save()
  kept?.free()
  send('snapshot',{id,tick:g.tick(),record,state,hud:JSON.parse(g.hud()),interface:interfacePack?renderer.interface_snapshot():null})
}
function changed() {
  armActive=false
  // A new clock owes no time, so no picture has to wait for a tick.
  lastAcousticsJson=''
  frameClock.reset();ticksRetired=false;queuedThrough=0;mustRefresh=true;controlKey=null;shownTick=-1
  state(true)
}
function resolveControls(proposal,init=false){
   if(init)layout=JSON.stringify(manifest.presentation?.controls??source.game.play?.controls??null)
   const result=JSON.parse(g.bindings(layout,JSON.stringify(proposal)))
   remap=proposal
   return result
}
async function handle(data) {
  const {op,id}=data
  // A load, edit or command can change a run at the same tick. A reset leaves a run that stands at its
  // opening alone, and then the ticks that are ready still belong to it.
  if(ticks&&op!=='frame'&&op!=='unseen'&&op!=='reset'){ticks.stop();ticksRetired=true}
  switch (op) {
    case 'init': return start(data)
    case 'frame': return render(data)
    case 'unseen': return streamUnseen(data)
    case 'acoustics':
      // Sound plays without occlusion if this cannot start.
      if(data.speakerHandle!==undefined)speakerHandle=data.speakerHandle?BigInt(data.speakerHandle):0n
      occlusion?.free()
      try{occlusion=new (await import('./audio.mjs')).Occlusion(SoundProbe,data.config)}
      catch{occlusion=null}
      syncSpeakerGameAcoustics()
      return
    case 'retryDetail': {
      const entries = [...failedDetails.values()]
      let retried = 0
      const pages = []
      for (const entry of entries) {
        if (entry.kind === 'mesh') {
          failed.delete(entry.id)
          if (entry.id !== 0) held.delete(entry.id)
          pages.push(entry.name)
          retried++
        } else if (entry.kind === 'material') {
          failed.delete(-entry.id - 1)
          const layer = (scenery?.materials || []).find(l => l.slot === entry.id)
          materialRequests.push({slot: entry.id, edge: entry.edge || 512, extra: !!entry.extra, flags: layer?.flags ?? 0, early: layer?.loadEarly})
          pages.push(entry.name)
          retried++
        } else if (entry.kind === 'sky') {
          backgroundRequest = !!streamPolicy.e.pe_stream_background(reduced(),!!(skyMap?.length&&scenery?.backgroundWidth))
          pages.push(entry.name)
          retried++
        }
      }
      retried += virtualPages.retry()
      failed.clear()
      failedDetails.clear()
      if (retried > 0) mustRefresh = true
      send('embedResult', {id, value: {retried, pages}})
      return
    }
    case 'embed': {
      try {
        const {gameControls}=await import('./embed.mjs')
        const api=gameControls(g)
        if(!Object.hasOwn(api,data.method))throw Error('Unsupported embedding operation')
        const value=await api[data.method](...data.args)
        if(data.method==='sequence'){
          const action=data.args[0].op
          syncSequence(action,action==='step'||action==='seek'?JSON.parse(g.sequence_status()):value)
        }
        send('embedResult',{id,value})
      } catch(e) { send('embedResult',{id,error:message(e)}) }
      return
    }
    case 'rebind':{
      try{
        let proposal=data.reset?{}:{...remap,...data.remap}
        if(data.ref){
          if(data.key===null)delete proposal[data.ref]
          else proposal={...proposal,[data.ref]:data.key}
        }
        const mapping=resolveControls(proposal)
        send('bindings',{mapping,remap,loading:data.loading})
      }catch(e){send('bindingError',{reason:message(e),loading:data.loading})}
      return
    }
    case 'reset':
      if(typeof disposeAutoVideos==='function')disposeAutoVideos()
      if(typeof videoSurfaces!=='undefined')videoSurfaces?.dispose()
      if(typeof lastAcousticsJson!=='undefined')lastAcousticsJson=''
      saveOpening.leave() // Or its run would take the place of the new one.
      try{
        await navigate(next=>next.reset(data.seed,data.seat,data.level),undefined,data)
        if(!ticks?.has_live?.(g))ticks?.stop()
        if(typeof initEnhancedInput==='function')initEnhancedInput()
        return send('reset',{id})
      }catch(e){ticks?.stop();return send('invalid',{id,reason:message(e)})}
    case 'progress':
      try{g.offerProgress(JSON.stringify(data.document))}
      catch(e){send('notice',{text:'Your progress could not be read. '+message(e)})}
      return
    case 'save': return checkpoint(id)
    case 'restore':return saveOpening.start(data)
    case 'leaveSave':return saveOpening.leave()
    case 'seek':
      try {await navigate(next=>next.seek(data.tick));send('seeked',{id,tick:g.tick()})}
      catch(e){send('invalid',{id,reason:message(e)})}
      return
    case 'output':
      // Another output mode or display range: a new surface configuration.
      rendererOptions={...rendererOptions,...data.output}
      suspended=true
      await connect()
      suspended=false
      send('recovered',{id,quality,tick:g.tick()})
      return
    case 'quality':
      if (quality===data.quality) return send('recovered',{id,quality,tick:g.tick()})
      quality=data.quality
      if(data.traces!==undefined)rendererOptions={...rendererOptions,traces:data.traces}
      suspended=true
      await connect()
      suspended=false
      send('recovered',{id,quality,tick:g.tick()})
      return
    case 'video': {
      const action=data.action||'sync'
      try{
        if(action==='frame'&&data.trackId){
          const ok=bridgedVideos.ingestFrame(data.trackId,data.frame,data.width,data.height,data.ptsNs)
          const meta=autoVideoTracks.get(data.trackId)
          if(ok&&meta)meta.hasFrame=true
          return
        }
        if(action==='open'&&data.trackId){
          const mgr=await ensureVideoSurfaces()
          if(!mgr)throw Error('Video surface manager unavailable')
          mgr.openVideoElement(data.trackId,data.source??data.url,data.options||{})
          if(typeof data.tickRateHz==='number'&&data.tickRateHz>0)videoTickRateHz=data.tickRateHz
          send('video',{id,action,trackId:data.trackId,stats:mgr.getStats(data.trackId)})
        }else if(action==='openWebCodecs'&&data.trackId){
          const mgr=await ensureVideoSurfaces()
          if(!mgr)throw Error('Video surface manager unavailable')
          mgr.openWebCodecs(data.trackId,data.config||{},data.options||{})
          send('video',{id,action,trackId:data.trackId,stats:mgr.getStats(data.trackId)})
        }else if(action==='decodeChunk'&&data.trackId&&data.chunk){
          const mgr=await ensureVideoSurfaces()
          const ok=Boolean(mgr?.decodeChunk(data.trackId,data.chunk))
          send('video',{id,action,trackId:data.trackId,ok})
        }else if(action==='pause'){
          videoPaused=Boolean(data.paused)
          send('video',{id,action,paused:videoPaused})
        }else if(action==='skip'){
          videoSkipped=Boolean(data.skipped)
          send('video',{id,action,skipped:videoSkipped})
        }else if(action==='close'&&data.trackId){
          const closed=Boolean(videoSurfaces?.close(data.trackId))||bridgedVideos.close(data.trackId)
          send('video',{id,action,trackId:data.trackId,closed})
        }else if(action==='dispose'){
          videoSurfaces?.dispose()
          bridgedVideos.dispose()
          send('video',{id,action,disposed:true})
        }else if(action==='stats'){
          const all=[...(videoSurfaces?videoSurfaces.ids().map(tid=>videoSurfaces.getStats(tid)):[]),
            ...bridgedVideos.ids().map(tid=>bridgedVideos.getStats(tid))]
          send('video',{id,action,tracks:all})
        }
      }catch(e){send('invalid',{id,reason:message(e)})}
      return
    }
  }
}
// A page whose graphics crashed twice is refused an adapter until it reloads,
// which reads like a computer without a graphics processor. Only the latter is
// told to look at its settings. `device_lost` leads to the advice to reload.
const secondFailure=e=>(GpuPolicy.second(!!e?.unavailable,adapterSeen)?'device_lost: ':'')+message(e)
async function recover(e,request){
   // What fails on a lost device can give any reason.
   const reason = renderer&&graphics?.lost?'device_lost: '+graphics.lost:message(e)
   const at=performance.now()
   // A program that stopped on an error of its own takes no more calls. The page still needs the reason.
   let action=0
   try{if(g)action=GpuPolicy.recover(reason,!!e?.final,!!e?.unavailable,opened,recoveryCount,at-lastLoss)}catch{}
   if(action===1){
       // Nothing was playable yet, so nothing needs saving or restoring. One
       // new start tells a crash from a device that cannot run the game. The
       // browser first needs a moment to replace its GPU process.
       recoveryCount++
       console.warn('Starting the graphics again. '+reason)
       progress(.66,'Restarting the graphics')
       try{
           await pause(GpuPolicy.delay())
           // After one crash the browser offers an adapter again. Look now,
           // because a second crash would hide it.
           adapterSeen||=!!await self.navigator.gpu.requestAdapter().catch(()=>null)
           await connect(true)
           return true
       }catch(second){return fatal(secondFailure(second))}
   }
   if(action>=2){
       recoveryCount=action-1
       lastLoss=at
       suspended=true
       checkpoint('recovery')
       send('recovering',{reason,tick:g.tick()})
       try{
           await connect(true)
           suspended=false
           send('recovered',{id:request.op==='quality'?request.id:undefined,quality,tick:g.tick()})
           return true
       }catch(second){return fatal(secondFailure(second))}
   }
   fatal(reason)
}
function fatal(reason){
   suspended=true
   if(typeof disposeAutoVideos==='function')disposeAutoVideos()
   if(typeof closeEnhancedInput==='function')closeEnhancedInput()
   if(typeof videoSurfaces!=='undefined')videoSurfaces?.dispose()
   saveOpening.leave()
   let tick=0
   if(g){
       try{checkpoint('recovery')}catch{}
       try{tick=g.tick()}catch{}
   }
   send('error',{reason,tick})
}
let work=Promise.resolve()
// Run `step` between two messages.
function turn(step){
  const done=work.then(step)
  work=done.catch(()=>{})
  return done
}
// This worker keeps all WebGPU objects. An opt-in atomic build can run the
// simulation on another worker with the same module and memory and its own
// stack. The default module has no dependency on shared memory or isolation.
async function openPageStore(){
  const {openKept}=await import('./keep.mjs')
  return openKept(true,import.meta.url)
}
// Warm engine code only during a slow first graphics connection. The worker
// receives the compiled module, never its instance, memory, queues or ports.
// No playback, save, user input or user progress is offered to its session.
function warmModule(module) {
  if(!(module instanceof WebAssembly.Module))return false
  const imports=WebAssembly.Module.imports(module)
  return imports.length===1&&imports[0].kind==='memory'&&
    imports[0].module==='env'&&imports[0].name==='memory'
}
function warmBytes(bytes) {
  return bytes instanceof Uint8Array||bytes instanceof ArrayBuffer
}
function startSimulationWarmup(manifest,levels,external,module,world,orders,tiles) {
  if(manifest.presentation?.startup?.prewarmSimulation!==true||
     manifest.typedScripts!==true||!levels?.index||levels.index.stream||external||
     typeof Worker!=='function'||!warmModule(module)||
     navigator.hardwareConcurrency<4||navigator.deviceMemory<4||
     !warmBytes(world)||!warmBytes(orders)||(tiles&&!warmBytes(tiles))||
     world.byteLength+orders.byteLength+(tiles?.byteLength??0)>32*1024*1024)return
  let worker
  const stop=()=>{worker?.terminate();worker=null}
  const timer=setTimeout(()=>{
    try{
      worker=new Worker(new URL('./runtime.mjs?simulation-prewarm',import.meta.url),
        {type:'module',name:'PsychoEngine simulation warmup'})
      worker.onerror=e=>{e.preventDefault();stop()}
      // Even when an input is a view into a larger allocation, send only
      // that range. Transfer newly allocated buffers, never the originals.
      const copy=x=>new Uint8Array(x instanceof ArrayBuffer?new Uint8Array(x):x)
      const data={module,world:copy(world),orders:copy(orders),tiles:tiles?copy(tiles):null}
      worker.postMessage(data,[data.world.buffer,data.orders.buffer,...(data.tiles?[data.tiles.buffer]:[])])
    }catch{stop()}
  },2400)
  return ()=>{clearTimeout(timer);stop()}
}
async function warmSimulation({module,world,orders,tiles},bindings) {
  // A module with any callable import could publish work outside this
  // instance. Recheck the contract here before loading any bindings.
  const owned=x=>x instanceof Uint8Array&&x.buffer instanceof ArrayBuffer&&
    x.byteOffset===0&&x.byteLength===x.buffer.byteLength
  if(!warmModule(module)||!owned(world)||!owned(orders)||(tiles&&!owned(tiles)))return
  const {initSync,Game}=await bindings()
  initSync({module})
  const source=new TextDecoder().decode(world)
  const game=tiles?Game.with_navigation(source,orders,tiles):new Game(source,orders)
  try{
    if(game.tick()===0&&game.levelFlags()===0)game.advanceLevelsProfiled(4)
  }finally{game.free()}
}
let readerURL=null,readWorker=false,gpuWorkerMode=false,warmWorker=false
try{
  readerURL=new URL('./runtime.mjs?geometry-reads',import.meta.url)
  const search=new URL(import.meta.url).search
  readWorker=search===readerURL.search
  gpuWorkerMode=search==='?gpu'
  warmWorker=search==='?simulation-prewarm'
}catch{}
// The worker that owns WebGPU, if one does, and whether another one is worth a
// try after it failed.
let gpuWorker=null,gpuHost=null,gpuBindings=null,gpuStarts=true
let takeCanvas
const gpuInbox=[]
function startGpuWorker(bindings){
  gpuBindings=bindings
  if(gpuWorker||!gpuStarts||typeof Worker==='undefined'||typeof OffscreenCanvas==='undefined'||
     !(output instanceof OffscreenCanvas)||rendererOptions?.submitThread===false||
     typeof bindings.attachGpuSubmitWorker!=='function')return
  let worker
  try{
    worker=new Worker(new URL('./runtime.mjs?gpu',import.meta.url),{type:'module',name:'PsychoEngine gpu submit'})
    bindings.attachGpuSubmitWorker(output,worker,{
      onAdapterSeen(){adapterSeen=true},
      onDeviceOpened(lost){
        adapterSeen=true
        graphics={device:{lost},lost:null,since:0,failed:false}
      },
      onDeviceLost(reason){if(worker===gpuWorker)deviceLost(graphics,reason)},
      onWorkerLost(reason,started){
        if(worker!==gpuWorker)return
        console.warn(reason)
        gpuWorker=null
        gpuEnded=reason
        gpuStarts=started
        graphics??={device:{lost:Promise.resolve()},lost:null,since:0,failed:false}
        deviceLost(graphics,reason)
      },
    })
    gpuWorker=worker
  }catch{
    worker?.terminate()
  }
}
// The canvas is lost with a graphics worker that had to be ended. Chrome never
// shows one again either that was drawn on from a worker when its graphics
// process died. Only the page can put another one in place.
async function renewCanvas(){
  if(!renews)throw Object.assign(Error('device_lost: The graphics worker had to be stopped, and this page has no other canvas for it.'),{final:true})
  gpuWorker?.terminate()
  gpuWorker=gpuEnded=null
  output=await new Promise(resolve=>{takeCanvas=resolve;send('canvas')})
  startGpuWorker(gpuBindings)
}
async function runGpuWorker(boot){
  const bindings=await import('./player.js')
  gpuHost=bindings.createGpuSubmitWorkerHost(self,{canvas:boot.canvas,syncSab:boot.syncSab})
  const queued=gpuInbox.splice(0)
  for(const msg of queued)gpuHost.handleMessage(msg)
}
let ticks,tickRuntime,tickWorker,pageWorker,discardWorker,simulationThreads
let ticksRetired=false
let queuedThrough=0
const helpers=[]
function startHelpers(bindings,module,memory,count,op,role,name){
  for(let i=0;i<count;i++){
    let worker
    try{
      worker=new Worker(new URL('./runtime.mjs?'+op,import.meta.url),{type:'module',name:`PsychoEngine ${name} ${i+1}`})
      worker.onerror=worker.onmessageerror=()=>console.warn(`Worker for ${name} unavailable`)
      worker.postMessage({op:op+'-worker',module,memory,thread:bindings.pe_thread_stack?.(role)})
      helpers.push(worker)
    }catch{
      worker?.terminate()
      break
    }
  }
}
function startTicks(bindings,module,memory){
  if(!bindings.pe_cpu_run||tickWorker)return
  const plan=streamPolicy.e.pe_worker_plan(navigator.hardwareConcurrency||0)
  if(!(plan&1))return
  try{
    tickWorker=new Worker(new URL('./runtime.mjs?simulation',import.meta.url),{type:'module',name:'PsychoEngine simulation'})
    const failed=()=>{
      ticks?.free()
      ticks=null
      console.warn('Simulation worker unavailable. Continuing on the player worker.')
    }
    tickWorker.onerror=failed
    tickWorker.onmessageerror=failed
    tickWorker.postMessage({op:'tick-worker',module,memory,thread:bindings.pe_thread_stack?.(1)})
    tickRuntime=bindings
    ticks=new bindings.PendingTick()
    if(bindings.pe_prepare_run)startHelpers(bindings,module,memory,plan>>>3&7,'prepare',2,'draw lists')
    if(bindings.pe_crew_run)startHelpers(bindings,module,memory,simulationThreads?simulationThreads-1:plan>>>6,'crew',5,'physics')
    if(bindings.pe_discard_run && (plan&2))startDiscard(module,memory)
    if(bindings.pe_page_run && (plan&4))startPages(module,memory)
  }catch{
    tickWorker?.terminate()
    ticks=null
  }
}
function startDiscard(module,memory){
  try{
    discardWorker=new Worker(new URL('./runtime.mjs?discard',import.meta.url),{type:'module',name:'PsychoEngine snapshot cleanup'})
    discardWorker.onerror=discardWorker.onmessageerror=()=>console.warn('Snapshot worker unavailable. Releasing snapshots locally.')
    discardWorker.postMessage({op:'discard-worker',module,memory,thread:tickRuntime.pe_thread_stack?.(4)})
  }catch{
    discardWorker?.terminate()
  }
}
function startPages(module,memory){
  try{
    pageWorker=new Worker(new URL('./runtime.mjs?geometry',import.meta.url),{type:'module',name:'PsychoEngine geometry'})
    pageWorker.onerror=pageWorker.onmessageerror=()=>{pageWorker=null}
    pageWorker.postMessage({op:'page-worker',module,memory,thread:tickRuntime.pe_thread_stack?.(3)})
  }catch{pageWorker=null}
}
async function runTicks({module,memory,op,thread}){
  const bindings=await import('./player.js')
  bindings.initSync({module,memory,thread,thread_stack_size:2097152})
  if(op==='discard-worker')bindings.pe_discard_run()
  else if(op==='page-worker')bindings.pe_page_run()
  else {
    // Panic=abort skips Rust destructors. Only this worker can know its
    // callback has stopped. Never retire a live worker on a timeout.
    try{
      if(op==='prepare-worker')bindings.pe_prepare_run()
      else if(op==='crew-worker')bindings.pe_crew_run()
      else bindings.pe_cpu_run()
    }catch(error){
      bindings.pe_prepare_stopped?.()
      throw error
    }
  }
}
self.onmessage=e=>{
  if(warmWorker){
    self.onmessage=null
    warmSimulation(e.data,()=>import('./player.js')).catch(()=>{}).finally(()=>self.close())
    return
  }
  if(readWorker){
    fetchPages(e.data).catch(e=>{setTimeout(()=>{throw e},0)})
    return
  }
  if(gpuWorkerMode||e.data?.op==='gpu-worker'){
    if(e.data?.op==='gpu-worker'){
      gpuWorkerMode=true
      runGpuWorker(e.data).catch(reason=>{setTimeout(()=>{throw reason})})
    }else if(gpuHost){
      gpuHost.handleMessage(e.data)
    }else{
      gpuInbox.push(e.data)
    }
    return
  }
  if(e.data.op==='tick-worker'||e.data.op==='page-worker'||e.data.op==='prepare-worker'||e.data.op==='crew-worker'||e.data.op==='discard-worker'){
    runTicks(e.data).catch(reason=>{setTimeout(()=>{throw reason})})
    return
  }
  // A recovery waits for it, and with it all other messages.
  if(e.data.op==='canvas')return takeCanvas(e.data.canvas)
  work=work.then(()=>handle(e.data)).catch(error=>recover(error,e.data))
}
