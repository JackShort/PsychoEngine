// Development-only live studio overlay (Shadow DOM isolated).
// Injected in memory by tools/live/host.mjs only when `editable: true`.
// Never linked, bundled or copied into standalone exported games.
export function installStudio() {
  if (globalThis.__peStudioInstalled) return
  globalThis.__peStudioInstalled = true

  const mount = () => {
    const edit = globalThis.__liveEdit
    if (!edit || document.getElementById('__pe-studio-root')) return
    const host = document.createElement('div')
    host.id = '__pe-studio-root'
    host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483640;font:12px/1.35 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;color:#e6edf7;'
    document.body.appendChild(host)
    const shadow = host.attachShadow({ mode: 'open' })

    const style = document.createElement('style')
    style.textContent = `
      *{box-sizing:border-box}
      .pill{pointer-events:auto;background:rgba(12,17,26,.86);border:1px solid rgba(112,216,255,.32);color:#d7e8ff;
        padding:4px 9px;border-radius:6px;cursor:pointer;font:inherit;transition:background .12s,border-color .12s}
      .pill:hover{background:rgba(22,34,52,.94);border-color:rgba(112,216,255,.7)}
      .pill.on{background:rgba(32,148,204,.35);border-color:#4ae2ff;color:#fff}
      .pill.warn{border-color:rgba(255,190,85,.5);color:#ffd584}
      .badge{position:fixed;left:10px;bottom:10px;display:flex;gap:6px;align-items:center}
      .topbar{position:fixed;top:8px;left:8px;right:8px;display:flex;flex-direction:column;gap:6px;pointer-events:none}
      .row{display:flex;flex-wrap:wrap;gap:4px;align-items:center;background:rgba(10,15,24,.88);
        border:1px solid rgba(120,165,210,.25);border-radius:8px;padding:5px 8px;pointer-events:auto;backdrop-filter:blur(8px)}
      .tag{color:#7ee8ff;font-weight:700;margin-right:4px}
      .sep{width:1px;height:16px;background:rgba(255,255,255,.15);margin:0 4px}
      .hoverbar{position:fixed;left:10px;bottom:10px;background:rgba(10,15,24,.88);border:1px solid rgba(120,165,210,.28);
        border-radius:7px;padding:5px 10px;pointer-events:none;font-size:11px;color:#cfe2f7;max-width:70vw;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .inspector{position:fixed;top:98px;right:10px;width:272px;max-height:calc(100vh - 120px);overflow:auto;
        background:rgba(10,15,24,.92);border:1px solid rgba(120,165,210,.3);border-radius:8px;padding:10px;pointer-events:auto;backdrop-filter:blur(8px)}
      .sec{margin-top:8px;padding-top:8px;border-top:1px solid rgba(255,255,255,.1)}
      .sec:first-child{margin-top:0;padding-top:0;border-top:none}
      .hdr{font-weight:700;color:#8ad8ff;margin-bottom:5px;display:flex;justify-content:space-between;align-items:center}
      .grid3{display:grid;grid-template-columns:1fr 1fr 1fr;gap:4px}
      .field{display:flex;flex-direction:column;gap:2px;margin-bottom:5px}
      .field label{font-size:10px;color:#8fa6bf}
      input[type=number],input[type=text]{width:100%;background:rgba(20,29,44,.95);border:1px solid rgba(130,175,220,.3);
        color:#eef6ff;border-radius:4px;padding:3px 5px;font:inherit;font-size:11px}
      input[type=range]{width:100%;accent-color:#38e8ff}
      input[type=color]{width:34px;height:22px;border:none;background:none;padding:0;cursor:pointer}
      .chips{display:flex;flex-wrap:wrap;gap:4px}
      .chip{display:inline-flex;align-items:center;gap:4px;background:rgba(56,232,255,.16);border:1px solid rgba(56,232,255,.45);
        border-radius:4px;padding:2px 6px;font-size:11px}
      .chip button{background:none;border:none;color:#9edfff;cursor:pointer;padding:0;font:inherit}
      .toast{position:fixed;bottom:44px;left:10px;background:rgba(16,32,48,.94);border:1px solid #38e8ff;
        color:#e6fbff;padding:5px 10px;border-radius:6px;font-size:11px;pointer-events:none;transition:opacity .2s}
      svg.gizmo{position:fixed;inset:0;width:100%;height:100%;pointer-events:none;overflow:visible}
      .hidden{display:none!important}
    `
    shadow.appendChild(style)

    const gizmoSvg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
    gizmoSvg.setAttribute('class', 'gizmo')
    shadow.appendChild(gizmoSvg)

    const badge = document.createElement('div')
    badge.className = 'badge'
    const badgeBtn = document.createElement('button')
    badgeBtn.className = 'pill'
    badgeBtn.onclick = () => edit.toggle(true)
    badge.appendChild(badgeBtn)
    shadow.appendChild(badge)

    const topbar = document.createElement('div')
    topbar.className = 'topbar hidden'
    const ctrlRow = document.createElement('div')
    ctrlRow.className = 'row'
    const modeRow = document.createElement('div')
    modeRow.className = 'row'
    topbar.append(ctrlRow, modeRow)
    shadow.appendChild(topbar)

    const hoverBar = document.createElement('div')
    hoverBar.className = 'hoverbar hidden'
    shadow.appendChild(hoverBar)

    const inspector = document.createElement('div')
    inspector.className = 'inspector hidden'
    shadow.appendChild(inspector)

    const toastEl = document.createElement('div')
    toastEl.className = 'toast hidden'
    shadow.appendChild(toastEl)

    let toastTimer = null
    const notify = (msg, isErr = false) => {
      toastEl.textContent = msg
      toastEl.style.borderColor = isErr ? '#ff6464' : '#38e8ff'
      toastEl.classList.remove('hidden')
      clearTimeout(toastTimer)
      toastTimer = setTimeout(() => toastEl.classList.add('hidden'), 2800)
    }

    const callBroker = async payload => {
      if (typeof globalThis.__peStudioAction !== 'function') {
        notify('Live broker edits unavailable in read-only mode', true)
        return null
      }
      try {
        const res = await globalThis.__peStudioAction(payload)
        if (res?.error) { notify(res.error, true); return null }
        if (res?.ok && (res.revision || res.build)) edit.setMeta(res)
        return res
      } catch (e) {
        notify(String(e?.message || e), true)
        return null
      }
    }

    globalThis.__studioUndo = async () => {
      const res = await callBroker({ op: 'undo' })
      if (res?.ok) notify('Undo → ' + (res.revision || 'reverted'))
    }
    globalThis.__studioRedo = async () => {
      const res = await callBroker({ op: 'redo' })
      if (res?.ok) notify('Redo → ' + (res.revision || 'reapplied'))
    }

    // Build top bar static buttons once
    const statusTag = document.createElement('span')
    statusTag.className = 'tag'
    const mkBtn = (text, fn, cls = 'pill') => {
      const b = document.createElement('button')
      b.className = cls
      b.textContent = text
      b.onclick = fn
      return b
    }
    const resumeBtn = mkBtn('Resume (F1)', () => edit.toggle(false), 'pill on')
    const isoBtn = mkBtn('Isolate (I)', () => edit.setIsolate(!edit.state().isolate))
    const xrayBtn = mkBtn('X-Ray (X)', () => edit.setXray(!edit.state().xray))
    const frameBtn = mkBtn('Frame (F)', () => edit.frameSelection())
    const bakeBtn = mkBtn('Bake Pose', async () => {
      const res = await callBroker({ op: 'bakePose' })
      if (res?.ok) notify('Baked ' + (res.count ?? 0) + ' settled poses')
    }, 'pill warn')
    const undoBtn = mkBtn('Undo (⌘Z)', () => globalThis.__studioUndo())
    const redoBtn = mkBtn('Redo', () => globalThis.__studioRedo())

    const ovBtns = new Map()
    ctrlRow.append(statusTag, resumeBtn, isoBtn, xrayBtn, frameBtn, bakeBtn, undoBtn, redoBtn)
    const sep = document.createElement('span'); sep.className = 'sep'; ctrlRow.appendChild(sep)
    for (const ov of edit.OVERLAYS) {
      const b = mkBtn(ov, () => edit.toggleOverlay(ov))
      ovBtns.set(ov, b)
      ctrlRow.appendChild(b)
    }

    const modeBtns = new Map()
    for (const m of edit.MODES) {
      const b = mkBtn(m, () => edit.setMode(m))
      modeBtns.set(m, b)
      modeRow.appendChild(b)
    }

    // Screen-space transform gizmo projection + drag
    let gizmoHandles = []
    let activeDrag = null
    const project3 = (p, m, w, h) => {
      if (!m || m.length !== 16 || !p) return null
      const cx = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]
      const cy = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]
      const cw = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]
      if (cw <= 1e-4) return null
      return [(cx / cw * 0.5 + 0.5) * w, (0.5 - cy / cw * 0.5) * h, cw]
    }

    function renderGizmo(st) {
      gizmoHandles = []
      gizmoSvg.replaceChildren()
      if (!st.paused || !st.selection.length || !st.matrix) return
      const primary = st.selection[0]
      const origin = primary.components?.Transform?.translation || primary.worldPos
      if (!origin) return
      const w = innerWidth, h = innerHeight
      const o2 = project3(origin, st.matrix, w, h)
      if (!o2) return
      const scaleLen = Math.max(0.6, o2[2] * 0.14)
      const axes = [
        { name: 'x', vec: [1, 0, 0], color: '#ff5c6c' },
        { name: 'y', vec: [0, 1, 0], color: '#5be37d' },
        { name: 'z', vec: [0, 0, 1], color: '#59a6ff' },
      ]
      for (const a of axes) {
        const tipW = [origin[0] + a.vec[0] * scaleLen, origin[1] + a.vec[1] * scaleLen, origin[2] + a.vec[2] * scaleLen]
        const t2 = project3(tipW, st.matrix, w, h)
        if (!t2) continue
        const line = document.createElementNS('http://www.w3.org/2000/svg', 'line')
        line.setAttribute('x1', o2[0].toFixed(1)); line.setAttribute('y1', o2[1].toFixed(1))
        line.setAttribute('x2', t2[0].toFixed(1)); line.setAttribute('y2', t2[1].toFixed(1))
        line.setAttribute('stroke', a.color); line.setAttribute('stroke-width', '2.6')
        const dot = document.createElementNS('http://www.w3.org/2000/svg', 'circle')
        dot.setAttribute('cx', t2[0].toFixed(1)); dot.setAttribute('cy', t2[1].toFixed(1))
        dot.setAttribute('r', '6'); dot.setAttribute('fill', a.color)
        gizmoSvg.append(line, dot)
        gizmoHandles.push({
          axis: a.name, vec: a.vec, origin: [...origin],
          ox: o2[0], oy: o2[1], tx: t2[0], ty: t2[1], scaleLen, entity: primary.entity,
          baseTransform: primary.components?.Transform || { translation: [...origin], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
        })
      }
    }

    globalThis.__studioHitGizmo = e => {
      if (e.button !== 0 || !gizmoHandles.length) return false
      for (const h of gizmoHandles) {
        if (Math.hypot(e.clientX - h.tx, e.clientY - h.ty) <= 13) {
          activeDrag = { ...h, startX: e.clientX, startY: e.clientY, deltaWorld: 0 }
          return true
        }
      }
      return false
    }
    globalThis.__studioDragGizmo = e => {
      if (!activeDrag) return false
      const dx = e.clientX - activeDrag.startX
      const dy = e.clientY - activeDrag.startY
      const ax = activeDrag.tx - activeDrag.ox
      const ay = activeDrag.ty - activeDrag.oy
      const al = Math.max(8, Math.hypot(ax, ay))
      const projPx = (dx * ax + dy * ay) / al
      activeDrag.deltaWorld = (projPx / al) * activeDrag.scaleLen
      notify(`Move ${activeDrag.entity || 'item'} ${activeDrag.axis.toUpperCase()}: ${activeDrag.deltaWorld >= 0 ? '+' : ''}${activeDrag.deltaWorld.toFixed(2)}m`)
      return true
    }
    globalThis.__studioEndGizmo = () => {
      if (!activeDrag) return false
      const d = activeDrag
      activeDrag = null
      if (!d.entity || Math.abs(d.deltaWorld) < 1e-3) return true
      const nextPos = [
        d.baseTransform.translation[0] + d.vec[0] * d.deltaWorld,
        d.baseTransform.translation[1] + d.vec[1] * d.deltaWorld,
        d.baseTransform.translation[2] + d.vec[2] * d.deltaWorld,
      ]
      callBroker({
        op: 'patch',
        ops: [{ op: 'set', entity: d.entity, component: 'Transform', field: 'translation', value: nextPos }],
      }).then(res => { if (res?.ok) notify('Moved ' + d.entity + ' → ' + res.revision) })
      return true
    }

    let lastSelectionSig = ''
    let paramSpecs = null
    async function refreshParams() {
      if (paramSpecs !== null) return
      const res = await callBroker({ op: 'describeParams' })
      paramSpecs = res?.params || {}
    }

    function renderInspector(st) {
      if (!st.paused || !st.selection.length) {
        inspector.classList.add('hidden')
        lastSelectionSig = ''
        return
      }
      inspector.classList.remove('hidden')
      const sig = JSON.stringify(st.selection.map(s => [s.entity, s.tag, s.materialSlot, s.components?.Prop?.tint, s.components?.Transform?.translation])) + ':' + st.gizmoMode
      if (sig === lastSelectionSig) return
      lastSelectionSig = sig
      inspector.replaceChildren()

      // Selected chips
      const selSec = document.createElement('div'); selSec.className = 'sec'
      const selHdr = document.createElement('div'); selHdr.className = 'hdr'
      selHdr.textContent = `Selection (${st.selection.length})`
      selSec.appendChild(selHdr)
      const chips = document.createElement('div'); chips.className = 'chips'
      for (const s of st.selection) {
        const c = document.createElement('span'); c.className = 'chip'
        c.textContent = (s.entity || ('#' + s.tag)) + (s.materialSlot != null ? ` · m${s.materialSlot}` : '')
        const x = document.createElement('button'); x.textContent = '×'
        x.onclick = () => edit.selectItem(s, true)
        c.appendChild(x)
        chips.appendChild(c)
      }
      selSec.appendChild(chips)
      inspector.appendChild(selSec)

      const primary = st.selection[0]
      const entityIds = st.selection.map(s => s.entity).filter(Boolean)

      // Transform editor for primary entity
      if (primary.entity) {
        const tr = primary.components?.Transform || { translation: primary.worldPos || [0, 0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }
        const trSec = document.createElement('div'); trSec.className = 'sec'
        const trHdr = document.createElement('div'); trHdr.className = 'hdr'
        trHdr.textContent = 'Transform'
        trSec.appendChild(trHdr)
        const posGrid = document.createElement('div'); posGrid.className = 'grid3'
        const posInputs = [0, 1, 2].map(i => {
          const inp = document.createElement('input')
          inp.type = 'number'; inp.step = '0.1'; inp.value = Number(tr.translation[i] || 0).toFixed(2)
          inp.onchange = async () => {
            const nextPos = posInputs.map(el => Number(el.value) || 0)
            const res = await callBroker({ op: 'patch', ops: [{ op: 'set', entity: primary.entity, component: 'Transform', field: 'translation', value: nextPos }] })
            if (res?.ok) notify('Transform updated → ' + res.revision)
          }
          posGrid.appendChild(inp)
          return inp
        })
        trSec.appendChild(posGrid)
        inspector.appendChild(trSec)
      }

      // Color / Material controls across all selected Prop entities
      if (entityIds.length) {
        const prop = primary.components?.Prop
        const matSec = document.createElement('div'); matSec.className = 'sec'
        const matHdr = document.createElement('div'); matHdr.className = 'hdr'
        matHdr.textContent = entityIds.length > 1 ? `Material (${entityIds.length} items)` : 'Material / Tint'
        matSec.appendChild(matHdr)

        const colorRow = document.createElement('div')
        colorRow.style.cssText = 'display:flex;gap:6px;align-items:center;margin-bottom:6px'
        const colorInp = document.createElement('input')
        colorInp.type = 'color'
        colorInp.value = /^#[0-9a-f]{6}$/i.test(prop?.tint || '') ? prop.tint : '#cccccc'
        const hexInp = document.createElement('input')
        hexInp.type = 'text'; hexInp.value = colorInp.value
        const applyTint = async hex => {
          if (!/^#[0-9a-f]{6}$/i.test(hex)) return
          const ops = st.selection.filter(s => s.entity).map(s => ({
            op: 'set',
            entity: s.entity,
            component: 'Prop',
            field: 'tint',
            value: hex,
          }))
          const res = await callBroker({ op: 'patch', ops })
          if (res?.ok) notify(`Tint ${hex} → ${res.revision}`)
        }
        colorInp.onchange = () => { hexInp.value = colorInp.value; applyTint(colorInp.value) }
        hexInp.onchange = () => { if (/^#[0-9a-f]{6}$/i.test(hexInp.value)) { colorInp.value = hexInp.value; applyTint(hexInp.value) } }
        colorRow.append(colorInp, hexInp)
        matSec.appendChild(colorRow)

        for (const [label, key, defVal] of [['Roughness', 'roughness', prop?.roughness ?? 0.72], ['Metallic', 'metallic', prop?.metallic ?? 0]]) {
          const f = document.createElement('div'); f.className = 'field'
          const l = document.createElement('label'); l.textContent = `${label}: ${Number(defVal).toFixed(2)}`
          const r = document.createElement('input'); r.type = 'range'; r.min = '0'; r.max = '1'; r.step = '0.02'; r.value = String(defVal)
          r.oninput = () => { l.textContent = `${label}: ${Number(r.value).toFixed(2)}` }
          r.onchange = async () => {
            const val = Number(r.value)
            const ops = st.selection.filter(s => s.entity).map(s => ({
              op: 'set', entity: s.entity, component: 'Prop', field: key, value: val,
            }))
            const res = await callBroker({ op: 'patch', ops })
            if (res?.ok) notify(`${label} ${val.toFixed(2)} → ${res.revision}`)
          }
          f.append(l, r); matSec.appendChild(f)
        }
        inspector.appendChild(matSec)
      }

      // Light controls if primary entity has Light
      if (primary.entity && primary.components?.Light) {
        const light = primary.components.Light
        const lSec = document.createElement('div'); lSec.className = 'sec'
        const lHdr = document.createElement('div'); lHdr.className = 'hdr'; lHdr.textContent = 'Light'
        lSec.appendChild(lHdr)
        const lumF = document.createElement('div'); lumF.className = 'field'
        const lumL = document.createElement('label'); lumL.textContent = `Lumens: ${Math.round(light.lumens || 800)}`
        const lumR = document.createElement('input'); lumR.type = 'range'; lumR.min = '0'; lumR.max = '20000'; lumR.step = '50'; lumR.value = String(light.lumens || 800)
        lumR.oninput = () => { lumL.textContent = `Lumens: ${Math.round(Number(lumR.value))}` }
        lumR.onchange = async () => {
          const res = await callBroker({ op: 'patch', ops: [{ op: 'set', entity: primary.entity, component: 'Light', field: 'lumens', value: Number(lumR.value) }] })
          if (res?.ok) notify('Light updated → ' + res.revision)
        }
        lumF.append(lumL, lumR); lSec.appendChild(lumF)
        inspector.appendChild(lSec)
      }

      // Runtime Params live sliders (zero-rebuild preview)
      if (paramSpecs && Object.keys(paramSpecs).length) {
        const pSec = document.createElement('div'); pSec.className = 'sec'
        const pHdr = document.createElement('div'); pHdr.className = 'hdr'; pHdr.textContent = 'Runtime Params'
        pSec.appendChild(pHdr)
        for (const [k, spec] of Object.entries(paramSpecs)) {
          if (spec.type !== 'number' || !Number.isFinite(spec.min) || !Number.isFinite(spec.max)) continue
          const f = document.createElement('div'); f.className = 'field'
          const l = document.createElement('label'); l.textContent = `${k}: ${Number(spec.value).toFixed(2)}`
          const r = document.createElement('input')
          r.type = 'range'; r.min = String(spec.min); r.max = String(spec.max); r.step = String((spec.max - spec.min) / 100); r.value = String(spec.value)
          r.oninput = () => {
            const v = Number(r.value)
            l.textContent = `${k}: ${v.toFixed(2)}`
            callBroker({ op: 'paramPreview', values: { [k]: v } })
          }
          f.append(l, r); pSec.appendChild(f)
        }
        inspector.appendChild(pSec)
      } else {
        refreshParams()
      }
    }

    const render = st => {
      badge.classList.toggle('hidden', st.paused)
      badgeBtn.textContent = `F1 Edit · T:${st.tick}`
      topbar.classList.toggle('hidden', !st.paused)
      hoverBar.classList.toggle('hidden', !st.paused)
      if (st.paused) {
        statusTag.textContent = `PAUSED · T:${st.tick}${st.revision ? ' · ' + st.revision.slice(0, 8) : ''}`
        isoBtn.classList.toggle('on', st.isolate)
        xrayBtn.classList.toggle('on', st.xray)
        for (const [ov, b] of ovBtns) b.classList.toggle('on', st.overlays.includes(ov))
        for (const [m, b] of modeBtns) b.classList.toggle('on', st.viewMode === m)
        const h = st.hover
        if (h?.hit) {
          const xyz = h.worldPos ? h.worldPos.map(v => Number(v).toFixed(2)).join(', ') : '-'
          const bv = h.bufferValue ? h.bufferValue.slice(0, 3).map(v => Number(v).toFixed(3)).join(', ') : '-'
          hoverBar.textContent = `${h.entity || ('#' + h.tag)}  mat:${h.material || ('class ' + h.materialClass)}${h.materialSlot != null ? ' [#' + h.materialSlot + ']' : ''}  xyz:[${xyz}]  z:${Number(h.axialDepth || 0).toFixed(2)}m  ${h.mode}:[${bv}]`
        } else {
          hoverBar.textContent = `Hover canvas to inspect · WASD/QE fly · Right-drag look · Scroll speed (${st.camera.speed.toFixed(1)}m/s) · Click/Shift-click pick · F frame`
        }
      }
      renderGizmo(st)
      renderInspector(st)
    }

    edit.subscribe(render)
    render(edit.state())
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount, { once: true })
  else mount()
}
