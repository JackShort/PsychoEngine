import '../runtime/display-player.mjs'
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {
  Resolution,
  Cadence,
  GraphicsSettings,
  GRAPHICS_OPTIONS,
  QUALITY_MODES,
  ANTI_ALIASING_MODES,
  displayPreferences,
  startupPreferences,
  deviceProfile,sceneSize,
  shadowCacheBudget,
} from '../../web/resolution.mjs'

const hostSrc = readFileSync(new URL('../../web/platform.mjs', import.meta.url), 'utf8')
const block = (a, b) => hostSrc.slice(hostSrc.indexOf(a), hostSrc.indexOf(b, hostSrc.indexOf(a)))

function makeHost(saved = new Map(), resizeAtConnection = null) {
  const storage = {
    getItem: k => (saved.has(k) ? saved.get(k) : null),
    setItem: (k, v) => saved.set(k, String(v)),
    removeItem: k => saved.delete(k),
  }
  const sent = []
  const ctx = {
    resizeAtConnection,
    Resolution,
    Cadence,
    GraphicsSettings,
    GRAPHICS_OPTIONS,
    QUALITY_MODES,
    ANTI_ALIASING_MODES,
    displayPreferences,
    startupPreferences,
    deviceProfile,sceneSize,
    shadowCacheBudget,
    phone: () => false,
    outputOptions: () => ({ output: 'auto', displayRange: 'standard' }),
    storeOutput: mode => {
      if (!['auto', 'sdr', 'hdr'].includes(mode)) return false
      storage.setItem('game.renderer.output', mode)
      return true
    },
    localStorage: storage,
    innerWidth: 1920,
    innerHeight: 1080,
    devicePixelRatio: 1,
    navigator: { hardwareConcurrency: 8 },
    stereo: null,
    ready: true,
    busy: false,
    telemetry: { output: { mode: 'sdr' } },
    settings: { scale: 1 },
    presented: [],
    getComputedStyle: () => ({}),
    document: { querySelector: () => null },
    byId() {},
    sample: (items, msg) => items.push(msg),
    errors: [],
    windowDisplay: () => ({ windowMode: 'windowed', windowModes: ['windowed'], windowPending: false, windowError: null }),
    // The code under test runs in a realm of its own, whose objects are never equal to those here.
    send: (op, fields) => sent.push(structuredClone({ op, ...fields })),
  }
  const api = vm.runInNewContext(
    [
      block('function preference(', 'let worker,game,hud').replace(/\bexport function /g, 'function '),
      block('function size()', '// Drop device state'),
      block('function command(', 'function pollDevices('),
      block('export function displayControl()', 'export function inspect()').replace(/\bexport function /g, 'function '),
      `if (resizeAtConnection) [innerWidth,innerHeight]=resizeAtConnection
      restoreDisplay()
      let view = size()
      renderFeatures = { spatial: true, antiAliasing: true }
      const ctrl = displayControl()
      ;({
        ctrl, displayInputs,
        read: graphicsDisplay,
        command: (name, data) => command({ kind: 'platform', name, data }),
        compile: () => graphicsSettings.compile(resolution.shading),
        get profile() { return profile },
        get qualityChoice() { return qualityChoice },
        get view() { return view },
        get busy() { return busy },
      })`,
    ].join('\n'),
    ctx,
  )
  return { api, ctx, sent, saved }
}

