// Development-only: the handles, the numbers and the keys for editing by hand.
// Injected in memory by tools/live/host.mjs next to the studio, which calls it once.
// All it changes goes through `callBroker`, so it becomes a revision like any other.
export function installHandles() {
  globalThis.__studioHands = ({ shadow, svg, edit, callBroker, notify, mkBtn, running }) => {
    const H = globalThis.__handMath?.()
    if (!H) return null
    const NAMES = ['X', 'Y', 'Z'], COLORS = ['#ff7a87', '#63e685', '#6db3ff'], AXES = [H.AXES.x, H.AXES.y, H.AXES.z]
    const MODES = [['translate', 'Move (G)'], ['rotate', 'Rotate (R)'], ['scale', 'Scale (T)']]
    const MOST = 256, MANY = 24, REACH = 92, STEPS = { move: 0.1, turn: 15, size: 0.1 }

    const style = document.createElement('style')
    style.textContent = `
      .tools{position:fixed;right:10px;bottom:10px;justify-content:flex-end;max-width:min(560px,calc(100vw - 20px))}
      .hand-row{display:grid;grid-template-columns:54px 1fr 1fr 1fr;gap:4px;align-items:center;margin-bottom:4px;font-size:11px;color:#cfe2f7}
      .hand-row input{min-width:0}
      .hand-axis{display:flex;align-items:center;gap:3px}
      .hand-frame{position:fixed;border:1.5px dashed #fff;outline:1.5px solid #05080f;background:rgba(74,226,255,.12);pointer-events:none}
      .tools form{margin:0}
      .tools input{width:96px}
      .hand-note{font-size:10px;color:#a9bfd6}
      .pill:focus-visible,input:focus-visible,select:focus-visible,button:focus-visible{outline:2px solid #fff;outline-offset:1px}
      svg.gizmo text{font:700 12px ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;paint-order:stroke;stroke:#05080f;stroke-width:4px;stroke-linejoin:round}
    `
    shadow.appendChild(style)

    // What the scene looks like, read once for each revision.
    let at = null, readFor = null, reading = null
    let own = false
    let drag = null, waiting = null, stepping = null
    // Objects whose new place isn't in the picture yet. They can be changed further meanwhile.
    let late = [], commits = 0
    // What a move holds on to: the edges of other objects, and a grid of so many metres (0 is none).
    let edgy = false, grid = 0, lastGrid = 0.5, meeting = []
    let drawn = '', handles = [], choosing = 0

    const chosen = () => at ? at.topmost(edit.selected().filter(id => at.rows.has(id))) : []
    const kindOf = () => ({ translate: 'move', rotate: 'turn', scale: 'size' })[edit.state().gizmoMode]
    const rowsOf = ids => ids.map(id => at.rows.get(id))

    function read() {
      const revision = edit.state().revision
      if (reading?.revision === revision) return reading.task
      const asked = edit.selected()
      const task = edit.requestScene(asked).then(async res => {
        if (reading?.task !== task) return at
        reading = null
        // Without an answer the numbers of the last revision stay. The next one is asked for again.
        readFor = revision
        if (!res?.entities) { notify('The objects of this revision could not be read', true); return at }
        const before = at
        at = H.scene(res)
        const held = drag?.ids ?? stepping?.ids ?? [], lost = held.filter(id => !at.rows.has(id))
        if (lost.length) {
          clearTimeout(stepping?.timer)
          drag = stepping = null
          notify(H.missing(lost.map(id => before.rows.get(id))), true)
        }
        if (res.selection) edit.refreshSelection(res.selection, asked)
        await findGround()
        render()
        return at
      })
      reading = { revision, task }
      return task
    }
    // The page knows the ground 64 m around the origin. Beyond that the engine tells where an object stands.
    async function findGround() {
      if (!at?.uneven) return
      const far = chosen().map(id => { let e = at.rows.get(id); while (e.parent) e = at.rows.get(e.parent); return e })
        .filter(e => e.ground === undefined && !e.live && at.height(e.t[0], e.t[2]) === null)
      if (!far.length) return
      const res = await callBroker({ op: 'standing', ids: far.map(e => e.id) }, { silentError: true })
      for (const e of far) e.ground = Number(res?.ground?.[e.id]) || 0
      at.place(new Map())
    }

    const camera = () => {
      const m = edit.matrix(), canvas = edit.canvas()
      if (!m || !canvas) return null
      const r = canvas.getBoundingClientRect()
      return r.width > 1 ? { m, w: r.width, h: r.height, x: r.left, y: r.top } : null
    }
    const pixel = (p, c) => { const q = H.project(p, c.m, c.w, c.h); return q && [q[0] + c.x, q[1] + c.y, q[2]] }
    const rayAt = (x, y, c) => H.ray(x - c.x, y - c.y, c.m, c.w, c.h)

    /** The three directions of the handles for what is chosen. */
    function directions(ids, kind) {
      if (ids.length !== 1 || (kind !== 'size' && !own)) return AXES
      const { q } = at.world(ids[0])
      return AXES.map(a => H.qrot(q, a))
    }
    const node = (name, attrs, text) => {
      const n = document.createElementNS('http://www.w3.org/2000/svg', name)
      for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v))
      if (text) n.textContent = text
      return n
    }
    const path = points => points.map((p, i) => (i ? 'L' : 'M') + p[0].toFixed(1) + ' ' + p[1].toFixed(1)).join('')

    const stroke = (d, color, width) => [node('path', { d, fill: 'none', stroke: '#05080f', 'stroke-width': width + 2, 'stroke-opacity': 0.6 }),
      node('path', { d, fill: 'none', stroke: color, 'stroke-width': width })]
    /** The grid around a place, at its height. */
    function lines(p, c) {
      const n = 6, mid = [0, 2].map(i => Math.round(p[i] / grid) * grid)
      let d = ''
      for (let k = -n; k <= n; k++) for (const [a, b] of [[[k, -n], [k, n]], [[-n, k], [n, k]]]) {
        const e = H.edge(...[a, b].map(q => [mid[0] + q[0] * grid, p[1], mid[1] + q[1] * grid]), c.m, c.w, c.h)
        if (e) d += path(e.map(q => [q[0] + c.x, q[1] + c.y]))
      }
      return stroke(d, '#cfe2f7', 0.8)
    }
    /** The edges of the boxes around objects and what hangs on them. */
    function outline(scene, ids, c) {
      const all = ids.flatMap(id => scene.tree(id))
      const boxes = all.length <= MANY ? all.map(scene.corners) : ids.length <= MANY ? ids.map(id => cube(scene.around([id]))) : [cube(scene.around(ids))]
      let d = ''
      for (const k of boxes) if (k.length === 8) d += edges(k, c)
      return d
    }
    const TWELVE = [0, 1, 2, 3, 4, 5, 6, 7].flatMap(i => [1, 2, 4].filter(bit => !(i & bit)).map(bit => [i, i | bit]))
    const edges = (k, c, pairs = TWELVE) => pairs.map(([a, b]) => H.edge(k[a], k[b], c.m, c.w, c.h)).filter(Boolean)
      .map(e => path(e.map(p => [p[0] + c.x, p[1] + c.y]))).join('')
    const cube = b => b ? [0, 1, 2, 3, 4, 5, 6, 7].map(i => [i & 1 ? b.hi[0] : b.lo[0], i & 2 ? b.hi[1] : b.lo[1], i & 4 ? b.hi[2] : b.lo[2]]) : []

    /** What the picture has to show elsewhere than the project: what is in the hand, and what was let go and is still being written. */
    function away() {
      const changing = drag?.changes ?? stepping?.changes ?? null, scene = changing ? at.preview(changing) : at
      const ids = [...new Set([...late.flat(), ...changing?.keys() ?? []])].filter(id => at.rows.has(id))
      return [...ids.map(id => ({ id, ...scene.stands(id) })), ...placing?.guests() ?? []]
    }
    function draw() {
      const st = edit.view(), c = camera(), ids = chosen()
      const changing = drag?.changes ?? stepping?.changes ?? null
      if (!st.paused || !c || !(ids.length || late.length || waiting)) {
        if (drawn) { svg.replaceChildren(); drawn = ''; handles = [] }
        return
      }
      const sig = JSON.stringify([c, ids, st.gizmoMode, own, grid, readFor, waiting?.n, late.length && commits, drag?.sig, stepping?.sig, drag?.handle.name])
      if (sig === drawn) return
      drawn = sig
      handles = []
      const scene = changing ? at.preview(changing) : at
      const out = []
      const boxes = (d, dash) => out.push(node('path', { d, fill: 'none', stroke: '#05080f', 'stroke-width': 4, 'stroke-opacity': 0.75, 'stroke-linecap': 'round' }),
        node('path', { d, fill: 'none', stroke: '#ffd84d', 'stroke-width': 1.8, 'stroke-linecap': 'round', ...(dash ? { 'stroke-dasharray': '5 4' } : {}) }))
      const unseen = [...new Set(late.flat())].filter(id => at.rows.has(id) && !(changing && ids.includes(id)))
      if (unseen.length) boxes(outline(at, unseen, c), true)
      if (waiting) boxes(waiting.show ? outline(at.preview(waiting.show.changes), waiting.show.ids, c) : outline(at, ids, c), true)
      if (changing) boxes(outline(scene, ids, c), false)
      const kind = kindOf()
      // While objects turn or grow, the handles stay about the point they do it from.
      const origin = drag && kind !== 'move' ? drag.pivot : scene.middle(ids)
      const o = origin && pixel(origin, c)
      if (kind === 'move' && grid && changing && o) out.push(...lines(scene.world(ids[0]).p, c))
      for (const m of drag ? meeting : []) {
        const e = H.edge(m.from, m.to, c.m, c.w, c.h)
        if (e) out.push(...stroke(path(e.map(p => [p[0] + c.x, p[1] + c.y])), '#4ae2ff', 2.5))
      }
      if (o) {
        const size = REACH / H.pixels(origin, c.m, c.h), dirs = directions(ids, kind)
        const active = drag?.handle.name
        const line = (d, color, name, width = 3) => out.push(
          node('path', { d, fill: 'none', stroke: '#05080f', 'stroke-width': width + 3, 'stroke-linecap': 'round', 'stroke-opacity': 0.7 }),
          node('path', { d, fill: 'none', stroke: active === name ? '#fff' : color, 'stroke-width': width, 'stroke-linecap': 'round' }))
        for (let i = 0; i < 3; i++) {
          const name = NAMES[i], dir = dirs[i], color = COLORS[i]
          if (kind === 'turn') {
            const helper = Math.abs(dir[1]) < 0.9 ? AXES[1] : AXES[0]
            const u = H.norm(H.cross(dir, helper)), v = H.cross(dir, u), ring = []
            for (let k = 0; k <= 64; k++) {
              const a = k / 32 * Math.PI, p = pixel(H.add(origin, H.add(H.mul(u, Math.cos(a) * size), H.mul(v, Math.sin(a) * size))), c)
              if (p) ring.push(p)
            }
            if (ring.length < 3) continue
            line(path(ring), color, name)
            const far = ring.reduce((a, b) => Math.hypot(b[0] - o[0], b[1] - o[1]) > Math.hypot(a[0] - o[0], a[1] - o[1]) ? b : a)
            out.push(node('text', { x: far[0] + 6, y: far[1] + 4, fill: color }, name))
            handles.push({ name, axis: i, dir, ring })
            continue
          }
          const tip = pixel(H.add(origin, H.mul(dir, size)), c)
          if (!tip) continue
          line(path([o, tip]), color, name)
          out.push(kind === 'size'
            ? node('rect', { x: tip[0] - 6, y: tip[1] - 6, width: 12, height: 12, fill: active === name ? '#fff' : color, stroke: '#05080f', 'stroke-width': 1.5 })
            : node('circle', { cx: tip[0], cy: tip[1], r: 6.5, fill: active === name ? '#fff' : color, stroke: '#05080f', 'stroke-width': 1.5 }))
          out.push(node('text', { x: tip[0] + 9, y: tip[1] + 4, fill: color }, name))
          handles.push({ name, axis: i, dir, tip })
        }
        if (kind !== 'turn') {
          // Its middle moves along the ground, or changes all three sizes alike.
          out.push(node('rect', { x: o[0] - 6, y: o[1] - 6, width: 12, height: 12, rx: 2, fill: active === 'all' ? '#fff' : '#ffd84d', stroke: '#05080f', 'stroke-width': 1.5 }))
          handles.unshift({ name: 'all', axis: -1, tip: o })
        }
      }
      svg.replaceChildren(...out)
    }

    const toLine = (x, y, a, b) => {
      const dx = b[0] - a[0], dy = b[1] - a[1], l = dx * dx + dy * dy
      const t = l ? Math.min(1, Math.max(0, ((x - a[0]) * dx + (y - a[1]) * dy) / l)) : 0
      return Math.hypot(x - a[0] - dx * t, y - a[1] - dy * t)
    }
    function handleAt(x, y) {
      let best = null, near = 13
      for (const h of handles) {
        const d = h.tip ? Math.hypot(x - h.tip[0], y - h.tip[1])
          : Math.min(...h.ring.slice(1).map((p, i) => toLine(x, y, h.ring[i], p))) + 3
        if (d < near) { near = d; best = h }
      }
      return best
    }

    globalThis.__studioHitGizmo = e => {
      if (placing?.takes(e)) { placing.click(e); return true }
      if (e.button !== 0 || waiting || !at) return false
      const handle = handleAt(e.clientX, e.clientY), c = camera()
      if (!handle || !c) return false
      finishSteps()
      const ids = chosen(), kind = kindOf(), pivot = at.middle(ids)
      if (!ids.length || !pivot) return false
      drag = { handle, kind, ids, pivot, dirs: directions(ids, kind), x: e.clientX, y: e.clientY, c, angle: 0, last: null, by: null, changes: null, sig: 0,
        start: startOf(handle, kind, pivot, e.clientX, e.clientY, c) }
      return true
    }
    function startOf(handle, kind, pivot, x, y, c) {
      const ray = rayAt(x, y, c)
      if (!ray) return null
      if (kind === 'turn') return H.across(ray, pivot, handle.dir)
      if (handle.axis < 0) return kind === 'move' ? H.across(ray, pivot, AXES[1]) : null
      return H.along(ray, pivot, handle.dir)
    }
    // How far the pointer has pulled a handle: metres, degrees or factors for the three axes.
    function pulled(d, x, y, snap) {
      const { handle: h, kind, pivot, c } = d, ray = rayAt(x, y, c)
      if (!ray) return null
      if (kind === 'turn') {
        const to = H.across(ray, pivot, h.dir), steep = Math.abs(H.dot(ray.d, h.dir)) > 0.2
        if (steep && to && d.start) {
          const a = H.norm(H.sub(d.last ?? d.start, pivot)), b = H.norm(H.sub(to, pivot))
          d.angle += Math.atan2(H.dot(H.cross(a, b), h.dir), H.dot(a, b)) / Math.PI * 180
          d.last = to
        } else {
          // Seen from its edge, a ring turns with the way along it.
          const o = pixel(pivot, c), t = pixel(H.add(pivot, H.mul(h.dir, REACH / H.pixels(pivot, c.m, c.h))), c)
          if (!o || !t) return null
          const l = Math.hypot(t[0] - o[0], t[1] - o[1]) || 1, px = d.px ?? [d.x, d.y]
          d.angle += ((x - px[0]) * -(t[1] - o[1]) + (y - px[1]) * (t[0] - o[0])) / l / REACH / Math.PI * 180
          d.last = to
          if (to) d.start ??= to
        }
        d.px = [x, y]
        const by = [0, 0, 0]
        by[h.axis] = H.snap(d.angle, snap ? STEPS.turn : 0)
        return by
      }
      if (kind === 'move') {
        if (h.axis < 0) {
          const to = H.across(ray, pivot, AXES[1])
          if (!to || !d.start) return null
          return H.sub(to, d.start).map((v, i) => i === 1 ? 0 : H.snap(v, snap ? STEPS.move : 0))
        }
        const to = H.along(ray, pivot, h.dir)
        if (to === null || d.start === null) return null
        const by = [0, 0, 0]
        by[h.axis] = H.snap(to - d.start, snap ? STEPS.move : 0)
        return by
      }
      const by = [1, 1, 1]
      let f
      if (h.axis < 0) f = Math.exp(((x - d.x) - (y - d.y)) / 160)
      else {
        const to = H.along(ray, pivot, h.dir)
        if (to === null || !d.start) return null
        f = to / d.start
      }
      f = Math.max(snap ? STEPS.size : 0.01, H.snap(f, snap ? STEPS.size : 0))
      if (h.axis < 0) by.fill(f)
      else by[h.axis] = f
      return by
    }
    /** The change that these numbers mean along the directions of the handles. */
    function meaning(ids, kind, by, dirs, pivot) {
      if (kind === 'move') return H.change(at, ids, { kind, by: dirs.reduce((s, d, i) => H.add(s, H.mul(d, by[i])), [0, 0, 0]) })
      if (kind === 'size') return H.change(at, ids, { kind, by, pivot })
      const q = dirs.reduce((s, d, i) => H.qmul(H.qaxis(d, by[i] * Math.PI / 180), s), [0, 0, 0, 1])
      return H.change(at, ids, { kind, by: q, pivot })
    }
    /** The pull `by` along axes of the world, held on to the grid and to edges. */
    function hold(ids, by, axes, boxes, c) {
      const p = at.world(ids[0]).p, out = [...by]
      meeting = []
      if (grid) for (const i of axes) {
        // Up and down counts from the ground, as the numbers do.
        const from = i === 1 ? at.height(p[0], p[2]) ?? 0 : 0
        out[i] = H.snap(p[i] + by[i] - from, grid) + from - p[i]
      }
      if (edgy) {
        const box = at.around(ids)
        if (box) {
          const moved = { lo: H.add(box.lo, by), hi: H.add(box.hi, by) }
          const m = H.meet(moved, boxes, axes, 10 / H.pixels(H.mul(H.add(moved.lo, moved.hi), 0.5), c.m, c.h))
          meeting = m.edges
          for (const e of m.edges) out[e.axis] = by[e.axis] + m.by[e.axis]
        }
      }
      return out
    }
    /** The axes of the world that a handle moves along, or none if its own axis is askew. */
    const worldly = d => d.handle.axis < 0 ? [0, 2] : d.dirs[d.handle.axis] === AXES[d.handle.axis] ? [d.handle.axis] : []
    /** Set each object down on what is below it. */
    function toGround() {
      finishSteps()
      const ids = chosen()
      if (!ids.length || waiting) return
      const boxes = H.others(at, ids), changes = new Map(), on = new Set()
      let unknown = 0
      for (const id of ids) {
        const box = at.around([id]) ?? { lo: at.world(id).p, hi: at.world(id).p }, mid = H.mul(H.add(box.lo, box.hi), 0.5)
        const s = H.settle(box, boxes, at.height(mid[0], mid[2]))
        if (!s) { unknown++; continue }
        for (const [k, v] of H.change(at, [id], { kind: 'move', by: [0, s.by, 0] })) changes.set(k, v)
        on.add(s.on ?? 'the ground')
      }
      if (unknown) notify(`How high the ground is below ${unknown === 1 ? 'one object' : unknown + ' objects'} is not known`, true)
      const moved = ids.filter(id => changes.has(id) && H.operations(at, new Map([[id, changes.get(id)]])).length)
      if (!moved.length) { if (!unknown) notify('Everything stands already'); return }
      commit(new Map(moved.map(id => [id, changes.get(id)])), H.sentence('put', { on: on.size === 1 ? [...on][0] : 'what is below' }, rowsOf(moved)))
    }
    /** Move along an axis until the next object is touched. */
    function toNext(axis, sign) {
      finishSteps()
      const ids = chosen(), box = ids.length && at.around(ids)
      if (!box || waiting) return
      let u = H.until(box, H.others(at, ids), axis, sign)
      if (axis === 1 && sign < 0) {
        const y = at.height((box.lo[0] + box.hi[0]) / 2, (box.lo[2] + box.hi[2]) / 2), d = y === null ? null : box.lo[1] - y
        if (d > 1e-3 && (!u || d < -u.by)) u = { by: -d, id: 'the ground' }
      }
      if (!u) return notify('Nothing stands in this direction')
      const by = [0, 0, 0]
      by[axis] = u.by
      commit(H.change(at, ids, { kind: 'move', by, follow: axis === 1 }), H.sentence('move', by, rowsOf(ids)).replace(/(?=: |$)/, ' up to ' + u.id))
    }
    const told = (kind, by, ids) => H.sentence(kind, by, rowsOf(ids), ids.length === 1 && own && kind !== 'size')

    globalThis.__studioDragGizmo = e => {
      if (!drag) return placing?.move(e) ?? false
      const steps = e.ctrlKey || e.metaKey
      let by = pulled(drag, e.clientX, e.clientY, steps)
      if (!by) return true
      meeting = []
      if (drag.kind === 'move' && !steps && (grid || edgy)) {
        const axes = worldly(drag)
        if (axes.length) by = hold(drag.ids, by, axes, edgy ? drag.boxes ??= H.others(at, drag.ids) : [], drag.c)
        else if (grid) by = by.map(v => H.snap(v, grid))
      }
      drag.by = by
      drag.sig++
      drag.changes = meaning(drag.ids, drag.kind, by, drag.dirs, drag.pivot)
      showNumbers(at.preview(drag.changes), drag.ids, drag.kind, by)
      notify(told(drag.kind, by, drag.ids).split(': ')[0])
      return true
    }
    globalThis.__studioEndGizmo = e => {
      if (!drag) return false
      const d = drag
      drag = null
      meeting = []
      // With Alt the objects stay and copies of them go where they were pulled.
      if (d.changes && d.kind === 'move' && e?.altKey) copy(d.ids, d.dirs.reduce((s, a, i) => H.add(s, H.mul(a, d.by[i])), [0, 0, 0]))
      else if (d.changes) commit(d.changes, told(d.kind, d.by, d.ids))
      draw()
      return true
    }
    /** Give up a pull that is under way. */
    function cancel() {
      if (!drag && !stepping) return false
      drag = null
      meeting = []
      clearTimeout(stepping?.timer)
      stepping = null
      render()
      notify('Nothing changed')
      return true
    }

    /** How the hand sees the objects that a change names, so that the host can tell what others did since. */
    const sight = ops => ({ seen: readFor, was: Object.fromEntries(ops.filter(op => at.rows.has(op.entity)).map(op => [op.entity, { name: at.rows.get(op.entity).name, ...at.stands(op.entity) }])) })
    /** Write changes into the project. The page shows them at once and reads the scene again afterwards. */
    async function commit(changes, message) {
      const ops = H.operations(at, changes)
      if (!ops.length) { render(); return null }
      const seen = sight(ops)
      at.place(changes)
      const mine = [...changes.keys()]
      late.push(mine)
      commits++
      notify(message.split(': ')[0] + ' …')
      render()
      const res = await callBroker({ op: 'patch', ops, message, ...seen })
      late = late.filter(ids => ids !== mine)
      commits++
      await written(res, ops, message)
      return res
    }
    /** After an answer. While others are out, the page knows more than the picture, so it reads after the last. */
    async function written(res, ops, message) {
      if (!late.length && !waiting) await read()
      render()
      setTimeout(() => placing?.flush())
      if (!res?.ok || late.length) return
      message = res.did ?? message
      notify(message.split(': ')[0] + ' → ' + res.revision.slice(0, 12))
    }
    async function copy(ids, by) {
      const used = new Set(at.rows.keys()), names = new Set([...at.rows.values()].map(e => e.name))
      const places = H.change(at, ids, { kind: 'move', by }), ops = [], fresh = []
      for (const e of rowsOf(ids)) {
        const id = H.nextName(e.id, used), to = places.get(e.id)
        fresh.push(id)
        ops.push({ op: 'duplicate', entity: e.id, id, name: H.nextName(e.name || e.id, names, ' '), at: to.translation, recursive: true })
        if (to.rotation) ops.push({ op: 'set', entity: id, component: 'Transform', field: 'rotation', value: to.rotation })
      }
      // It is done when the copies are chosen.
      choosing++
      try {
        const res = await send(ops, H.copied(rowsOf(ids), fresh, by), { ids, changes: places })
        if (res?.ok) await choose(fresh, { quiet: true })
      } finally { choosing-- }
    }
    /** Copies stand beside the objects, to the right as seen on the screen. */
    function duplicate() {
      finishSteps()
      const ids = chosen()
      if (!ids.length || waiting) return
      const box = at.around(ids), [axis, sign] = onScreen(AXES, false), by = [0, 0, 0]
      by[axis] = sign * (Math.ceil((box.hi[axis] - box.lo[axis]) * 100) / 100 || 0.5)
      copy(ids, by)
    }
    function remove() {
      stepping = null
      const ids = chosen()
      if (!ids.length || waiting) return
      const below = ids.reduce((n, id) => n + at.tree(id).length - 1, 0)
      send(ids.map(entity => ({ op: 'remove', entity, recursive: true })), H.deleted(rowsOf(ids), below))
    }
    /** `show` are changes to outline until the game has them. */
    async function send(ops, message, show = null) {
      waiting = { n: ++commits, show }
      notify(message.split(': ')[0] + ' …')
      render()
      const res = await callBroker({ op: 'patch', ops, message, ...sight(ops) })
      waiting = null
      await written(res, ops, message)
      return res
    }

    // Arrow keys. Presses that follow each other become one change.
    function step(axis, amount, aligned = false) {
      const ids = chosen(), kind = kindOf()
      if (!ids.length || waiting || drag) return
      const s = stepping?.kind === kind ? stepping : { kind, ids, pivot: at.middle(ids), dirs: directions(ids, kind), by: kind === 'size' ? [1, 1, 1] : [0, 0, 0], sig: 0 }
      clearTimeout(s.timer)
      for (let i = 0; i < 3; i++) if (axis < 0 || axis === i) s.by[i] = kind === 'size' ? Math.max(0.01, Number((s.by[i] + amount).toFixed(4))) : Number((s.by[i] + amount).toFixed(4))
      // On a grid each press goes to its next line, also from a place between two of them.
      if (aligned && s.dirs[axis] === AXES[axis]) {
        const p = at.world(ids[0]).p, from = axis === 1 ? at.height(p[0], p[2]) ?? 0 : 0, line = (p[axis] - from + s.by[axis]) / grid
        s.by[axis] = Number(((amount > 0 ? Math.floor(line + 1e-4) : Math.ceil(line - 1e-4)) * grid + from - p[axis]).toFixed(4))
      }
      s.sig++
      s.changes = meaning(ids, kind, s.by, s.dirs, s.pivot)
      s.timer = setTimeout(finishSteps, 700)
      stepping = s
      showNumbers(at.preview(s.changes), ids, kind, s.by)
      notify(told(kind, s.by, ids).split(': ')[0])
      draw()
    }
    function finishSteps() {
      const s = stepping
      if (!s) return
      clearTimeout(s.timer)
      stepping = null
      commit(s.changes, told(s.kind, s.by, s.ids))
    }
    /** The axis along the ground that runs most nearly to the right on the screen, or away from the camera. */
    function onScreen(dirs, away) {
      const { eye, target } = edit.view().camera, f = H.norm(H.sub(target, eye))
      const want = away ? H.norm([f[0], 0, f[2]]) : H.norm(H.cross(f, AXES[1]))
      let axis = 0, best = 0
      for (const i of [0, 2]) { const d = H.dot(dirs[i], want); if (Math.abs(d) > Math.abs(best)) { best = d; axis = i } }
      return [axis, best < 0 ? -1 : 1]
    }
    function next(back) {
      if (!at) return
      const c = camera(), now = edit.selected()[0], list = [...at.rows.values()]
      let to
      if (now && at.rows.has(now)) to = list[(list.findIndex(e => e.id === now) + (back ? list.length - 1 : 1)) % list.length]
      else {
        // The first one is what stands nearest to the middle of the picture.
        let near = Infinity
        for (const e of list) {
          const p = e.lo && c && H.project(H.mul(H.add(...diagonal(e.id)), 0.5), c.m, c.w, c.h)
          const d = p ? Math.hypot(p[0] - c.w / 2, p[1] - c.h / 2) : Infinity
          if (d < near) { near = d; to = e }
        }
        to ??= list[0]
      }
      if (to) choose([to.id])
    }
    const diagonal = id => { const b = at.around([id]); return [b.lo, b.hi] }
    async function choose(ids, { append = false, quiet = false } = {}) {
      finishSteps()
      choosing++
      const res = await edit.requestScene(ids.slice(0, MOST), false).finally(() => choosing--)
      if (!res?.selection) return
      edit.setSelection(res.selection, { append })
      if (quiet) return
      const rows = rowsOf(edit.selected().filter(id => at.rows.has(id)))
      notify(!rows.length ? 'Nothing chosen' : ids.length > MOST ? `Chose ${MOST} of ${ids.length} objects. More are not possible at once.`
        : `Chose ${H.naming(rows).split(': ')[0]}`)
    }

    // A frame pulled over the picture.
    const frame = document.createElement('div')
    frame.className = 'hand-frame hidden'
    shadow.appendChild(frame)
    const sides = (a, b) => [Math.min(a.x, b.x), Math.min(a.y, b.y), Math.max(a.x, b.x), Math.max(a.y, b.y)]
    globalThis.__studioFrame = {
      show(a, b) {
        const [x0, y0, x1, y1] = sides(a, b)
        frame.classList.remove('hidden')
        frame.style.cssText = `left:${x0}px;top:${y0}px;width:${x1 - x0}px;height:${y1 - y0}px`
      },
      hide() { frame.classList.add('hidden') },
      take(a, b, append) {
        this.hide()
        const c = camera(), [x0, y0, x1, y1] = sides(a, b)
        if (at && c) choose(H.within(at, [x0 - c.x, y0 - c.y, x1 - c.x, y1 - c.y], c.m, c.w, c.h), { append })
      },
    }
    /** The box around what is chosen, for looking at it. */
    globalThis.__studioAround = () => { const ids = chosen(); return ids.length ? at.around(ids) : null }
    function find(text) {
      const words = text.toLowerCase().split(/\s+/).filter(Boolean)
      if (!at || !words.length) return
      choose(at.topmost([...at.rows.values()].filter(e => words.every(w => (e.id + ' ' + e.name).toLowerCase().includes(w))).map(e => e.id)))
    }

    /** Takes a key while the game is paused. True if it meant something here. */
    globalThis.__studioHandKey = e => {
      if (!e.ctrlKey && !e.metaKey && placing?.key(e)) return true
      if (e.ctrlKey || e.metaKey) {
        const c = camera(), arrow = { ArrowRight: 1, ArrowLeft: -1, ArrowUp: 1, ArrowDown: -1, PageUp: 1, PageDown: -1 }[e.code]
        if (arrow && chosen().length) {
          const [axis, sign] = e.code.startsWith('Page') ? [1, 1] : onScreen(AXES, e.code === 'ArrowUp' || e.code === 'ArrowDown')
          toNext(axis, sign * arrow)
          return true
        }
        if (e.code === 'KeyD') { duplicate(); return true }
        if (e.code !== 'KeyA' || !c) return false
        globalThis.__studioFrame.take({ x: c.x, y: c.y }, { x: c.x + c.w, y: c.y + c.h }, false)
        return true
      }
      if (e.code === 'Slash') { search.focus(); search.select?.(); return true }
      if (e.code === 'Escape') return cancel()
      if (e.code === 'KeyG' || e.code === 'KeyR' || e.code === 'KeyT') {
        finishSteps()
        edit.setGizmoMode({ KeyG: 'translate', KeyR: 'rotate', KeyT: 'scale' }[e.code])
        return true
      }
      if (e.code === 'KeyV') { setEdges(!edgy); return true }
      if (e.code === 'KeyB') { setGrid(grid ? 0 : lastGrid); return true }
      if (e.code === 'KeyL') { setOwn(!own); return true }
      if (e.code === 'KeyN') { finishSteps(); next(e.shiftKey); return true }
      if (e.code === 'Enter' && stepping) { finishSteps(); return true }
      if (!chosen().length) return false
      if (e.code === 'End') { toGround(); return true }
      if (e.code === 'Delete' || e.code === 'Backspace') { remove(); return true }
      const kind = kindOf(), dirs = directions(chosen(), kind)
      const aligned = kind === 'move' && grid > 0 && !e.altKey && !e.shiftKey
      const amount = aligned ? grid : { move: e.altKey ? 0.01 : e.shiftKey ? 1 : 0.1, turn: e.altKey ? 1 : e.shiftKey ? 45 : 15, size: e.altKey ? 0.01 : e.shiftKey ? 0.5 : 0.1 }[kind]
      const level = { ArrowRight: 1, ArrowLeft: -1 }[e.code], deep = { ArrowUp: 1, ArrowDown: -1 }[e.code], high = { PageUp: 1, PageDown: -1 }[e.code]
      if (level || deep) {
        const [axis, sign] = onScreen(dirs, Boolean(deep)), way = level || deep
        // Left and right turn about the upright axis, up and down tip about the one that runs across the picture.
        if (kind === 'turn') deep ? step(onScreen(dirs, false)[0], -deep * onScreen(dirs, false)[1] * amount) : step(1, way * amount)
        else step(axis, (kind === 'move' ? sign : 1) * way * amount, aligned)
        return true
      }
      if (high) {
        if (kind === 'turn') { const [axis, sign] = onScreen(dirs, true); step(axis, high * sign * amount) } else step(1, high * amount, aligned)
        return true
      }
      if (kind === 'size' && ['Equal', 'NumpadAdd', 'Minus', 'NumpadSubtract'].includes(e.code)) {
        step(-1, (e.code === 'Equal' || e.code === 'NumpadAdd' ? 1 : -1) * amount)
        return true
      }
      return false
    }

    // The tools in the lower corner.
    const tools = document.createElement('div')
    tools.className = 'row tools hidden'
    tools.setAttribute('role', 'toolbar')
    tools.setAttribute('aria-label', 'Tools for objects')
    const modeBtns = MODES.map(([mode, label]) => {
      const b = mkBtn(label, () => { finishSteps(); edit.setGizmoMode(mode) })
      b.dataset.hand = mode
      return [mode, b]
    })
    const ownBtn = mkBtn('Own axes (L)', () => setOwn(!own))
    ownBtn.dataset.hand = 'own'
    ownBtn.title = 'Move and turn one object along its own axes instead of those of the world.'
    const setOwn = v => { own = v; render() }
    const groundBtn = mkBtn('To the ground (End)', toGround)
    groundBtn.dataset.hand = 'ground'
    groundBtn.title = 'Set each object down on what is below its middle.'
    const edgeBtn = mkBtn('Edges (V)', () => setEdges(!edgy))
    edgeBtn.dataset.hand = 'edges'
    edgeBtn.title = 'While you pull, sides and middles line up with those of other objects.'
    const setEdges = v => { edgy = v; render(); notify(v ? 'Objects line up with the edges of others' : 'Edges are off') }
    const gridBox = document.createElement('select')
    gridBox.dataset.hand = 'grid'
    gridBox.setAttribute('aria-label', 'Grid (B)')
    for (const g of [0, 0.1, 0.25, 0.5, 1, 2]) {
      const o = document.createElement('option')
      o.value = String(g); o.textContent = g ? `Grid ${g} m (B)` : 'No grid (B)'
      gridBox.appendChild(o)
    }
    const setGrid = v => { grid = v; if (v) lastGrid = v; gridBox.value = String(v); render(); notify(v ? `Objects move on a grid of ${v} m` : 'The grid is off') }
    gridBox.onchange = () => setGrid(Number(gridBox.value))
    const finder = document.createElement('form')
    const search = document.createElement('input')
    search.type = 'text'
    search.placeholder = 'Find (/)'
    search.setAttribute('aria-label', 'Choose objects by their name')
    search.dataset.hand = 'find'
    finder.appendChild(search)
    finder.onsubmit = e => { e.preventDefault(); find(search.value); search.blur() }
    const copyBtn = mkBtn('Copy (Ctrl+D)', duplicate), removeBtn = mkBtn('Delete (Del)', remove, 'pill danger')
    copyBtn.dataset.hand = 'copy'; removeBtn.dataset.hand = 'delete'
    copyBtn.title = 'Copies stand beside the objects. Or hold Alt while you pull a handle of Move.'
    const placing = globalThis.__studioPlacing?.({ H, scene: () => at, shadow, svg, edit, callBroker, notify, mkBtn, camera, rayAt, edges, held: () => ({ grid, edgy }),
      send, choose, above: () => tools.getBoundingClientRect().top, busy: () => Boolean(waiting || !at), settle: finishSteps })
    tools.append(...modeBtns.map(b => b[1]), ownBtn, ...(placing ? [placing.button] : []), copyBtn, removeBtn, groundBtn, edgeBtn, gridBox, finder)
    shadow.appendChild(tools)

    // The numbers of what is chosen. They stay in place while the rest of the panel is made anew.
    const panel = document.createElement('div')
    panel.className = 'sec hidden'
    panel.dataset.panel = 'transform'
    const title = document.createElement('div'); title.className = 'hdr'
    const note = document.createElement('div'); note.className = 'hand-note'
    panel.appendChild(title)
    const FIELDS = [['translation', 'Position', 'm', 0.1], ['rotation', 'Rotation', '°', 15], ['scale', 'Scale', '×', 0.1]]
    const inputs = {}
    for (const [field, label, unit, by] of FIELDS) {
      const line = document.createElement('div'); line.className = 'hand-row'
      const name = document.createElement('span'); name.textContent = label
      line.appendChild(name)
      inputs[field] = NAMES.map((axis, i) => {
        const wrap = document.createElement('label'); wrap.className = 'hand-axis'
        const letter = document.createElement('span'); letter.textContent = axis; letter.style.color = COLORS[i]
        const input = document.createElement('input')
        input.type = 'number'; input.step = String(by)
        input.setAttribute('aria-label', `${label} ${axis}, ${unit === 'm' ? 'metres' : unit === '°' ? 'degrees' : 'factor'}`)
        input.dataset.hand = field + '.' + axis.toLowerCase()
        input.typed = () => typed(field, i, Number(input.value))
        input.onchange = input.typed
        input.onblur = () => showNumbers()
        wrap.append(letter, input)
        line.appendChild(wrap)
        return input
      })
      panel.appendChild(line)
    }
    panel.appendChild(note)

    // Escape gives a number back unchanged. Without its old value the browser would report a change.
    globalThis.__studioFieldKey = (e, input) => {
      if (placing?.field(e, input)) return true
      if (e.code !== 'Escape') return false
      leave(input)
      return true
    }
    const leave = input => {
      if (input === search) return search.blur()
      if (!input?.dataset?.hand) return
      input.onchange = null
      input.blur()
      input.onchange = input.typed
    }

    let shown = {}
    function showNumbers(scene = at, ids = chosen(), kind = null, by = null) {
      if (!scene || !ids.length) return
      let now
      if (ids.length === 1) {
        const e = scene.stands(ids[0])
        now = { translation: e.translation, rotation: H.toEuler(e.rotation), scale: e.scale }
      } else now = { translation: scene.middle(ids), rotation: kind === 'turn' ? by : [0, 0, 0], scale: kind === 'size' ? by : [1, 1, 1] }
      shown = now
      for (const [field, , , ] of FIELDS) for (let i = 0; i < 3; i++) {
        const input = inputs[field][i]
        if (shadow.activeElement !== input) input.value = H.plain(now[field][i], field === 'rotation' ? 1 : 3)
      }
    }
    function typed(field, i, value) {
      const ids = chosen()
      if (!ids.length || !Number.isFinite(value) || waiting) return showNumbers()
      finishSteps()
      const to = [...shown[field]]
      if (Math.abs(to[i] - value) < 1e-6) return
      const from = to[i]
      to[i] = value
      const pivot = at.middle(ids)
      if (field === 'scale' && value <= 0) { notify('A scale has to be above 0', true); return showNumbers() }
      if (ids.length > 1) {
        const by = field === 'scale' ? [1, 1, 1] : [0, 0, 0], kind = { translation: 'move', rotation: 'turn', scale: 'size' }[field]
        by[i] = field === 'translation' ? value - from : value
        return commit(meaning(ids, kind, by, AXES, pivot), told(kind, by, ids))
      }
      const [id] = ids, unit = field === 'rotation' ? '°' : field === 'translation' ? ' m' : ''
      const next = { [field]: field === 'rotation' ? H.fromEuler(to) : to }
      return commit(new Map([[id, next]]), H.sentence('set', { field: { translation: 'position', rotation: 'rotation', scale: 'scale' }[field], value: to, unit }, rowsOf(ids)))
    }

    function render() {
      const st = edit.view(), ids = st.paused ? chosen() : []
      tools.classList.toggle('hidden', !st.paused)
      for (const [mode, b] of modeBtns) {
        b.classList.toggle('on', st.gizmoMode === mode)
        b.setAttribute('aria-pressed', String(st.gizmoMode === mode))
      }
      ownBtn.classList.toggle('on', own)
      ownBtn.setAttribute('aria-pressed', String(own))
      panel.classList.toggle('hidden', !ids.length)
      copyBtn.disabled = removeBtn.disabled = groundBtn.disabled = !ids.length
      edgeBtn.classList.toggle('on', edgy)
      edgeBtn.setAttribute('aria-pressed', String(edgy))
      if (ids.length) {
        title.textContent = ids.length === 1 ? 'Transform' : `Transform of ${ids.length} objects`
        const e = at.rows.get(ids[0])
        note.textContent = ids.length > 1 ? 'Position is their middle. Rotation and scale change them from here.'
          : e.parent ? `Counts from ${e.parent}` : at.uneven ? 'Y counts from the ground' : ''
        if (!drag && !stepping) showNumbers()
      }
      draw()
    }

    let wasPaused = false, wasChosen = ''
    /** Called with each change of the editor's state. */
    function update(st) {
      if (!st.paused) {
        if (wasPaused) { globalThis.__studioFrame.hide(); placing?.end(); drag = null; clearTimeout(stepping?.timer); stepping = null }
        wasPaused = false
        return render()
      }
      const now = edit.selected().join(' ')
      if (now !== wasChosen) {
        // What was stepped with the keys belongs to the objects chosen before.
        if (stepping) finishSteps()
        wasChosen = now
        if (at) findGround().then(render)
      }
      if (!wasPaused || (st.revision !== readFor && !waiting && !late.length)) read()
      wasPaused = true
      render()
    }
    // The camera's matrix comes with the frames, after the state that asked for it.
    const follow = () => { requestAnimationFrame(follow); if (edit.view().paused) { draw(); placing?.draw(); if (at) edit.hold(away()) } }
    requestAnimationFrame(follow)

    /** For an agent that looks on: what is chosen and where on the page the handles are. */
    const state = () => ({ tool: { move: 'move', turn: 'rotate', size: 'scale' }[kindOf()], ownAxes: own, objects: chosen(),
      busy: Boolean(waiting || late.length || reading || stepping || drag || choosing || running() || placing?.waits()),
      placing: placing?.state() ?? null, notice: globalThis.__studioHistoryApi?.state().lastToast ?? null, grid, edges: edgy, meets: drag ? meeting.map(m => m.id) : [],
      handles: handles.map(h => ({ name: h.name, at: (h.tip ?? h.ring[8]).slice(0, 2).map(Math.round) })), numbers: chosen().length ? shown : null })
    /** A line for the history about another change of the same objects. */
    const say = (what, ids, to) => {
      const rows = at ? rowsOf(ids.filter(id => at.rows.has(id))) : []
      return rows.length ? H.sentence('set', { field: what, to }, rows) : undefined
    }
    return { panel, update, state, say, name: id => at?.rows.get(id)?.name }
  }
}
