// End-to-end Playwright + WebGPU verification for live Play/Edit mode:
// Play -> F1 Pause -> Free-Fly -> Switch Buffers & Overlays -> Shift-Click 3 Items
// -> runtime.selection (CLI + MCP runtime_selection) -> scene.patch ("make them blue")
// -> Live SceneSwap & ProgramSwap in frozen frame -> F1 Resume at T+1 -> Export seal check.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFile, spawn } from 'node:child_process'
import { promisify } from 'node:util'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import zlib from 'node:zlib'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'
import { engineFile } from '../runtime/harness.mjs'

const execFileAsync = promisify(execFile)
const ROOT = path.resolve(fileURLToPath(new URL('../..', import.meta.url)))
const ENGINE = engineFile(ROOT)

// Minimal PNG decoder for RGBA8/RGB8 (zlib-decompressed) to measure real rendered pixel colors.
function decodePng(buf) {
  assert.equal(buf.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', 'valid PNG header')
  let width = 0, height = 0, colorType = 6
  const idat = []
  let off = 8
  while (off < buf.length) {
    const len = buf.readUInt32BE(off)
    const type = buf.subarray(off + 4, off + 8).toString('ascii')
    const data = buf.subarray(off + 8, off + 8 + len)
    if (type === 'IHDR') {
      width = data.readUInt32BE(0)
      height = data.readUInt32BE(4)
      colorType = data[9]
    } else if (type === 'IDAT') {
      idat.push(data)
    } else if (type === 'IEND') break
    off += 12 + len
  }
  const bpp = colorType === 6 ? 4 : colorType === 2 ? 3 : 4
  const raw = zlib.inflateSync(Buffer.concat(idat))
  const stride = width * bpp
  const out = Buffer.alloc(height * stride)
  const paeth = (a, b, c) => {
    const p = a + b - c
    const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c)
    return pa <= pb && pa <= pc ? a : pb <= pc ? b : c
  }
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)]
    const rowOff = y * (stride + 1) + 1
    const dst = y * stride
    for (let x = 0; x < stride; x++) {
      const v = raw[rowOff + x]
      const a = x >= bpp ? out[dst + x - bpp] : 0
      const b = y > 0 ? out[dst - stride + x] : 0
      const c = x >= bpp && y > 0 ? out[dst - stride + x - bpp] : 0
      let val = v
      if (filter === 1) val = (v + a) & 255
      else if (filter === 2) val = (v + b) & 255
      else if (filter === 3) val = (v + ((a + b) >> 1)) & 255
      else if (filter === 4) val = (v + paeth(a, b, c)) & 255
      out[dst + x] = val
    }
  }
  return { width, height, bpp, data: out }
}

function samplePatchRGB(png, u, v, radius = 4) {
  const cx = Math.min(png.width - 1, Math.max(0, Math.round(u * png.width)))
  const cy = Math.min(png.height - 1, Math.max(0, Math.round(v * png.height)))
  let r = 0, g = 0, b = 0, n = 0
  for (let dy = -radius; dy <= radius; dy++) {
    for (let dx = -radius; dx <= radius; dx++) {
      const x = cx + dx, y = cy + dy
      if (x < 0 || y < 0 || x >= png.width || y >= png.height) continue
      const idx = (y * png.width + x) * png.bpp
      r += png.data[idx]; g += png.data[idx + 1]; b += png.data[idx + 2]; n++
    }
  }
  return [r / n, g / n, b / n]
}

function projectToUV(pos, matrix) {
  const [x, y, z] = pos
  const cx = matrix[0] * x + matrix[4] * y + matrix[8] * z + matrix[12]
  const cy = matrix[1] * x + matrix[5] * y + matrix[9] * z + matrix[13]
  const cw = matrix[3] * x + matrix[7] * y + matrix[11] * z + matrix[15]
  return [(cx / cw) * 0.5 + 0.5, 0.5 - (cy / cw) * 0.5]
}

async function pe(args, session = null) {
  // The test changes the scene beside its code, as the hand in Studio does.
  const [op, data, ...more] = args
  const given = data?.startsWith('{') ? [op, JSON.stringify({ byHand: true, ...JSON.parse(data) }), ...more] : args
  const argv = session ? ['--session', session, ...given] : given
  try {
    const { stdout } = await execFileAsync(ENGINE, argv, {
      cwd: ROOT,
      env: { ...process.env, ENGINE_HOME: ROOT, HEADLESS: '1' },
      maxBuffer: 16 * 1024 * 1024,
    })
    const parsed = JSON.parse(stdout)
    if (parsed?.ok === false || parsed?.error) throw Error(parsed.message || parsed.error?.message || stdout)
    return parsed
  } catch (e) {
    if (e.stdout) throw Error(`${args[0]} failed: ${e.stdout.trim()}`)
    throw e
  }
}