test('GraphicsSettings defaults to auto, validates atomically, compiles relief precedence, and persists', () => {
  const g = new GraphicsSettings()
  assert.equal(g.customized, false)
  assert.equal(g.toStored(), null)
  assert.deepEqual(g.compile(null), { shading: null, clusterErrorScale: null })

  // Automatic relief passes through when groups are auto.
  const relief = { meshTracing: false, sunDetail: false, softShadows: false, ambientOcclusion: false }
  assert.deepEqual(g.compile(relief), { shading: relief, clusterErrorScale: null })

  // Explicit player groups override relief while auto groups still follow relief.
  g.applyPatch({
    shadows: 'high',
    ambientOcclusion: 'low',
    postProcess: 'low',
    bloom: true,
    geometry: 'low',
    surfaceDetail: 'medium',
  })
  assert.equal(g.customized, true)
  const compiled = g.compile(relief)
  assert.equal(compiled.clusterErrorScale, 3.0)
  assert.equal(compiled.shading.meshTracing, false, 'auto reflections still accept relief')
  assert.equal(compiled.shading.sunDetail, true, 'explicit shadows override relief')
  assert.equal(compiled.shading.softShadows, true)
  assert.equal(compiled.shading.ambientOcclusion, true)
  assert.equal(compiled.shading.ambientOcclusionQuality, 'low')
  assert.equal(compiled.shading.bloom, true, 'individual bloom toggle overrides postProcess=low')
  assert.equal(compiled.shading.motionBlur, false)
  assert.equal(compiled.shading.depthOfField, false)
  assert.equal(compiled.shading.tsrSharpening, false)
  assert.equal(compiled.shading.parallax, false)
  assert.equal(compiled.shading.decals, true)

  // Atomic validation rejects invalid updates without mutating state.
  const before = g.model()
  assert.throws(() => g.applyPatch({ shadows: 'low', bogus: 'high' }))
  assert.throws(() => g.applyPatch({ shadows: 'off' }))
  assert.throws(() => g.applyPatch({ ambientOcclusion: 'medium' }))
  assert.throws(() => g.applyPatch({ bloom: 'maybe' }))
  assert.deepEqual(g.model(), before)

  // Storage round-trip and lenient recovery from corrupted JSON.
  const stored = g.toStored()
  assert.deepEqual(GraphicsSettings.fromStored(stored).model(), before)
  assert.equal(GraphicsSettings.fromStored('{broken').customized, false)
  assert.equal(GraphicsSettings.fromStored('{"shadows":"low","bad":"nope"}').shadows, 'low')

  // Reset clears all custom groups and can combine with fresh overrides.
  g.applyPatch({ reset: true, reflections: 'low' })
  assert.equal(g.shadows, 'auto')
  assert.equal(g.reflections, 'low')
  assert.equal(g.compile(null).shading.refraction, false)
  g.applyPatch({ reset: true })
  assert.equal(g.customized, false)
  assert.equal(g.toStored(), null)
})

test('web player supports command("graphics"), command("quality"), and persists across reload', () => {
  const saved = new Map()
  const { api, ctx, sent } = makeHost(saved)

  assert.equal(api.profile, 'standard')
  assert.equal(api.qualityChoice, 'auto')
  assert.equal(api.read().graphics.customized, false)
  assert.deepEqual([...api.read().qualityModes], [...QUALITY_MODES])

  // Player tweaks individual graphics groups -> persisted, no worker reconnect.
  api.command('graphics', { shadows: 'low', ambientOcclusion: 'off', geometry: 'medium', motionBlur: 'off' })
  assert.equal(ctx.errors.length, 0)
  assert.equal(sent.length, 0)
  assert.equal(api.read().graphics.shadows, 'low')
  assert.equal(api.read().graphics.ambientOcclusion, 'off')
  assert.equal(api.read().graphics.geometry, 'medium')
  assert.equal(api.read().graphics.motionBlur, 'off')
  assert.equal(api.read().graphics.customized, true)
  const compiled = api.compile()
  assert.equal(compiled.clusterErrorScale, 1.75)
  assert.equal(compiled.shading.localShadowMaps, false)
  assert.equal(compiled.shading.ambientOcclusion, false)
  assert.equal(compiled.shading.motionBlur, false)

  // Reboot restores persisted graphics settings cleanly.
  const reboot = makeHost(saved).api
  assert.equal(reboot.read().graphics.shadows, 'low')
  assert.equal(reboot.read().graphics.ambientOcclusion, 'off')
  assert.equal(reboot.read().graphics.geometry, 'medium')
  assert.equal(reboot.read().graphics.motionBlur, 'off')

  // Selecting an overall quality tier resets custom graphics overrides (Unreal behavior)
  // and reconnects the worker with the new profile.
  api.command('quality', { mode: 'compact' })
  assert.equal(api.profile, 'compact')
  assert.equal(api.qualityChoice, 'compact')
  assert.equal(api.read().graphics.customized, false)
  assert.equal(saved.get('game.renderer.profile'), 'compact')
  assert.equal(saved.has('game.renderer.graphics'), false)
  assert.deepEqual(sent.at(-1), { op: 'quality', quality: 'compact', traces: true })

  // Invalid commands report clean errors and leave state intact.
  api.command('quality', { mode: 'extreme' })
  api.command('graphics', { unknownKey: 'low' })
  api.command('vsync', { mode: 'off' })
  assert.equal(ctx.errors.length, 3)
  assert.equal(api.profile, 'compact')
})

