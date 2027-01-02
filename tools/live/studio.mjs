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
      .pill.danger{border-color:rgba(255,108,108,.55);color:#ffb0b0}
      .pill.danger:hover{background:rgba(120,24,34,.85);border-color:#ff6b6b;color:#fff}
      .pill:disabled{opacity:.42;cursor:not-allowed}
      .pill.sm{padding:2px 6px;font-size:10px;border-radius:4px}
      .badge{position:fixed;left:10px;bottom:10px;display:flex;gap:6px;align-items:center}
      .topbar{position:fixed;top:8px;left:8px;right:8px;display:flex;flex-direction:column;gap:6px;pointer-events:none}
      .row{display:flex;flex-wrap:wrap;gap:4px;align-items:center;background:rgba(10,15,24,.88);
        border:1px solid rgba(120,165,210,.25);border-radius:8px;padding:5px 8px;pointer-events:auto;backdrop-filter:blur(8px)}
      .cache{gap:6px 14px;max-width:min(100%,920px);font-size:11px;color:#cfe2f7;font-variant-numeric:tabular-nums;flex-direction:column;align-items:stretch}
      .cache-bar{display:flex;flex-wrap:wrap;gap:6px 12px;align-items:center}
      .cache select{color-scheme:dark}
      .sc-cascades{display:flex;flex-wrap:wrap;gap:5px;align-items:center}
      .sc-pill{display:inline-flex;align-items:center;gap:6px;padding:3px 8px;border-radius:5px;cursor:pointer;font:inherit;font-size:11px;
        background:rgba(14,22,34,.9);border:1px solid rgba(120,165,210,.28);color:#cfe2f7}
      .sc-pill:hover{border-color:rgba(112,216,255,.7)}
      .sc-pill.on{background:rgba(32,148,204,.32);border-color:#4ae2ff;color:#fff}
      .sc-act{font-size:9px;padding:1px 4px;border-radius:3px;text-transform:uppercase;background:rgba(120,165,210,.18);color:#a8cbe8}
      .sc-act.full{background:rgba(255,152,72,.22);color:#ffc48c}
      .sc-act.compose,.sc-act.build{background:rgba(74,226,255,.2);color:#9bf2ff}
      .sc-act.skip{opacity:.6}
      .sc-meta{display:flex;flex-wrap:wrap;gap:6px 10px;align-items:center;justify-content:space-between;font-size:10px;color:#9ab6d4}
      .sc-reasons{display:flex;flex-wrap:wrap;gap:4px;align-items:center}
      .sc-chip{font-size:9px;padding:1px 5px;border-radius:3px;background:rgba(255,196,86,.16);border:1px solid rgba(255,196,86,.4);color:#ffe0a3}
      .sc-chip.ok{background:rgba(91,227,125,.14);border-color:rgba(91,227,125,.42);color:#b8f8c7}
      .sc-chip.unk{background:rgba(160,175,195,.16);border-color:rgba(160,175,195,.38);color:#cfdbe8}
      .sc-table-wrap{max-height:210px;overflow:auto;border:1px solid rgba(120,165,210,.22);border-radius:5px;background:rgba(7,12,19,.86)}
      .sc-table{width:100%;border-collapse:collapse;font-size:11px;font-variant-numeric:tabular-nums}
      .sc-table th{position:sticky;top:0;background:rgba(15,23,36,.96);color:#8ad8ff;font-size:10px;text-align:left;padding:4px 6px;border-bottom:1px solid rgba(120,165,210,.24)}
      .sc-table th.num,.sc-table td.num{text-align:right}
      .sc-table td{padding:4px 6px;border-bottom:1px solid rgba(255,255,255,.05);vertical-align:middle}
      .sc-row{cursor:pointer}
      .sc-row:hover{background:rgba(74,226,255,.12)}
      .sc-row.on{background:rgba(74,226,255,.24);outline:1px solid rgba(74,226,255,.75)}
      .sc-dot{display:inline-block;width:7px;height:7px;border-radius:50%;margin-right:4px}
      .sc-dot.static{background:#52e5ff}
      .sc-dot.dynamic{background:#ff55cc}
      .sc-foot{display:flex;flex-wrap:wrap;justify-content:space-between;gap:6px;font-size:10px;color:#8fa6bf}
      .sc-empty{padding:10px 8px;text-align:center;color:#8fa6bf;font-size:11px}
      .gfx-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(168px,1fr));gap:6px 10px;width:100%}
      .gfx-item{display:flex;align-items:center;justify-content:space-between;gap:6px;font-size:11px;color:#cfe2f7}
      .gfx-item select{min-width:84px}
      .gfx-bar{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:6px;width:100%;padding-bottom:4px;border-bottom:1px solid rgba(255,255,255,.1)}
      .tag{color:#7ee8ff;font-weight:700;margin-right:4px}
      .sep{width:1px;height:16px;background:rgba(255,255,255,.15);margin:0 4px}
      .hoverbar{position:fixed;left:10px;bottom:10px;background:rgba(10,15,24,.88);border:1px solid rgba(120,165,210,.28);
        border-radius:7px;padding:5px 10px;pointer-events:none;font-size:11px;color:#cfe2f7;max-width:70vw;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .inspector{position:fixed;top:98px;right:10px;width:272px;max-height:calc(100vh - 120px);overflow:auto;
        background:rgba(10,15,24,.92);border:1px solid rgba(120,165,210,.3);border-radius:8px;padding:10px;pointer-events:auto;backdrop-filter:blur(8px)}
      .history-drawer{position:fixed;top:98px;left:10px;width:376px;max-width:calc(100vw - 296px);max-height:calc(100vh - 148px);
        display:flex;flex-direction:column;background:rgba(10,15,24,.94);border:1px solid rgba(120,165,210,.34);
        border-radius:8px;pointer-events:auto;backdrop-filter:blur(8px);overflow:hidden;box-shadow:0 8px 28px rgba(0,0,0,.45)}
      .history-hdr{display:flex;align-items:center;justify-content:space-between;gap:6px;padding:8px 10px;
        border-bottom:1px solid rgba(255,255,255,.1);background:rgba(16,24,38,.9)}
      .history-title{font-weight:700;color:#8ad8ff;display:flex;align-items:center;gap:6px}
      .history-actions{display:flex;align-items:center;gap:4px}
      .history-body{overflow:auto;padding:8px;display:flex;flex-direction:column;gap:6px}
      .history-empty{color:#8fa6bf;font-size:11px;padding:10px 4px;text-align:center}
      .rev-card{background:rgba(16,23,36,.88);border:1px solid rgba(120,165,210,.22);border-radius:6px;padding:7px 8px;
        display:flex;flex-direction:column;gap:5px}
      .rev-card.live{border-color:rgba(74,226,255,.65);background:rgba(18,32,50,.92)}
      .rev-top{display:flex;align-items:center;justify-content:space-between;gap:6px}
      .rev-id{font-weight:700;color:#dff2ff;font-size:11px}
      .rev-badges{display:flex;align-items:center;gap:4px;flex-wrap:wrap}
      .rbadge{font-size:9px;font-weight:700;padding:1px 5px;border-radius:3px;letter-spacing:.03em;text-transform:uppercase}
      .rbadge.live{background:rgba(56,232,255,.22);border:1px solid #38e8ff;color:#b8f6ff}
      .rbadge.head{background:rgba(91,227,125,.18);border:1px solid rgba(91,227,125,.65);color:#b8f8c7}
      .rbadge.snap{background:rgba(255,196,86,.18);border:1px solid rgba(255,196,86,.55);color:#ffe2a8}
      .rev-meta{font-size:10px;color:#8fa6bf;display:flex;justify-content:space-between;gap:6px}
      .rev-summary{font-size:11px;color:#e6edf7;word-break:break-word}
      .sub-chips{display:flex;flex-wrap:wrap;gap:3px}
      .sub-chip{font-size:9px;padding:1px 5px;border-radius:3px;background:rgba(120,165,210,.16);
        border:1px solid rgba(120,165,210,.3);color:#b7d3ee}
      .rev-btns{display:flex;align-items:center;justify-content:space-between;gap:6px;margin-top:2px}
      .diff-panel{margin-top:4px;padding-top:6px;border-top:1px solid rgba(255,255,255,.1);display:flex;flex-direction:column;gap:6px}
      .diff-tabs{display:flex;align-items:center;justify-content:space-between;gap:4px;flex-wrap:wrap}
      .diff-group{display:flex;flex-direction:column;gap:3px}
      .diff-group-hdr{font-size:10px;font-weight:700;color:#8ad8ff;text-transform:uppercase;letter-spacing:.04em}
      .diff-entity{background:rgba(9,14,22,.82);border:1px solid rgba(120,165,210,.18);border-radius:4px;padding:4px 6px}
      .diff-entity-name{font-size:10px;font-weight:700;color:#d6ecff;margin-bottom:2px}
      .diff-row{display:flex;align-items:flex-start;gap:5px;font-size:10px;line-height:1.35;padding:1px 0;word-break:break-word}
      .dkind{flex:0 0 auto;width:14px;text-align:center;font-weight:700;border-radius:2px}
      .dkind.add{color:#6df28e;background:rgba(91,227,125,.14)}
      .dkind.remove{color:#ff8484;background:rgba(255,100,100,.16)}
      .dkind.replace{color:#ffd275;background:rgba(255,200,85,.14)}
      .dfield{color:#9cc7e8;font-weight:600}
      .dval{color:#cfdbe8}
      .visual-box{display:flex;flex-direction:column;gap:6px;background:rgba(8,13,20,.88);border:1px solid rgba(120,165,210,.22);border-radius:5px;padding:6px}
      .visual-modes{display:flex;gap:4px;flex-wrap:wrap}
      .visual-grid{display:grid;grid-template-columns:1fr 1fr;gap:4px}
      .visual-pane{display:flex;flex-direction:column;gap:2px}
      .visual-pane span{font-size:9px;color:#8fa6bf}
      .visual-pane img,.visual-canvas{width:100%;height:auto;border-radius:3px;border:1px solid rgba(255,255,255,.12);background:#05080f;display:block}
      .visual-metrics{display:flex;flex-wrap:wrap;gap:6px;font-size:10px;color:#b8d7f2;padding-top:2px;border-top:1px solid rgba(255,255,255,.08)}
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
      /* Between the history on the left and the inspector on the right */
      .standing{position:fixed;top:10px;left:max(10px,min(396px,100vw - 592px));right:max(10px,min(292px,100vw - 310px));
        margin:0 auto;width:fit-content;max-width:640px;box-sizing:border-box;background:rgba(16,32,48,.97);
        border:1px solid #ffc35a;border-left-width:5px;color:#fff4dc;padding:10px 12px;border-radius:6px;font-size:13px;line-height:1.45;
        pointer-events:auto;display:flex;gap:14px;align-items:flex-start;overflow-wrap:anywhere;white-space:pre-line;
        max-height:50vh;overflow:auto;box-shadow:0 8px 28px rgba(0,0,0,.45)}
      .standing button{flex:none;background:rgba(255,195,90,.18);border:1px solid #ffc35a;color:#fff4dc;border-radius:4px;
        padding:3px 9px;font:inherit;cursor:pointer}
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

    const inspectorBox = document.createElement('div')
    inspectorBox.className = 'inspector hidden'
    shadow.appendChild(inspectorBox)
    const inspector = document.createElement('div')

    const historyDrawer = document.createElement('div')
    historyDrawer.className = 'history-drawer hidden'
    historyDrawer.setAttribute('data-panel', 'history')
    shadow.appendChild(historyDrawer)

    const toastEl = document.createElement('div')
    toastEl.className = 'toast hidden'
    shadow.appendChild(toastEl)

    // News that nobody may miss: it stays until somebody closes it, and the next one waits behind it.
    const standingEl = document.createElement('div')
    standingEl.className = 'standing hidden'
    standingEl.setAttribute('data-panel', 'notice')
    standingEl.setAttribute('role', 'alert')
    const standingText = document.createElement('span')
    const standingClose = document.createElement('button')
    standingEl.append(standingText, standingClose)
    shadow.appendChild(standingEl)
    const standing = []
    const showStanding = () => {
      standingText.textContent = standing[0]?.text ?? ''
      standingClose.textContent = standing.length > 1 ? `Close (${standing.length - 1} more)` : 'Close'
      standingEl.classList.toggle('hidden', !standing.length)
    }
    standingClose.onclick = async () => {
      const { event } = standing.shift()
      showStanding()
      if (event) await callBroker({ op: 'noticeRead', event })
    }

    let toastTimer = null
    let lastToast = null
    const notify = (msg, isErr = false) => {
      lastToast = { message: msg, error: Boolean(isErr), at: Date.now() }
      toastEl.textContent = msg
      toastEl.style.borderColor = isErr ? '#ff6464' : '#38e8ff'
      toastEl.classList.remove('hidden')
      clearTimeout(toastTimer)
      // Longer lines stay long enough to be read.
      toastTimer = setTimeout(() => toastEl.classList.add('hidden'), Math.max(3200, msg.length * 60))
    }

    let feedState = {
      loading: false,
      error: null,
      head: null,
      branch: null,
      liveRevision: null,
      liveBuild: null,
      rows: [],
      loadedOnce: false,
    }
    let expandedRev = null
    let revertingRev = null
    const diffCache = new Map()
    const visualModeByRev = new Map()
    const diffTabByRev = new Map()

    const shortRev = rev => typeof rev === 'string' ? rev.slice(0, 12) : '-'
    const fmtVal = v => {
      if (v === undefined) return '∅'
      if (v === null) return 'null'
      if (typeof v === 'string') return v.length > 48 ? JSON.stringify(v.slice(0, 45) + '…') : JSON.stringify(v)
      if (typeof v === 'number') return Number.isInteger(v) ? String(v) : v.toFixed(3).replace(/\.?0+$/, '')
      if (typeof v === 'boolean') return String(v)
      try {
        const s = JSON.stringify(v)
        return s.length > 56 ? s.slice(0, 53) + '…' : s
      } catch { return String(v) }
    }
    const fmtTime = ts => {
      // A folder that was read for the first time has an entry without a time
      if (!Number.isFinite(ts) || ts < 1e9) return ''
      const ms = ts > 1e12 ? ts : ts * 1000
      const deltaSec = Math.max(0, Math.round((Date.now() - ms) / 1000))
      if (deltaSec < 60) return `${deltaSec}s ago`
      if (deltaSec < 3600) return `${Math.floor(deltaSec / 60)}m ago`
      return `${Math.floor(deltaSec / 3600)}h ago`
    }

    const CHANGES = ['patch', 'bakePose', 'undo', 'redo', 'revertRevision', 'showNewest']
    let running = 0
    const callBroker = async (payload, { silentError = false } = {}) => {
      if (typeof globalThis.__peStudioAction !== 'function') {
        if (!silentError) notify('Live broker edits unavailable in read-only mode', true)
        return null
      }
      const changes = CHANGES.includes(payload?.op)
      if (changes) running++
      try {
        const res = await globalThis.__peStudioAction(payload)
        if (res?.error) {
          if (!silentError) notify(res.error, true)
          // Somebody else has changed the project. The picture follows.
          if (res.outdated) callBroker({ op: 'showNewest' })
          return res
        }
        if (res?.ok && (res.revision || res.build)) edit.setMeta(res)
        if (res?.ok && CHANGES.includes(payload?.op) && payload.op !== 'revertRevision') {
          diffCache.clear()
          if (edit.state().historyOpen) refreshFeed()
        }
        return res
      } catch (e) {
        const msg = String(e?.message || e)
        if (!silentError) notify(msg, true)
        return { error: msg }
      } finally { if (changes) running-- }
    }

    // What the host finds out by itself, after its answer: that a build behind a change failed, for example.
    globalThis.__studioTold = news => {
      if (news.revision || news.build) edit.setMeta(news)
      if (news.error) notify(news.error, true)
      if (news.notice) { standing.push({ text: news.notice, event: news.event }); showStanding() }
      diffCache.clear()
      if (edit.state().historyOpen) refreshFeed()
    }

    const refreshFeed = async () => {
      if (typeof globalThis.__peStudioAction !== 'function') {
        feedState = { ...feedState, loading: false, loadedOnce: true, error: 'Live studio broker unavailable (read-only mode)' }
        renderHistory(edit.state())
        return feedState
      }
      feedState = { ...feedState, loading: true, error: null }
      renderHistory(edit.state())
      const res = await callBroker({ op: 'revisionList', limit: 24, includeDiffs: false }, { silentError: true })
      if (!res || res.error) {
        feedState = { ...feedState, loading: false, loadedOnce: true, error: res?.error || 'Failed to load revision history' }
      } else {
        feedState = {
          loading: false,
          error: null,
          head: res.head || null,
          branch: res.branch || null,
          liveRevision: res.liveRevision || edit.state().revision || null,
          liveBuild: res.liveBuild || edit.state().build || null,
          rows: Array.isArray(res.rows) ? res.rows : [],
          loadedOnce: true,
        }
      }
      renderHistory(edit.state())
      compareRows()
      return feedState
    }

    // Comparing two revisions of a large project can take seconds. So the rows are there first, and learn one after the
    // other what changed in them.
    let comparing = 0
    const rowTexts = new Map()
    const tellRow = row => {
      const at = rowTexts.get(row.revision)
      if (!at) return
      at.sum.textContent = row.summary || row.message || 'Revision'
      at.meta.textContent = `${row.actor || 'local'} · ${row.pending ? 'comparing …' : (row.changes ?? 0) + ' chg'}`
      at.subs.replaceChildren(...(row.invalidated || []).map(sub => {
        const chip = document.createElement('span')
        chip.className = 'sub-chip'
        chip.textContent = sub
        return chip
      }))
      at.subs.classList.toggle('hidden', !row.invalidated?.length)
    }
    const compareRows = async () => {
      const turn = ++comparing
      for (const row of feedState.rows.filter(r => r.pending)) {
        const { revision, parent: base, message } = row
        const res = await callBroker({ op: 'revisionDiff', revision, base, message: message || '', limit: 64, includeVisual: false }, { silentError: true })
        if (turn !== comparing) return
        row.pending = false
        if (res?.ok) Object.assign(row, { summary: res.summary, changes: res.total, counts: res.counts, invalidated: res.invalidated })
        tellRow(row)
        if (!edit.state().historyOpen) return
      }
    }

    const loadDiff = async (revision, base = null, { force = false } = {}) => {
      if (!force && diffCache.has(revision)) return diffCache.get(revision)
      diffCache.set(revision, { loading: true })
      renderHistory(edit.state())
      const res = await callBroker({ op: 'revisionDiff', revision, base, includeVisual: true }, { silentError: true })
      if (!res || res.error) {
        const entry = { error: res?.error || 'Failed to load diff' }
        diffCache.set(revision, entry)
        renderHistory(edit.state())
        return entry
      }
      diffCache.set(revision, res)
      renderHistory(edit.state())
      return res
    }

    const toggleDiff = async (revision, base = null) => {
      if (expandedRev === revision) {
        expandedRev = null
        renderHistory(edit.state())
        return null
      }
      expandedRev = revision
      return loadDiff(revision, base)
    }

    const captureStudioSnapshot = async () => {
      const res = await callBroker({ op: 'captureSnapshot' })
      if (res?.ok) {
        notify('Captured viewport snapshot · ' + shortRev(res.snapshot?.revision))
        diffCache.clear()
        await refreshFeed()
        if (expandedRev) {
          const row = feedState.rows.find(r => r.revision === expandedRev)
          await loadDiff(expandedRev, row?.parent || null, { force: true })
        }
      }
      return res
    }

    const revertToRevision = async revision => {
      if (!revision || revertingRev) return null
      revertingRev = revision
      renderHistory(edit.state())
      const res = await callBroker({ op: 'revertRevision', revision }, { silentError: true })
      revertingRev = null
      if (!res || res.error) {
        const msg = res?.error || 'Revert failed'
        notify(msg, true)
        await refreshFeed()
        return res
      }
      if (res.unchanged) {
        notify('Revision already reverted (' + shortRev(res.revision) + ')')
      } else {
        notify(`Reverted ${shortRev(revision)} → ${shortRev(res.revision)}`)
      }
      diffCache.clear()
      await refreshFeed()
      return res
    }

    globalThis.__studioUndo = async () => {
      notify('Undo …')
      const res = await callBroker({ op: 'undo' })
      if (res?.ok) notify(res.did?.split(/: (?=\S+,)/)[0] ?? 'Undo → ' + (res.revision || 'reverted'))
    }
    globalThis.__studioRedo = async () => {
      notify('Redo …')
      const res = await callBroker({ op: 'redo' })
      if (res?.ok) notify(res.did?.split(/: (?=\S+,)/)[0] ?? 'Redo → ' + (res.revision || 'reapplied'))
    }
    globalThis.__studioHistoryApi = {
      refreshFeed,
      toggleDiff,
      loadDiff,
      revertRevision: revertToRevision,
      captureSnapshot: captureStudioSnapshot,
      state: () => ({
        open: edit.state().historyOpen,
        feed: feedState,
        expandedRev,
        revertingRev,
        diffs: Object.fromEntries(diffCache.entries()),
        lastToast,
      }),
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
    globalThis.__studioBake = async () => {
      const res = await callBroker({ op: 'bakePose' })
      if (res?.ok) notify(res.count ? `Baked the poses of ${res.count} object${res.count === 1 ? '' : 's'}` : 'Every object is where the project has it')
    }
    const bakeBtn = mkBtn('Bake Pose (K)', () => globalThis.__studioBake(), 'pill warn')
    const undoBtn = mkBtn(/Mac/.test(globalThis.navigator?.platform || '') ? 'Undo (⌘Z)' : 'Undo (Ctrl+Z)', () => globalThis.__studioUndo())
    const redoBtn = mkBtn('Redo', () => globalThis.__studioRedo())
    const historyBtn = mkBtn('History (H)', () => edit.toggleHistory())
    historyBtn.setAttribute('data-action', 'toggle-history')

    const ovBtns = new Map()
    ctrlRow.append(statusTag, resumeBtn, isoBtn, xrayBtn, frameBtn, bakeBtn, undoBtn, redoBtn, historyBtn)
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

    // The worker already publishes these counters. No new readbacks and no
    // renderer or project mutation while inspecting the performance panel.
    const cacheBox = document.createElement('section')
    cacheBox.className = 'row cache hidden'
    cacheBox.setAttribute('aria-label', 'Sun shadow cache')
    cacheBox.dataset.panel = 'shadow-cache'
    const cacheBtn = mkBtn('Sun cache', () => {
      const open = cacheBox.classList.toggle('hidden') === false
      cacheBtn.setAttribute('aria-expanded', String(open))
      cacheBtn.classList.toggle('on', open)
      edit.setShadowPanelOpen?.(open)
    })
    cacheBtn.dataset.action = 'shadow-cache'
    cacheBtn.setAttribute('aria-expanded', 'false')
    cacheBtn.classList.add('hidden')
    modeRow.appendChild(cacheBtn)
    const cacheBar = document.createElement('div')
    cacheBar.className = 'cache-bar'
    const budgetLabel = document.createElement('label')
    budgetLabel.textContent = 'Static depth '
    const budget = document.createElement('select')
    budget.className = 'pill'
    budget.setAttribute('aria-label', 'Sun shadow cache budget')
    budget.title = 'Auto uses remaining renderer memory. A fixed cap overrides Auto. Off redraws changed shadows at full resolution.'
    budgetLabel.appendChild(budget)
    const usage = document.createElement('span')
    usage.className = 'tag'
    const activity = document.createElement('span')
    const timing = document.createElement('span')
    const owners = document.createElement('span')
    const pinned = document.createElement('span')
    pinned.className = 'row cache hidden'
    pinned.style.pointerEvents = 'none'
    badge.appendChild(pinned)
    const pin = mkBtn('Show in play', () => {
      const show = pin.getAttribute('aria-pressed') !== 'true'
      pin.setAttribute('aria-pressed', String(show))
      pin.classList.toggle('on', show)
      pinned.classList.toggle('hidden', !show)
    })
    pin.setAttribute('aria-pressed', 'false')
    const freezeBtn = mkBtn('Frozen', () => {
      edit.setFreezeShadows?.(!edit.state().freezeShadows)
    }, 'pill sm on')
    freezeBtn.dataset.action = 'shadow-freeze'
    freezeBtn.title = 'Freeze the sampled sun shadow frame while orbiting so paused frames do not overwrite redraw attribution with Skip.'
    const resampleBtn = mkBtn('Resample', () => {
      edit.resampleShadows?.()
    }, 'pill sm')
    resampleBtn.dataset.action = 'shadow-resample'
    resampleBtn.title = 'Capture a fresh sun shadow attribution snapshot from the current view.'
    cacheBar.append(budgetLabel, pin, freezeBtn, resampleBtn, usage, owners, activity, timing)

    const cascadeRow = document.createElement('div')
    cascadeRow.className = 'sc-cascades'
    cascadeRow.dataset.role = 'shadow-cascades'
    const cascadeMeta = document.createElement('div')
    cascadeMeta.className = 'sc-meta'
    const casterWrap = document.createElement('div')
    casterWrap.className = 'sc-table-wrap'
    casterWrap.dataset.role = 'shadow-casters'
    const casterFoot = document.createElement('div')
    casterFoot.className = 'sc-foot'

    cacheBox.append(cacheBar, cascadeRow, cascadeMeta, casterWrap, casterFoot)
    topbar.appendChild(cacheBox)

    const gfxBox = document.createElement('div')
    gfxBox.className = 'row cache hidden'
    gfxBox.setAttribute('aria-label', 'Graphics settings')
    gfxBox.dataset.panel = 'graphics'
    const gfxBtn = mkBtn('Graphics', () => {
      const open = gfxBox.classList.toggle('hidden') === false
      gfxBtn.setAttribute('aria-expanded', String(open))
      gfxBtn.classList.toggle('on', open)
      if (open) syncGraphicsPanel()
    })
    gfxBtn.dataset.action = 'graphics'
    gfxBtn.setAttribute('aria-expanded', 'false')
    gfxBtn.classList.add('hidden')
    modeRow.appendChild(gfxBtn)

    const gfxBar = document.createElement('div')
    gfxBar.className = 'gfx-bar'
    const gfxStatus = document.createElement('span')
    gfxStatus.className = 'tag'
    const gfxResetBtn = mkBtn('Reset to Auto', () => {
      try {
        globalThis.__studioDisplay?.apply?.({ resetAll: true }, { persist: false })
        syncGraphicsPanel()
        notify('Graphics reset to Auto (session)')
      } catch (err) {
        notify(err.message || 'Reset failed')
      }
    }, 'pill sm')
    gfxResetBtn.dataset.action = 'graphics-reset'
    gfxBar.append(gfxStatus, gfxResetBtn)

    const gfxGrid = document.createElement('div')
    gfxGrid.className = 'gfx-grid'
    const gfxSelects = new Map()
    const GFX_CONTROLS = [
      ['quality', 'Quality', () => globalThis.__studioDisplay?.read?.()?.qualityModes || ['auto', 'mobile', 'compact', 'standard', 'high', 'ultra']],
      ['outputResolution', 'Resolution', () => globalThis.__studioDisplay?.read?.()?.outputResolutions || ['auto', 'native']],
      ['resolution', 'Render scale', () => ['auto', '0.5', '0.66', '0.75', '0.85', '1']],
      ['antiAliasing', 'Anti-aliasing', () => globalThis.__studioDisplay?.read?.()?.antiAliasingModes || ['tsr', 'fxaa', 'off']],
      ['frameLimit', 'Frame cap', () => ['auto', '30', '60', '90', '120', '144']],
      ['shadows', 'Shadows', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.shadows || ['auto', 'low', 'medium', 'high']],
      ['ambientOcclusion', 'AO', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.ambientOcclusion || ['auto', 'off', 'low', 'high']],
      ['reflections', 'Reflections', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.reflections || ['auto', 'low', 'medium', 'high']],
      ['geometry', 'Geometry LOD', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.geometry || ['auto', 'low', 'medium', 'high']],
      ['surfaceDetail', 'Surface', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.surfaceDetail || ['auto', 'low', 'medium', 'high']],
      ['postProcess', 'Post-FX', () => globalThis.__studioDisplay?.read?.()?.graphicsOptions?.postProcess || ['auto', 'low', 'medium', 'high']],
      ['bloom', 'Bloom', () => ['auto', 'off', 'on']],
      ['motionBlur', 'Motion blur', () => ['auto', 'off', 'on']],
      ['depthOfField', 'Depth of field', () => ['auto', 'off', 'on']],
      ['outerSunCascade', 'Outer sun cascade', () => ['auto', 'off', 'on']],
      ['extendedLightGrid', 'Extended compact light grid', () => ['auto', 'off', 'on']],
      ['distantCasterLod', 'Distant shadow mesh detail', () => ['auto', 'off', 'on']],
      ['tsrSharpening', 'TSR sharpen', () => ['auto', 'off', 'on']],
    ]
    for (const [key, label] of GFX_CONTROLS) {
      const wrap = document.createElement('label')
      wrap.className = 'gfx-item'
      const span = document.createElement('span')
      span.textContent = label
      const sel = document.createElement('select')
      sel.className = 'pill'
      sel.dataset.setting = key
      sel.setAttribute('aria-label', label)
      sel.onchange = () => {
        let value = sel.value
        if (key === 'resolution' && value !== 'auto') value = Number(value)
        if (key === 'frameLimit' && value !== 'auto') value = Number(value)
        try {
          globalThis.__studioDisplay?.apply?.({ [key]: value }, { persist: false })
          syncGraphicsPanel()
          notify(`${label} → ${sel.value}`)
        } catch (err) {
          notify(err.message || `Failed to update ${label}`)
          syncGraphicsPanel()
        }
        sel.blur()
      }
      wrap.append(span, sel)
      gfxGrid.appendChild(wrap)
      gfxSelects.set(key, sel)
    }
    gfxBox.append(gfxBar, gfxGrid)
    topbar.appendChild(gfxBox)

    function syncGraphicsPanel() {
      const ctrl = globalThis.__studioDisplay
      const d = ctrl?.read?.()
      if (!d || !d.graphics) {
        gfxBtn.classList.add('hidden')
        gfxBox.classList.add('hidden')
        gfxBtn.classList.remove('on')
        gfxBtn.setAttribute('aria-expanded', 'false')
        return
      }
      gfxBtn.classList.remove('hidden')
      const custom = d.graphics.customized ? ' · custom' : ''
      gfxBtn.textContent = `Graphics · ${d.profile}${custom}`
      const scalePct = Number.isFinite(d.scale) ? Math.round(d.scale * 100) + '%' : '—'
      const sizeStr = Array.isArray(d.outputSize) ? `${d.outputSize[0]}×${d.outputSize[1]}` : ''
      gfxStatus.textContent = `${d.profile} (${d.quality}) · ${sizeStr} @ ${scalePct} · ${d.antiAliasing || 'tsr'}${d.relief ? ` · relief:${d.relief.label}` : ''}`
      for (const [key, , getChoices] of GFX_CONTROLS) {
        const sel = gfxSelects.get(key)
        if (!sel) continue
        const choices = [...getChoices()]
        const current = key in d.graphics ? String(d.graphics[key]) : String(d[key] ?? 'auto')
        if (!choices.includes(current)) choices.push(current)
        const sig = choices.join('|')
        if (sel.dataset.sig !== sig) {
          sel.dataset.sig = sig
          sel.replaceChildren(...choices.map(c => new Option(c, c)))
        }
        if (shadow.activeElement !== sel) sel.value = current
      }
    }
    budget.onchange = () => {
      globalThis.__studioShadowCache?.(budget.value)
      edit.resampleShadows?.()
      budget.blur()
    }
    const mib = bytes => Math.round(bytes / 1048576 * 100) / 100
    const fmtTris = n => {
      if (!Number.isFinite(n)) return '0'
      if (n >= 1e6) return (n / 1e6).toFixed(2) + 'M'
      if (n >= 1e3) return (n / 1e3).toFixed(1) + 'k'
      return String(Math.round(n))
    }
    let lastShadowAttr = null
    let selectedCascade = null
    let bucketFilter = 'all'

    function renderShadowCasters() {
      const st = edit.state()
      freezeBtn.textContent = st.freezeShadows ? 'Frozen' : 'Live'
      freezeBtn.classList.toggle('on', Boolean(st.freezeShadows))
      const attr = lastShadowAttr
      cascadeRow.replaceChildren()
      cascadeMeta.replaceChildren()
      casterWrap.replaceChildren()
      casterFoot.replaceChildren()
      if (!attr || !Array.isArray(attr.cascades)) {
        const empty = document.createElement('div')
        empty.className = 'sc-empty'
        empty.textContent = 'Waiting for sampled sun shadow attribution… click Resample to sample now.'
        casterWrap.appendChild(empty)
        return
      }
      if (!selectedCascade || !attr.cascades.some(c => c.name === selectedCascade)) {
        const busiest = [...attr.cascades].sort((a, b) => (b.submittedTriangles || 0) - (a.submittedTriangles || 0))[0]
        selectedCascade = busiest?.submittedTriangles > 0 ? busiest.name : (attr.cascades[0]?.name || 'near')
      }
      for (const c of attr.cascades) {
        const btn = document.createElement('button')
        btn.className = 'sc-pill' + (c.name === selectedCascade ? ' on' : '')
        btn.dataset.cascade = c.name
        const actCls = c.action === 'full' ? 'full' : c.action === 'skip' ? 'skip' : 'compose'
        const msTxt = Number.isFinite(c.gpuMs) ? c.gpuMs.toFixed(2) + 'ms' : '—'
        btn.innerHTML = ''
        const nEl = document.createElement('strong'); nEl.textContent = c.name
        const aEl = document.createElement('span'); aEl.className = 'sc-act ' + actCls; aEl.textContent = c.action
        const tEl = document.createElement('span'); tEl.textContent = fmtTris(c.submittedTriangles) + ' △'
        const gEl = document.createElement('span'); gEl.textContent = msTxt; gEl.title = 'Whole-pass GPU duration from latest timestamp batch (not per-object)'
        btn.append(nEl, aEl, tEl, gEl)
        btn.onclick = () => { selectedCascade = c.name; renderShadowCasters() }
        cascadeRow.appendChild(btn)
      }
      const cur = attr.cascades.find(c => c.name === selectedCascade) || attr.cascades[0]
      if (!cur) return

      const reasonsBox = document.createElement('div')
      reasonsBox.className = 'sc-reasons'
      const rLbl = document.createElement('span'); rLbl.textContent = 'Why:'
      reasonsBox.appendChild(rLbl)
      for (const reason of cur.refreshReasons || ['unknown']) {
        const chip = document.createElement('span')
        chip.className = 'sc-chip' + (reason === 'unchanged' || reason === 'cadenceHold' ? ' ok' : reason === 'unknown' ? ' unk' : '')
        chip.textContent = reason
        reasonsBox.appendChild(chip)
      }
      const splitSpan = document.createElement('span')
      splitSpan.textContent = `Static ${fmtTris(cur.staticTriangles)} △ · Dynamic ${fmtTris(cur.dynamicTriangles)} △ · ${cur.drawCount} draws`
      reasonsBox.appendChild(splitSpan)

      const filterBox = document.createElement('div')
      filterBox.className = 'sc-reasons'
      for (const b of ['all', 'static', 'dynamic']) {
        const fb = mkBtn(b[0].toUpperCase() + b.slice(1), () => { bucketFilter = b; renderShadowCasters() }, 'pill sm' + (bucketFilter === b ? ' on' : ''))
        fb.dataset.bucketFilter = b
        filterBox.appendChild(fb)
      }
      if (st.shadowHighlight) {
        const clearBtn = mkBtn('Clear bounds', () => edit.setShadowHighlight?.(null), 'pill sm warn')
        clearBtn.dataset.action = 'shadow-clear-highlight'
        filterBox.appendChild(clearBtn)
      }
      cascadeMeta.append(reasonsBox, filterBox)

      const rows = (cur.rows || []).filter(r => bucketFilter === 'all' || r.bucket === bucketFilter)
      if (!rows.length) {
        const empty = document.createElement('div')
        empty.className = 'sc-empty'
        empty.textContent = cur.redrawn
          ? `No ${bucketFilter === 'all' ? '' : bucketFilter + ' '}casters submitted in ${cur.name}.`
          : `${cur.name} skipped (${(cur.refreshReasons || ['unknown']).join(', ')}) — 0 shadow triangles redrawn on this frame.`
        casterWrap.appendChild(empty)
      } else {
        const table = document.createElement('table')
        table.className = 'sc-table'
        const thead = document.createElement('thead')
        const hr = document.createElement('tr')
        for (const [label, isNum] of [['Asset', false], ['LOD', false], ['Bucket', false], ['Inst', true], ['Triangles', true], ['Share', true], ['Why', false]]) {
          const th = document.createElement('th')
          if (isNum) th.className = 'num'
          th.textContent = label
          hr.appendChild(th)
        }
        thead.appendChild(hr)
        table.appendChild(thead)
        const tbody = document.createElement('tbody')
        const activeRowId = st.shadowHighlight?.rowId || null
        for (const row of rows) {
          const tr = document.createElement('tr')
          const selected = activeRowId === row.rowId
          tr.className = 'sc-row' + (selected ? ' on' : '')
          tr.dataset.rowId = row.rowId
          tr.title = 'Click to highlight world-space caster AABB bounds in the scene (press F to frame, X for X-Ray)'
          tr.onclick = () => {
            if (selected) edit.setShadowHighlight?.(null)
            else edit.setShadowHighlight?.({ rowId: row.rowId }, row.bounds || null)
          }
          const tdAsset = document.createElement('td'); tdAsset.textContent = row.asset + (row.source !== 'visual' ? ` (${row.source})` : '')
          const tdLod = document.createElement('td'); tdLod.textContent = row.lod
          const tdBucket = document.createElement('td')
          const dot = document.createElement('span'); dot.className = 'sc-dot ' + row.bucket
          tdBucket.append(dot, document.createTextNode(row.bucket))
          const tdInst = document.createElement('td'); tdInst.className = 'num'; tdInst.textContent = String(row.instanceCount)
          const tdTris = document.createElement('td'); tdTris.className = 'num'; tdTris.textContent = fmtTris(row.submittedTriangles)
          const tdShare = document.createElement('td'); tdShare.className = 'num'; tdShare.textContent = Math.round((row.cascadeShare || 0) * 100) + '%'
          const tdWhy = document.createElement('td'); tdWhy.textContent = (row.reasons || ['unknown']).join(', ')
          tr.append(tdAsset, tdLod, tdBucket, tdInst, tdTris, tdShare, tdWhy)
          tbody.appendChild(tr)
        }
        table.appendChild(tbody)
        casterWrap.appendChild(table)
      }

      const rec = attr.reconciliation
      const recEl = document.createElement('span')
      recEl.textContent = rec
        ? `Frame #${attr.frame} · T:${attr.tick} · ${attr.frozen ? 'Frozen' : 'Live'} · Reconciles ${rec.reconciles ? '✓' : '✗'} (${fmtTris(rec.attributedTotalTriangles)}/${fmtTris(rec.rendererTotalTriangles)} △)`
        : `Frame #${attr.frame} · T:${attr.tick}`
      const noteEl = document.createElement('span')
      noteEl.textContent = 'Geometry counts only — not per-object GPU time.'
      casterFoot.append(recEl, noteEl)
    }

    function cacheSample(detail) {
      const c = detail?.sunCascadeRefresh?.staticCache
      if (detail?.sunShadowAttribution) {
        lastShadowAttr = detail.sunShadowAttribution
      }
      if (!c?.layerBytes || !globalThis.__studioShadowCache) {
        pinned.classList.add('hidden')
        cacheBtn.classList.add('hidden')
        cacheBox.classList.add('hidden')
        cacheBtn.classList.remove('on')
        cacheBtn.setAttribute('aria-expanded', 'false')
        return
      }
      cacheBtn.classList.remove('hidden')
      pinned.classList.toggle('hidden', pin.getAttribute('aria-pressed') !== 'true')
      const layer = mib(c.layerBytes)
      const current = String(c.requestedMiB ?? 'auto')
      if (budget.dataset.layer !== String(layer)) {
        budget.dataset.layer = String(layer)
        budget.replaceChildren(new Option('Auto', 'auto'), new Option('Off', '0'))
        for (let i = 1; i <= 5; i++) {
          const cap = Math.ceil(i * layer)
          budget.add(new Option(cap + ' MiB', String(cap)))
        }
      }
      if (![...budget.options].some(o => o.value === current)) budget.add(new Option(current + ' MiB', current))
      if (shadow.activeElement !== budget) budget.value = current
      cacheBtn.textContent = 'Sun cache · ' + mib(c.usedBytes) + ' MiB'
      usage.textContent = mib(c.usedBytes) + ' MiB used · ' + c.layers.length + '/' + c.capacity +
        ' layers · ' + mib(detail.bytes) + '/' + mib(c.memoryBudgetBytes) + ' MiB estimated GPU memory'
      owners.textContent = c.layers.length ? c.layers.join(', ') : 'No cached layers'
      activity.textContent = c.hits + ' reuses · ' + c.builds + ' builds · ' + c.bypasses +
        ' bypasses · ' + c.fullDraws + ' redraws · ' + c.evictions + ' evictions'
      const ms = name => {
        const t = detail.timing?.passes?.find(p => p.name === name)?.rawMs
        return Number.isFinite(t) ? t.toFixed(2) + ' ms' : '—'
      }
      timing.textContent = 'Near ' + ms('shadowNear') + ' · Far ' + ms('shadowFar')
      pinned.textContent = 'Sun cache ' + mib(c.usedBytes) + ' MiB · ' + c.hits + ' reuses · ' +
        c.bypasses + ' bypasses · ' + timing.textContent
      timing.title = 'Latest GPU pass spans. They can overlap. A dash means no timestamp is available.'
      renderShadowCasters()
    }
    new PerformanceObserver(list => {
      const mark = list.getEntriesByName('game-passes').at(-1)
      if (mark) {
        cacheSample(mark.detail)
        syncGraphicsPanel()
      }
    }).observe({type: 'mark', buffered: true})

    // The handles, their numbers and their keys live in handles.mjs.
    const hands = globalThis.__studioHands?.({ shadow, svg: gizmoSvg, edit, callBroker, notify, mkBtn, running: () => running > 0 })
    globalThis.__studioHandState = hands?.state
    inspectorBox.append(...(hands ? [hands.panel] : []), inspector)

    let lastSelectionSig = ''
    let paramSpecs = null
    async function refreshParams() {
      if (paramSpecs !== null) return
      const res = await callBroker({ op: 'describeParams' })
      paramSpecs = res?.params || {}
    }

    function renderInspector(st) {
      if (!st.paused || !st.selection.length) {
        inspectorBox.classList.add('hidden')
        lastSelectionSig = ''
        return
      }
      inspectorBox.classList.remove('hidden')
      const sig = JSON.stringify(st.selection.map(s => [s.entity, s.tag, s.materialSlot, s.components?.Prop?.tint, s.components?.Prop?.roughness, s.components?.Prop?.metallic,
        s.components?.Visual?.color, s.components?.Visual?.roughness, s.components?.Visual?.metallic, s.components?.Light?.lumens]))
      if (sig === lastSelectionSig) return
      lastSelectionSig = sig
      inspector.replaceChildren()

      // Selected chips
      const selSec = document.createElement('div'); selSec.className = 'sec'
      const selHdr = document.createElement('div'); selHdr.className = 'hdr'
      selHdr.textContent = `Selection (${st.selection.length})`
      selSec.appendChild(selHdr)
      const chips = document.createElement('div'); chips.className = 'chips'
      const CHIPS = 12
      for (const s of st.selection.slice(0, CHIPS)) {
        const c = document.createElement('span'); c.className = 'chip'
        c.textContent = (s.entity || ('#' + s.tag)) + (s.materialSlot != null ? ` · m${s.materialSlot}` : '')
        const x = document.createElement('button'); x.textContent = '×'
        x.setAttribute('aria-label', `Leave out ${s.entity || '#' + s.tag}`)
        x.onclick = () => edit.selectItem(s, true)
        c.appendChild(x)
        chips.appendChild(c)
      }
      if (st.selection.length > CHIPS) {
        const more = document.createElement('span'); more.className = 'chip'
        more.textContent = `and ${st.selection.length - CHIPS} more`
        chips.appendChild(more)
      }
      selSec.appendChild(chips)
      inspector.appendChild(selSec)

      const primary = st.selection[0]

      // Color / Material controls across all selected objects that have a surface.
      const surface = s => s.components?.Prop ? 'Prop' : s.components?.Visual && s.components.Visual.kind !== 'group' ? 'Visual' : null
      const painted = st.selection.filter(s => s.entity && surface(s))
      const seen = items => ({ seen: st.revision, was: Object.fromEntries(items.map(s => [s.entity, { name: hands?.name(s.entity) }])) })
      const paint = async (key, value, what, shown) => {
        const ops = painted.map(s => ({
          op: 'set', entity: s.entity, component: surface(s), field: key === 'tint' && surface(s) === 'Visual' ? 'color' : key, value,
        }))
        const res = await callBroker({ op: 'patch', ops, message: hands?.say(what, painted.map(s => s.entity), shown), ...seen(painted) })
        if (res?.ok) notify(`${what[0].toUpperCase() + what.slice(1)} ${shown} → ${res.revision}`)
      }
      if (painted.length) {
        const look = painted[0].components[surface(painted[0])]
        const matSec = document.createElement('div'); matSec.className = 'sec'
        const matHdr = document.createElement('div'); matHdr.className = 'hdr'
        matHdr.textContent = painted.length > 1 ? `Material (${painted.length} items)` : 'Material / Tint'
        matSec.appendChild(matHdr)

        const colorRow = document.createElement('div')
        colorRow.style.cssText = 'display:flex;gap:6px;align-items:center;margin-bottom:6px'
        const colorInp = document.createElement('input')
        colorInp.type = 'color'
        colorInp.setAttribute('aria-label', 'Colour')
        const color = look.tint ?? look.color
        colorInp.value = /^#[0-9a-f]{6}$/i.test(color || '') ? color : '#cccccc'
        const hexInp = document.createElement('input')
        hexInp.type = 'text'; hexInp.value = colorInp.value
        hexInp.setAttribute('aria-label', 'Colour as #RRGGBB')
        colorInp.onchange = () => { hexInp.value = colorInp.value; paint('tint', colorInp.value, 'colour', colorInp.value) }
        hexInp.onchange = () => { if (/^#[0-9a-f]{6}$/i.test(hexInp.value)) { colorInp.value = hexInp.value; paint('tint', hexInp.value, 'colour', hexInp.value) } }
        colorRow.append(colorInp, hexInp)
        matSec.appendChild(colorRow)

        for (const [label, key, defVal] of [['Roughness', 'roughness', look.roughness ?? 0.72], ['Metallic', 'metallic', look.metallic ?? 0]]) {
          const f = document.createElement('div'); f.className = 'field'
          const l = document.createElement('label'); l.textContent = `${label}: ${Number(defVal).toFixed(2)}`
          const r = document.createElement('input'); r.type = 'range'; r.min = '0'; r.max = '1'; r.step = '0.02'; r.value = String(defVal)
          r.setAttribute('aria-label', label)
          r.oninput = () => { l.textContent = `${label}: ${Number(r.value).toFixed(2)}` }
          r.onchange = () => paint(key, Number(r.value), label.toLowerCase(), Number(r.value).toFixed(2))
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
          const res = await callBroker({ op: 'patch', ops: [{ op: 'set', entity: primary.entity, component: 'Light', field: 'lumens', value: Number(lumR.value) }],
            message: hands?.say('light', [primary.entity], Math.round(Number(lumR.value)) + ' lumens'), ...seen([primary]) })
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

    function drawPixelDiffCanvas(canvas, beforeUrl, afterUrl) {
      if (!beforeUrl || !afterUrl || typeof Image !== 'function') return
      try {
        const imgA = new Image()
        const imgB = new Image()
        let loaded = 0
        const onBoth = () => {
          if (++loaded < 2) return
          const w = Math.min(imgA.width || 320, imgB.width || 320)
          const h = Math.min(imgA.height || 180, imgB.height || 180)
          if (!w || !h) return
          canvas.width = w
          canvas.height = h
          const ctx = canvas.getContext('2d')
          if (!ctx) return
          const tmp = document.createElement('canvas')
          tmp.width = w; tmp.height = h
          const tctx = tmp.getContext('2d')
          if (!tctx) return
          tctx.drawImage(imgA, 0, 0, w, h)
          const da = tctx.getImageData(0, 0, w, h).data
          tctx.clearRect(0, 0, w, h)
          tctx.drawImage(imgB, 0, 0, w, h)
          const db = tctx.getImageData(0, 0, w, h).data
          const out = ctx.createImageData(w, h)
          for (let i = 0; i < da.length; i += 4) {
            const dr = Math.abs(da[i] - db[i])
            const dg = Math.abs(da[i + 1] - db[i + 1])
            const dblue = Math.abs(da[i + 2] - db[i + 2])
            const peak = Math.max(dr, dg, dblue)
            if (peak > 2) {
              const amp = Math.min(255, peak * 3)
              out.data[i] = amp
              out.data[i + 1] = Math.min(255, Math.round(peak * 0.6))
              out.data[i + 2] = 255
              out.data[i + 3] = 255
            } else {
              out.data[i] = Math.round(db[i] * 0.25)
              out.data[i + 1] = Math.round(db[i + 1] * 0.25)
              out.data[i + 2] = Math.round(db[i + 2] * 0.25)
              out.data[i + 3] = 255
            }
          }
          ctx.putImageData(out, 0, 0)
        }
        imgA.onload = onBoth
        imgB.onload = onBoth
        imgA.src = beforeUrl
        imgB.src = afterUrl
      } catch {}
    }

    function appendDiffRow(parent, kind, fieldText, before, after) {
      const row = document.createElement('div')
      row.className = 'diff-row'
      const k = document.createElement('span')
      k.className = 'dkind ' + (kind === 'add' ? 'add' : kind === 'remove' ? 'remove' : 'replace')
      k.textContent = kind === 'add' ? '+' : kind === 'remove' ? '−' : '~'
      const body = document.createElement('span')
      body.className = 'dval'
      const f = document.createElement('span')
      f.className = 'dfield'
      f.textContent = fieldText + ' '
      body.appendChild(f)
      if (kind === 'add') body.appendChild(document.createTextNode(fmtVal(after)))
      else if (kind === 'remove') body.appendChild(document.createTextNode(fmtVal(before)))
      else body.appendChild(document.createTextNode(`${fmtVal(before)} → ${fmtVal(after)}`))
      row.append(k, body)
      parent.appendChild(row)
    }

    function buildVisualDiffBox(rev, vdiff) {
      const box = document.createElement('div')
      box.className = 'visual-box'
      box.setAttribute('data-visual-diff', rev)
      if (!vdiff?.available) {
        const msg = document.createElement('div')
        msg.className = 'rev-meta'
        msg.textContent = vdiff?.reason || 'No viewport snapshots available for both revisions.'
        const capBtn = mkBtn('Capture Snapshot', () => captureStudioSnapshot(), 'pill sm')
        capBtn.setAttribute('data-action', 'capture-snapshot')
        box.append(msg, capBtn)
        return box
      }
      const mode = visualModeByRev.get(rev) || 'side'
      const modesRow = document.createElement('div')
      modesRow.className = 'visual-modes'
      for (const [key, label] of [['side', 'Side-by-Side'], ['before', 'Before'], ['after', 'After'], ['diff', 'Pixel Diff']]) {
        const b = mkBtn(label, () => {
          visualModeByRev.set(rev, key)
          renderHistory(edit.state())
        }, 'pill sm' + (mode === key ? ' on' : ''))
        b.setAttribute('data-visual-mode', key)
        modesRow.appendChild(b)
      }
      box.appendChild(modesRow)

      const mkImgPane = (title, dataUrl) => {
        const p = document.createElement('div')
        p.className = 'visual-pane'
        const lbl = document.createElement('span')
        lbl.textContent = title
        p.appendChild(lbl)
        if (dataUrl) {
          const img = document.createElement('img')
          img.src = dataUrl
          img.alt = title
          p.appendChild(img)
        } else {
          const na = document.createElement('span')
          na.textContent = 'Preview bytes unavailable'
          p.appendChild(na)
        }
        return p
      }

      if (mode === 'side') {
        const grid = document.createElement('div')
        grid.className = 'visual-grid'
        grid.append(
          mkImgPane('Before · ' + shortRev(vdiff.before?.revision), vdiff.before?.dataUrl),
          mkImgPane('After · ' + shortRev(vdiff.after?.revision), vdiff.after?.dataUrl),
        )
        box.appendChild(grid)
      } else if (mode === 'before') {
        box.appendChild(mkImgPane('Before · ' + shortRev(vdiff.before?.revision), vdiff.before?.dataUrl))
      } else if (mode === 'after') {
        box.appendChild(mkImgPane('After · ' + shortRev(vdiff.after?.revision), vdiff.after?.dataUrl))
      } else {
        const p = document.createElement('div')
        p.className = 'visual-pane'
        const lbl = document.createElement('span')
        lbl.textContent = 'Amplified Pixel Diff (magenta = changed pixels)'
        const canvas = document.createElement('canvas')
        canvas.className = 'visual-canvas'
        p.append(lbl, canvas)
        box.appendChild(p)
        drawPixelDiffCanvas(canvas, vdiff.before?.dataUrl, vdiff.after?.dataUrl)
      }

      if (vdiff.compare?.difference) {
        const d = vdiff.compare.difference
        const a = vdiff.compare.analysis || {}
        const metrics = document.createElement('div')
        metrics.className = 'visual-metrics'
        const pct = Number.isFinite(d.fraction) ? (d.fraction * 100).toFixed(2) + '%' : '-'
        const mae = Number.isFinite(d.meanAbsolute) ? d.meanAbsolute.toFixed(2) : '-'
        const parts = [`Changed: ${pct}`, `MAE: ${mae}`, `Peak: ${d.peak ?? '-'}`]
        if (Number.isFinite(a.exposureStops)) parts.push(`EV: ${a.exposureStops >= 0 ? '+' : ''}${a.exposureStops.toFixed(2)}`)
        if (Number.isFinite(a.edgeAlignment)) parts.push(`Edge: ${(a.edgeAlignment * 100).toFixed(0)}%`)
        metrics.textContent = parts.join(' · ')
        box.appendChild(metrics)
      }
      return box
    }

    function buildDiffPanel(row, diff) {
      const panel = document.createElement('div')
      panel.className = 'diff-panel'
      panel.setAttribute('data-diff-panel', row.revision)
      if (!diff || diff.loading) {
        const l = document.createElement('div')
        l.className = 'rev-meta'
        l.textContent = 'Loading revision diff…'
        panel.appendChild(l)
        return panel
      }
      if (diff.error) {
        const e = document.createElement('div')
        e.className = 'rev-meta'
        e.style.color = '#ff9a9a'
        e.textContent = diff.error
        panel.appendChild(e)
        return panel
      }
      if (diff.root) {
        const r = document.createElement('div')
        r.className = 'rev-meta'
        r.textContent = 'Initial project revision (no parent diff).'
        panel.appendChild(r)
        return panel
      }

      const activeTab = diffTabByRev.get(row.revision) || 'changes'
      const tabs = document.createElement('div')
      tabs.className = 'diff-tabs'
      const tabGroup = document.createElement('div')
      tabGroup.style.cssText = 'display:flex;gap:4px'
      const chBtn = mkBtn(`Changes (${diff.total ?? 0})`, () => {
        diffTabByRev.set(row.revision, 'changes')
        renderHistory(edit.state())
      }, 'pill sm' + (activeTab === 'changes' ? ' on' : ''))
      chBtn.setAttribute('data-diff-tab', 'changes')
      const visLabel = diff.visualDiff?.available ? 'Visual Diff ●' : 'Visual Diff'
      const visBtn = mkBtn(visLabel, () => {
        diffTabByRev.set(row.revision, 'visual')
        renderHistory(edit.state())
      }, 'pill sm' + (activeTab === 'visual' ? ' on' : ''))
      visBtn.setAttribute('data-diff-tab', 'visual')
      tabGroup.append(chBtn, visBtn)
      const baseNote = document.createElement('span')
      baseNote.className = 'rev-meta'
      baseNote.textContent = `vs ${shortRev(diff.base)}`
      tabs.append(tabGroup, baseNote)
      panel.appendChild(tabs)

      if (activeTab === 'visual') {
        panel.appendChild(buildVisualDiffBox(row.revision, diff.visualDiff))
        return panel
      }

      const groups = diff.groups || {}
      let renderedAny = false
      if (groups.entities?.length) {
        renderedAny = true
        const sec = document.createElement('div'); sec.className = 'diff-group'
        const hdr = document.createElement('div'); hdr.className = 'diff-group-hdr'
        hdr.textContent = `Entities (${groups.entities.length})`
        sec.appendChild(hdr)
        for (const ent of groups.entities) {
          const box = document.createElement('div'); box.className = 'diff-entity'
          const name = document.createElement('div'); name.className = 'diff-entity-name'
          name.textContent = ent.entity
          box.appendChild(name)
          for (const ch of ent.changes) appendDiffRow(box, ch.kind, ch.label || ch.path, ch.before, ch.after)
          sec.appendChild(box)
        }
        panel.appendChild(sec)
      }
      if (groups.scripts?.length) {
        renderedAny = true
        const sec = document.createElement('div'); sec.className = 'diff-group'
        const hdr = document.createElement('div'); hdr.className = 'diff-group-hdr'
        hdr.textContent = `Scripts (${groups.scripts.length})`
        sec.appendChild(hdr)
        const box = document.createElement('div'); box.className = 'diff-entity'
        for (const sc of groups.scripts) appendDiffRow(box, sc.kind, sc.script, sc.before, sc.after)
        sec.appendChild(box)
        panel.appendChild(sec)
      }
      for (const [key, title] of [['ui', 'UI'], ['environment', 'Environment'], ['assets', 'Assets'], ['game', 'Game'], ['other', 'Other']]) {
        const items = groups[key]
        if (!items?.length) continue
        renderedAny = true
        const sec = document.createElement('div'); sec.className = 'diff-group'
        const hdr = document.createElement('div'); hdr.className = 'diff-group-hdr'
        hdr.textContent = `${title} (${items.length})`
        sec.appendChild(hdr)
        const box = document.createElement('div'); box.className = 'diff-entity'
        for (const item of items) appendDiffRow(box, item.kind, item.asset || item.field || item.path, item.before, item.after)
        sec.appendChild(box)
        panel.appendChild(sec)
      }
      if (!renderedAny) {
        const empty = document.createElement('div')
        empty.className = 'rev-meta'
        empty.textContent = 'No field differences.'
        panel.appendChild(empty)
      }
      if (diff.truncated) {
        const more = document.createElement('div')
        more.className = 'rev-meta'
        more.textContent = `Showing ${diff.rows?.length || 0} of ${diff.total} changes.`
        panel.appendChild(more)
      }
      return panel
    }

    let prevHistoryOpen = false
    function renderHistory(st) {
      const visible = Boolean(st.paused && st.historyOpen)
      historyDrawer.classList.toggle('hidden', !visible)
      if (!visible) {
        prevHistoryOpen = false
        return
      }
      if (!prevHistoryOpen) {
        prevHistoryOpen = true
        if (!feedState.loadedOnce && !feedState.loading) {
          refreshFeed()
          return
        }
        compareRows()
      }
      historyDrawer.replaceChildren()
      rowTexts.clear()
      const hdr = document.createElement('div')
      hdr.className = 'history-hdr'
      const title = document.createElement('div')
      title.className = 'history-title'
      title.textContent = 'Activity Feed'
      const livePill = document.createElement('span')
      livePill.className = 'rbadge live'
      livePill.textContent = shortRev(st.revision || feedState.liveRevision)
      title.appendChild(livePill)
      const acts = document.createElement('div')
      acts.className = 'history-actions'
      const snapBtn = mkBtn('Snap', () => captureStudioSnapshot(), 'pill sm')
      snapBtn.setAttribute('data-action', 'snapshot')
      const refBtn = mkBtn('Refresh', () => refreshFeed(), 'pill sm')
      refBtn.setAttribute('data-action', 'refresh')
      const closeBtn = mkBtn('×', () => edit.setHistoryOpen(false), 'pill sm')
      closeBtn.setAttribute('data-action', 'close-history')
      acts.append(snapBtn, refBtn, closeBtn)
      hdr.append(title, acts)
      historyDrawer.appendChild(hdr)

      const body = document.createElement('div')
      body.className = 'history-body'
      if (feedState.loading && !feedState.rows.length) {
        const msg = document.createElement('div')
        msg.className = 'history-empty'
        msg.textContent = 'Loading session revisions…'
        body.appendChild(msg)
      } else if (feedState.error) {
        const msg = document.createElement('div')
        msg.className = 'history-empty'
        msg.style.color = '#ff9a9a'
        msg.textContent = feedState.error
        body.appendChild(msg)
      } else if (!feedState.rows.length) {
        const msg = document.createElement('div')
        msg.className = 'history-empty'
        msg.textContent = 'No revisions recorded yet.'
        body.appendChild(msg)
      } else {
        for (const row of feedState.rows) {
          const isLive = row.isLive || (st.revision && row.revision === st.revision)
          const card = document.createElement('div')
          card.className = 'rev-card' + (isLive ? ' live' : '')
          card.setAttribute('data-revision', row.revision)

          const top = document.createElement('div')
          top.className = 'rev-top'
          const idEl = document.createElement('span')
          idEl.className = 'rev-id'
          idEl.textContent = shortRev(row.revision)
          const badges = document.createElement('div')
          badges.className = 'rev-badges'
          if (isLive) {
            const b = document.createElement('span'); b.className = 'rbadge live'; b.textContent = 'LIVE'; badges.appendChild(b)
          }
          if (row.isHead) {
            const b = document.createElement('span'); b.className = 'rbadge head'; b.textContent = 'HEAD'; badges.appendChild(b)
          }
          if (row.hasSnapshot) {
            const b = document.createElement('span'); b.className = 'rbadge snap'; b.textContent = 'SNAP'; badges.appendChild(b)
          }
          top.append(idEl, badges)
          card.appendChild(top)

          const sum = document.createElement('div')
          sum.className = 'rev-summary'
          card.appendChild(sum)

          const meta = document.createElement('div')
          meta.className = 'rev-meta'
          const leftMeta = document.createElement('span')
          const rightMeta = document.createElement('span')
          rightMeta.textContent = fmtTime(row.time)
          meta.append(leftMeta, rightMeta)
          card.appendChild(meta)

          const subs = document.createElement('div')
          subs.className = 'sub-chips'
          card.appendChild(subs)
          rowTexts.set(row.revision, { sum, meta: leftMeta, subs })
          tellRow(row)

          const btns = document.createElement('div')
          btns.className = 'rev-btns'
          const isExpanded = expandedRev === row.revision
          const diffBtn = mkBtn(isExpanded ? 'Hide Diff' : 'Diff', () => toggleDiff(row.revision, row.parent), 'pill sm' + (isExpanded ? ' on' : ''))
          diffBtn.setAttribute('data-action', 'diff')
          diffBtn.setAttribute('data-revision', row.revision)
          const isReverting = revertingRev === row.revision
          const revBtn = mkBtn(isReverting ? 'Reverting…' : 'Revert', () => revertToRevision(row.revision), 'pill sm danger')
          revBtn.setAttribute('data-action', 'revert')
          revBtn.setAttribute('data-revision', row.revision)
          revBtn.disabled = !row.canRevert || Boolean(revertingRev)
          btns.append(diffBtn, revBtn)
          card.appendChild(btns)

          if (isExpanded) {
            card.appendChild(buildDiffPanel(row, diffCache.get(row.revision)))
          }
          body.appendChild(card)
        }
      }
      historyDrawer.appendChild(body)
    }

    // The bar takes more lines in a narrow window and with a panel open. What hangs below it starts after them.
    const hangBelow = () => {
      standingEl.style.top = ''
      if (!topbar.offsetHeight) return
      const top = topbar.offsetTop + topbar.offsetHeight + 8
      for (const [box, below] of [[inspectorBox, 56], [historyDrawer, 84]]) {
        box.style.top = top + 'px'
        box.style.maxHeight = `calc(100vh - ${top + below}px)`
      }
      standingEl.style.top = top + 'px'
    }
    new ResizeObserver(hangBelow).observe(topbar)

    const render = st => {
      badge.classList.toggle('hidden', st.paused)
      badgeBtn.textContent = `F1 Edit · T:${st.tick}`
      topbar.classList.toggle('hidden', !st.paused)
      hoverBar.classList.toggle('hidden', !st.paused)
      hangBelow()
      if (st.paused) {
        statusTag.textContent = `PAUSED · T:${st.tick}${st.revision ? ' · ' + st.revision.slice(0, 8) : ''}`
        isoBtn.classList.toggle('on', st.isolate)
        xrayBtn.classList.toggle('on', st.xray)
        historyBtn.classList.toggle('on', st.historyOpen)
        for (const [ov, b] of ovBtns) b.classList.toggle('on', st.overlays.includes(ov))
        for (const [m, b] of modeBtns) {
          b.classList.toggle('on', st.viewMode === m)
          b.textContent = st.viewMode === m && st.viewCompiling ? m + ' (compiling…)' : m
        }
        const h = st.hover
        if (h?.hit) {
          const xyz = h.worldPos ? h.worldPos.map(v => Number(v).toFixed(2)).join(', ') : '-'
          const bv = h.bufferValue ? h.bufferValue.slice(0, 3).map(v => Number(v).toFixed(3)).join(', ') : '-'
          hoverBar.textContent = `${h.entity || ('#' + h.tag)}  mat:${h.material || ('class ' + h.materialClass)}${h.materialSlot != null ? ' [#' + h.materialSlot + ']' : ''}  xyz:[${xyz}]  z:${Number(h.axialDepth || 0).toFixed(2)}m  ${h.mode}:[${bv}]`
        } else {
          hoverBar.textContent = `Hover canvas to inspect · WASD/QE fly · Right-drag look · Scroll speed (${st.camera.speed.toFixed(1)}m/s) · Click/Shift-click pick · F frame · H history`
        }
      }
      hands?.update(st)
      renderInspector(st)
      renderHistory(st)
      renderShadowCasters()
      syncGraphicsPanel()
    }

    edit.subscribe(render)
    render(edit.state())
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mount, { once: true })
  else mount()
}