async function buildRevision(sid, rev, key) {
  const job = await pe(['build.create', JSON.stringify({ revision: rev, requestKey: key })], sid)
  const waited = await pe(['job.wait', JSON.stringify({ job: job.id, timeoutMs: 120000 })], sid)
  assert.equal(waited.state, 'succeeded', 'build succeeded: ' + JSON.stringify(waited))
  return waited.result
}

async function callMcpSelection(sid, attachment) {
  return new Promise((resolve, reject) => {
    const child = spawn(ENGINE, ['mcp', '--session', sid, '--tools', 'runtime'], {
      cwd: ROOT,
      env: { ...process.env, ENGINE_HOME: ROOT },
      stdio: ['pipe', 'pipe', 'pipe'],
    })
    let buf = ''
    let sentCall = false
    const send = msg => child.stdin.write(JSON.stringify(msg) + '\n')
    child.stdout.on('data', chunk => {
      buf += chunk.toString('utf8')
      let nl
      while ((nl = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, nl).trim()
        buf = buf.slice(nl + 1)
        if (!line) continue
        const msg = JSON.parse(line)
        if (msg.id === 1 && !sentCall) {
          sentCall = true
          send({ jsonrpc: '2.0', method: 'notifications/initialized' })
          send({
            jsonrpc: '2.0',
            id: 2,
            method: 'tools/call',
            params: { name: 'runtime_selection', arguments: { session: sid, attachment, capture: true, annotate: true } },
          })
        } else if (msg.id === 2) {
          child.kill()
          resolve(msg)
        }
      }
    })
    child.on('error', reject)
    setTimeout(() => { child.kill(); reject(Error('MCP runtime_selection timeout')) }, 15000)
    send({
      jsonrpc: '2.0',
      id: 1,
      method: 'initialize',
      params: { protocolVersion: '2025-03-26', capabilities: {}, clientInfo: { name: 'test', version: '1' } },
    })
  })
}

