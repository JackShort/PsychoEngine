// Verification for Deliverable 1C: Studio Revision Activity Feed, Diff & One-Click Revert.
// Covers:
// 1. Diff grouping & summary generation (entities, components/fields, scripts, UI, environment).
// 2. Live studio broker against real `engine` CLI (`revision.list`, `revision.diff`,
//    `revision.revert`, `scene.patch`, `scene.query`) + `runtime.preflight`/`runtime.apply`
//    hot-swap orchestration + viewport snapshot & `view.compare` visual diff + rollback safety.
// 3. Shadow DOM `installStudio()` Activity Feed drawer rendering, expandable structured/visual
//    diff panel, one-click Revert with toast confirmation, and rollback error toast.
// 4. Dev-only isolation check ensuring studio overlay symbols never enter standalone player files.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import fsSync from 'node:fs'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import {
  createStudioBroker,
  groupDiffRows,
  summarizeRevisionDiff,
} from '../../tools/live/host.mjs'
import { installLiveEdit } from '../../tools/live/edit.mjs'
import { installStudio } from '../../tools/live/studio.mjs'

const execFileAsync = promisify(execFile)
const ROOT = path.resolve(fileURLToPath(new URL('../..', import.meta.url)))

function resolveEngineBin() {
  const candidates = [
    process.env.PE_BIN,
    process.env.ENGINE_BIN,
    ...(process.platform === 'win32'
      ? ['pe.exe', 'target/release/engine.exe', 'target/debug/engine.exe']
      : ['pe', 'target/release/engine', 'target/debug/engine', 'engine']).map(file => path.join(ROOT, file)),
  ].filter(Boolean)
  for (const c of candidates) {
    if (fsSync.existsSync(c)) return c
  }
  throw new Error('Could not find compiled pe binary; run ./scripts/build.sh')
}

async function runRealPe(engineBin, stateDir, args, session = null) {
  const argv = session ? ['--session', session, ...args] : args
  try {
    const { stdout } = await execFileAsync(engineBin, argv, {
      cwd: ROOT,
      env: { ...process.env, ENGINE_HOME: ROOT, ENGINE_STATE: stateDir, HEADLESS: '1' },
      maxBuffer: 16 * 1024 * 1024,
    })
    const parsed = JSON.parse(stdout)
    if (parsed?.ok === false || parsed?.error) {
      throw new Error(parsed.message || parsed.error?.message || stdout)
    }
    return parsed
  } catch (e) {
    if (e.stdout) throw new Error(`${args[0]} failed: ${e.stdout.trim()}`)
    throw e
  }
}

// 1x1 tiny PNG data URLs for visual diff testing.
const RED_PNG_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=='
const BLUE_PNG_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPj/HwADBwIAMCbHYQAAAABJRU5ErkJggg=='

test('groupDiffRows and summarizeRevisionDiff group entity/component/script/UI changes cleanly', () => {
  const rows = [
    { path: '/scene/entities/crate_a/components/Prop/tint', kind: 'replace', before: '#d93829', after: '#1658ff' },
    { path: '/scene/entities/crate_a/components/Transform/translation', kind: 'replace', before: [0, 1, 0], after: [2, 1, 0] },
    { path: '/scene/entities/lamp~1main/components/Light/lumens', kind: 'replace', before: 800, after: 4500 },
    { path: '/scripts/game', kind: 'replace', before: 'v1', after: 'v2' },
    { path: '/ui/screens/hud', kind: 'add', before: null, after: { id: 'hud' } },
    { path: '/game/environment/fog', kind: 'replace', before: 0.01, after: 0.05 },
    { path: '/assets/hero_mesh/digest', kind: 'replace', before: 'aaa', after: 'bbb' },
  ]
  const groups = groupDiffRows(rows)
  assert.equal(groups.entities.length, 2)
  assert.equal(groups.entities[0].entity, 'crate_a')
  assert.equal(groups.entities[0].changes.length, 2)
  assert.equal(groups.entities[0].changes[0].component, 'Prop')
  assert.equal(groups.entities[0].changes[0].field, 'tint')
  assert.equal(groups.entities[0].changes[0].label, 'Prop.tint')
  assert.equal(groups.entities[1].entity, 'lamp/main')
  assert.equal(groups.scripts.length, 1)
  assert.equal(groups.scripts[0].script, 'game')
  assert.equal(groups.ui.length, 1)
  assert.equal(groups.environment.length, 1)
  assert.equal(groups.assets.length, 1)

  const summary = summarizeRevisionDiff(rows, 'scene.patch')
  assert.match(summary.text, /crate_a, lamp\/main/)
  assert.match(summary.text, /script: game/)
  assert.match(summary.text, /UI \(1\)/)
  assert.equal(summary.counts.total, 7)

  const revertSummary = summarizeRevisionDiff([rows[0]], 'revision.revert')
  assert.equal(revertSummary.text, 'Revert · crate_a · Prop.tint')

  const customSummary = summarizeRevisionDiff([rows[0]], 'Make crate blue')
  assert.match(customSummary.text, /^Make crate blue \(crate_a · Prop\.tint\)$/)
})

