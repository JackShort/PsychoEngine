// End-to-end Playwright + WebGPU verification for live graphics settings:
// runtime.open -> read vs control access gating -> runtime.graphics (instant
// per-category overrides + live renderer.shading/upscaling verification + F1
// paused mode compatibility + live quality tier reconnect + resetAll) -> clean export.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { engineFile } from '../runtime/harness.mjs'

const execFileAsync = promisify(execFile)
const ROOT = path.resolve(fileURLToPath(new URL('../..', import.meta.url)))
const ENGINE = engineFile(ROOT)

async function pe(args, session = null) {
  const argv = session ? ['--session', session, ...args] : args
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

test('live runtime.graphics gates controls, changes shading and restores fixed resolution', { timeout: 240_000 }, async () => {
  const work = await fs.mkdtemp(path.join(os.tmpdir(), 'pe-live-graphics-'))
  const proj = path.join(work, 'demo')
  let sid = null
  let instance = null
  try {
    const created = await pe(['project.create', JSON.stringify({ path: proj, template: 'blank', requestKey: 'k-create' })])
    const opened = await pe(['session.open', JSON.stringify({ project: proj, branch: 'main', requestKey: 'k-open' })])
    sid = opened.session

    const build = await buildRevision(sid, created.revision, 'k-build')
    const run = await pe([
      'runtime.open',
      JSON.stringify({
        build: build.build,
        width: 960,
        height: 540,
        profile: 'standard',
        controls: true,
        editable: true,
        requestKey: 'k-run',
      }),
    ], sid)
    instance = run.instance

    const readAtt = (await pe(['runtime.attach', JSON.stringify({ instance, access: 'read', requestKey: 'k-read-att' })], sid)).attachment
    const ctrlAtt = (await pe(['runtime.attach', JSON.stringify({ instance, access: 'control', requestKey: 'k-ctrl-att' })], sid)).attachment

    // 1. Automatic quality and a fixed internal resolution are independent.
    const initial = await pe(['runtime.graphics', JSON.stringify({ attachment: readAtt })], sid)
    assert.equal(initial.display.profile, 'standard')
    assert.equal(initial.display.resolution, 1)
    assert.equal(initial.graphics.customized, false)
    assert.equal(initial.graphics.shadows, 'auto')
    assert.equal(initial.graphics.ambientOcclusion, 'auto')
    assert.equal(initial.shading.ambientOcclusion.enabled, true)
    assert.equal(initial.shading.ambientOcclusion.depthTaps, 24)
    assert.equal(initial.shading.upscaling.mode, 'tsr')
    assert.equal(initial.shading.postProcess.bloom, true)
    assert.equal(initial.shading.geometry.clusterErrorScale, 1)
    assert.ok(Array.isArray(initial.graphicsOptions.shadows))

    // 2. Mutating on read-only attachment is rejected cleanly.
    await assert.rejects(
      pe(['runtime.graphics', JSON.stringify({ attachment: readAtt, shadows: 'low' })], sid),
      /runtime_read_only|control attachment/i,
    )

    // 3. Mutating per-category settings on control attachment applies live on GPU without reconnect.
    const tuned = await pe([
      'runtime.graphics',
      JSON.stringify({
        attachment: ctrlAtt,
        shadows: 'low',
        ambientOcclusion: 'off',
        reflections: 'low',
        geometry: 'low',
        surfaceDetail: 'low',
        postProcess: 'low',
        bloom: 'on',
        antiAliasing: 'fxaa',
        resolution: 0.75,
        frameLimit: 60,
        requestKey: 'k-tune-1',
      }),
    ], sid)
    assert.equal(tuned.reconnected, false)
    assert.ok(tuned.audit > 0)
    assert.equal(tuned.graphics.customized, true)
    assert.equal(tuned.graphics.shadows, 'low')
    assert.equal(tuned.graphics.ambientOcclusion, 'off')
    assert.equal(tuned.graphics.bloom, 'on')
    assert.equal(tuned.display.antiAliasing, 'fxaa')
    assert.equal(tuned.display.resolution, 0.75)
    assert.equal(tuned.display.frameLimit, 60)
    // Verify real GPU renderer report reflects every applied toggle.
    assert.equal(tuned.shading.ambientOcclusion.enabled, false)
    assert.equal(tuned.shading.sunDetail.enabled, false)
    assert.equal(tuned.shading.localSoftShadows.enabled, false)
    assert.equal(tuned.shading.localShadowMaps.enabled, false)
    assert.equal(tuned.shading.meshTracing.requested, false)
    assert.equal(tuned.shading.refraction.enabled, false)
    assert.equal(tuned.shading.parallax.enabled, false)
    assert.equal(tuned.shading.geometry.clusterErrorScale, 3)
    assert.equal(tuned.shading.postProcess.bloom, true)
    assert.equal(tuned.shading.postProcess.motionBlur, false)
    assert.equal(tuned.shading.postProcess.depthOfField, false)
    assert.equal(tuned.shading.upscaling.mode, 'fxaa')

    // 4. Low AO mode reduces depth taps from 24 to 12 while keeping AO enabled.
    const lowAo = await pe([
      'runtime.graphics',
      JSON.stringify({ attachment: ctrlAtt, ambientOcclusion: 'low', requestKey: 'k-ao-low' }),
    ], sid)
    assert.equal(lowAo.shading.ambientOcclusion.enabled, true)
    assert.equal(lowAo.shading.ambientOcclusion.quality, 'low')
    assert.equal(lowAo.shading.ambientOcclusion.depthTaps, 12)

    // 5. runtime.query with parts:["display","renderer"] observes the updated settings.
    const queried = await pe([
      'runtime.query',
      JSON.stringify({ attachment: readAtt, parts: ['display', 'renderer'] }),
    ], sid)
    assert.equal(queried.display.antiAliasing, 'fxaa')
    assert.equal(queried.display.graphics.ambientOcclusion, 'low')
    assert.equal(queried.renderer.shading.ambientOcclusion.depthTaps, 12)

    // 6. Works cleanly while paused in F1 live-edit mode, and switching quality tier reconnects cleanly.
    await pe(['runtime.edit', JSON.stringify({ attachment: ctrlAtt, paused: true, requestKey: 'k-pause' })], sid)
    const switched = await pe([
      'runtime.graphics',
      JSON.stringify({ attachment: ctrlAtt, quality: 'compact', requestKey: 'k-compact' }),
    ], sid)
    assert.equal(switched.reconnected, true)
    assert.equal(switched.display.profile, 'compact')
    assert.equal(switched.display.quality, 'compact')
    assert.equal(switched.graphics.customized, false)

    assert.equal(switched.display.resolution, 0.75)
    const optedIn = await pe([
      'runtime.graphics',
      JSON.stringify({ attachment: ctrlAtt, resolution: 'auto', requestKey: 'k-dynamic' }),
    ], sid)
    assert.equal(optedIn.display.resolution, 'auto')

    // 7. resetAll restores automatic quality, fixed scale, TSR and default shading.
    const restored = await pe([
      'runtime.graphics',
      JSON.stringify({ attachment: ctrlAtt, resetAll: true, requestKey: 'k-reset' }),
    ], sid)
    assert.equal(restored.display.quality, 'auto')
    assert.equal(restored.display.profile, 'standard')
    assert.equal(restored.display.antiAliasing, 'tsr')
    assert.equal(restored.display.resolution, 1)
    assert.equal(restored.graphics.customized, false)
    assert.equal(restored.shading.ambientOcclusion.enabled, true)
    assert.equal(restored.shading.ambientOcclusion.depthTaps, 24)
    assert.equal(restored.shading.upscaling.mode, 'tsr')

    // 8. Zero browser errors occurred during the entire session.
    const listAfter = await pe(['runtime.list'], sid)
    const liveRow = listAfter.instances.find(i => i.instance === instance)
    assert.deepEqual(liveRow?.status?.errors || [], [], 'expected zero browser errors')

    // 9. Standalone export never includes live studio display hooks.
    await pe(['export.web', JSON.stringify({ path: 'dist/web', revision: created.revision, requestKey: 'k-export' })], sid)
    const exportDir = path.join(proj, 'dist', 'web')
    for (const entry of await fs.readdir(exportDir, { withFileTypes: true })) {
      if (!entry.isFile() || !/\.(mjs|js|html|json|css)$/.test(entry.name)) continue
      const body = await fs.readFile(path.join(exportDir, entry.name), 'utf8')
      assert.equal(body.includes('__studioDisplay'), false, `${entry.name} must not contain dev hook`)
      assert.equal(body.includes('tools/live'), false, `${entry.name} must not reference tools/live`)
    }
  } finally {
    if (sid && instance) {
      await pe(['runtime.close', JSON.stringify({ instance, requestKey: 'k-close' })], sid).catch(() => {})
    }
    await fs.rm(work, { recursive: true, force: true }).catch(() => {})
  }
})