test('live Play -> F1 Pause -> Free-Fly -> Buffers/Overlays -> Shift-Click 3 Items -> runtime.selection -> Live Blue Swap -> Resume T+1 -> Clean Export', { timeout: 240_000 }, async () => {
  const work = await fs.mkdtemp(path.join(os.tmpdir(), 'pe-live-edit-'))
  const proj = path.join(work, 'demo')
  let sid = null
  let instance = null
  const W = 960, H = 540

  try {
    // 1. Create project & author 3 distinct colored cubes (no colliders) + moving actor + light.
    await pe(['project.create', JSON.stringify({ path: proj, template: 'blank', id: 'liveedit', name: 'Live Edit Demo', requestKey: 'k-create' })])
    const sess = await pe(['session.open', JSON.stringify({ project: proj, branch: 'main', requestKey: 'k-sess' })])
    sid = sess.session
    let rev = sess.revision

    const scriptV1 = [
      '@deterministic',
      'pub fn step(state: str, input: str) -> Result<str, str> {',
      '    let _ = state',
      '    let ci = std.json.Cursor.new(input)',
      '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }',
      '    let x = std.f64.sin(tick.to_f64() * 0.08f64) * 1.5f64',
      '    .Ok("{\\"state\\":{\\"version\\":1,\\"ticksSeen\\":${tick}},\\"camera\\":{\\"eye\\":[0,3.2,8.2],\\"target\\":[0,1.0,0],\\"fov\\":48},\\"actors\\":{\\"runner\\":{\\"translation\\":[${x},0.5,-2.5]}}}")',
      '}',
      '',
    ].join('\n')

    const patched = await pe(['scene.patch', JSON.stringify({
      base: rev,
      requestKey: 'k-patch-setup',
      ops: [
        { op: 'component.set', entity: 'camera', component: 'Transform', value: { translation: [0, 3.2, 8.2], rotation: [0, 0, 0, 1], scale: [1, 1, 1] } },
        { op: 'component.set', entity: 'camera', component: 'Camera', value: { target: [0, 1.0, 0], fov: 48 } },
        { op: 'create', id: 'box_left', name: 'Box Left', components: { Transform: { translation: [-2.1, 1.0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }, Prop: { kind: 'box', tint: '#d93829', roughness: 0.5, metallic: 0.0, size: [1.2, 1.2, 1.2] } } },
        { op: 'create', id: 'box_mid', name: 'Box Mid', components: { Transform: { translation: [0.0, 1.0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }, Prop: { kind: 'box', tint: '#e87a24', roughness: 0.5, metallic: 0.0, size: [1.2, 1.2, 1.2] } } },
        { op: 'create', id: 'box_right', name: 'Box Right', components: { Transform: { translation: [2.1, 1.0, 0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }, Prop: { kind: 'box', tint: '#e0c028', roughness: 0.5, metallic: 0.0, size: [1.2, 1.2, 1.2] } } },
        { op: 'create', id: 'runner', name: 'Runner', components: { Transform: { translation: [0, 0.5, -2.5], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }, Prop: { kind: 'box', tint: '#38c76b', size: [0.8, 0.8, 0.8] }, Driver: {} } },
        { op: 'create', id: 'lamp', name: 'Lamp', components: { Transform: { translation: [0, 4.5, 3.0], rotation: [0, 0, 0, 1], scale: [1, 1, 1] }, Light: { color: '#fff4e0', lumens: 4500, radius: 14 } } },
        { op: 'script.set', id: 'game', source: scriptV1 },
      ],
    })], sid)
    rev = patched.revision

    const b1Res = await buildRevision(sid, rev, 'k-b1')
    const b1 = b1Res.build

    // 2. Open editable live runtime and attach control.
    const opened = await pe(['runtime.open', JSON.stringify({
      build: b1, width: W, height: H, visible: false, controls: true, editable: true, requestKey: 'k-open',
    })], sid)
    instance = opened.instance
    assert.equal(opened.editable, true)
    const att = (await pe(['runtime.attach', JSON.stringify({
      instance, access: 'control', requestKey: 'k-attach',
    })], sid)).attachment

    // Enter playing phase if on menu (blank template uses portable UI with Play/Enter).
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [{ type: 'press', key: 'Enter' }, { type: 'wait', ms: 400 }],
      requestKey: 'k-start-play',
    })], sid)

    const running1 = await pe(['runtime.query', JSON.stringify({ attachment: att, parts: ['gameplay', 'camera'] })], sid)
    assert.ok(running1.stamp.tick > 0, `expected gameplay ticks to advance, got ${running1.stamp.tick}`)
    assert.equal(running1.gameplay.state.version, 1)

    // 3. Press F1 to pause into Live Edit / Inspect mode.
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [{ type: 'press', key: 'F1' }, { type: 'wait', ms: 120 }],
      requestKey: 'k-pause-f1',
    })], sid)

    const paused1 = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.equal(paused1.paused, true, 'F1 should enter paused live-edit mode')
    const frozenTick = paused1.tick
    const startGpuFrame = paused1.gpuFrame
    assert.ok(frozenTick > 0, 'frozen at positive tick T')
    // The first pause can hold the picture for half a second while Chrome compiles its overlay.
    let paused2
    for (let i = 0; i < 20; i++) {
      await delay(260)
      paused2 = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
      if (paused2.gpuFrame > startGpuFrame + 2) break
    }
    assert.equal(paused2.tick, frozenTick, 'simulation must stay frozen at tick T while paused')
    assert.ok(paused2.gpuFrame > startGpuFrame + 2, `WebGPU must keep rendering while paused (${startGpuFrame} -> ${paused2.gpuFrame})`)

    // 4. Exercise Free-Fly camera (WASD/Q/E + right-drag look + wheel speed) while tick stays frozen.
    const camBefore = paused2.camera
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [
        { type: 'down', key: 'KeyD' }, { type: 'wait', ms: 160 }, { type: 'up', key: 'KeyD' },
        { type: 'down', key: 'KeyE' }, { type: 'wait', ms: 120 }, { type: 'up', key: 'KeyE' },
        { type: 'wheel', x: 0, y: -120 },
        { type: 'pointer', x: 480, y: 270 },
        { type: 'pointerdown', button: 'right' },
        { type: 'pointer', x: 540, y: 250, steps: 4 },
        { type: 'pointerup', button: 'right' },
        { type: 'wait', ms: 80 },
      ],
      requestKey: 'k-freefly',
    })], sid)
    const afterFly = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.equal(afterFly.tick, frozenTick, 'tick must stay frozen during free-fly')
    assert.ok(Math.hypot(afterFly.camera.eye[0] - camBefore.eye[0], afterFly.camera.eye[1] - camBefore.eye[1]) > 0.2,
      `free-fly eye should move: before=${JSON.stringify(camBefore.eye)} after=${JSON.stringify(afterFly.camera.eye)}`)
    assert.ok(afterFly.camera.speed > camBefore.speed, 'wheel up should increase fly speed')

    // Restore crisp camera framing the 3 boxes cleanly.
    await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      camera: { eye: [0, 3.2, 8.2], target: [0, 1.0, 0], fov: 48 },
      requestKey: 'k-cam-frame',
    })], sid)
    await delay(100)

    // 5. Switch live across renderer buffers & overlays at 60 fps.
    const channels = [
      'presented', 'color', 'albedo', 'normals', 'material',
      'direct', 'indirect', 'bounce', 'specular', 'shadow',
      'fog', 'emission', 'localRadiance', 'airVisibility',
      'depth', 'velocity', 'ids', 'materialIds', 'wireframe', 'cost',
    ]
    const modeCaptures = {}
    for (const mode of channels) {
      const st = await pe(['runtime.edit', JSON.stringify({ attachment: att, viewMode: mode, requestKey: 'k-mode-' + mode })], sid)
      assert.equal(st.viewMode, mode)
      if (['presented', 'albedo', 'normals', 'ids', 'wireframe', 'cost'].includes(mode)) {
        await delay(50)
        const cap = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true })], sid)
        modeCaptures[mode] = await fs.readFile(cap.previews[0])
      }
    }
    assert.notDeepEqual(modeCaptures.presented, modeCaptures.albedo, 'albedo view differs from presented')
    assert.notDeepEqual(modeCaptures.albedo, modeCaptures.normals, 'normals view differs from albedo')
    assert.notDeepEqual(modeCaptures.normals, modeCaptures.ids, 'ids view differs from normals')
    assert.notDeepEqual(modeCaptures.ids, modeCaptures.wireframe, 'wireframe view differs from ids')
    assert.notDeepEqual(modeCaptures.wireframe, modeCaptures.cost, 'cost view differs from wireframe')

    const ovSt = await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      viewMode: 'presented',
      overlays: ['bounds', 'colliders', 'navigation', 'skeleton', 'joints'],
      xray: true,
      requestKey: 'k-overlays',
    })], sid)
    assert.deepEqual(ovSt.overlays, ['bounds', 'colliders', 'navigation', 'skeleton', 'joints'])
    assert.equal(ovSt.xray, true)
    await delay(80)
    // Clear overlays for crisp pixel picking & color check.
    await pe(['runtime.edit', JSON.stringify({
      attachment: att, viewMode: 'presented', overlays: [], xray: false, requestKey: 'k-overlays-off',
    })], sid)
    await delay(80)

    // 6. Click / Shift-click 3 items using real mouse clicks & GPU @ids/@materialIds/@depth picking!
    const qCam = await pe(['runtime.query', JSON.stringify({ attachment: att, parts: ['camera'] })], sid)
    const mat = qCam.camera.viewProjection
    const uvLeft = projectToUV([-2.1, 1.0, 0], mat)
    const uvMid = projectToUV([0.0, 1.0, 0], mat)
    const uvRight = projectToUV([2.1, 1.0, 0], mat)

    // Hover over middle box -> verify 1-pixel hover readout!
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [{ type: 'pointer', x: Math.round(uvMid[0] * W), y: Math.round(uvMid[1] * H) }, { type: 'wait', ms: 120 }],
      requestKey: 'k-hover',
    })], sid)
    const hovered = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.equal(hovered.hover?.hit, true, 'hover readout should hit middle box: ' + JSON.stringify(hovered.hover))
    assert.equal(hovered.hover?.entity, 'box_mid')
    assert.ok(hovered.hover?.axialDepth > 1 && hovered.hover?.worldPos?.length === 3)

    // Click box_left, Shift-click box_mid, Shift-click box_right!
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [
        { type: 'click', x: Math.round(uvLeft[0] * W), y: Math.round(uvLeft[1] * H) },
        { type: 'wait', ms: 120 },
        { type: 'down', key: 'ShiftLeft' },
        { type: 'click', x: Math.round(uvMid[0] * W), y: Math.round(uvMid[1] * H) },
        { type: 'wait', ms: 120 },
        { type: 'click', x: Math.round(uvRight[0] * W), y: Math.round(uvRight[1] * H) },
        { type: 'up', key: 'ShiftLeft' },
        { type: 'wait', ms: 140 },
      ],
      requestKey: 'k-shift-select-3',
    })], sid)

    // 7. Read runtime.selection via CLI (with annotated capture) AND via MCP `runtime_selection`!
    const selCli = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true, annotate: true })], sid)
    assert.equal(selCli.tick, frozenTick)
    assert.equal(selCli.paused, true)
    assert.equal(selCli.selection.length, 3, 'expected 3 shift-clicked entities: ' + JSON.stringify(selCli.selection))
    assert.deepEqual(selCli.selection.map(s => s.entity).sort(), ['box_left', 'box_mid', 'box_right'])
    assert.equal(selCli.annotated, true)
    assert.ok(selCli.previews?.length === 1 && (await fs.stat(selCli.previews[0])).size > 5000)

    const mcpReply = await callMcpSelection(sid, att)
    assert.equal(mcpReply.result?.isError, false, 'MCP runtime_selection should succeed: ' + JSON.stringify(mcpReply))
    const mcpData = mcpReply.result?.structuredContent || JSON.parse(mcpReply.result?.content?.[0]?.text || '{}')
    assert.deepEqual(mcpData.selection.map(s => s.entity).sort(), ['box_left', 'box_mid', 'box_right'],
      'MCP runtime_selection should match CLI selection')
    const mcpImg = mcpReply.result?.content?.find(c => c.type === 'image' && c.mimeType === 'image/jpeg')
    assert.ok(mcpImg?.data?.length > 1000, 'MCP runtime_selection(capture:true) should attach inline JPEG preview')

    // Test Isolate selected items + F key framing selection cleanly.
    const isoSt = await pe(['runtime.edit', JSON.stringify({ attachment: att, isolate: true, requestKey: 'k-iso-on' })], sid)
    assert.equal(isoSt.isolate, true)
    await delay(80)
    await pe(['runtime.edit', JSON.stringify({ attachment: att, isolate: false, requestKey: 'k-iso-off' })], sid)
    // Pan camera away, then press F to frame the 3 selected boxes.
    await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      camera: { eye: [14, 9, 14], target: [8, 4, 8], fov: 48 },
      requestKey: 'k-cam-offset',
    })], sid)
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [{ type: 'press', key: 'KeyF' }, { type: 'wait', ms: 80 }],
      requestKey: 'k-frame-f',
    })], sid)
    const framed = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.ok(Math.hypot(framed.camera.target[0], framed.camera.target[1] - 1.0, framed.camera.target[2]) < 1.2,
      `F should frame centroid of 3 boxes near [0,1,0], got ${JSON.stringify(framed.camera.target)}`)

    // Test agent-driven selection by entity ID (even while camera looks away) + append + error preservation.
    const byId = await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      camera: { eye: [-20, 12, -20], target: [-30, 12, -30], fov: 48 },
      select: ['box_left', 'box_right'],
      frameSelection: true,
      requestKey: 'k-select-by-id',
    })], sid)
    assert.deepEqual(byId.selection.map(s => s.entity).sort(), ['box_left', 'box_right'])
    assert.ok(byId.selection.every(s => Number.isInteger(s.tag) && s.tag >= 2000))
    assert.ok(Math.hypot(byId.camera.target[0], byId.camera.target[1] - 1.0, byId.camera.target[2]) < 1.0,
      `select+frameSelection should snap camera from off-screen back to selection centroid, got ${JSON.stringify(byId.camera.target)}`)

    const appended = await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      select: ['runner'],
      append: true,
      requestKey: 'k-select-append',
    })], sid)
    assert.deepEqual(appended.selection.map(s => s.entity).sort(), ['box_left', 'box_right', 'runner'])
    const runnerSel = appended.selection.find(s => s.entity === 'runner')
    assert.ok(runnerSel?.worldPos?.length === 3 && Math.abs(runnerSel.worldPos[2] - (-2.5)) < 0.01,
      'appended moving actor should resolve live worldPos: ' + JSON.stringify(runnerSel))

    await assert.rejects(
      pe(['runtime.edit', JSON.stringify({ attachment: att, select: ['nonexistent_entity'], requestKey: 'k-select-bad' })], sid),
      /Unknown entity ID/i,
      'unknown entity IDs should be rejected cleanly without clobbering selection'
    )
    const afterBad = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.deepEqual(afterBad.selection.map(s => s.entity).sort(), ['box_left', 'box_right', 'runner'])

    // Restore 3-box selection & exact test camera for deterministic UV pixel checks.
    await pe(['runtime.edit', JSON.stringify({
      attachment: att,
      select: ['box_left', 'box_mid', 'box_right'],
      camera: { eye: [0, 3.2, 8.2], target: [0, 1.0, 0], fov: 48 },
      requestKey: 'k-cam-restore',
    })], sid)
    await delay(80)

    // Sample pixel colors of all 3 boxes BEFORE turning them blue (should be warm red/orange/yellow: R > B).
    const capBefore = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true })], sid)
    const pngBefore = decodePng(await fs.readFile(capBefore.previews[0]))
    const beforeMid = samplePatchRGB(pngBefore, uvMid[0], uvMid[1])
    assert.ok(beforeMid[0] > beforeMid[2] + 30, `expected warm orange before edit, got RGB=${beforeMid}`)

    // 8. Commit scene.patch ("make these three items blue") + fast dev build + in-place SceneSwap at tick T!
    const bluePatch = await pe(['scene.patch', JSON.stringify({
      base: rev,
      requestKey: 'k-patch-blue',
      ops: selCli.selection.map(s => ({
        op: 'set',
        entity: s.entity,
        component: 'Prop',
        field: 'tint',
        value: '#1658ff',
      })),
    })], sid)
    rev = bluePatch.revision

    const b2Res = await buildRevision(sid, rev, 'k-b2')
    const b2 = b2Res.build
    assert.equal(b2Res.reuse.mode, 'devImmutable', 'dev builds must use fast hardlink reuse')
    assert.ok(b2Res.reuse.linkedFiles > 0, `expected hardlinked unchanged assets, got ${JSON.stringify(b2Res.reuse)}`)

    const preflightScene = await pe(['runtime.preflight', JSON.stringify({ fromBuild: b1, build: b2 })], sid)
    assert.equal(preflightScene.compatible, true, JSON.stringify(preflightScene))
    assert.equal(preflightScene.restartRequired, false)
    assert.equal(preflightScene.steps[0].kind, 'sceneSwap')

    const appliedScene = await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b1, build: b2, expectedTick: frozenTick, requestKey: 'k-apply-blue',
    })], sid)
    assert.equal(appliedScene.compatible, true)
    await delay(120)

    // Verify frozen frame is still at tick T AND all 3 boxes rendered BLUE!
    const capAfter = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true })], sid)
    assert.equal(capAfter.tick, frozenTick, 'tick must stay frozen at T across live SceneSwap')
    const pngAfter = decodePng(await fs.readFile(capAfter.previews[0]))
    for (const [label, uv] of [['left', uvLeft], ['mid', uvMid], ['right', uvRight]]) {
      const rgb = samplePatchRGB(pngAfter, uv[0], uv[1])
      assert.ok(rgb[2] > rgb[0] + 40, `expected ${label} box to be blue after live SceneSwap, got RGB=${rgb}`)
    }

    // 8b. Shared Human + AI Revision Undo/Redo (Ctrl+Z reverts AI blue patch in frozen frame; Ctrl+Shift+Z reapplies)!
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [
        { type: 'down', key: 'ControlLeft' },
        { type: 'press', key: 'KeyZ' },
        { type: 'up', key: 'ControlLeft' },
      ],
      requestKey: 'k-studio-undo',
    })], sid)
    let afterUndo = null
    for (let i = 0; i < 60; i++) {
      const s = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
      if (s.revision !== rev && s.build !== b2) { afterUndo = s; break }
      await delay(250)
    }
    assert.ok(afterUndo, 'Ctrl+Z should commit revision.revert and live-swap back in frozen frame')
    assert.equal(afterUndo.revision, (await pe(['session.attach', '{}'], sid)).revision,
      'the first visible undo frame must carry the undo revision even when its build was cached')
    assert.equal(afterUndo.tick, frozenTick, 'tick must remain frozen across Ctrl+Z undo')
    await delay(100)
    const capUndo = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true })], sid)
    const undoMid = samplePatchRGB(decodePng(await fs.readFile(capUndo.previews[0])), uvMid[0], uvMid[1])
    assert.ok(undoMid[0] > undoMid[2] + 30, `expected warm orange after Ctrl+Z undo, got RGB=${undoMid}`)

    // Redo (Ctrl+Shift+Z) -> boxes return to BLUE!
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [
        { type: 'down', key: 'ControlLeft' },
        { type: 'down', key: 'ShiftLeft' },
        { type: 'press', key: 'KeyZ' },
        { type: 'up', key: 'ShiftLeft' },
        { type: 'up', key: 'ControlLeft' },
      ],
      requestKey: 'k-studio-redo',
    })], sid)
    let afterRedo = null
    for (let i = 0; i < 60; i++) {
      const s = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
      if (s.revision !== afterUndo.revision && s.build !== afterUndo.build) { afterRedo = s; break }
      await delay(250)
    }
    assert.ok(afterRedo, 'Ctrl+Shift+Z should redo and live-swap back to blue')
    await delay(100)
    const capRedo = await pe(['runtime.selection', JSON.stringify({ attachment: att, capture: true })], sid)
    assert.equal(afterRedo.revision, (await pe(['session.attach', '{}'], sid)).revision,
      'the first visible redo frame must carry the redo revision even when its build was cached')
    const redoMid = samplePatchRGB(decodePng(await fs.readFile(capRedo.previews[0])), uvMid[0], uvMid[1])
    assert.ok(redoMid[2] > redoMid[0] + 40, `expected blue restored after Ctrl+Shift+Z redo, got RGB=${redoMid}`)
    rev = afterRedo.revision
    const liveBuildAfterRedo = afterRedo.build

    // 9. ProgramSwap in frozen frame (update gameplay script to state.version = 2 without restarting).
    const scriptV2 = [
      '@deterministic',
      'pub fn step(state: str, input: str) -> Result<str, str> {',
      '    let _ = state',
      '    let ci = std.json.Cursor.new(input)',
      '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }',
      '    let x = std.f64.sin(tick.to_f64() * 0.08f64) * 1.5f64',
      '    let params = ci.field("params") catch { _ => std.json.Cursor.new("{}") }',
      '    let glow_c = params.field("glow") catch { _ => std.json.Cursor.new("null") }',
      '    let glow = std.text.from_utf8_lossy(glow_c.raw() catch { _ => "null" })',
      '    .Ok("{\\"state\\":{\\"version\\":2,\\"glow\\":${glow},\\"ticksSeen\\":${tick}},\\"camera\\":{\\"eye\\":[0,3.2,8.2],\\"target\\":[0,1.0,0],\\"fov\\":48},\\"actors\\":{\\"runner\\":{\\"translation\\":[${x},0.5,-2.5]}}}")',
      '}',
      '',
    ].join('\n')
    const progPatch = await pe(['scene.patch', JSON.stringify({
      base: rev,
      requestKey: 'k-patch-prog',
      ops: [{ op: 'script.set', id: 'game', source: scriptV2 }],
    })], sid)
    rev = progPatch.revision
    const b3 = (await buildRevision(sid, rev, 'k-b3')).build
    const preflightProg = await pe(['runtime.preflight', JSON.stringify({ fromBuild: liveBuildAfterRedo, build: b3 })], sid)
    assert.equal(preflightProg.compatible, true, JSON.stringify(preflightProg))
    assert.equal(preflightProg.restartRequired, false)
    assert.equal(preflightProg.steps[0].kind, 'programSwap')
    const programEdit = {
      attachment: att, fromBuild: liveBuildAfterRedo, build: b3, expectedTick: frozenTick, requestKey: 'k-apply-prog',
    }
    const applied = await pe(['runtime.apply', JSON.stringify(programEdit)], sid)
    assert.deepEqual(await pe(['runtime.apply', JSON.stringify(programEdit)], sid), applied)
    await assert.rejects(pe(['runtime.apply', JSON.stringify({
      ...programEdit, requestKey: 'k-stale-prog',
    })], sid), /(?:live_update_rolled_back|Live update failed)/)
    const afterStale = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.equal(afterStale.liveBuild, b3)
    assert.equal(afterStale.tick, frozenTick)

    // 9b. Each returned rollback is a complete call. First undo and redo an edit that adds a parameter and
    // previews it, so the build restored by the undo does not declare the preview it drops.
    const paramPatch = await pe(['scene.patch', JSON.stringify({
      base: rev,
      requestKey: 'k-patch-param',
      ops: [{ op: 'game.set', field: 'play.params', value: { glow: { type: 'number', default: 1, min: 0, max: 10 } } }],
    })], sid)
    rev = paramPatch.revision
    const b4 = (await buildRevision(sid, rev, 'k-b4')).build
    const previewed = await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b3, build: b4, expectedTick: frozenTick,
      params: { glow: 3.5 }, preview: true, requestKey: 'k-apply-param',
    })], sid)
    assert.deepEqual(previewed.rollback.clearPreview, ['glow'], JSON.stringify(previewed.rollback))
    const undone = await pe(['runtime.apply', JSON.stringify({ ...previewed.rollback, requestKey: 'k-undo-param' })], sid)
    assert.equal(undone.rollback.build, b4)
    assert.deepEqual(undone.rollback.params, { glow: 3.5 }, JSON.stringify(undone.rollback))
    const redone = await pe(['runtime.apply', JSON.stringify({ ...undone.rollback, requestKey: 'k-redo-param' })], sid)
    assert.deepEqual(redone.rollback.clearPreview, ['glow'], JSON.stringify(redone.rollback))
    await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b4, build: b4, preview: true, clearPreview: ['glow'], requestKey: 'k-drop-param',
    })], sid)
    // Then preview it alone. The apply finds no preview left over, the undo reports the value it drops and
    // the redo sets that value again.
    const tuned = await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b4, build: b4, params: { glow: 4.5 }, preview: true, requestKey: 'k-tune',
    })], sid)
    assert.deepEqual(tuned.rollback.clearPreview, ['glow'], JSON.stringify(tuned.rollback))
    const untuned = await pe(['runtime.apply', JSON.stringify({ ...tuned.rollback, requestKey: 'k-untune' })], sid)
    assert.deepEqual(untuned.rollback.params, { glow: 4.5 }, JSON.stringify(untuned.rollback))
    const retuned = await pe(['runtime.apply', JSON.stringify({ ...untuned.rollback, requestKey: 'k-retune' })], sid)
    assert.deepEqual(retuned.rollback.clearPreview, ['glow'], JSON.stringify(retuned.rollback))
    // 9c. Undo and redo the same edit when it sets the value without a preview. The build restored by the
    // undo does not declare the parameter, and the frozen game has not reached the tick that commits it.
    await pe(['runtime.apply', JSON.stringify({ ...retuned.rollback, build: b3, requestKey: 'k-leave-param' })], sid)
    const committed = await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b3, build: b4, params: { glow: 2.5 }, requestKey: 'k-commit-param',
    })], sid)
    assert.deepEqual(committed.rollback.params, { glow: 1 }, JSON.stringify(committed.rollback))
    const uncommitted = await pe(['runtime.apply', JSON.stringify({ ...committed.rollback, requestKey: 'k-undo-commit' })], sid)
    assert.equal(uncommitted.rollback.build, b4)
    assert.deepEqual(uncommitted.rollback.params, { glow: 2.5 }, JSON.stringify(uncommitted.rollback))
    await pe(['runtime.apply', JSON.stringify({ ...uncommitted.rollback, requestKey: 'k-redo-commit' })], sid)

    // 10. Resume (F1) and verify simulation resumes cleanly at T + 1 with the newly swapped script!
    await pe(['runtime.input', JSON.stringify({
      attachment: att,
      actions: [{ type: 'press', key: 'F1' }, { type: 'wait', ms: 320 }],
      requestKey: 'k-resume-f1',
    })], sid)
    const resumed = await pe(['runtime.query', JSON.stringify({ attachment: att, parts: ['gameplay'] })], sid)
    assert.ok(resumed.stamp.tick > frozenTick, `expected tick to advance past ${frozenTick}, got ${resumed.stamp.tick}`)
    assert.equal(resumed.gameplay.state.version, 2, 'resumed tick T+1 must run the live-swapped script')
    assert.equal(resumed.gameplay.state.glow, 2.5, 'the redone parameter must reach the script')
    // An edit that only takes the parameter away names no value to restore. The edit back finds it anyway.
    const removed = await pe(['runtime.apply', JSON.stringify({
      attachment: att, fromBuild: b4, build: b3, requestKey: 'k-remove-param',
    })], sid)
    const without = await pe(['runtime.query', JSON.stringify({ attachment: att, parts: ['gameplay'] })], sid)
    assert.equal(without.gameplay.state.glow, null)
    assert.equal(removed.rollback.params, undefined, JSON.stringify(removed.rollback))
    await pe(['runtime.apply', JSON.stringify({ ...removed.rollback, requestKey: 'k-return-param' })], sid)
    await delay(300)
    const returned = await pe(['runtime.query', JSON.stringify({ attachment: att, parts: ['gameplay'] })], sid)
    assert.equal(returned.gameplay.state.glow, 2.5, 'the removed parameter must come back with its value')
    const resumedSel = await pe(['runtime.selection', JSON.stringify({ attachment: att })], sid)
    assert.equal(resumedSel.paused, false)

    // Verify zero runtime errors in browser console/pageerror.
    const listAfter = await pe(['runtime.list'], sid)
    const liveRow = listAfter.instances.find(i => i.instance === instance)
    assert.deepEqual(liveRow?.status?.errors || [], [], 'expected zero browser errors during full live edit session')

    // 11. Standalone production export MUST remain 100% sealed with zero dev overlay code AND isolated files (no hardlinks).
    const exp = await pe(['export.web', JSON.stringify({ path: 'dist/web', revision: rev, requestKey: 'k-export-web' })], sid)
    const sealedDir = path.join(proj, 'dist', 'web')
    assert.ok(exp.path, 'export.web should report exported directory')
    const forbidden = ['studio.mjs', 'edit.mjs', '__liveEdit', '__peStudioAction', '__pe-studio-root', 'tools/live']
    async function scanDir(dir) {
      for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name)
        if (entry.isDirectory()) { await scanDir(full); continue }
        if (!/\.(mjs|js|html|json|css)$/.test(entry.name)) continue
        const body = await fs.readFile(full, 'utf8')
        for (const needle of forbidden) {
          assert.ok(!body.includes(needle), `forbidden dev symbol ${needle} leaked into exported ${full}`)
        }
      }
    }
    await scanDir(sealedDir)
    // Verify standalone export wasm is physically isolated (distinct inode from internal dev build cache).
    const expManifest = JSON.parse(await fs.readFile(path.join(sealedDir, 'manifest.json'), 'utf8'))
    const wasmRel = expManifest.files['player_bg.wasm'].path
    const expWasmStat = await fs.stat(path.join(sealedDir, wasmRel))
    const devWasmStat = await fs.stat(path.join(proj, '.engine', 'builds', b4, wasmRel))
    assert.notEqual(expWasmStat.ino, devWasmStat.ino, 'standalone export must never hardlink into internal dev builds')
  } finally {
    if (sid && instance) {
      await pe(['runtime.close', JSON.stringify({ instance, requestKey: 'k-close' })], sid).catch(() => {})
    }
    if (sid) {
      await pe(['session.close', JSON.stringify({ requestKey: 'k-sess-close' })], sid).catch(() => {})
    }
    await fs.rm(work, { recursive: true, force: true }).catch(() => {})
  }
})

