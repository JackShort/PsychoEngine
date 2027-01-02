import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  normalizeShaderTokens,
  stripWgslLineComments,
  matchShaderLabel,
  spliceOriginalWgsl,
  hunkSpliceWgsl,
  applyShaderOverrides,
  createShaderOverrideRuntime,
} from '../runtime/shader-override.mjs'
import {
  formatCaptureAtLabel,
  buildGameplayTimeline,
  passOverlapSummary,
} from '../runtime/profile.mjs'
import { startReport, summarizeGpuPassTimings } from '../runtime/start-report.mjs'

test('label matching handles core aliases, prefixes, plugin paths, camelCase, and generic stem guards', () => {
  assert.deepEqual(normalizeShaderTokens('pe_render_screen'), ['screen'])
  assert.deepEqual(normalizeShaderTokens('pe-atmosphere.clouds'), ['atmosphere', 'clouds'])
  assert.deepEqual(normalizeShaderTokens('pe-atmosphere.stormResolve'), ['atmosphere', 'storm', 'resolve'])

  // Core engine human labels -> shader stems
  assert.equal(matchShaderLabel('image formation', { name: 'screen', targets: ['screen'] }), true)
  assert.equal(matchShaderLabel('image formation', { name: 'packages/render/shaders/screen.wgsl', targets: ['packages/render/shaders/screen.wgsl'] }), true)
  assert.equal(matchShaderLabel('visual and forward', { name: 'main', targets: ['main'] }), true)
  assert.equal(matchShaderLabel('volumetric clouds', { name: 'clouds', targets: ['clouds'] }), true)
  assert.equal(matchShaderLabel('pe-atmosphere.clouds', { name: 'atmosphere/clouds', targets: ['atmosphere/clouds'] }), true)
  assert.equal(matchShaderLabel('pe-atmosphere.stormResolve', { name: 'storm_resolve', targets: ['storm_resolve'] }), true)
  assert.equal(matchShaderLabel('pe_vis_raster', { name: 'vis_raster.wgsl', targets: ['vis_raster.wgsl'] }), true)

  // Plugin-qualified `common.wgsl` MUST NOT match another plugin's `common`
  const oceanCommon = { name: 'plugins/ocean/shaders/common.wgsl', targets: ['plugins/ocean/shaders/common.wgsl', 'ocean/common'] }
  assert.equal(matchShaderLabel('pe-ocean.common', oceanCommon), true)
  assert.equal(matchShaderLabel('pe-atmosphere.common', oceanCommon), false)
  assert.equal(matchShaderLabel('pe-fluids.common', oceanCommon), false)
})

test('exact substring splice preserves preambles, #defines, and common headers in concatenated modules', () => {
  const preamble = 'enable f16;\nalias hp = f16;\nstruct Frame { time: f32 }\n'
  const common = 'fn ocean_wave(p: vec2f) -> f32 { return sin(p.x); }\n'
  const origSurface = '@fragment fn fs_main() -> @location(0) vec4f { return vec4f(ocean_wave(vec2f(1.0)), 0.0, 0.0, 1.0); }\n'
  const editedSurface = '@fragment fn fs_main() -> @location(0) vec4f { return vec4f(0.0, 1.0, ocean_wave(vec2f(1.0)), 1.0); }\n'
  const combined = preamble + common + origSurface

  const res = spliceOriginalWgsl(combined, origSurface, editedSurface)
  assert.equal(res.matched, true)
  assert.equal(res.mode, 'splice')
  assert.equal(res.code, preamble + common + editedSurface)
  assert.ok(res.code.includes('enable f16;'))
  assert.ok(res.code.includes('fn ocean_wave'))

  // CRLF line endings normalize cleanly
  const crlfRes = spliceOriginalWgsl(combined, origSurface.replace(/\n/g, '\r\n'), editedSurface)
  assert.equal(crlfRes.matched, true)
  assert.equal(crlfRes.code, preamble + common + editedSurface)
})

