// Development-only: choosing a model or a prefab of the project and putting it where the mouse points.
// Injected in memory by tools/live/host.mjs. `handles.mjs` calls it once and passes on the pointer and the keys.
export function installPlacing() {
  globalThis.__studioPlacing = ({ H, scene, shadow, svg, edit, callBroker, notify, mkBtn, camera, rayAt, edges, held, send, choose, above, busy, settle }) => {
    const UP = [0, 1, 0], TURN = 15
    const box = document.createElement('div')
    box.className = 'place hidden'
    box.dataset.panel = 'place'
    box.setAttribute('role', 'group')
    box.setAttribute('aria-label', 'Place from a list')
    const style = document.createElement('style')
    style.textContent = `
      .place{position:fixed;pointer-events:auto;right:10px;width:264px;padding:10px;max-height:min(420px,calc(100vh - 160px));overflow:auto;
        box-sizing:border-box;background:rgba(10,15,24,.92);border:1px solid rgba(255,255,255,.16);border-radius:8px}
      .place .row{background:none;border:none;padding:0}
      .place select,.tools select{color-scheme:dark;background:#0f1722;color:#e8f4ff;border:1px solid rgba(255,255,255,.24);border-radius:4px;font:inherit;font-size:11px}
      .place select,.place input{width:100%;box-sizing:border-box;margin-bottom:6px}
      .place option{padding:2px 4px}
    `
    const title = document.createElement('div'); title.className = 'hdr'; title.textContent = 'Place from a list'
    const words = document.createElement('input')
    words.type = 'text'; words.placeholder = 'Search'; words.dataset.hand = 'place.search'
    words.setAttribute('aria-label', 'Search models and prefabs')
    const list = document.createElement('select')
    list.size = 8; list.dataset.hand = 'place.list'
    list.setAttribute('aria-label', 'Models and prefabs of the project')
    const row = document.createElement('div'); row.className = 'row'
    const slopeBtn = mkBtn('Along the slope (O)', () => setSlope(!slope))
    slopeBtn.dataset.hand = 'place.slope'
    const middleBtn = mkBtn('Put it in the middle (Enter)', () => putInMiddle())
    middleBtn.dataset.hand = 'place.middle'
    const note = document.createElement('div'); note.className = 'hand-note'
    row.append(slopeBtn, middleBtn)
    box.append(title, words, list, row, note)
    const layer = svg.cloneNode(false)
    shadow.append(style, layer, box)

    let open = false, slope = false, turn = 0
    let items = [], item = null
    // The place under the mouse, where the mouse is, and what waits to be put there.
    let spot = null, mouse = null, looking = false, again = false, drawn = '', queue = [], guests = []

    const setSlope = v => {
      slope = v
      slopeBtn.classList.toggle('on', slope)
      slopeBtn.setAttribute('aria-pressed', String(slope))
      if (mouse) look()
      draw()
    }
    setSlope(false)

    async function show(on = !open) {
      open = on
      box.classList.toggle('hidden', !open)
      placeBtn.classList.toggle('on', open)
      placeBtn.setAttribute('aria-expanded', String(open))
      if (!open) { item = null; spot = null; mouse = null; list.value = ''; draw(); return }
      settle()
      turn = 0
      // It stands on the tools, which take more rows in a narrow window.
      box.style.bottom = `${Math.max(10, innerHeight - above() + 8)}px`
      note.textContent = 'Reading the project …'
      words.value = ''
      words.focus()
      const res = await callBroker({ op: 'placeable' })
      items = res?.items ?? []
      fill()
    }
    function fill() {
      const wanted = words.value.toLowerCase().split(/\s+/).filter(Boolean)
      const rows = items.filter(i => wanted.every(w => `${i.id} ${i.kind}`.toLowerCase().includes(w)))
      list.replaceChildren(...rows.map(i => {
        const o = document.createElement('option')
        o.value = `${i.kind}:${i.id}`; o.textContent = i.kind === 'prefab' ? `${i.id} (prefab)` : i.id
        return o
      }))
      if (item) list.value = `${item.kind}:${item.id}`
      if (!item) note.textContent = !items.length ? 'The project has no models or prefabs yet.' : rows.length ? 'Choose one, then click where it should stand.' : 'Nothing has this name.'
    }
    words.oninput = fill
    let reading = null
    list.onchange = () => { reading = aim(readSize()) }
    async function readSize() {
      const [kind, ...rest] = list.value.split(':'), id = rest.join(':')
      if (!id) return
      const asked = item = { kind, id, box: null }
      note.textContent = 'Reading its size …'
      const res = await callBroker({ op: 'placeable', kind, id })
      if (item !== asked) return
      if (!res?.ok) { item = null; return fill() }
      // Without a box, as a lamp of a prefab, a small one shows the place.
      Object.assign(asked, { known: Boolean(res.box), box: res.box ?? { lo: [-0.15, 0, -0.15], hi: [0.15, 0.3, 0.15] }, r: res.rotation ?? [0, 0, 0, 1], s: res.scale ?? [1, 1, 1] })
      const size = H.sub(asked.box.hi, asked.box.lo).map((v, i) => H.plain(v * asked.s[i]))
      note.textContent = `${asked.known ? size.join(' × ') + ' m. ' : ''}Click where it should stand. Shift puts down several, R turns it, Escape ends.`
      draw()
    }

    /** Where the object has to stand so that it touches the spot from above: its turn and its point. */
    let rest = null
    function pose({ p, n, on }) {
      const lean = slope ? H.qbetween(UP, n) : [0, 0, 0, 1], normal = slope ? n : UP
      const q = H.qnorm(H.qmul(H.qmul(lean, H.qaxis(UP, turn * Math.PI / 180)), item.r)), m = H.linear(q, item.s)
      const reach = corners().map(c => H.apply(m, c))
      const low = Math.min(...reach.map(c => H.dot(c, normal)))
      const stand = H.sub(p, H.mul(normal, low)), { grid, edgy } = held(), at = scene()
      if (grid) for (const i of [0, 2]) stand[i] = H.snap(stand[i], grid)
      if (edgy && at) {
        const around = reach.map(c => H.add(stand, c)), c = camera()
        const mine = { lo: [0, 1, 2].map(i => Math.min(...around.map(v => v[i]))), hi: [0, 1, 2].map(i => Math.max(...around.map(v => v[i]))) }
        if (rest?.at !== at) rest = { at, boxes: H.others(at, []) }
        const m = c && H.meet(mine, rest.boxes, [0, 2], 10 / H.pixels(stand, c.m, c.h))
        if (m) { stand[0] += m.by[0]; stand[2] += m.by[2] }
      }
      // Beside the spot the ground may be higher or lower.
      const there = on ? null : at?.height(stand[0], stand[2]), here = on ? null : at?.height(p[0], p[2])
      if (Number.isFinite(there) && Number.isFinite(here)) stand[1] += there - here
      return { p: stand, q, corners: reach.map(c => H.add(stand, c)) }
    }
    const corners = () => { const { lo, hi } = item.box; return [0, 1, 2, 3, 4, 5, 6, 7].map(i => [i & 1 ? hi[0] : lo[0], i & 2 ? hi[1] : lo[1], i & 4 ? hi[2] : lo[2]]) }

    /** What the picture shows at a pixel, and which way its surface looks. */
    async function under(x, y) {
      const c = camera(), at = scene()
      if (!c || !at) return null
      const pick = (dx, dy) => edit.pick((x + dx - c.x) / c.w, (y + dy - c.y) / c.h)
      const hit = await pick(0, 0)
      if (!hit?.hit || !hit.worldPos) return null
      const p = hit.worldPos, ground = at.height(p[0], p[2]), on = at.rows.has(hit.entity) ? hit.entity : null
      let n = UP
      if (slope && !on && ground !== null) {
        const d = 0.25, a = [[d, 0], [-d, 0], [0, d], [0, -d]].map(([i, k]) => at.height(p[0] + i, p[2] + k) ?? ground)
        n = H.norm([a[1] - a[0], 2 * d, a[3] - a[2]])
      } else if (slope) {
        // The surface runs through three points of the picture, if they are on the same thing.
        const [a, b] = [await pick(6, 0), await pick(0, 6)]
        if (a?.hit && b?.hit && a.tag === hit.tag && b.tag === hit.tag) {
          const k = H.cross(H.sub(b.worldPos, p), H.sub(a.worldPos, p))
          const up = H.norm(k[1] < 0 ? H.mul(k, -1) : k)
          if (up[1] > 0.2) n = up
        }
      }
      return { p, n, on, ground: ground ?? (on ? null : p[1]) }
    }
    async function look() {
      if (looking) { again = true; return }
      looking = true
      const { x, y } = mouse, found = await under(x, y)
      looking = false
      if (item && mouse) { spot = found; draw() }
      if (again && mouse && item) { again = false; look() }
    }

    function draw() {
      const c = camera(), aimed = item?.box && spot ? pose(spot) : null
      const shown = [...queue.map(q => ({ ...q, waits: true })), ...(aimed ? [aimed] : [])]
      // The picture shows a model that it has loaded for something else already. For all others the outline stands in.
      const ground = aimed && (scene()?.height(aimed.p[0], aimed.p[2]) ?? spot.ground)
      const next = Number.isFinite(ground) ? [{ kind: item.kind, id: item.id, translation: [aimed.p[0], aimed.p[1] - ground, aimed.p[2]], rotation: aimed.q }] : []
      guests = [...queue, ...next].filter(o => o.kind === 'model').map((o, i) => ({ id: `+${i}`, asset: o.id, translation: o.translation, rotation: o.rotation, scale: [1, 1, 1] }))
      const sig = c && (open || queue.length) && shown.length ? JSON.stringify([c, shown.map(s => [s.corners, s.waits])]) : ''
      if (sig === drawn) return
      drawn = sig
      if (!sig) return layer.replaceChildren()
      const line = (d, color, width, more = {}) => {
        const n = document.createElementNS('http://www.w3.org/2000/svg', 'path')
        for (const [k, v] of Object.entries({ d, fill: 'none', stroke: color, 'stroke-width': width, 'stroke-linecap': 'round', ...more })) n.setAttribute(k, String(v))
        return n
      }
      layer.replaceChildren(...shown.flatMap(s => {
        const d = edges(s.corners, c), dash = s.waits ? { 'stroke-dasharray': '5 4' } : {}
        // The lower edge on the side of +Z is white, so that a turn can be seen.
        const front = edges(s.corners, c, [[4, 5]])
        return [line(d, '#05080f', 4, { 'stroke-opacity': 0.75 }), line(d, '#ffd84d', 1.8, dash), line(front, '#05080f', 6), line(front, '#fff', 3)]
      }))
    }

    /** Remember one more, and write all that wait as soon as the last change is in the picture. */
    function put(where) {
      const at = scene(), { p, q, corners } = pose(where), ground = at.height(p[0], p[2]) ?? where.ground
      if (ground === null) { notify('How high the ground is here is not known. Put it on the ground first.', true); return false }
      queue.push({ kind: item.kind, id: item.id, on: where.on, translation: H.tidy([p[0], p[1] - ground, p[2]], 4), rotation: H.tidy(q, 7), corners })
      draw()
      flush()
      return true
    }
    // A click that still asks the picture where it is.
    let aiming = 0
    const aim = found => { aiming++; return found.finally(() => aiming--) }
    let flushing = false
    async function flush() {
      if (flushing || busy() || !queue.length) return
      flushing = true
      const now = [...queue], at = scene(), used = new Set(at.rows.keys()), names = new Set([...at.rows.values()].map(e => e.name))
      const ops = [], rows = []
      for (const o of now) {
        const id = H.free(o.id, used), name = H.free(H.title(o.id), names, ' ')
        rows.push({ id, name })
        if (o.kind === 'prefab') ops.push({ op: 'prefab.instantiate', prefab: o.id, id, name, at: o.translation, rotation: o.rotation })
        else {
          ops.push({ op: 'create', id, name, at: o.translation, components: { Visual: { kind: 'model', asset: o.id } } })
          if (o.rotation[3] < 1 - 1e-7) ops.push({ op: 'set', entity: id, component: 'Transform', field: 'rotation', value: o.rotation })
        }
      }
      const res = await send(ops, H.placed(rows, now))
      queue = queue.slice(now.length)
      draw()
      if (res?.ok && !item) await choose(rows.map(r => r.id), { quiet: true })
      flushing = false
      flush()
    }
    async function putInMiddle() {
      // Enter may come before the size has been read.
      if (item && !item.box) { await reading; if (!item) return }
      if (!item?.box) return notify('Choose a model from the list first', true)
      const c = camera()
      if (!c) return
      const found = await aim(under(c.x + c.w / 2, c.y + c.h / 2)) ?? ahead(c)
      if (!found || !item) return notify('There is no ground in the middle of the picture', true)
      if (put(found)) end()
    }
    // A picture that shows only sky in its middle still has ground 5 m ahead.
    function ahead(c) {
      const ray = rayAt(c.x + c.w / 2, c.y + c.h / 2, c), flat = ray && H.norm([ray.d[0], 0, ray.d[2]])
      if (!flat) return null
      const p = H.add(ray.o, H.mul(flat, 5)), y = scene().height(p[0], p[2])
      return y === null ? null : { p: [p[0], y, p[2]], n: UP, on: null, ground: y }
    }
    /** Nothing more to put down. What waits is still written. */
    function end() { if (open) show(false) }

    const placeBtn = mkBtn('Place (P)', () => show())
    placeBtn.dataset.hand = 'place'
    placeBtn.setAttribute('aria-expanded', 'false')

    const overPanel = e => e.composedPath().includes(shadow.host)
    return {
      button: placeBtn, end, draw, flush,
      /** New objects for the picture, see `hold` in `edit.mjs`. */
      guests: () => guests,
      /** True as long as something waits to be written. */
      waits: () => queue.length > 0 || flushing || aiming > 0,
      state: () => open ? { chosen: item?.box ? item.id : null, slope, turn, spot: spot && { at: H.tidy(spot.p, 3), on: spot.on } } : null,
      move(e) {
        if (!item?.box || e.buttons & 2) return false
        if (overPanel(e)) { mouse = null; spot = null; draw(); return true }
        if (shadow.activeElement) shadow.activeElement.blur()
        mouse = { x: e.clientX, y: e.clientY }
        // Until the picture has answered, it slides along the surface found last.
        const c = camera(), ray = c && rayAt(mouse.x, mouse.y, c), p = spot && ray && H.across(ray, spot.p, spot.n)
        if (p) { spot = { ...spot, p }; draw() }
        look()
        return true
      },
      async click(e) {
        const more = e.shiftKey, found = await aim(under(e.clientX, e.clientY))
        if (!item?.box) return
        if (!found) return notify('Nothing is there to put it on', true)
        if (put(found) && !more) end()
      },
      takes: e => Boolean(item?.box) && e.button === 0 && !overPanel(e),
      key(e) {
        if (e.code === 'KeyP') { show(); return true }
        if (!open) return false
        if (e.code === 'Escape') { end(); return true }
        if (!item?.box) return false
        if (e.code === 'KeyR') { turn = (turn + (e.shiftKey ? 360 - TURN : TURN)) % 360; draw(); return true }
        if (e.code === 'KeyO') { setSlope(!slope); return true }
        if (e.code === 'Enter') { putInMiddle(); return true }
        return false
      },
      /** A key inside of the list. */
      field(e, input) {
        if (input !== list && input !== words) return false
        if (e.code === 'Escape') { end(); return true }
        if (e.code === 'Enter' && input === list) { putInMiddle(); return true }
        if (e.code === 'ArrowDown' && input === words) { list.focus(); if (list.options.length && !list.value) { list.selectedIndex = 0; list.onchange() } return true }
        return false
      },
    }
  }
}