test('createStudioBroker drives real engine revision.list, revision.diff, view.compare, transactional revision.revert and rollback safety', async () => {
  const engineBin = resolveEngineBin()
  const work = await fs.mkdtemp(path.join(os.tmpdir(), 'pe-studio-feed-'))
  const proj = path.join(work, 'demo')
  const stateDir = path.join(work, 'state')
  let sid = null

  try {
    await runRealPe(engineBin, stateDir, [
      'project.create',
      JSON.stringify({ path: proj, template: 'blank', id: 'studiofeed', name: 'Studio Feed Test', requestKey: 'k-create' }),
    ])
    const sess = await runRealPe(engineBin, stateDir, [
      'session.open',
      JSON.stringify({ project: proj, branch: 'main', requestKey: 'k-open' }),
    ])
    sid = sess.session
    const rootRev = sess.revision

    // Commit rev1: create crate_a (red) + game script v1.
    const r1 = await runRealPe(engineBin, stateDir, [
      'scene.patch',
      JSON.stringify({
        base: rootRev,
        message: 'Add red crate and v1 script',
        requestKey: 'k-r1',
        ops: [
          {
            op: 'create',
            id: 'crate_a',
            name: 'Crate A',
            components: {
              Transform: { translation: [0, 1, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] },
              Prop: { kind: 'box', tint: '#d93829', roughness: 0.5, metallic: 0.0, size: [1, 1, 1] },
            },
          },
          {
            op: 'script.set',
            id: 'game',
            source: '@deterministic\npub fn step(_state: str, input: str) -> Result<str, str> {\n    let ci = std.json.Cursor.new(input)\n    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n    .Ok("{\\"state\\":{\\"version\\":1,\\"tick\\":${tick}}}")\n}',
          },
        ],
      }),
    ], sid)

    // Commit rev2: turn crate_a blue and move it.
    const r2 = await runRealPe(engineBin, stateDir, [
      'scene.patch',
      JSON.stringify({
        base: r1.revision,
        message: 'Paint crate blue',
        requestKey: 'k-r2',
        ops: [
          { op: 'set', entity: 'crate_a', component: 'Prop', field: 'tint', value: '#1658ff' },
          { op: 'set', entity: 'crate_a', component: 'Transform', field: 'translation', value: [2, 1, 0] },
        ],
      }),
    ], sid)

    // Commit rev3: bump script to v2 (independent of crate_a).
    const r3 = await runRealPe(engineBin, stateDir, [
      'scene.patch',
      JSON.stringify({
        base: r2.revision,
        message: 'Script v2',
        requestKey: 'k-r3',
        ops: [
          {
            op: 'script.set',
            id: 'game',
            source: '@deterministic\npub fn step(_state: str, input: str) -> Result<str, str> {\n    let ci = std.json.Cursor.new(input)\n    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n    .Ok("{\\"state\\":{\\"version\\":2,\\"tick\\":${tick}}}")\n}',
          },
        ],
      }),
    ], sid)

    // Wire createStudioBroker: real engine CLI for all journal ops, tracked mock for browser-only live ops.
    let liveState = { build: 'b_r3', revision: r3.revision }
    let buildSeq = 3
    let failApplyMode = null // null | 'preflight' | 'apply'
    const liveCallLog = []
    let compareCalls = 0

    const broker = createStudioBroker({
      config: { session: sid, build: liveState.build, revision: liveState.revision },
      getLiveState: () => ({ ...liveState }),
      setLiveState: next => { liveState = { ...liveState, ...next } },
      ensureAttachment: async () => 'watch_studio_1',
      runPe: async (op, args) => {
        if (op === 'build.create') {
          liveCallLog.push({ op, revision: args.revision })
          return { id: 'job_' + (++buildSeq), revision: args.revision }
        }
        if (op === 'job.wait') {
          liveCallLog.push({ op, job: args.job })
          return { state: 'succeeded', result: { build: 'b_next_' + buildSeq } }
        }
        if (op === 'runtime.preflight') {
          liveCallLog.push({ op, fromBuild: args.fromBuild, build: args.build, poseMode: args.poseMode })
          if (failApplyMode === 'preflight') {
            return {
              compatible: false,
              restartRequired: true,
              issues: [{ code: 'gpu_graph_changed', message: 'Custom GPU graph changed; restart required' }],
            }
          }
          return { compatible: true, restartRequired: false, steps: [{ kind: 'sceneSwap' }] }
        }
        if (op === 'runtime.apply') {
          liveCallLog.push({ op, attachment: args.attachment, fromBuild: args.fromBuild, build: args.build })
          if (failApplyMode === 'apply') {
            throw new Error('Simulated GPU swap failure (rolled back earlier consumers)')
          }
          return { compatible: true, applied: [{ index: 0, kind: 'sceneSwap' }] }
        }
        if (op === 'runtime.capture') {
          const id = 'ev_cap_' + (liveState.revision || 'cur').slice(0, 12)
          return {
            artifact: { id, metadata: { width: 320, height: 180 } },
            width: 320,
            height: 180,
            stamp: { tick: 42, frame: 100 },
          }
        }
        if (op === 'view.compare') {
          compareCalls++
          return {
            verdict: 'fail',
            region: [0, 0, 320, 180],
            conditionsMatch: true,
            mismatches: [],
            analysis: { exposureStops: 0.14, edgeAlignment: 0.96 },
            difference: { meanAbsolute: 14.25, peak: 210, threshold: 2, changed: 3200, fraction: 0.0556 },
          }
        }
        return runRealPe(engineBin, stateDir, [op, JSON.stringify(args)], sid)
      },
    })

    // 1. revisionList returns lineage with op summaries, invalidated subsystems, and badges.
    const feed1 = await broker.handleAction({ op: 'revisionList', limit: 20 })
    assert.equal(feed1.ok, true)
    assert.equal(feed1.head, r3.revision)
    assert.equal(feed1.liveRevision, r3.revision)
    assert.equal(feed1.rows.length, 4)

    const row3 = feed1.rows.find(r => r.revision === r3.revision)
    const row2 = feed1.rows.find(r => r.revision === r2.revision)
    const rowRoot = feed1.rows.find(r => r.revision === rootRev)
    assert.equal(row3.isHead, true)
    assert.equal(row3.isLive, true)
    assert.equal(row3.canRevert, true)
    assert.match(row3.summary, /Script v2/)
    assert.ok(row3.invalidated.includes('rules'), `expected rules invalidation, got ${JSON.stringify(row3.invalidated)}`)

    assert.equal(row2.canRevert, true)
    assert.equal(row2.changes, 2)
    assert.match(row2.summary, /Paint crate blue/)
    assert.ok(row2.invalidated.includes('geometry'), `expected geometry invalidation, got ${JSON.stringify(row2.invalidated)}`)
    assert.equal(rowRoot.canRevert, false, 'root revision must not be revertible')

    // 2. Capture viewport snapshots on r1 & r2, then inspect revisionDiff (structured + view.compare visual diff).
    const s1 = await broker.handleAction({
      op: 'captureSnapshot',
      revision: r1.revision,
      artifactId: 'ev_snap_r1',
      dataUrl: RED_PNG_DATA_URL,
      width: 320,
      height: 180,
      tick: 10,
    })
    assert.equal(s1.ok, true)
    const s2 = await broker.handleAction({
      op: 'captureSnapshot',
      revision: r2.revision,
      artifactId: 'ev_snap_r2',
      dataUrl: BLUE_PNG_DATA_URL,
      width: 320,
      height: 180,
      tick: 20,
    })
    assert.equal(s2.ok, true)

    const diff2 = await broker.handleAction({ op: 'revisionDiff', revision: r2.revision, base: r1.revision })
    assert.equal(diff2.ok, true)
    assert.equal(diff2.total, 2)
    assert.equal(diff2.groups.entities.length, 1)
    assert.equal(diff2.groups.entities[0].entity, 'crate_a')
    assert.deepEqual(
      diff2.groups.entities[0].changes.map(c => c.label).sort(),
      ['Prop.tint', 'Transform.translation'],
    )
    assert.equal(diff2.visualDiff.available, true)
    assert.equal(diff2.visualDiff.before.dataUrl, RED_PNG_DATA_URL)
    assert.equal(diff2.visualDiff.after.dataUrl, BLUE_PNG_DATA_URL)
    assert.equal(diff2.visualDiff.compare.difference.peak, 210)
    assert.equal(compareCalls, 1)

    // Cached view.compare should not re-invoke engine on second call.
    const diff2Cached = await broker.handleAction({ op: 'revisionDiff', revision: r2.revision, base: r1.revision })
    assert.equal(diff2Cached.visualDiff.compare.difference.peak, 210)
    assert.equal(compareCalls, 1)

    // 3. One-click Revert of r2 (the blue paint) while keeping later independent script v2!
    liveCallLog.length = 0
    const reverted = await broker.handleAction({ op: 'revertRevision', revision: r2.revision })
    assert.equal(reverted.ok, true, JSON.stringify(reverted))
    assert.equal(reverted.revertedTarget, r2.revision)
    assert.equal(reverted.previousHead, r3.revision)
    assert.notEqual(reverted.revision, r3.revision)
    assert.equal(liveState.revision, reverted.revision)
    assert.equal(liveState.build, reverted.build)
    assert.deepEqual(
      liveCallLog.map(c => c.op),
      ['build.create', 'job.wait', 'runtime.preflight', 'runtime.apply'],
      'revert must build, preflight, and atomically apply to live host',
    )

    // Confirm in real engine SQLite store that crate_a is back to red '#d93829' and [0,1,0], while game script stays v2!
    const queried = await runRealPe(engineBin, stateDir, [
      'scene.query',
      JSON.stringify({ id: 'crate_a' }),
    ], sid)
    assert.equal(queried.rows.length, 1)
    assert.equal(queried.rows[0].components.Prop.tint, '#d93829')
    assert.deepEqual(queried.rows[0].components.Transform.translation, [0, 1, 0])

    const headAfterRevert = reverted.revision
    const buildAfterRevert = reverted.build

    // 4. Rollback safety when runtime.apply fails!
    failApplyMode = 'apply'
    const failedApply = await broker.handleAction({ op: 'revertRevision', revision: r3.revision })
    assert.ok(failedApply.error, 'failed apply must return an error')
    assert.equal(failedApply.rolledBack, true, 'journal revert must be rolled back on swap failure')
    assert.ok(failedApply.rollbackRevision, 'rollback commit ID should be recorded')
    assert.equal(liveState.revision, headAfterRevert, 'liveRevision must stay on previous working revision')
    assert.equal(liveState.build, buildAfterRevert, 'liveBuild must stay on previous working build')

    // Verify real engine head tree is byte-identical (0 diff rows) to headAfterRevert!
    const attAfterFail = await runRealPe(engineBin, stateDir, ['session.attach', '{}'], sid)
    const verifyClean = await runRealPe(engineBin, stateDir, [
      'revision.diff',
      JSON.stringify({ base: headAfterRevert, revision: attAfterFail.revision }),
    ], sid)
    assert.equal(verifyClean.total, 0, `rolled-back head must match pre-revert tree exactly, got ${JSON.stringify(verifyClean.rows)}`)

    // 5. Rollback safety when runtime.preflight rejects as incompatible (restartRequired)!
    failApplyMode = 'preflight'
    const headBeforePreflight = attAfterFail.revision
    const failedPreflight = await broker.handleAction({ op: 'revertRevision', revision: r3.revision })
    assert.ok(failedPreflight.error)
    assert.match(failedPreflight.error, /restart required/i)
    assert.equal(failedPreflight.rolledBack, true)
    assert.equal(liveState.revision, headAfterRevert)
    assert.equal(liveState.build, buildAfterRevert)
    const attAfterPreflight = await runRealPe(engineBin, stateDir, ['session.attach', '{}'], sid)
    const verifyClean2 = await runRealPe(engineBin, stateDir, [
      'revision.diff',
      JSON.stringify({ base: headBeforePreflight, revision: attAfterPreflight.revision }),
    ], sid)
    assert.equal(verifyClean2.total, 0)
  } finally {
    if (sid) {
      await runRealPe(engineBin, stateDir, ['session.close', JSON.stringify({ requestKey: 'k-close' })], sid).catch(() => {})
    }
    await fs.rm(work, { recursive: true, force: true }).catch(() => {})
  }
})