test('chaining multiple overrides splices both air.wgsl and screen.wgsl inside image formation', () => {
  const head = 'alias hp = f32;\nstruct Frame { view: mat4x4f }\n'
  const origAir = 'fn air_scatter(d: f32) -> f32 { return exp(-d * 0.01); }\n'
  const newAir = 'fn air_scatter(d: f32) -> f32 { return exp(-d * 0.05); }\n'
  const origScreen = '@fragment fn fs_tonemap() -> @location(0) vec4f { return vec4f(air_scatter(10.0)); }\n'
  const newScreen = '@fragment fn fs_tonemap() -> @location(0) vec4f { return vec4f(air_scatter(10.0) * 2.0); }\n'

  const overrides = [
    { name: 'air', targets: ['air'], code: newAir, originalCode: origAir },
    { name: 'screen', targets: ['screen'], code: newScreen, originalCode: origScreen },
  ]
  const matches = []
  const applied = applyShaderOverrides('image formation', head + origAir + origScreen, overrides, (i, lbl, mode) => {
    matches.push({ i, lbl, mode })
  })
  assert.equal(applied.changed, true)
  assert.equal(applied.code, head + newAir + newScreen)
  assert.deepEqual(matches, [
    { i: 0, lbl: 'image formation', mode: 'splice' },
    { i: 1, lbl: 'image formation', mode: 'splice' },
  ])
})

test('hunk-splice patches multi-site edits inside main.wgsl while preserving expanded OE markers', () => {
  const origMain = [
    'fn surface_albedo(uv: vec2f) -> vec3f {',
    '  let base = vec3f(0.5, 0.5, 0.5);',
    '  return base;',
    '}',
    '/*OE_DETAIL_PAIR*/',
    'fn mid_helper(x: f32) -> f32 {',
    '  let a = x * 2.0;',
    '  return a + 1.0;',
    '}',
    '/*OE_STREAM_VISUAL*/',
    'fn finish_surface_lighting(c: vec3f) -> vec4f {',
    '  let tone = c * 1.0;',
    '  return vec4f(tone, 1.0);',
    '}',
  ].join('\n')

  // Runtime expanded both OE markers AND added a Frame preamble
  const runtimeModule = [
    'alias hp = f32;',
    'struct Frame { exposure: f32 }',
    'fn surface_albedo(uv: vec2f) -> vec3f {',
    '  let base = vec3f(0.5, 0.5, 0.5);',
    '  return base;',
    '}',
    'let detail_expanded = textureSampleLevel(tile_1024, s, p, 0, 0.0);',
    'fn mid_helper(x: f32) -> f32 {',
    '  let a = x * 2.0;',
    '  return a + 1.0;',
    '}',
    'if (instance.refs.w & 0x80000000u) != 0u { o.p = deformed; }',
    'fn finish_surface_lighting(c: vec3f) -> vec4f {',
    '  let tone = c * 1.0;',
    '  return vec4f(tone, 1.0);',
    '}',
  ].join('\n')

  // Developer edited BOTH top and bottom of main.wgsl without touching the OE markers
  const editedMain = origMain
    .replace('let base = vec3f(0.5, 0.5, 0.5);', 'let base = vec3f(1.0, 0.2, 0.1);')
    .replace('let tone = c * 1.0;', 'let tone = c * 1.75;')

  const res = hunkSpliceWgsl(runtimeModule, origMain, editedMain, { labelMatched: true })
  assert.equal(res.matched, true)
  assert.equal(res.mode, 'hunk-splice')
  assert.ok(res.code.includes('let base = vec3f(1.0, 0.2, 0.1);'))
  assert.ok(res.code.includes('let tone = c * 1.75;'))
  // Expanded OE markers and Frame preamble MUST remain intact!
  assert.ok(res.code.includes('let detail_expanded = textureSampleLevel'))
  assert.ok(res.code.includes('if (instance.refs.w & 0x80000000u) != 0u'))
  assert.ok(res.code.includes('struct Frame { exposure: f32 }'))
})