test('pe play --edit CLI launches editable live runtime and supports F1 pause cleanly', { timeout: 120_000 }, async () => {
  const work = await fs.mkdtemp(path.join(os.tmpdir(), 'pe-play-cli-'))
  const proj = path.join(work, 'demo')
  let sid = null
  let instance = null
  try {
    await pe(['project.create', JSON.stringify({ path: proj, template: 'blank', requestKey: 'k-play-create' })])
    const played = await pe(['play', proj, '--edit', '--headless', '--width', '640', '--height', '360'])
    sid = played.session
    instance = played.instance
    assert.equal(played.editable, true)
    assert.ok(played.attachment && played.build && played.instance)
    await pe(['runtime.input', JSON.stringify({
      attachment: played.attachment,
      actions: [{ type: 'press', key: 'F1' }, { type: 'wait', ms: 100 }],
      requestKey: 'k-play-f1',
    })], sid)
    const sel = await pe(['runtime.selection', JSON.stringify({ attachment: played.attachment })], sid)
    assert.equal(sel.paused, true)
    assert.equal(sel.editable, true)
  } finally {
    if (sid && instance) {
      await pe(['runtime.close', JSON.stringify({ instance, requestKey: 'k-play-close' })], sid).catch(() => {})
    }
    if (sid) {
      await pe(['session.close', JSON.stringify({ requestKey: 'k-play-sess-close' })], sid).catch(() => {})
    }
    await fs.rm(work, { recursive: true, force: true }).catch(() => {})
  }
})