// Lightweight zero-dependency DOM + ShadowRoot harness for verifying `installStudio()` UI behavior.
function createDomHarness() {
  class ClassList {
    constructor(el) { this.el = el; this.set = new Set() }
    syncFromString(str) {
      this.set = new Set(String(str || '').split(/\s+/).filter(Boolean))
    }
    toString() { return [...this.set].join(' ') }
    add(...names) { for (const n of names) if (n) this.set.add(n) }
    remove(...names) { for (const n of names) this.set.delete(n) }
    contains(n) { return this.set.has(n) }
    toggle(n, force) {
      const want = force === undefined ? !this.set.has(n) : Boolean(force)
      if (want) this.set.add(n)
      else this.set.delete(n)
      return want
    }
  }

  class Node {
    constructor(nodeType) {
      this.nodeType = nodeType
      this.parentNode = null
      this.childNodes = []
    }
    appendChild(child) {
      if (child.parentNode) {
        const idx = child.parentNode.childNodes.indexOf(child)
        if (idx >= 0) child.parentNode.childNodes.splice(idx, 1)
      }
      child.parentNode = this
      this.childNodes.push(child)
      return child
    }
    append(...items) {
      for (const item of items) {
        this.appendChild(typeof item === 'string' ? new TextNode(item) : item)
      }
    }
    replaceChildren(...items) {
      for (const c of this.childNodes) c.parentNode = null
      this.childNodes = []
      this.append(...items)
    }
    get textContent() {
      return this.childNodes.map(c => c.textContent).join('')
    }
    set textContent(v) {
      this.replaceChildren()
      const s = String(v ?? '')
      if (s) this.appendChild(new TextNode(s))
    }
  }

  class TextNode extends Node {
    constructor(text) { super(3); this._text = String(text ?? '') }
    get textContent() { return this._text }
    set textContent(v) { this._text = String(v ?? '') }
  }

  class Element extends Node {
    constructor(tagName) {
      super(1)
      this.tagName = String(tagName).toUpperCase()
      this.attributes = new Map()
      this.style = { cssText: '' }
      this.dataset = {}
      this.classList = new ClassList(this)
      this.disabled = false
      this.onclick = null
      this.shadowRoot = null
    }
    get id() { return this.attributes.get('id') || '' }
    set id(v) { this.attributes.set('id', String(v)) }
    get className() { return this.classList.toString() }
    set className(v) { this.classList.syncFromString(v) }
    setAttribute(k, v) {
      if (k === 'class') this.className = v
      else this.attributes.set(k, String(v))
    }
    getAttribute(k) {
      if (k === 'class') return this.className
      return this.attributes.has(k) ? this.attributes.get(k) : null
    }
    attachShadow() {
      this.shadowRoot = new Element('#shadow-root')
      return this.shadowRoot
    }
    click() {
      if (this.disabled) return
      if (typeof this.onclick === 'function') return this.onclick({ target: this })
    }
    findAll(pred, out = []) {
      for (const c of this.childNodes) {
        if (c instanceof Element) {
          if (pred(c)) out.push(c)
          c.findAll(pred, out)
        }
      }
      return out
    }
    find(pred) { return this.findAll(pred)[0] || null }
  }

  const windowListeners = new Map()
  const body = new Element('body')
  const document = {
    readyState: 'complete',
    body,
    pointerLockElement: null,
    createElement: tag => new Element(tag),
    createElementNS: (_ns, tag) => new Element(tag),
    createTextNode: txt => new TextNode(txt),
    getElementById: id => body.find(el => el.id === id),
    querySelector: () => null,
    addEventListener: () => {},
  }
  const window = {
    addEventListener: (ev, fn) => {
      if (!windowListeners.has(ev)) windowListeners.set(ev, [])
      windowListeners.get(ev).push(fn)
    },
    dispatchEvent: (ev, payload) => {
      for (const fn of windowListeners.get(ev) || []) fn(payload)
    },
  }
  return { document, window, Element }
}