test('full replacement fallback applies on label match and avoids duplicating Frame preamble', () => {
  const fullOverride = 'alias hp = f32;\nstruct Frame { x: f32 }\n@fragment fn fs() -> @location(0) vec4f { return vec4f(1.0); }\n'
  const origFragment = '@fragment fn fs() -> @location(0) vec4f { return vec4f(0.0); }\n'
  const runtimeMod = 'alias hp = f32;\nstruct Frame { x: f32 }\n' + origFragment

  const spliced = spliceOriginalWgsl(runtimeMod, origFragment, fullOverride)
  assert.equal(spliced.matched, false)
  assert.equal(spliced.fullModuleOverride, true)

  const applied = applyShaderOverrides('image formation', runtimeMod, [
    { name: 'screen', targets: ['screen'], code: fullOverride, originalCode: origFragment },
  ])
  assert.equal(applied.changed, true)
  assert.equal(applied.code, fullOverride)
})

test('GPUDevice.prototype interceptor captures WGSL getCompilationInfo errors and unmatched shaders', async () => {
  const overrides = [
    { name: 'pe_debug_draw', path: '/tmp/debug.wgsl', targets: ['pe_debug_draw'], code: '@fragment fn broken( -> vec4f {}' },
    { name: 'nonexistent_pass', path: '/tmp/missing.wgsl', targets: ['nonexistent_pass'], code: '// unused' },
  ]
  const rt = createShaderOverrideRuntime(overrides)
  const received = []
  class FakeGPUDevice {
    createShaderModule(desc) {
      received.push(desc)
      return {
        async getCompilationInfo() {
          if (desc.code.includes('broken(')) {
            return { messages: [{ type: 'error', lineNum: 1, linePos: 22, message: "expected ')' for function parameters" }] }
          }
          return { messages: [] }
        },
      }
    }
  }
  rt.patchDevicePrototype(FakeGPUDevice.prototype)
  const dev = new FakeGPUDevice()
  dev.createShaderModule({ label: 'pe_debug_draw', code: '@fragment fn ok() -> @location(0) vec4f { return vec4f(1.0); }' })
  dev.createShaderModule({ label: 'pe_portable_ui', code: '@vertex fn vs() -> @builtin(position) vec4f { return vec4f(0.0); }' })
  await rt.waitPending()

  assert.equal(received[0].code, '@fragment fn broken( -> vec4f {}')
  assert.equal(received[1].code, '@vertex fn vs() -> @builtin(position) vec4f { return vec4f(0.0); }')
  const snap = rt.snapshot()
  assert.equal(snap.shaderOverrides.length, 2)
  assert.equal(snap.shaderOverrides[0].matchedCount, 1)
  assert.deepEqual(snap.shaderOverrides[0].matchedLabels, ['pe_debug_draw'])
  assert.equal(snap.shaderOverrides[0].mode, 'replace')
  assert.equal(snap.shaderOverrides[1].matchedCount, 0)
  assert.equal(snap.shaderOverrides[1].mode, 'unmatched')
  assert.deepEqual(snap.unmatchedShaders, ['nonexistent_pass'])
  assert.equal(snap.compileErrors.length, 1)
  assert.ok(snap.compileErrors[0].includes("pe_debug_draw"))
  assert.ok(snap.compileErrors[0].includes(':1:22:'))
  assert.deepEqual(snap.seenLabels, ['pe_debug_draw', 'pe_portable_ui'])
})

test('buildGameplayTimeline merges actions and timed captures in chronological order and validates bounds', () => {
  assert.equal(formatCaptureAtLabel(1), 'at-1s')
  assert.equal(formatCaptureAtLabel(2.5), 'at-2.5s')
  assert.equal(formatCaptureAtLabel(0.25), 'at-0.25s')
  assert.equal(formatCaptureAtLabel(3.14159), 'at-3.142s')

  const schedule = [
    { at: 0.2, key: 'KeyW' },   // 2000 ms for duration=10
    { at: 0.5, key: 'Space' },  // 5000 ms for duration=10
  ]
  const timeline = buildGameplayTimeline(schedule, [5, 1, 2.5, 1.0], 10)
  assert.deepEqual(
    timeline.map(e => e.kind === 'action' ? `action:${e.action.key}@${e.timeMs}` : `capture:${e.label}@${e.timeMs}`),
    [
      'capture:at-1s@1000',
      'action:KeyW@2000',
      'capture:at-2.5s@2500',
      'action:Space@5000',
      'capture:at-5s@5000',
    ],
  )

  assert.throws(() => buildGameplayTimeline([], [12], 10), /Invalid captureAt timestamp/)
  assert.throws(() => buildGameplayTimeline([], [-0.5], 10), /Invalid captureAt timestamp/)
})

