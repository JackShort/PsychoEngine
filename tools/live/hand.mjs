// What editing by hand calculates: where objects stand, what a pull at a
// handle means, and the operations of `scene.patch` that say the same.
// The function needs nothing from outside, so the host can hand its text to
// the page, and a test can call it without a page.
export function handMath() {
  const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
  const mul = (a, s) => [a[0] * s, a[1] * s, a[2] * s]
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
  const norm = a => { const l = Math.hypot(...a); return l > 1e-9 ? mul(a, 1 / l) : [0, 0, 0] }
  const AXES = { x: [1, 0, 0], y: [0, 1, 0], z: [0, 0, 1] }

  // Quaternions are [x, y, z, w], as the engine stores them.
  const qmul = (a, b) => [
    a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
    a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
    a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
    a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
  ]
  const qinv = q => [-q[0], -q[1], -q[2], q[3]]
  const qnorm = q => { const l = Math.hypot(...q); return l > 1e-9 ? q.map(v => v / l) : [0, 0, 0, 1] }
  const qaxis = (axis, angle) => [...mul(norm(axis), Math.sin(angle / 2)), Math.cos(angle / 2)]
  const qrot = (q, v) => {
    const t = mul(cross(q, v), 2)
    return add(add(v, mul(t, q[3])), cross(q, t))
  }
  /** The shortest turn from one direction to another. */
  const qbetween = (from, to) => {
    const a = norm(from), b = norm(to), d = dot(a, b)
    if (d < -0.99999) return qaxis(Math.abs(a[0]) < 0.9 ? cross(a, AXES.x) : cross(a, AXES.z), Math.PI)
    return qnorm([...cross(a, b), 1 + d])
  }
  const RAD = Math.PI / 180
  /** Degrees about X, Y and Z of a turn, applied Z first, then X, then Y. */
  const toEuler = q => {
    const [x, y, z, w] = qnorm(q)
    const sx = 2 * (w * x - y * z)
    if (Math.abs(sx) > 0.99999) return [Math.sign(sx) * 90, wrap(2 * Math.atan2(y, w) / RAD), 0]
    return [Math.asin(sx), Math.atan2(2 * (x * z + w * y), 1 - 2 * (x * x + y * y)),
      Math.atan2(2 * (x * y + w * z), 1 - 2 * (x * x + z * z))].map(v => v / RAD)
  }
  const wrap = d => ((d + 180) % 360 + 360) % 360 - 180
  const fromEuler = ([x, y, z]) => qmul(qmul(qaxis(AXES.y, y * RAD), qaxis(AXES.x, x * RAD)), qaxis(AXES.z, z * RAD))

  // A linear part is three columns of three numbers.
  const linear = (q, s) => [mul(qrot(q, AXES.x), s[0]), mul(qrot(q, AXES.y), s[1]), mul(qrot(q, AXES.z), s[2])]
  const apply = (m, v) => add(add(mul(m[0], v[0]), mul(m[1], v[1])), mul(m[2], v[2]))
  const compose = (a, b) => b.map(c => apply(a, c))
  const invert = m => {
    const r = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])]
    const det = dot(m[0], r[0])
    if (Math.abs(det) < 1e-12) return null
    return [0, 1, 2].map(i => [r[0][i] / det, r[1][i] / det, r[2][i] / det])
  }

  /** The height of the ground at a place, or null where nobody told it. */
  const groundOf = ground => {
    if (!ground?.heights) { const y = ground?.flat ?? 0; return () => y }
    const { heights, size, step } = ground, half = (size - 1) / 2
    return (x, z) => {
      const u = x / step + half, v = z / step + half
      if (!(u >= 0 && v >= 0 && u <= size - 1 && v <= size - 1)) return null
      const i = Math.min(size - 2, Math.floor(u)), j = Math.min(size - 2, Math.floor(v)), a = u - i, b = v - j
      const at = (c, r) => heights[r * size + c]
      return (at(i, j) * (1 - a) + at(i + 1, j) * a) * (1 - b) + (at(i, j + 1) * (1 - a) + at(i + 1, j + 1) * a) * b
    }
  }

  /** The box around the parts of a Visual, in the space of its entity. `next` gives the model of a part. */
  const visualBox = (visual, next) => {
    const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity]
    const reach = (min, max, chain) => {
      for (let i = 0; i < 8; i++) {
        let p = [i & 1 ? max[0] : min[0], i & 2 ? max[1] : min[1], i & 4 ? max[2] : min[2]]
        for (let k = chain.length - 1; k >= 0; k--) p = add(chain[k].p, apply(chain[k].m, p))
        for (let j = 0; j < 3; j++) { lo[j] = Math.min(lo[j], p[j]); hi[j] = Math.max(hi[j], p[j]) }
      }
    }
    const part = (v, above) => {
      const q = qnorm(v.rotation ?? [0, 0, 0, 1]), scale = v.scale ?? [1, 1, 1], size = v.size ?? [1, 1, 1]
      const chain = [...above, { p: v.translation ?? [0, 0, 0], m: linear(q, scale) }]
      if (v.kind !== 'group') {
        const pieces = next(v)?.pieces, own = [...chain, { p: [0, 0, 0], m: linear([0, 0, 0, 1], size) }]
        if (pieces?.length && (v.asset || v.kind === 'model' || v.kind === 'mesh')) for (const x of pieces) reach(x.min, x.max, own)
        else reach([-0.5, v.kind === 'plane' ? 0 : -0.5, -0.5], [0.5, v.kind === 'plane' ? 0 : 0.5, 0.5], own)
      }
      for (const child of v.parts ?? []) part(child, chain)
    }
    part(visual, [])
    return lo[0] <= hi[0] ? { lo, hi } : null
  }

  /**
   * The box of a prefab in the space of its first object, and the turn and scale that object has.
   * `models` gives `{lo, hi}` of a model by its name.
   */
  function prefabBox(prefabs, key, models) {
    const part = (visual, at) => ({ kind: 'group', translation: at.translation, rotation: at.rotation, scale: at.scale, parts: visual })
    const looks = c => [...(c?.Visual ? [c.Visual] : []), ...(c?.Prop?.kind === 'box' ? [{ kind: 'box', size: c.Prop.size }] : [])]
    // Where the first object of a branch stands, and what it and the rest show in its space.
    const branch = (node, depth) => {
      if (!node || depth > 16) return { at: {}, parts: [] }
      const base = node.prefab ? named(node.prefab, depth + 1) : { at: {}, parts: [] }, own = node.components?.Transform ?? {}
      const at = { translation: node.at ?? own.translation ?? base.at.translation, rotation: node.rotation ?? own.rotation ?? base.at.rotation, scale: node.scale ?? own.scale ?? base.at.scale }
      const below = Object.values(node.children ?? {}).map(n => branch(n, depth + 1)).map(b => part(b.parts, b.at))
      return { at, parts: [...(looks(node.components).length ? looks(node.components) : base.parts.slice(0, base.own)), ...base.parts.slice(base.own ?? 0), ...below], own: looks(node.components).length || base.own || 0 }
    }
    const named = (name, depth) => {
      const p = prefabs?.[name]
      return branch(p?.tree ?? (p && { components: p }), depth)
    }
    const { at, parts } = named(key, 0)
    const box = visualBox({ kind: 'group', parts }, v => { const m = v.asset && models(v.asset); return m && { pieces: [{ min: m.lo, max: m.hi }] } })
    return { box, rotation: at.rotation ?? [0, 0, 0, 1], scale: at.scale ?? [1, 1, 1] }
  }

  /**
   * The rows for `scene` out of what a running game holds: the entities of its project, the
   * description of its models, and the poses that differ from the project while it runs.
   */
  function rowsOf({ entities, scenery, poses, ground }) {
    const catalog = scenery?.visuals, slots = catalog?.slots ?? []
    let parts = 0
    const count = v => (v.kind === 'group' ? 0 : 1) + (v.parts ?? []).reduce((n, p) => n + count(p), 0)
    for (const e of entities) if (e.components.Visual) parts += count(e.components.Visual)
    // The parts of all visuals have one number after the other. A list of another length is not theirs.
    const models = parts === slots.length ? catalog?.models : null
    const boxes = new Map(), tags = new Map()
    for (const [tag, id] of Object.entries(scenery?.labels ?? {})) if (!tags.has(id)) tags.set(id, Number(tag))
    for (const p of scenery?.proxies ?? []) {
      const tag = -p.min[3], had = boxes.get(tag)
      const lo = p.min.slice(0, 3), hi = p.max.slice(0, 3)
      boxes.set(tag, had ? { lo: had.lo.map((v, i) => Math.min(v, lo[i])), hi: had.hi.map((v, i) => Math.max(v, hi[i])) } : { lo, hi })
    }
    let slot = 0
    const rows = entities.map((e, i) => {
      const { Transform: at, Visual: visual, Prop: prop, Body: body } = e.components
      const row = { id: e.id, name: e.name, parent: e.parent ?? null, tag: tags.get(e.id) ?? 2000 + i,
        t: at?.translation ?? [0, 0, 0], r: at?.rotation ?? [0, 0, 0, 1], s: at?.scale ?? [1, 1, 1] }
      if (body?.kind && body.kind !== 'static') row.body = body.kind
      if (e.components.Light) row.light = true
      const box = visual && visualBox(visual, () => models?.[slots[slot++]])
      if (box) Object.assign(row, box)
      else if (prop?.kind === 'box') Object.assign(row, { lo: (prop.size ?? [1, 1, 1]).map(v => -v / 2), hi: (prop.size ?? [1, 1, 1]).map(v => v / 2) })
      return row
    })
    const at = scene({ entities: rows, ground })
    for (const row of rows) {
      const w = at.world(row.id), pose = poses?.[row.id]
      // Other props tell their box only in the world.
      const box = !row.lo && boxes.get(row.tag), back = box && invert(w.m)
      if (back) {
        row.lo = [Infinity, Infinity, Infinity]; row.hi = [-Infinity, -Infinity, -Infinity]
        for (let i = 0; i < 8; i++) {
          const p = apply(back, sub([i & 1 ? box.hi[0] : box.lo[0], i & 2 ? box.hi[1] : box.lo[1], i & 4 ? box.hi[2] : box.lo[2]], w.p))
          for (let j = 0; j < 3; j++) { row.lo[j] = Math.min(row.lo[j], p[j]); row.hi[j] = Math.max(row.hi[j], p[j]) }
        }
      }
      if (!pose?.translation) continue
      const r = pose.rotation ?? [0, 0, 0, 1], turnedBy = 1 - Math.abs(r.reduce((n, v, i) => n + v * w.q[i], 0))
      if (Math.hypot(...sub(pose.translation, w.p)) > 2e-3 || turnedBy > 1e-6) row.live = { t: pose.translation, r, s: pose.scale ?? row.s }
    }
    return rows
  }

  /**
   * The objects of a scene. A row holds `id`, `name`, `parent`, `t`, `r`, `s` as the project
   * stores them, and the box `lo` to `hi` around the object in its own space. `live` tells
   * where in the world a running game has taken it.
   * The height of an object without a parent counts from the ground below it.
   */
  function scene({ entities, ground }) {
    return over(new Map(entities.map(e => [e.id, e])), groundOf(ground), { uneven: Boolean(ground?.heights), below: null })
  }
  function over(rows, height, shared) {
    let known = new Map()
    const floor = (e, x, z) => height(x, z) ?? (e.ground || 0)
    // Position, linear part and turn in the world. `depth` ends a loop of parents.
    const world = (id, depth = 0) => {
      const had = known.get(id)
      if (had) return had
      const e = rows.get(id)
      if (!e) return null
      const up = e.parent && depth < 256 ? world(e.parent, depth + 1) : null
      const own = linear(e.r, e.s)
      const at = e.live ? { p: e.live.t, m: linear(e.live.r, e.live.s), q: qnorm(e.live.r), up } : up
        ? { p: add(up.p, apply(up.m, e.t)), m: compose(up.m, own), q: qnorm(qmul(up.q, e.r)), up }
        : { p: [e.t[0], e.t[1] + floor(e, e.t[0], e.t[2]), e.t[2]], m: own, q: qnorm(e.r), up: null }
      known.set(id, at)
      return at
    }
    /** What the project has to store so that the object stands at a place of the world. */
    const stored = (id, p) => {
      const e = rows.get(id), { up } = world(id)
      if (!up) return [p[0], p[1] - floor(e, p[0], p[2]), p[2]]
      const back = invert(up.m)
      return back ? apply(back, sub(p, up.p)) : [...e.t]
    }
    const corners = id => {
      const e = rows.get(id), w = world(id)
      if (!e?.lo) return w ? [w.p] : []
      const out = []
      for (let i = 0; i < 8; i++)
        out.push(add(w.p, apply(w.m, [i & 1 ? e.hi[0] : e.lo[0], i & 2 ? e.hi[1] : e.lo[1], i & 4 ? e.hi[2] : e.lo[2]])))
      return out
    }
    /** An object and everything that hangs on it. */
    const tree = id => {
      if (!shared.below) {
        shared.below = new Map()
        for (const e of rows.values()) if (e.parent) shared.below.set(e.parent, [...(shared.below.get(e.parent) || []), e.id])
      }
      const out = [id]
      for (let i = 0; i < out.length && out.length < 4096; i++) out.push(...(shared.below.get(out[i]) || []))
      return out
    }
    /** The box in the world around these objects and what hangs on them. */
    const around = ids => {
      const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity]
      for (const id of ids) for (const c of tree(id).flatMap(corners))
        for (let i = 0; i < 3; i++) { lo[i] = Math.min(lo[i], c[i]); hi[i] = Math.max(hi[i], c[i]) }
      return lo[0] <= hi[0] ? { lo, hi } : null
    }
    /** Leaves out what follows another of these objects anyway. */
    const topmost = ids => {
      const all = new Set(ids)
      return [...all].filter(id => {
        if (!rows.has(id)) return false
        for (let e = rows.get(rows.get(id).parent), n = 0; e && n < 256; e = rows.get(e.parent), n++) if (all.has(e.id)) return false
        return true
      })
    }
    /** Where the handles sit: at the point of one object, or in the middle of several. */
    const middle = ids => {
      if (ids.length === 1) return world(ids[0])?.p ?? null
      const box = around(ids)
      return box && mul(add(box.lo, box.hi), 0.5)
    }
    const put = (e, c) => ({ ...e, t: c.translation ?? e.t, r: c.rotation ?? e.r, s: c.scale ?? e.s, live: undefined })
    /** Put objects somewhere without telling the project, until the scene is read again. */
    const place = changes => {
      for (const [id, c] of changes) if (rows.has(id)) rows.set(id, put(rows.get(id), c))
      known = new Map()
    }
    /** The scene as it would be after these changes. It costs no more than what is asked of it. */
    const preview = changes => {
      const moved = new Map([...changes].filter(([id]) => rows.has(id)).map(([id, c]) => [id, put(rows.get(id), c)]))
      return over({ get: id => moved.get(id) ?? rows.get(id), has: id => rows.has(id), values: () => rows.values() }, height, shared)
    }
    const stands = id => { const e = rows.get(id); return { translation: e.t, rotation: e.r, scale: e.s } }
    return { rows, world, stored, corners, tree, around, topmost, middle, place, preview, stands, height, uneven: shared.uneven }
  }

  /**
   * What a change of these objects stores for each of them.
   * `move`: `by` in metres. With `follow` an object without a parent keeps its height above the ground.
   * `turn`: the turn `by` about `pivot`. `size`: factors `by` for the three axes, from `pivot`.
   * Several objects grow along the axes of the world, one along its own.
   */
  function change(at, ids, { kind, by, pivot, follow = true }) {
    const out = new Map(), one = ids.length === 1
    for (const id of ids) {
      const e = at.rows.get(id), w = at.world(id)
      if (!e || !w) continue
      if (kind === 'move') {
        const t = at.stored(id, add(w.p, by))
        if (!w.up && (follow || at.height(w.p[0] + by[0], w.p[2] + by[2]) === null)) t[1] = at.stored(id, w.p)[1] + by[1]
        out.set(id, { translation: tidy(t, 4), ...(e.live ? { rotation: turned(qmul(qinv(w.up?.q ?? [0, 0, 0, 1]), w.q)) } : {}) })
      } else if (kind === 'turn') {
        const up = w.up?.q ?? [0, 0, 0, 1]
        const next = { rotation: turned(qmul(qmul(qinv(up), by), w.q)) }
        const p = add(pivot, qrot(by, sub(w.p, pivot)))
        if (e.live || Math.hypot(...sub(p, w.p)) > 1e-5) next.translation = tidy(at.stored(id, p), 4)
        out.set(id, next)
      } else {
        let f = by
        // The axis of the object that lies nearest to an axis of the world takes its factor.
        if (!one) f = [0, 1, 2].map(i => { const a = norm(w.m[i]).map(Math.abs); return by[a.indexOf(Math.max(...a))] })
        const next = { scale: tidy(e.s.map((s, i) => Math.max(0.001, s * f[i])), 4) }
        if (e.live) next.rotation = turned(qmul(qinv(w.up?.q ?? [0, 0, 0, 1]), w.q))
        const p = one ? w.p : add(pivot, sub(w.p, pivot).map((v, i) => v * by[i]))
        if (e.live || Math.hypot(...sub(p, w.p)) > 1e-5) next.translation = tidy(at.stored(id, p), 4)
        out.set(id, next)
      }
    }
    return out
  }
  const tidy = (v, digits) => v.map(x => { const n = Number(x.toFixed(digits)); return n === 0 ? 0 : n })
  const turned = q => { const n = qnorm(q); return tidy(n[3] < 0 ? n.map(v => -v) : n, 7) }

  /** The operations of `scene.patch` for such a change. A part that stays the same isn't named. */
  function operations(at, changes) {
    const ops = []
    for (const [entity, next] of changes) {
      const now = at.stands(entity)
      for (const field of ['translation', 'rotation', 'scale']) {
        if (!next[field] || next[field].every((v, i) => Math.abs(v - now[field][i]) < 1e-6)) continue
        ops.push({ op: 'set', entity, component: 'Transform', field, value: next[field] })
      }
    }
    return ops
  }

  const plain = (n, digits = 2) => String(Number(n.toFixed(digits)) || 0)
  /** `Desk 1 (desk-1)`, or `3 × Desk: desk-1, desk-2, desk-3`. */
  function naming(rows) {
    if (rows.length === 1) {
      const [e] = rows
      return !e.name || e.name === e.id ? e.id : `${e.name} (${e.id})`
    }
    const stems = new Set(rows.map(e => (e.name || e.id).replace(/[\s_-]*\d+$/, '')))
    const ids = rows.slice(0, 8).map(e => e.id).join(', ') + (rows.length > 8 ? ` and ${rows.length - 8} more` : '')
    return `${rows.length} ${stems.size === 1 && [...stems][0] ? '× ' + [...stems][0] : 'objects'}: ${ids}`
  }
  /** `desk-3` becomes `desk-4`, or the next number that is free. `used` gets the new one. */
  const nextName = (name, used, gap = '-') => {
    const [, stem, , digits] = /^(.*?)([\s_-]?)(\d*)$/.exec(name), sep = digits ? /^(.*?)([\s_-]?)(\d*)$/.exec(name)[2] : gap
    for (let n = digits ? Number(digits) + 1 : 2; ; n++) {
      const next = (digits ? stem : name) + sep + String(n).padStart(digits.length, '0')
      if (!used.has(next)) { used.add(next); return next }
    }
  }
  const free = (name, used, gap) => { if (used.has(name)) return nextName(name, used, gap); used.add(name); return name }
  /** `office-chair` becomes `Office chair`. */
  const title = id => { const t = id.replace(/[-_]+/g, ' ').trim(); return t.charAt(0).toUpperCase() + t.slice(1) }
  /** `Placed Chair (chair-2) at X 1, Y 0, Z 2 on desk-1` */
  const placed = (rows, places) => {
    const [head, list] = split(naming(rows)), [{ translation, on }] = places
    return `Placed ${head}${rows.length > 1 ? '' : ` at ${['X', 'Y', 'Z'].map((a, i) => a + ' ' + plain(translation[i])).join(', ')}${on ? ' on ' + on : ''}`}${list}`.slice(0, 300)
  }
  /** `Copied 2 × Desk by 2 m along X: desk-1 → desk-3, desk-2 → desk-4` */
  const copied = (rows, ids, by) => {
    const [head] = split(naming(rows)), s = spread(by, ' m')
    const pairs = rows.slice(0, 8).map((e, i) => `${e.id} → ${ids[i]}`).join(', ') + (rows.length > 8 ? ` and ${rows.length - 8} more` : '')
    return `Copied ${rows.length === 1 ? rows[0].name || rows[0].id : head}${s ? ` by ${s.amount}${s.axis ? ' along ' + s.axis : ''}` : ''}: ${pairs}`.slice(0, 300)
  }
  /** `below` is how many objects hang on these and go with them. */
  const deleted = (rows, below) => {
    const [head, list] = split(naming(rows))
    return `Deleted ${head}${below ? ` with ${below} object${below === 1 ? '' : 's'} on ${rows.length === 1 ? 'it' : 'them'}` : ''}${list}`.slice(0, 300)
  }
  const spread = (by, unit, digits) => {
    const parts = ['X', 'Y', 'Z'].map((a, i) => [a, plain(by[i], digits)]).filter(p => p[1] !== '0')
    if (!parts.length) return null
    return parts.length === 1 ? { amount: parts[0][1] + unit, axis: parts[0][0] }
      : { amount: parts.map(p => p.join(' ')).join(', ') + unit, axis: null }
  }
  /** One line for the history that a person and an agent can read. `by` is what was done, in metres, degrees or factors. */
  function sentence(kind, by, rows, own = false) {
    const [head, list] = split(naming(rows))
    let text
    if (kind === 'move') {
      const s = spread(by, ' m')
      text = s ? `Moved ${head} by ${s.amount}${s.axis ? ` along ${own ? 'its own ' : ''}${s.axis}` : ''}` : `Moved ${head}`
    } else if (kind === 'turn') {
      const s = spread(by, '°', 1)
      text = s ? `Turned ${head} by ${s.amount}${s.axis ? ` about ${own ? 'its own ' : ''}${s.axis}` : ''}` : `Turned ${head}`
    } else if (kind === 'put') {
      text = `Set ${head} down on ${by.on}`
    } else if (kind === 'set') {
      text = `Set the ${by.field} of ${head} to ${by.to ?? ['X', 'Y', 'Z'].map((a, i) => a + ' ' + plain(by.value[i], 3)).join(', ')}${by.unit ?? ''}`
    } else {
      const same = by.every(v => plain(v, 3) === plain(by[0], 3))
      text = `Scaled ${head} by ${same ? plain(by[0], 3) : ['X', 'Y', 'Z'].map((a, i) => [a, plain(by[i], 3)]).filter(p => p[1] !== '1').map(p => p.join(' ')).join(', ')}`
    }
    return (text + list).slice(0, 300)
  }
  const split = name => { const i = /^\d+ /.test(name) ? name.indexOf(': ') : -1; return i < 0 ? [name, ''] : [name.slice(0, i), name.slice(i)] }

  /** The line `text` for a change of `count` objects that others had changed since the hand saw them. `fields` are the parts. */
  const overtaken = (text, rows, fields, count) => {
    const did = { translation: 'moved', rotation: 'turned', scale: 'scaled' }
    const what = rows.length === count ? (count === 1 ? 'it' : 'them') : rows.length === 1 ? naming(rows)
      : rows.slice(0, 3).map(e => e.id).join(', ') + (rows.length > 3 ? ` and ${rows.length - 3} more` : '')
    // The list of names of several objects stays at the end.
    const i = count > 1 ? text.indexOf(': ') : -1, [head, list] = i < 0 ? [text, ''] : [text.slice(0, i), text.slice(i)]
    return `${head}, after somebody else had ${fields.length === 1 ? did[fields[0]] : 'changed'} ${what}${list}`.slice(0, 300)
  }
  const missing = rows => `Nothing was changed: somebody else has removed ${naming(rows)}.`.slice(0, 300)
  const rehung = rows => `Nothing was changed: somebody else has hung ${naming(rows)} on something else.`.slice(0, 300)

  // The camera's matrix has 16 numbers, column after column.
  /** Pixels and depth of a place, or null behind the camera. */
  const project = (p, m, w, h) => {
    const cw = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]
    if (cw <= 1e-4) return null
    return [((m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12]) / cw * 0.5 + 0.5) * w,
      (0.5 - (m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13]) / cw * 0.5) * h, cw]
  }
  /** Both ends of an edge in pixels, cut off at the camera. */
  const edge = (a, b, m, w, h) => {
    const depth = p => m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]
    const da = depth(a), db = depth(b), near = 0.02
    if (da < near && db < near) return null
    const cut = () => add(a, mul(sub(b, a), (near - da) / (db - da)))
    const p = project(da < near ? cut() : a, m, w, h), q = project(db < near ? cut() : b, m, w, h)
    return p && q ? [p, q] : null
  }
  /** How many pixels a metre takes at a place. */
  const pixels = (p, m, h) => {
    const cw = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15]
    return Math.hypot(m[1], m[5], m[9]) * h * 0.5 / Math.max(cw, 1e-4)
  }
  /** The ray through a pixel. */
  const ray = (x, y, m, w, h) => {
    const nx = x / w * 2 - 1, ny = 1 - y / h * 2
    // Two planes of the camera meet in the ray: clip.x = nx * clip.w and clip.y = ny * clip.w.
    const a = [m[0] - nx * m[3], m[4] - nx * m[7], m[8] - nx * m[11]], ad = nx * m[15] - m[12]
    const b = [m[1] - ny * m[3], m[5] - ny * m[7], m[9] - ny * m[11]], bd = ny * m[15] - m[13]
    let d = norm(cross(a, b))
    const forward = [m[3], m[7], m[11]]
    if (dot(d, forward) < 0) d = mul(d, -1)
    // The point of the ray where the depth is nothing: the eye.
    const inv = invert([0, 1, 2].map(i => [a[i], b[i], forward[i]]))
    return inv ? { o: apply(inv, [ad, bd, -m[15]]), d } : null
  }
  /** How far along an axis a ray passes nearest, or null if it runs along the axis. */
  const along = (r, origin, axis) => {
    const w = sub(origin, r.o), b = dot(axis, r.d), rest = 1 - b * b
    return rest < 1e-3 ? null : (b * dot(r.d, w) - dot(axis, w)) / rest
  }
  /** Where a ray meets a plane, or null if it hardly does. */
  const across = (r, origin, normal) => {
    const d = dot(normal, r.d)
    if (Math.abs(d) < 0.02) return null
    const t = dot(normal, sub(origin, r.o)) / d
    return t > 0 ? add(r.o, mul(r.d, t)) : null
  }
  /**
   * The objects that lie wholly inside a frame of the picture, the nearest first. Without a box
   * only a light counts, by its place. What hangs on one of them comes along with it.
   */
  const within = (at, [x0, y0, x1, y1], m, w, h) => {
    const found = []
    for (const e of at.rows.values()) {
      if (!e.lo && !e.light) continue
      let near = Infinity
      const whole = at.corners(e.id).every(c => {
        const p = project(c, m, w, h)
        if (p) near = Math.min(near, p[2])
        return p && p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1
      })
      if (whole) found.push([near, e.id])
    }
    const ids = found.sort((a, b) => a[0] - b[0]).map(f => f[1])
    return at.topmost(ids)
  }
  /** The boxes in the world of all objects but these and what hangs on them. */
  const others = (at, ids) => {
    const mine = new Set(ids.flatMap(at.tree)), out = []
    for (const e of at.rows.values()) {
      if (!e.lo || mine.has(e.id)) continue
      const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity]
      for (const c of at.corners(e.id)) for (let i = 0; i < 3; i++) { lo[i] = Math.min(lo[i], c[i]); hi[i] = Math.max(hi[i], c[i]) }
      out.push({ id: e.id, lo, hi })
    }
    return out
  }
  /**
   * How far a box has to go along these axes until one of its sides, or its middle, lines up
   * with that of a box at most `reach` away. `edges` tell where they meet.
   */
  const meet = (box, boxes, axes, tolerance, reach = 3) => {
    const by = [0, 0, 0], edges = []
    for (const i of axes) {
      const [j, k] = [0, 1, 2].filter(a => a !== i), mine = [box.lo[i], box.hi[i], (box.lo[i] + box.hi[i]) / 2]
      let best = null
      for (const o of boxes) {
        if (o.lo[i] > box.hi[i] + reach || o.hi[i] < box.lo[i] - reach) continue
        const away = Math.max(0, o.lo[j] - box.hi[j], box.lo[j] - o.hi[j], o.lo[k] - box.hi[k], box.lo[k] - o.hi[k])
        if (away > reach) continue
        // When a desk already touches its neighbour, line up with that desk
        // before reaching across a gap. Use the contact tolerance of until().
        const beside = away <= 1e-3
        if (best?.beside && !beside) continue
        const its = [o.lo[i], o.hi[i], (o.lo[i] + o.hi[i]) / 2]
        for (const [a, b] of [[0, 0], [0, 1], [1, 0], [1, 1], [2, 2]]) {
          const d = its[b] - mine[a]
          // Of two that are as near, the one beside it wins over the one farther off, and a side over the middle.
          const cost = Math.abs(d) + away * 1e-3 + (a === 2 ? 1e-3 : 0)
          if (Math.abs(d) <= tolerance && (!best || beside !== best.beside || cost < best.cost)) {
            best = { d, cost, value: its[b], o, beside }
          }
        }
      }
      if (!best) continue
      by[i] = best.d
      const line = i === 1 ? 0 : i === 0 ? 2 : 0, rest = [0, 1, 2].find(a => a !== i && a !== line), a = [0, 0, 0], b = [0, 0, 0]
      a[i] = b[i] = best.value
      a[line] = Math.min(box.lo[line], best.o.lo[line]); b[line] = Math.max(box.hi[line], best.o.hi[line])
      a[rest] = b[rest] = rest === 1 ? box.lo[1] : (box.lo[rest] + box.hi[rest]) / 2
      edges.push({ axis: i, id: best.o.id, from: a, to: b })
    }
    return { by, edges }
  }
  /** How far a box can go along an axis until it touches the next one, or null. */
  const until = (box, boxes, axis, sign) => {
    const [j, k] = [0, 1, 2].filter(a => a !== axis)
    let best = null
    for (const o of boxes) {
      if (o.lo[j] >= box.hi[j] - 1e-3 || o.hi[j] <= box.lo[j] + 1e-3 || o.lo[k] >= box.hi[k] - 1e-3 || o.hi[k] <= box.lo[k] + 1e-3) continue
      const d = sign > 0 ? o.lo[axis] - box.hi[axis] : box.lo[axis] - o.hi[axis]
      if (d > 1e-3 && (!best || d < best.d)) best = { d, id: o.id }
    }
    return best && { by: sign * best.d, id: best.id }
  }
  /**
   * How far an object has to go up or down to stand on what is below its middle: the ground, or the
   * highest box whose top isn't above the middle of the object. Null if neither is known.
   */
  const settle = (box, boxes, ground) => {
    const [x, y, z] = mul(add(box.lo, box.hi), 0.5)
    let top = ground, on = null
    for (const o of boxes)
      if (o.lo[0] < x && x < o.hi[0] && o.lo[2] < z && z < o.hi[2] && o.hi[1] <= y && (top === null || o.hi[1] > top + 1e-4)) { top = o.hi[1]; on = o.id }
    return top === null ? null : { by: top - box.lo[1], on }
  }
  const snap = (v, step) => step > 0 ? Math.round(v / step) * step : v

  return { AXES, within, others, meet, until, settle, add, sub, mul, dot, cross, norm, qmul, qinv, qnorm, qaxis, qrot, qbetween, toEuler, fromEuler, wrap, linear, apply,
    scene, rowsOf, change, operations, prefabBox, naming, nextName, free, title, placed, copied, deleted, overtaken, missing, rehung, sentence, plain, tidy, project, edge, pixels, ray, along, across, snap }
}