test('live displayControl applies session-scoped settings without polluting localStorage unless persist=true', () => {
  const saved = new Map()
  const { api, sent } = makeHost(saved)

  const res = api.ctrl.apply({
    shadows: 'low',
    ambientOcclusion: 'off',
    antiAliasing: 'fxaa',
    resolution: 0.75,
    frameLimit: 60,
    shadowCacheMiB: 8,
  })
  assert.equal(res.reconnected, false)
  assert.equal(saved.size, 0, 'session-scoped live tweaks must not write to localStorage')
  assert.equal(res.display.graphics.shadows, 'low')
  assert.equal(res.display.graphics.ambientOcclusion, 'off')
  assert.equal(res.display.antiAliasing, 'fxaa')
  assert.equal(res.display.resolution, 0.75)
  assert.equal(res.display.frameLimit, 60)
  assert.equal(res.display.shadowCacheMiB, 8)

  // Quality tier switch in live mode reconnects worker and preserves explicit overrides when sent together.
  const qRes = api.ctrl.apply({ quality: 'high', shadows: 'medium' })
  assert.equal(qRes.reconnected, true)
  assert.equal(qRes.display.profile, 'high')
  assert.equal(qRes.display.graphics.shadows, 'medium')
  assert.equal(saved.size, 0)
  assert.deepEqual(sent.at(-1), { op: 'quality', quality: 'high', traces: true })

  // Reset restores fixed rendering while leaving automatic quality and cadence independent.
  const reset = api.ctrl.apply({ resetAll: true })
  assert.equal(reset.display.quality, 'auto')
  assert.equal(reset.display.profile, 'standard')
  assert.equal(reset.display.antiAliasing, 'tsr')
  assert.equal(reset.display.resolution, 1)
  assert.equal(reset.display.scale, 1)
  assert.equal(reset.display.frameLimit, 'auto')
  assert.equal(reset.display.shadowCacheMiB, 'auto')
  assert.equal(reset.display.graphics.customized, false)
  assert.equal(saved.size, 0)

  // Explicit persist: true writes to localStorage.
  api.ctrl.apply({ shadows: 'low', antiAliasing: 'off' }, { persist: true })
  assert.equal(saved.get('game.renderer.antiAliasing'), 'off')
  assert.match(saved.get('game.renderer.graphics'), /"shadows":"low"/)
})

test('distant caster detail round-trips without changing the shadow profile', () => {
  const g = new GraphicsSettings()
  assert.equal(g.model().distantCasterLod, 'auto')
  g.applyPatch({distantCasterLod:true})
  assert.deepEqual(JSON.parse(g.toStored()), {distantCasterLod:'on'})
  assert.deepEqual(GraphicsSettings.fromStored(g.toStored()).compile().shading, {distantCasterLod:true})
  g.applyPatch({distantCasterLod:'off'})
  assert.equal(g.compile({distantCasterLod:true}).shading.distantCasterLod, false)
  g.applyPatch({reset:true})
  assert.equal(g.compile().shading, null)
})

test('extended compact light grid round-trips without changing geometry settings', () => {
  const g = new GraphicsSettings()
  assert.equal(g.model().extendedLightGrid, 'auto')
  g.applyPatch({extendedLightGrid:true})
  assert.deepEqual(JSON.parse(g.toStored()), {extendedLightGrid:'on'})
  assert.deepEqual(GraphicsSettings.fromStored(g.toStored()).compile().shading, {extendedLightGrid:true})
  g.applyPatch({extendedLightGrid:'off'})
  assert.equal(g.compile({extendedLightGrid:true}).shading.extendedLightGrid, false)
  g.applyPatch({reset:true})
  assert.equal(g.compile().shading, null)
})