test('passOverlapSummary, summarizeGpuPassTimings, and startReport expose per-pass GPU timings and shader status', () => {
  // columns.gpu: [frame, gpu, culling, shadowNear, shadowFar, giUpdate, forward, pyramid, atmosphere, reconstruct, bloom, transfer]
  const gpuRows = [
    [1, 4.0, 0.2, 0.5, 0.3, 0.4, 1.6, 0.1, 0.3, 0.3, 0.2, 0.1],
    [2, 5.0, 0.3, 0.6, 0.4, 0.5, 2.0, 0.2, 0.3, 0.4, 0.2, 0.1],
    [3, 4.5, 0.25, 0.55, 0.35, 0.45, 1.8, 0.15, 0.3, 0.35, 0.2, 0.1],
  ]
  const buffers = [
    {
      frame: 2,
      programs: {
        stages: [
          { id: 'forward', executing: true, timing: { gpuMs: 1.9 } },
          { id: 'shadowNear', executing: true, timing: { gpuMs: 0.55 } },
        ],
      },
      timing: {
        totalMs: 4.5,
        unionMs: 4.4,
        overlapRatio: 1.02,
        passes: [
          { label: 'visual and forward', rawMs: 1.85, exclusiveMs: 1.7, attributedMs: 1.8 },
          { label: 'image formation', rawMs: 0.5, exclusiveMs: 0.5, attributedMs: 0.5 },
        ],
      },
    },
  ]
  const gpuPasses = passOverlapSummary(gpuRows, buffers)
  assert.equal(gpuPasses.available, true)
  assert.equal(gpuPasses.frames, 3)
  assert.equal(gpuPasses.passes[0].name, 'forward')
  assert.ok(gpuPasses.stages.length === 2)
  assert.ok(gpuPasses.intervals.passes.length === 2)

  const summary = summarizeGpuPassTimings(gpuPasses)
  assert.equal(summary.available, true)
  assert.equal(summary.frames, 3)
  assert.equal(summary.totalMs.p50, 4.5)
  assert.equal(summary.totalMs.p95, 5.0)
  assert.equal(summary.passes[0].name, 'forward')
  assert.equal(summary.passes[0].minMs, 1.6)
  assert.equal(summary.passes[0].p50Ms, 1.8)
  assert.equal(summary.passes[0].p95Ms, 2.0)
  assert.equal(summary.stages[0].name, 'forward')
  assert.equal(summary.intervals.passes[0].name, 'visual and forward')

  // Matched shader + gpuPasses -> passes cleanly with gpuPassTimings + shaderOverrides
  const okReport = startReport({
    checks: [{ assert: 'player.errors', pass: true }],
    metrics: { firstPlayableMs: 800, ticks: 240, rate: 60, seconds: 5 },
    gpuPasses,
    shaderOverrides: [{ name: 'screen', path: '/tmp/screen.wgsl', matchedCount: 1, matchedLabels: ['image formation'], mode: 'splice' }],
  })
  assert.equal(okReport.verdict, 'pass')
  assert.equal(okReport.gpuPassTimings.passes[0].name, 'forward')
  assert.equal(okReport.shaderOverrides[0].matchedCount, 1)
  assert.equal('unmatchedShaders' in okReport, false)

  // Unmatched shader MUST fail loudly so typos never silently pass
  const badReport = startReport({
    checks: [{ assert: 'player.errors', pass: true }],
    metrics: { firstPlayableMs: 800, ticks: 240, rate: 60, seconds: 5 },
    gpuPasses,
    shaderOverrides: [{ name: 'typo_shader', path: '/tmp/typo.wgsl', matchedCount: 0, matchedLabels: [], mode: 'unmatched' }],
    seenShaderLabels: ['image formation', 'visual and forward'],
  })
  assert.equal(badReport.verdict, 'fail')
  assert.deepEqual(badReport.failed, ['shader.unmatched'])
  assert.deepEqual(badReport.unmatchedShaders, ['typo_shader'])
  assert.ok(badReport.reason.includes('typo_shader'))
  assert.ok(badReport.reason.includes('image formation'))
})