test('installStudio Shadow DOM Activity Feed renders revisions, structured/visual diffs, and one-click Revert with toast & rollback handling', async () => {
  const prevGlobals = {
    window: globalThis.window,
    document: globalThis.document,
    innerWidth: globalThis.innerWidth,
    innerHeight: globalThis.innerHeight,
    __liveEdit: globalThis.__liveEdit,
    __peStudioInstalled: globalThis.__peStudioInstalled,
    __peStudioAction: globalThis.__peStudioAction,
    __studioHistoryApi: globalThis.__studioHistoryApi,
    __studioUndo: globalThis.__studioUndo,
    __studioRedo: globalThis.__studioRedo,
  }

  try {
    const dom = createDomHarness()
    globalThis.window = dom.window
    globalThis.document = dom.document
    globalThis.innerWidth = 1280
    globalThis.innerHeight = 720
    delete globalThis.__liveEdit
    delete globalThis.__peStudioInstalled
    delete globalThis.__studioHistoryApi

    // Track simulated broker state.
    let currentRev = 'rev_0002_blue'
    let currentBuild = 'b_0002'
    let failRevert = false
    const brokerCalls = []
    let feedRows = [
      {
        revision: 'rev_0002_blue',
        parent: 'rev_0001_red',
        actor: 'local',
        message: 'Paint crate blue',
        time: Math.floor(Date.now() / 1000) - 15,
        summary: 'Paint crate blue (crate_a · Prop.tint)',
        changes: 2,
        invalidated: ['geometry', 'light', 'history', 'package'],
        isHead: true,
        isLive: true,
        canRevert: true,
        hasSnapshot: true,
      },
      {
        revision: 'rev_0001_red',
        parent: 'rev_0000_root',
        actor: 'local',
        message: 'Add red crate',
        time: Math.floor(Date.now() / 1000) - 60,
        summary: 'Add red crate (crate_a)',
        changes: 3,
        invalidated: ['geometry', 'package'],
        isHead: false,
        isLive: false,
        canRevert: true,
        hasSnapshot: true,
      },
      {
        revision: 'rev_0000_root',
        parent: null,
        actor: 'local',
        message: 'initial',
        time: Math.floor(Date.now() / 1000) - 120,
        summary: 'initial',
        changes: 0,
        invalidated: [],
        isHead: false,
        isLive: false,
        canRevert: false,
        hasSnapshot: false,
      },
    ]

    globalThis.__peStudioAction = async req => {
      brokerCalls.push(req)
      if (req.op === 'revisionList') {
        return {
          ok: true,
          head: currentRev,
          branch: 'main',
          liveRevision: currentRev,
          liveBuild: currentBuild,
          total: feedRows.length,
          rows: feedRows.map(r => ({ ...r, isHead: r.revision === currentRev, isLive: r.revision === currentRev })),
        }
      }
      if (req.op === 'revisionDiff') {
        return {
          ok: true,
          revision: req.revision,
          base: req.base || 'rev_0001_red',
          total: 2,
          truncated: false,
          invalidated: ['geometry', 'light'],
          groups: {
            entities: [{
              entity: 'crate_a',
              changes: [{ kind: 'replace', component: 'Prop', field: 'tint', label: 'Prop.tint', before: '#d93829', after: '#1658ff' }],
            }],
            scripts: [{ script: 'game', kind: 'replace', before: 'v1', after: 'v2' }],
            ui: [],
            environment: [],
            game: [],
            assets: [],
            other: [],
          },
          visualDiff: {
            available: true,
            before: { revision: 'rev_0001_red', dataUrl: RED_PNG_DATA_URL },
            after: { revision: 'rev_0002_blue', dataUrl: BLUE_PNG_DATA_URL },
            compare: {
              verdict: 'fail',
              difference: { fraction: 0.125, meanAbsolute: 18.4, peak: 220 },
              analysis: { exposureStops: -0.22, edgeAlignment: 0.94 },
            },
          },
        }
      }
      if (req.op === 'revertRevision') {
        if (failRevert) {
          return {
            error: 'Revert live-swap failed and rolled back cleanly: GPU swap rejected',
            rolledBack: true,
            liveRevision: currentRev,
            liveBuild: currentBuild,
          }
        }
        currentRev = 'rev_0003_reverted'
        currentBuild = 'b_0003'
        feedRows = [
          {
            revision: currentRev,
            parent: 'rev_0002_blue',
            actor: 'local',
            message: 'Studio revert rev_0002_blu',
            time: Math.floor(Date.now() / 1000),
            summary: 'Revert · crate_a · Prop.tint',
            changes: 1,
            invalidated: ['geometry', 'light'],
            isHead: true,
            isLive: true,
            canRevert: true,
            hasSnapshot: true,
          },
          ...feedRows,
        ]
        return {
          ok: true,
          revertedTarget: req.revision,
          revision: currentRev,
          build: currentBuild,
          invalidated: ['geometry', 'light'],
        }
      }
      return { ok: true }
    }

    // Verify installStudio is 100% self-contained when serialized (matching Playwright addInitScript).
    const serializedInstallStudio = new Function(`return (${installStudio.toString()})`)()
    installLiveEdit({ build: currentBuild, revision: currentRev })
    serializedInstallStudio()

    const host = dom.document.getElementById('__pe-studio-root')
    assert.ok(host?.shadowRoot, 'studio overlay must mount into a Shadow DOM root')
    const shadow = host.shadowRoot

    // Pause into edit mode and open the History / Activity Feed drawer via topbar button.
    globalThis.__liveEdit.toggle(true)
    const historyBtn = shadow.find(el => el.getAttribute('data-action') === 'toggle-history')
    assert.ok(historyBtn, 'History (H) toggle button must exist in topbar')
    historyBtn.click()
    await new Promise(r => setImmediate(r))
    await new Promise(r => setImmediate(r))

    const drawer = shadow.find(el => el.getAttribute('data-panel') === 'history')
    assert.ok(drawer && !drawer.classList.contains('hidden'), 'Activity Feed drawer must open when toggled')
    const cards = drawer.findAll(el => el.classList.contains('rev-card'))
    assert.equal(cards.length, 3, 'all 3 revisions should render in feed')
    assert.match(cards[0].textContent, /Paint crate blue/)
    assert.match(cards[0].textContent, /geometry/)
    assert.match(cards[0].textContent, /LIVE/)
    assert.match(cards[0].textContent, /HEAD/)

    // Root revision Revert button must be disabled.
    const rootRevertBtn = cards[2].find(el => el.getAttribute('data-action') === 'revert')
    assert.equal(rootRevertBtn.disabled, true, 'root revision Revert button must be disabled')

    // Click Diff on rev_0002_blue -> structured entity + script diffs render.
    const diffBtn = cards[0].find(el => el.getAttribute('data-action') === 'diff')
    await diffBtn.click()
    await new Promise(r => setImmediate(r))

    const diffPanel = drawer.find(el => el.getAttribute('data-diff-panel') === 'rev_0002_blue')
    assert.ok(diffPanel, 'expanding Diff should render structured diff panel')
    assert.match(diffPanel.textContent, /Entities \(1\)/)
    assert.match(diffPanel.textContent, /crate_a/)
    assert.match(diffPanel.textContent, /Prop\.tint/)
    assert.match(diffPanel.textContent, /#d93829/)
    assert.match(diffPanel.textContent, /#1658ff/)
    assert.match(diffPanel.textContent, /Scripts \(1\)/)

    // Toggle to Visual Diff tab -> before/after images & view.compare metrics render.
    const visTab = diffPanel.find(el => el.getAttribute('data-diff-tab') === 'visual')
    assert.ok(visTab, 'Visual Diff tab should exist')
    visTab.click()
    const visualBox = drawer.find(el => el.getAttribute('data-visual-diff') === 'rev_0002_blue')
    assert.ok(visualBox, 'Visual Diff view should render when toggled')
    const imgs = visualBox.findAll(el => el.tagName === 'IMG')
    assert.equal(imgs.length, 2, 'Side-by-Side visual diff should show before & after snapshots')
    assert.match(visualBox.textContent, /Changed: 12\.50%/)
    assert.match(visualBox.textContent, /MAE: 18\.40/)
    assert.match(visualBox.textContent, /Peak: 220/)

    // Click one-click Revert button -> calls broker revertRevision, hot-swaps meta, shows confirmation toast, refreshes feed!
    const revertBtn = drawer.find(
      el => el.getAttribute('data-action') === 'revert' && el.getAttribute('data-revision') === 'rev_0002_blue',
    )
    await revertBtn.click()
    await new Promise(r => setImmediate(r))
    await new Promise(r => setImmediate(r))

    assert.equal(globalThis.__liveEdit.state().revision, 'rev_0003_reverted')
    assert.equal(globalThis.__liveEdit.state().build, 'b_0003')
    const toastAfterRevert = globalThis.__studioHistoryApi.state().lastToast
    assert.equal(toastAfterRevert.error, false)
    assert.match(toastAfterRevert.message, /Reverted rev_0002_blu → rev_0003_rev/)
    const updatedCards = drawer.findAll(el => el.classList.contains('rev-card'))
    assert.equal(updatedCards.length, 4, 'feed should refresh and include newly committed revert revision')

    // Simulate failed Revert with rollback -> shows error toast and keeps live revision/build untouched!
    failRevert = true
    const revertBtn2 = drawer.find(
      el => el.getAttribute('data-action') === 'revert' && el.getAttribute('data-revision') === 'rev_0001_red',
    )
    await revertBtn2.click()
    await new Promise(r => setImmediate(r))
    await new Promise(r => setImmediate(r))

    assert.equal(globalThis.__liveEdit.state().revision, 'rev_0003_reverted', 'failed revert must keep live revision intact')
    assert.equal(globalThis.__liveEdit.state().build, 'b_0003', 'failed revert must keep live build intact')
    const errToast = globalThis.__studioHistoryApi.state().lastToast
    assert.equal(errToast.error, true)
    assert.match(errToast.message, /rolled back cleanly/i)
    assert.ok(brokerCalls.some(c => c.op === 'revertRevision' && c.revision === 'rev_0002_blue'))
  } finally {
    for (const [k, v] of Object.entries(prevGlobals)) {
      if (v === undefined) delete globalThis[k]
      else globalThis[k] = v
    }
  }
})

// The page, the host and the engine are the real ones. Only the running game behind them is not there.
test('a change by hand after a look at Diff is not taken for somebody else\'s', async () => {
  const names = ['window', 'document', 'innerWidth', 'innerHeight', '__liveEdit', '__peStudioInstalled', '__peStudioAction', '__studioHistoryApi', '__studioUndo', '__studioRedo']
  const before = names.map(k => [k, globalThis[k]])
  const engineBin = resolveEngineBin()
  const work = await fs.mkdtemp(path.join(os.tmpdir(), 'pe-studio-shown-'))
  const stateDir = path.join(work, 'state')
  let sid = null
  const pe = (op, args) => runRealPe(engineBin, stateDir, [op, JSON.stringify(args)], sid)
  const at = translation => ({ translation, rotation: [0, 0, 0, 1], scale: [1, 1, 1] })
  try {
    await pe('project.create', { path: path.join(work, 'demo'), template: 'blank', id: 'shown', name: 'Shown', requestKey: 'k-create' })
    const session = await pe('session.open', { project: path.join(work, 'demo'), branch: 'main', requestKey: 'k-open' })
    sid = session.session
    const box = (id, place) => ({ op: 'create', id, name: id, components: { Transform: at(place), Prop: { kind: 'box', size: [1, 1, 1] } } })
    const first = await pe('scene.patch', { base: session.revision, message: 'A shelf and a crate', requestKey: 'k-1', ops: [box('shelf', [3, 1, 0]), box('crate', [0, 1, 0])] })
    const second = await pe('scene.patch', { base: first.revision, message: 'The crate hangs on the shelf', requestKey: 'k-2', ops: [{ op: 'reparent', entity: 'crate', parent: 'shelf' }] })

    let shown = { build: 'b_1', revision: second.revision }
    const broker = createStudioBroker({
      config: { session: sid, ...shown },
      getLiveState: () => ({ ...shown }),
      setLiveState: next => { shown = { ...shown, ...next } },
      ensureAttachment: async () => 'watch_1',
      runPe: async (op, args) => {
        if (op === 'build.create') return { id: 'job_1', revision: args.revision }
        if (op === 'job.wait') return { state: 'succeeded', result: { build: 'b_2' } }
        if (op === 'runtime.preflight') return { compatible: true, restartRequired: false, steps: [{ kind: 'sceneSwap' }] }
        if (op === 'runtime.apply') return { compatible: true, applied: [{ index: 0, kind: 'sceneSwap' }] }
        return pe(op, args)
      },
    })
    const dom = createDomHarness()
    Object.assign(globalThis, { window: dom.window, document: dom.document, innerWidth: 1280, innerHeight: 720 })
    for (const k of ['__liveEdit', '__peStudioInstalled', '__studioHistoryApi']) delete globalThis[k]
    globalThis.__peStudioAction = req => broker.handleAction(req)
    installLiveEdit(shown)
    installStudio()
    globalThis.__liveEdit.toggle(true)
    const shadow = dom.document.getElementById('__pe-studio-root').shadowRoot
    const button = (action, revision) => shadow.find(el => el.getAttribute('data-action') === action && (!revision || el.getAttribute('data-revision') === revision))
    const until = async (there, what) => {
      for (let i = 0; i < 600; i++) { if (there()) return; await new Promise(r => setTimeout(r, 50)) }
      assert.fail(what)
    }
    button('toggle-history').click()
    await until(() => button('diff', first.revision), 'the history did not open')
    await button('diff', first.revision).click()
    await until(() => shadow.find(el => el.getAttribute('data-diff-panel') === first.revision)?.textContent.includes('crate'), 'the comparison did not open')
    assert.equal(globalThis.__liveEdit.state().revision, second.revision, 'the picture still shows the newest revision')

    // The hand moves the crate. It sends along which revision its author saw, as the handles do.
    const moved = await globalThis.__peStudioAction({
      op: 'patch', message: 'Moved crate', seen: globalThis.__liveEdit.state().revision, was: { crate: { name: 'crate', ...at([0, 1, 0]) } },
      ops: [{ op: 'set', entity: 'crate', component: 'Transform', field: 'translation', value: [0.5, 1, 0] }],
    })
    assert.equal(moved.error, undefined)
    assert.deepEqual((await pe('scene.query', { id: 'crate' })).rows[0].components.Transform.translation, [0.5, 1, 0])
    assert.equal((await pe('revision.list', { limit: 1 })).rows[0].message, 'Moved crate')
  } finally {
    if (sid) await pe('session.close', { requestKey: 'k-close' }).catch(() => {})
    await fs.rm(work, { recursive: true, force: true }).catch(() => {})
    for (const [k, v] of before) { if (v === undefined) delete globalThis[k]; else globalThis[k] = v }
  }
})

test('studio Activity Feed symbols remain strictly dev-only and never appear in standalone web/ runtime files', async () => {
  const webDir = path.join(ROOT, 'web')
  const forbidden = [
    'studio.mjs',
    'edit.mjs',
    '__peStudioAction',
    '__pe-studio-root',
    '__studioHistoryApi',
    'revertRevision',
    'revisionFeed',
    'history-drawer',
  ]
  async function scan(dir) {
    for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name)
      if (entry.isDirectory()) { await scan(full); continue }
      if (!/\.(mjs|js|html|css|json)$/.test(entry.name)) continue
      const body = await fs.readFile(full, 'utf8')
      for (const needle of forbidden) {
        assert.ok(!body.includes(needle), `dev-only studio symbol ${needle} leaked into standalone runtime file ${full}`)
      }
    }
  }
  await scan(webDir)
})