test('the outer sun cascade is optional across storage, relief and reset', () => {
  const g = new GraphicsSettings()
  assert.equal(g.model().outerSunCascade, 'auto')
  g.applyPatch({outerSunCascade:true})
  assert.deepEqual(JSON.parse(g.toStored()), {outerSunCascade:'on'})
  assert.equal(GraphicsSettings.fromStored(g.toStored()).compile().shading.outerSunCascade, true)
  g.applyPatch({outerSunCascade:'off'})
  assert.equal(g.compile({outerSunCascade:true}).shading.outerSunCascade, false)
  g.applyPatch({reset:true})
  assert.equal(g.compile().shading, null)
})

test('only a chosen dynamic scale survives a fresh web session and Reset returns to fixed', () => {
  const saved=new Map()
  const {api}=makeHost(saved)
  assert.equal(api.ctrl.read().resolution,1)
  assert.equal(api.ctrl.read().scale,1)
  api.ctrl.apply({resolution:'auto'},{persist:true})
  assert.equal(saved.get('game.renderer.resolution'),'auto')
  const restored=makeHost(saved).api
  assert.equal(restored.ctrl.read().resolution,'auto')
  assert.equal(restored.ctrl.read().scale,.88)
  restored.ctrl.apply({resetAll:true},{persist:true})
  assert.equal(saved.has('game.renderer.resolution'),false)
  assert.equal(makeHost(saved).api.ctrl.read().resolution,1)
})

test('a resize during startup changes the viewport without splitting the worker and page profiles', () => {
  const stored = new Map([['game.renderer.cadence','90'],['game.renderer.resolution','0.72'],
    ['game.renderer.graphics','{"ambientOcclusion":"low"}'],['game.renderer.shadowCacheMiB','0']])
  const { api } = makeHost(stored,[600,400])
  assert.equal(api.displayInputs.w,1920)
  assert.equal(api.profile,'standard')
  assert.deepEqual([...api.view.viewport.size],[600,400])
  assert.equal(api.ctrl.read().scale,.72)
  assert.equal(api.ctrl.read().targetHz,90)
  assert.equal(api.ctrl.read().shadowCacheMiB,0)
  assert.equal(api.ctrl.read().graphics.ambientOcclusion,'low')
  assert.equal(api.ctrl.apply({quality:'compact'}).display.scale,.72)
  assert.equal(api.ctrl.read().targetHz,90)
})

test('reflections asked for later open a renderer with rays, once, and only where there can be any', () => {
  const low = new Map([['game.renderer.graphics', JSON.stringify({ reflections: 'low' })]])
  const { api, sent } = makeHost(new Map(low))
  api.command('graphics', { ambientOcclusion: 'low' })
  assert.deepEqual(sent, [])
  api.command('graphics', { reflections: 'high' })
  assert.deepEqual(sent, [{ op: 'output', output: { traces: true } }])
  assert.equal(api.busy, true)
  api.command('graphics', { reflections: 'low' })
  api.command('graphics', { reflections: 'high' })
  assert.equal(sent.length, 1, 'the scene stays until the renderer opens anew')

  const settings = makeHost(new Map(low))
  assert.equal(settings.api.ctrl.apply({ reflections: 'high' }).reconnected, true)
  assert.deepEqual(settings.sent, [{ op: 'output', output: { traces: true } }])

  // One new renderer is enough for a new quality and rays together.
  const both = makeHost(new Map(low))
  assert.equal(both.api.ctrl.apply({ quality: 'high', reflections: 'high' }).reconnected, true)
  assert.deepEqual(both.sent, [{ op: 'quality', quality: 'high', traces: true }])
  const without = makeHost(new Map(low))
  without.api.ctrl.apply({ quality: 'high', keepOverrides: true })
  assert.deepEqual(without.sent, [{ op: 'quality', quality: 'high', traces: false }])

  const compact = makeHost(new Map([...low, ['game.renderer.profile', 'compact']]))
  compact.api.command('graphics', { reflections: 'high' })
  assert.deepEqual(compact.sent, [])
})