test('bare() comment-stripped splice and tree-shaken multi-entry sub-modules preserve unrelated siblings', () => {
  const origWithComments = [
    '// Comment stripped by shader_texts.py::bare()',
    '/*OE_KEEP_MARKER*/',
    '// oe:keep-directive',
    '@fragment fn bloom_down() -> @location(0) vec4f { return vec4f(0.5); }',
    'fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));} // trailing comment',
    '@fragment fn present() -> @location(0) vec4f { return vec4f(sat3(f.grade.xyz), 1.0); }',
  ].join('\n')

  const bare = stripWgslLineComments(origWithComments)
  assert.equal(bare.includes('Comment stripped'), false)
  assert.equal(bare.includes('trailing comment'), false)
  assert.equal(bare.includes('/*OE_KEEP_MARKER*/'), true)
  assert.equal(bare.includes('// oe:keep-directive'), true)

  const edited = origWithComments.replace(
    'fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));}',
    'fn sat3(c:vec3f)->vec3f{return clamp(c*2.0,vec3f(0.),vec3f(1.));}',
  )
  const overrides = [{ name: 'screen', targets: ['screen'], code: edited, originalCode: origWithComments }]

  // 1. Full concatenated bare module splices verbatim
  const fullLinked = 'struct Frame { grade: vec4f }\n@group(0) @binding(0) var<uniform> f: Frame;\n' + bare
  const fullApplied = applyShaderOverrides('image formation', fullLinked, overrides)
  assert.equal(fullApplied.changed, true)
  assert.ok(fullApplied.code.includes('clamp(c*2.0'))
  assert.ok(fullApplied.code.includes('struct Frame { grade: vec4f }'))

  // 2. Tree-shaken sibling sub-module (bloom_down, does NOT use sat3 or Frame) MUST NOT be overwritten
  const bloomSubMod = '@fragment fn bloom_down() -> @location(0) vec4f { return vec4f(0.5); }\n'
  const bloomApplied = applyShaderOverrides('image formation', bloomSubMod, overrides)
  assert.equal(bloomApplied.changed, false)
  assert.equal(bloomApplied.code, bloomSubMod)

  // 3. Tree-shaken `present` sub-module (uses sat3 + Frame, without bloom_down) hunk-splices cleanly
  const presentSubMod = [
    'struct Frame { grade: vec4f }',
    '@group(0) @binding(0) var<uniform> f: Frame;',
    'fn sat3(c:vec3f)->vec3f{return clamp(c,vec3f(0.),vec3f(1.));}',
    '@fragment fn present() -> @location(0) vec4f { return vec4f(sat3(f.grade.xyz), 1.0); }',
  ].join('\n')
  const matches = []
  const presentApplied = applyShaderOverrides('image formation', presentSubMod, overrides, (i, lbl, mode) => matches.push(mode))
  assert.equal(presentApplied.changed, true)
  assert.deepEqual(matches, ['hunk-splice'])
  assert.ok(presentApplied.code.includes('clamp(c*2.0'))
  assert.ok(presentApplied.code.includes('struct Frame { grade: vec4f }'))
})

