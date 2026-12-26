// Runs in the development browser page only when `editable: true`.
// Never linked or copied into standalone exported games.
export function installLiveEdit(config = {}) {
  if (globalThis.__liveEdit) return
  const MODES = [
    'presented', 'color', 'albedo', 'normals', 'material',
    'direct', 'indirect', 'bounce', 'specular', 'shadow',
    'fog', 'emission', 'localRadiance', 'airVisibility',
    'depth', 'velocity', 'ids', 'materialIds', 'wireframe', 'cost',
  ]
  // As many as the renderer can mark at once.
  const MOST = 256
  const OVERLAYS = ['bounds', 'colliders', 'navigation', 'skeleton', 'joints', 'shadowCasters']

  const audioContexts = new Set()
  const NativeAudioCtx = globalThis.AudioContext || globalThis.webkitAudioContext
  if (typeof NativeAudioCtx === 'function') {
    const WrappedAudioCtx = function (...args) {
      const ctx = new NativeAudioCtx(...args)
      audioContexts.add(ctx)
      return ctx
    }
    WrappedAudioCtx.prototype = NativeAudioCtx.prototype
    globalThis.AudioContext = WrappedAudioCtx
    if (globalThis.webkitAudioContext) globalThis.webkitAudioContext = WrappedAudioCtx
  }

  let workerRef = null
  let pickSeq = 0
  const pendingPicks = new Map()
  let hoverInFlight = false
  let lastHoverAt = 0
  let lastFlyAt = 0
  let pointerDown = null
  let looking = false
  let lastMouse = null
  let hadPointerLock = false
  let lastGameCamera = { eye: [0, 5, 10], target: [0, 0, 0], fov: 50 }
  let lastMatrix = null
  let latestMeta = null
  let shadowHighlightBounds = null
  let resampleShadowFrames = 0
  let requestShadowSnapshot = false
  const listeners = new Set()

  const state = {
    editable: true,
    paused: false,
    frozenTick: null,
    viewMode: 'presented',
    overlays: [],
    xray: false,
    isolate: false,
    highlightSelected: true,
    shadowPanelOpen: false,
    freezeShadows: true,
    shadowHighlight: null,
    camera: { eye: [0, 5, 10], target: [0, 0, 0], fov: 50, yaw: 0, pitch: -0.35, speed: 10 },
    selection: [],
    hover: null,
    gizmoMode: 'translate',
    historyOpen: false,
    revision: config.revision || null,
    build: config.build || null,
  }

  function cleanShadowHighlight(hl) {
    if (!hl || typeof hl !== 'object') return null
    const out = {}
    for (const key of ['rowId', 'cascade', 'asset', 'lod', 'bucket']) {
      if (typeof hl[key] === 'string' && hl[key].length > 0) out[key] = hl[key]
    }
    return Object.keys(out).length ? out : null
  }

  const held = new Set()
  // Where the hand holds objects that the project still has elsewhere.
  let inHand = []

  const emit = () => {
    for (const fn of listeners) {
      try { fn(snapshot()) } catch {}
    }
  }

  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v))
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
  const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
  const scale = (a, s) => [a[0] * s, a[1] * s, a[2] * s]
  const len = a => Math.hypot(a[0], a[1], a[2])
  const norm = a => { const l = len(a); return l > 1e-6 ? [a[0] / l, a[1] / l, a[2] / l] : [0, 0, -1] }
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]

  function syncYawPitchFromCamera() {
    const d = norm(sub(state.camera.target, state.camera.eye))
    state.camera.yaw = Math.atan2(d[0], -d[2])
    state.camera.pitch = Math.asin(clamp(d[1], -0.999, 0.999))
  }

  function updateTargetFromAngles(dist = null) {
    const prevDist = dist ?? Math.max(1.0, len(sub(state.camera.target, state.camera.eye)))
    const cp = Math.cos(state.camera.pitch)
    const dir = [Math.sin(state.camera.yaw) * cp, Math.sin(state.camera.pitch), -Math.cos(state.camera.yaw) * cp]
    state.camera.target = add(state.camera.eye, scale(dir, prevDist))
  }

  function stepFreeFly(nowMs) {
    if (!state.paused) { lastFlyAt = nowMs; return }
    const dt = lastFlyAt ? clamp((nowMs - lastFlyAt) * 0.001, 0, 0.1) : 0
    lastFlyAt = nowMs
    if (!dt || !held.size) return
    const forward = norm(sub(state.camera.target, state.camera.eye))
    const right = norm(cross(forward, [0, 1, 0]))
    let move = [0, 0, 0]
    if (held.has('KeyW') || held.has('ArrowUp')) move = add(move, forward)
    if (held.has('KeyS') || held.has('ArrowDown')) move = sub(move, forward)
    if (held.has('KeyD') || held.has('ArrowRight')) move = add(move, right)
    if (held.has('KeyA') || held.has('ArrowLeft')) move = sub(move, right)
    if (held.has('KeyE') || held.has('Space')) move = add(move, [0, 1, 0])
    if (held.has('KeyQ') || held.has('KeyC')) move = sub(move, [0, 1, 0])
    const mLen = len(move)
    if (mLen < 1e-6) return
    const boost = held.has('ShiftLeft') || held.has('ShiftRight') ? 3.0 : 1.0
    const delta = scale(norm(move), state.camera.speed * boost * dt)
    state.camera.eye = add(state.camera.eye, delta)
    state.camera.target = add(state.camera.target, delta)
    emit()
  }

  function getCanvas() {
    return document.getElementById('world') || document.getElementById('valley') || document.querySelector('canvas')
  }

  function isStudioEvent(e) {
    const host = document.getElementById('__pe-studio-root')
    if (!host) return false
    const path = e.composedPath ? e.composedPath() : [e.target]
    return path.includes(host)
  }

  function isTextInput(e) {
    const path = e.composedPath ? e.composedPath() : [e.target]
    return path.some(el => el && ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName))
  }

  function requestPick(u, v, { kind = 'hover', shift = false } = {}) {
    if (!workerRef) return Promise.resolve({ hit: false, reason: 'worker not ready' })
    const cu = clamp(u, 0, 1), cv = clamp(v, 0, 1)
    const id = ++pickSeq
    return new Promise(resolve => {
      const timer = setTimeout(() => {
        pendingPicks.delete(id)
        resolve({ hit: false, reason: 'pick timeout' })
      }, kind === 'hover' ? 2000 : 15000)
      pendingPicks.set(id, result => { clearTimeout(timer); resolve(result) })
      workerRef.postMessage({ op: 'livePick', id, u: cu, v: cv, kind, shift })
    })
  }

  /** What stands where in the revision that is being drawn. `ids` get full rows for a selection. */
  function requestScene(ids = [], entities = true) {
    if (!workerRef) return Promise.resolve(null)
    const id = ++pickSeq
    return new Promise(resolve => {
      const timer = setTimeout(() => { pendingPicks.delete(id); resolve(null) }, 30000)
      pendingPicks.set(id, result => { clearTimeout(timer); resolve(result) })
      workerRef.postMessage({ op: 'liveScene', id, ids, entities })
    })
  }

  function applySelectPick(result, shift) {
    if (!result?.hit || !result.tag) {
      if (!shift) {
        state.selection = []
        emit()
      }
      return state.selection
    }
    const item = {
      entity: result.entity ?? null,
      tag: result.tag,
      kind: result.kind ?? 'entity',
      materialSlot: result.materialSlot ?? null,
      material: result.material ?? null,
      materialClass: result.materialClass ?? null,
      worldPos: result.worldPos ?? null,
      axialDepth: result.axialDepth ?? null,
      deviceDepth: result.deviceDepth ?? null,
      pixel: result.pixel ?? null,
      components: result.components ?? undefined,
    }
    const key = x => x.entity || ('#' + x.tag)
    if (shift) {
      const idx = state.selection.findIndex(x => key(x) === key(item))
      if (idx >= 0) state.selection.splice(idx, 1)
      else if (state.selection.length < MOST) state.selection.push(item)
    } else {
      state.selection = [item]
    }
    emit()
    return state.selection
  }

  function setPaused(next) {
    const target = Boolean(next)
    if (target === state.paused) return snapshot()
    state.paused = target
    held.clear()
    looking = false
    pointerDown = null
    if (target) {
      hadPointerLock = !!document.pointerLockElement
      if (document.pointerLockElement) {
        try { document.exitPointerLock() } catch {}
      }
      for (const ctx of audioContexts) {
        try { if (ctx.state === 'running') ctx.suspend() } catch {}
      }
      state.frozenTick = latestMeta?.tick ?? null
      requestShadowSnapshot = true
      if (lastGameCamera?.eye && lastGameCamera?.target) {
        state.camera.eye = [...lastGameCamera.eye]
        state.camera.target = [...lastGameCamera.target]
        state.camera.fov = Number(lastGameCamera.fov) || 50
        syncYawPitchFromCamera()
      }
      lastFlyAt = performance.now()
    } else {
      state.frozenTick = null
      state.hover = null
      for (const ctx of audioContexts) {
        try { if (ctx.state === 'suspended') ctx.resume() } catch {}
      }
      if (hadPointerLock) {
        hadPointerLock = false
        const canvas = getCanvas()
        try { canvas?.requestPointerLock?.() } catch {}
      }
    }
    emit()
    return snapshot()
  }

  function frameSelection() {
    const around = globalThis.__studioAround?.()
    if (around) {
      const dir = norm(sub(state.camera.eye, state.camera.target))
      state.camera.target = scale(add(around.lo, around.hi), 0.5)
      state.camera.eye = add(state.camera.target, scale(dir, Math.max(2.5, len(sub(around.hi, around.lo)) * 1.2)))
      syncYawPitchFromCamera()
      emit()
      return true
    }
    const pts = state.selection.map(s => s.worldPos).filter(p => Array.isArray(p) && p.length === 3)
    if (pts.length) {
      const center = [0, 0, 0]
      for (const p of pts) { center[0] += p[0]; center[1] += p[1]; center[2] += p[2] }
      center[0] /= pts.length; center[1] /= pts.length; center[2] /= pts.length
      let radius = 1.5
      for (const p of pts) radius = Math.max(radius, len(sub(p, center)) + 1.2)
      const dir = norm(sub(state.camera.eye, state.camera.target))
      const dist = Math.max(2.5, radius * 2.6)
      state.camera.target = center
      state.camera.eye = add(center, scale(dir, dist))
      syncYawPitchFromCamera()
      emit()
      return true
    }
    const b = shadowHighlightBounds
    if (b && Array.isArray(b.min) && Array.isArray(b.max) && b.min.length === 3 && b.max.length === 3) {
      const center = [
        (b.min[0] + b.max[0]) * 0.5,
        (b.min[1] + b.max[1]) * 0.5,
        (b.min[2] + b.max[2]) * 0.5,
      ]
      const radius = Math.max(1.0, len(sub(b.max, b.min)) * 0.5)
      const dir = norm(sub(state.camera.eye, state.camera.target))
      const dist = Math.max(2.5, radius * 2.4)
      state.camera.target = center
      state.camera.eye = add(center, scale(dir, dist))
      syncYawPitchFromCamera()
      emit()
      return true
    }
    return false
  }

  function setMode(mode) {
    if (!MODES.includes(mode)) throw Error('Unknown live view mode: ' + mode)
    state.viewMode = mode
    emit()
    return state.viewMode
  }

  function cycleMode(step = 1) {
    const idx = MODES.indexOf(state.viewMode)
    const next = MODES[(idx + step + MODES.length) % MODES.length]
    return setMode(next)
  }

  function toggleOverlay(name, force) {
    if (!OVERLAYS.includes(name)) throw Error('Unknown overlay: ' + name)
    const has = state.overlays.includes(name)
    const want = force === undefined ? !has : Boolean(force)
    if (want && !has) state.overlays = [...state.overlays, name]
    else if (!want && has) state.overlays = state.overlays.filter(x => x !== name)
    emit()
    return state.overlays
  }

  function framePayload() {
    stepFreeFly(performance.now())
    const active = state.paused || state.viewMode !== 'presented' || state.overlays.length > 0 || state.isolate
    const resampling = resampleShadowFrames > 0
    if (resampling) resampleShadowFrames--
    const freezeShadows = state.paused && state.freezeShadows && !resampling
    const reqSnap = requestShadowSnapshot || resampling
    requestShadowSnapshot = false
    if (!active) {
      return {
        paused: false,
        shadowAttribution: true,
        freezeShadowAttribution: false,
        ...(reqSnap ? { requestShadowSnapshot: true } : {}),
      }
    }
    return {
      paused: state.paused,
      ...(state.paused && inHand.length ? { held: inHand } : {}),
      shadowAttribution: true,
      freezeShadowAttribution: freezeShadows,
      ...(reqSnap ? { requestShadowSnapshot: true } : {}),
      camera: state.paused ? {
        eye: [...state.camera.eye],
        target: [...state.camera.target],
        fov: state.camera.fov,
        roll: 0,
      } : null,
      liveView: {
        active: true,
        mode: state.viewMode,
        overlays: [...state.overlays],
        xray: state.xray,
        isolate: state.isolate && state.selection.length > 0,
        selectedTags: state.selection.map(s => s.tag).filter(t => Number.isInteger(t) && t > 0),
        highlightSelected: state.highlightSelected,
        freezeShadows,
        ...(state.shadowHighlight ? { shadowHighlight: { ...state.shadowHighlight } } : {}),
      },
    }
  }

  function snapshot() {
    return {
      editable: true,
      paused: state.paused,
      tick: latestMeta?.tick ?? state.frozenTick ?? 0,
      frame: latestMeta?.frame ?? 0,
      gpuFrame: latestMeta?.gpuFrame ?? 0,
      viewMode: state.viewMode,
      viewCompiling: !!latestMeta?.viewCompiling,
      overlays: [...state.overlays],
      xray: state.xray,
      isolate: state.isolate,
      highlightSelected: state.highlightSelected,
      shadowPanelOpen: state.shadowPanelOpen,
      freezeShadows: state.freezeShadows,
      shadowHighlight: state.shadowHighlight ? { ...state.shadowHighlight } : null,
      gizmoMode: state.gizmoMode,
      historyOpen: state.historyOpen,
      pointerLocked: !!document.pointerLockElement,
      camera: {
        eye: [...state.camera.eye],
        target: [...state.camera.target],
        fov: state.camera.fov,
        speed: state.camera.speed,
      },
      matrix: lastMatrix ? [...lastMatrix] : null,
      selection: state.selection.map(s => ({ ...s })),
      hover: state.hover ? { ...state.hover } : null,
      revision: state.revision,
      build: state.build,
    }
  }

  // Capture-phase input listeners so F1 and Edit controls never leak into the game.
  window.addEventListener('keydown', e => {
    if (e.code === 'F1') {
      e.preventDefault()
      e.stopImmediatePropagation()
      setPaused(!state.paused)
      return
    }
    if (!state.paused) return
    // The panels keep the keys that move between their controls, press them and
    // write in them. The game must not see those, or it takes Tab for itself.
    const ownPanel = isStudioEvent(e)
    if (isTextInput(e)) {
      if (ownPanel) e.stopImmediatePropagation()
      if (ownPanel && globalThis.__studioFieldKey?.(e, e.composedPath()[0])) e.preventDefault()
      return
    }
    if (e.code === 'Tab' || (ownPanel && ['Enter', 'Space'].includes(e.code))) { e.stopImmediatePropagation(); return }
    if (e.metaKey || e.ctrlKey) {
      if (e.code === 'KeyZ') {
        e.preventDefault()
        e.stopImmediatePropagation()
        if (e.shiftKey) globalThis.__studioRedo?.()
        else globalThis.__studioUndo?.()
      } else if (e.code === 'KeyY') {
        e.preventDefault()
        e.stopImmediatePropagation()
        globalThis.__studioRedo?.()
      } else if (globalThis.__studioHandKey?.(e)) {
        e.preventDefault()
        e.stopImmediatePropagation()
      }
      return
    }
    e.preventDefault()
    e.stopImmediatePropagation()
    if (e.code === 'Escape' && pointerDown?.framing) { pointerDown = null; globalThis.__studioFrame?.hide(); return }
    if (globalThis.__studioHandKey?.(e)) return
    if (e.code === 'BracketRight') { cycleMode(1); return }
    if (e.code === 'BracketLeft') { cycleMode(-1); return }
    if (e.code === 'KeyF') { frameSelection(); return }
    if (e.code === 'KeyK') { globalThis.__studioBake?.(); return }
    if (e.code === 'KeyI') { state.isolate = !state.isolate; emit(); return }
    if (e.code === 'KeyX') { state.xray = !state.xray; emit(); return }
    if (e.code === 'KeyH') { state.historyOpen = !state.historyOpen; emit(); return }
    if (e.code === 'Digit1') { setMode('presented'); return }
    if (e.code === 'Escape') { state.selection = []; emit(); return }
    held.add(e.code)
  }, true)

  window.addEventListener('keyup', e => {
    if (!state.paused) return
    held.delete(e.code)
    if (isStudioEvent(e) && (isTextInput(e) || ['Enter', 'Space'].includes(e.code))) { e.stopImmediatePropagation(); return }
    if (!isTextInput(e)) {
      e.preventDefault()
      e.stopImmediatePropagation()
    }
  }, true)

  window.addEventListener('contextmenu', e => {
    if (!state.paused || isStudioEvent(e)) return
    e.preventDefault()
    e.stopImmediatePropagation()
  }, true)

  window.addEventListener('pointerdown', e => {
    if (!state.paused || isStudioEvent(e)) return
    if (globalThis.__studioHitGizmo?.(e)) {
      e.preventDefault()
      e.stopImmediatePropagation()
      return
    }
    e.preventDefault()
    e.stopImmediatePropagation()
    if (e.button === 2) {
      looking = true
      lastMouse = { x: e.clientX, y: e.clientY }
    } else if (e.button === 0) {
      pointerDown = { x: e.clientX, y: e.clientY, shift: e.shiftKey }
    }
  }, true)

  window.addEventListener('pointermove', e => {
    if (!state.paused) return
    if (globalThis.__studioDragGizmo?.(e)) {
      e.preventDefault()
      e.stopImmediatePropagation()
      return
    }
    // Pulling over the picture opens a frame around the objects to choose.
    if (pointerDown && globalThis.__studioFrame && (pointerDown.framing || Math.hypot(e.clientX - pointerDown.x, e.clientY - pointerDown.y) > 6)) {
      e.preventDefault()
      e.stopImmediatePropagation()
      pointerDown.framing = true
      globalThis.__studioFrame.show(pointerDown, { x: e.clientX, y: e.clientY })
      return
    }
    if (looking && lastMouse) {
      e.preventDefault()
      e.stopImmediatePropagation()
      const dx = e.clientX - lastMouse.x
      const dy = e.clientY - lastMouse.y
      lastMouse = { x: e.clientX, y: e.clientY }
      state.camera.yaw += dx * 0.0045
      state.camera.pitch = clamp(state.camera.pitch - dy * 0.0045, -1.52, 1.52)
      updateTargetFromAngles()
      emit()
      return
    }
    if (isStudioEvent(e)) return
    const nowMs = performance.now()
    if (hoverInFlight || nowMs - lastHoverAt < 32) return
    const canvas = getCanvas()
    if (!canvas) return
    const rect = canvas.getBoundingClientRect()
    if (rect.width < 2 || rect.height < 2) return
    const u = (e.clientX - rect.left) / rect.width
    const v = (e.clientY - rect.top) / rect.height
    if (u < 0 || u > 1 || v < 0 || v > 1) return
    hoverInFlight = true
    lastHoverAt = nowMs
    requestPick(u, v, { kind: 'hover' }).then(res => {
      hoverInFlight = false
      if (state.paused) {
        state.hover = res
        emit()
      }
    })
  }, true)

  window.addEventListener('pointerup', e => {
    if (!state.paused) return
    if (globalThis.__studioEndGizmo?.(e)) {
      e.preventDefault()
      e.stopImmediatePropagation()
      return
    }
    if (e.button === 2 && looking) {
      looking = false
      lastMouse = null
      e.preventDefault()
      e.stopImmediatePropagation()
      return
    }
    if (e.button === 0 && pointerDown) {
      const start = pointerDown
      pointerDown = null
      if (start.framing) {
        e.preventDefault()
        e.stopImmediatePropagation()
        globalThis.__studioFrame?.take(start, { x: e.clientX, y: e.clientY }, start.shift || e.shiftKey)
        return
      }
      if (isStudioEvent(e)) return
      e.preventDefault()
      e.stopImmediatePropagation()
      if (Math.hypot(e.clientX - start.x, e.clientY - start.y) > 6) return
      const canvas = getCanvas()
      if (!canvas) return
      const rect = canvas.getBoundingClientRect()
      if (rect.width < 2 || rect.height < 2) return
      const u = (e.clientX - rect.left) / rect.width
      const v = (e.clientY - rect.top) / rect.height
      if (u < 0 || u > 1 || v < 0 || v > 1) return
      requestPick(u, v, { kind: 'select', shift: start.shift || e.shiftKey }).then(res => {
        applySelectPick(res, start.shift || e.shiftKey)
      })
    }
  }, true)

  window.addEventListener('wheel', e => {
    if (!state.paused || isStudioEvent(e)) return
    e.preventDefault()
    e.stopImmediatePropagation()
    const factor = e.deltaY < 0 ? 1.18 : 1 / 1.18
    state.camera.speed = clamp(state.camera.speed * factor, 0.5, 160)
    emit()
  }, { capture: true, passive: false })

  globalThis.__liveEdit = {
    MODES,
    OVERLAYS,
    attachWorker(w) {
      workerRef = w
      w.addEventListener('message', e => {
        const d = e.data
        if (d?.type === 'livePickResult' || d?.type === 'liveSceneResult') {
          const cb = pendingPicks.get(d.id)
          if (cb) { pendingPicks.delete(d.id); cb(d.result) }
          return
        }
        if (d?.type === 'frame') {
          if (d.matrix) lastMatrix = d.matrix
          if (d.observed) {
            const compiling = latestMeta?.viewCompiling
            latestMeta = d.observed
            if (!compiling !== !latestMeta.viewCompiling) emit()
            if (!state.paused && d.observed.camera?.eye && d.observed.camera?.target) {
              lastGameCamera = {
                eye: [...d.observed.camera.eye],
                target: [...d.observed.camera.target],
                fov: Number(d.observed.camera.fov) || 50,
              }
            }
          }
        }
      })
    },
    framePayload,
    state: snapshot,
    /** Parts of the state for callers that ask on every frame. Not to be written to. */
    view: () => state,
    /** Draw these objects at other places than the project says, until it is called again: `[{id,translation,rotation,scale}]`. */
    hold: poses => { inHand = poses },
    matrix: () => lastMatrix,
    canvas: getCanvas,
    selected: () => state.selection.map(s => s.entity).filter(Boolean),
    requestScene,
    /** New rows for objects that are chosen already. Those that were asked for and have none are gone. */
    refreshSelection(items, asked) {
      const rows = new Map(items.map(i => [i.entity, i])), gone = new Set(asked.filter(id => !rows.has(id)))
      state.selection = state.selection.filter(s => !gone.has(s.entity)).map(s => s.entity ? { ...s, ...rows.get(s.entity) } : s)
      emit()
    },
    subscribe(fn) { listeners.add(fn); return () => listeners.delete(fn) },
    toggle: setPaused,
    setMode,
    cycleMode,
    toggleOverlay,
    setOverlays(list) {
      state.overlays = list.filter(x => OVERLAYS.includes(x))
      emit()
      return state.overlays
    },
    setXray(v) { state.xray = Boolean(v); emit(); return state.xray },
    setIsolate(v) { state.isolate = Boolean(v); emit(); return state.isolate },
    setHighlight(v) { state.highlightSelected = Boolean(v); emit(); return state.highlightSelected },
    setShadowPanelOpen(v) {
      state.shadowPanelOpen = Boolean(v)
      if (state.shadowPanelOpen) requestShadowSnapshot = true
      emit()
      return state.shadowPanelOpen
    },
    setFreezeShadows(v) {
      state.freezeShadows = Boolean(v)
      requestShadowSnapshot = true
      emit()
      return state.freezeShadows
    },
    setShadowHighlight(hl, bounds = null) {
      const clean = cleanShadowHighlight(hl)
      state.shadowHighlight = clean
      shadowHighlightBounds = clean && bounds ? bounds : null
      if (clean && !state.overlays.includes('shadowCasters')) {
        state.overlays = [...state.overlays, 'shadowCasters']
      }
      emit()
      return state.shadowHighlight
    },
    resampleShadows() {
      resampleShadowFrames = 1
      requestShadowSnapshot = true
      emit()
    },
    setGizmoMode(m) { if (['translate', 'rotate', 'scale'].includes(m)) { state.gizmoMode = m; emit() } },
    setHistoryOpen(v) { state.historyOpen = Boolean(v); emit(); return state.historyOpen },
    toggleHistory(force) {
      state.historyOpen = force === undefined ? !state.historyOpen : Boolean(force)
      emit()
      return state.historyOpen
    },
    setCamera(cam) {
      if (Array.isArray(cam?.eye) && cam.eye.length === 3) state.camera.eye = cam.eye.map(Number)
      if (Array.isArray(cam?.target) && cam.target.length === 3) state.camera.target = cam.target.map(Number)
      if (Number.isFinite(cam?.fov)) state.camera.fov = clamp(Number(cam.fov), 5, 155)
      if (Number.isFinite(cam?.speed)) state.camera.speed = clamp(Number(cam.speed), 0.5, 160)
      syncYawPitchFromCamera()
      emit()
      return snapshot().camera
    },
    setMeta({ revision, build } = {}) {
      if (revision) state.revision = revision
      if (build) state.build = build
      emit()
    },
    frameSelection,
    clearSelection() { state.selection = []; emit() },
    setSelection(items, { append = false } = {}) {
      const next = append ? state.selection.map(s => ({ ...s })) : []
      const key = x => x.entity || ('#' + x.tag)
      for (const raw of Array.isArray(items) ? items : []) {
        if (!raw || !raw.tag) continue
        const item = {
          entity: raw.entity ?? null,
          tag: raw.tag,
          kind: raw.kind ?? 'entity',
          materialSlot: raw.materialSlot ?? null,
          material: raw.material ?? null,
          materialClass: raw.materialClass ?? null,
          worldPos: raw.worldPos ?? null,
          axialDepth: raw.axialDepth ?? null,
          deviceDepth: raw.deviceDepth ?? null,
          pixel: raw.pixel ?? null,
          components: raw.components ?? undefined,
        }
        const idx = next.findIndex(x => key(x) === key(item))
        if (idx >= 0) next[idx] = item
        else if (next.length < MOST) next.push(item)
      }
      state.selection = next
      emit()
      return snapshot().selection
    },
    async pick(u, v, { select = false, shift = false } = {}) {
      const res = await requestPick(u, v, { kind: select ? 'select' : 'hover', shift })
      if (select) applySelectPick(res, shift)
      else { state.hover = res; emit() }
      return res
    },
    selectItem(item, shift = false) { return applySelectPick({ hit: true, ...item }, shift) },
  }
}