test('a changed function finds its place in a shader without line breaks, and brings along what the pass left out', () => {
  const source = [
    '@group(0) @binding(0) var<uniform> f: Frame;',
    'const WIDE: f32 = 2.; // how far a ray goes',
    'fn noise(p: vec2f) -> f32 {',
    '    return fract(p.x * 7.);',
    '}',
    'fn ray(p: vec2f) -> f32 {',
    '    // starts beside the surface',
    '    return p.x + .5;',
    '}',
    '@fragment fn show(@location(0) at: vec2f) -> @location(0) vec4f { return vec4f(ray(at)); }',
  ].join('\n')
  const shipped = '@group(0) @binding(0) var<uniform>f:Frame;\nfn ray(p:vec2f)->f32{return p.x+.5;}\n@fragment fn show(@location(0) at:vec2f)->@location(0) vec4f{return vec4f(ray(at));}'
  const changed = source.replace('p.x + .5;', 'p.x + noise(p) * WIDE;')
  const override = { name: 'screen', targets: ['screen'], originalCode: source, code: changed }

  const seen = []
  const res = applyShaderOverrides('image formation', shipped, [override], (i, label, mode) => seen.push([i, label, mode]))
  assert.equal(res.changed, true)
  assert.deepEqual(seen, [[0, 'image formation', 'declaration-splice']])
  assert.match(res.code, /p\.x \+ noise\(p\) \* WIDE;/)
  assert.doesNotMatch(res.code, /p\.x\+\.5/)
  assert.equal(res.code.match(/fn noise\(/g).length, 1)
  assert.equal(res.code.match(/const WIDE/g).length, 1)
  assert.equal(res.code.match(/fn show\(/g).length, 1)

  // A pass without the function stays as it is, and so does one that was built from another source.
  const without = '@fragment fn dark()->@location(0) vec4f{return vec4f(0.);}'
  assert.equal(applyShaderOverrides('sky', without, [override]).changed, false)
  const other = shipped.replace('p.x+.5', 'p.x+.25')
  assert.equal(applyShaderOverrides('sky', other, [override]).changed, false)
})

test('a change finds its place in a function that a scene has slimmed down, by the words around it', () => {
  const source = [
    'fn shade(p: vec3f, s: Flesh) -> vec3f {',
    '    if !oe_has(oe_lamps) || f.counts.z == 0u { return vec3f(0.); }',
    '    let list = lamp_list(p);',
    '    let looks = select(1u, 2u, glows(s.depth, s.round));',
    '    return walk(list, looks * 2u);',
    '}',
  ].join('\n')
  // The pass knows that the scene has lamps.
  const shipped = 'fn shade(p:vec3f,s:Flesh)->vec3f{if f.counts.z==0u{return vec3f(0.);}let list=lamp_list(p);let looks=select(1u,2u,glows(s.depth,s.round));return walk(list,looks*2u);}'
  const swap = (from, to, code = shipped) => {
    const override = { name: 'main', targets: ['main'], originalCode: source, code: source.replace(from, to) }
    return applyShaderOverrides('visual and forward', code, [override])
  }
  const flat = s => s.replace(/\s+/g, '')

  const one = swap('select(1u, 2u, glows(s.depth, s.round))', '1u')
  assert.equal(one.changed, true)
  assert.equal(flat(one.code), flat(shipped.replace('select(1u,2u,glows(s.depth,s.round))', '1u')))
  assert.equal(flat(swap('looks * 2u', 'looks * 2u + 1u').code), flat(shipped.replace('looks*2u', 'looks*2u+1u')))
  assert.equal(flat(swap('    let list', '    if p.x < 0. { return p; }\n    let list').code), flat(shipped.replace('let list', 'if p.x<0.{return p;}let list')))

  // What the pass has left out cannot be changed. The same words elsewhere stay as they are.
  assert.equal(swap('oe_has(oe_lamps)', 'oe_has(oe_fires)').changed, false)
  const twice = shipped.replace('return walk(list,looks*2u);', 'let other=walk(list,looks*2u);return walk(list,looks*2u);')
  assert.equal(flat(swap('walk(list, looks * 2u)', 'walk(list, looks * 3u)', twice).code), flat(twice.replace('return walk(list,looks*2u)', 'return walk(list,looks*3u)')))
})

test('a changed number keeps its point and its exponent in a function that a scene has slimmed down', () => {
  const source = (share, least, gain) => [
    'fn blend(a: f32, b: f32) -> f32 {',
    '    if oe_has(oe_lamps) { return 2. * a; }',
    `    let share = ${share} * (1. - a);`,
    `    let least = max(b, ${least});`,
    `    return share + least * ${gain};`,
    '}',
  ].join('\n')
  // The pass knows that the scene has no lamps.
  const shipped = 'fn blend(a:f32,b:f32)->f32{let share=.3*(1.-a);let least=max(b,1e-3);return share+least*2.5;}'
  const override = { name: 'main', targets: ['main'], originalCode: source('.3', '1e-3', '2.5'), code: source('.25', '1e-4', '2.75') }
  const { code } = applyShaderOverrides('visual and forward', shipped, [override])
  const words = code.split(/[\s=*,);]+/)
  for (const number of ['.25', '1e-4', '2.75']) assert.ok(words.includes(number), `${number} in ${code}`)
})
