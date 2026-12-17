"""Atmosphere presentation for PsychoEngine GPU ABI 1.

Read-only inspection follows the committed storm channel, with no dependence
on renderer history. The upper-left 384 x 216 pixels of the screen textures
hold Standard/offline views. Compact uses 192 x 108, 32 instead of 64
segments, the first layer and half the cosmetic slots. Both reuse 64 x 40 x
64 feature voxels. Screen distances and integrals saturate at 60,000 in f16.

* stormTravel contains up to nine committed records of 16 vec4f. Each
  record has the region ID and phase, followed by three overlapping cohorts.
  Each cohort holds rain, snow and hail displacement (wind xyz, drop distance),
  birth centre and generation, radial and angular displacement. Metadata zw
  holds axial tracer phase and filtered radial response. The three pairs of
  unused displacement zw carry six annular rotation phases in turns.
* stormMetrics gives optical depth, transmittance, projected cloud shadow
  fraction and scene range in metres (60,000 for sky). stormRadiance holds
  premultiplied linear radiance and transmittance. stormMask gives wetness,
  standing water, snow cover and shelter. Core lighting and geometry precede
  this depth-aware HDR material response. No cooked assets are rewritten.
* stormReceivers holds 8 records of 16 f32 in surface order. Fields are
  centre.xyz, ID, mask.xyzw, projected shadow, rain/snow/hail reaching the
  surface, wind.xyz and local regional extinction. Cloud optical depth is
  separate. Overlapping surfaces use the last mask and union of shelters.
* stormStats is u32[32]. Indices 0..2 hold airborne rain/snow/hail,
  3..5 accepted impacts, 6..8 shelter rejections, 9 flow tracers,
  10 emitting strikes, 11 active layers, 12..19 impacts by receiver,
  20..27 rejections by receiver and 28..30 impacts on visible geometry.
  These are presentation counts per sample. Gameplay uses guest queries.
* stormCache has 8 records of 20 f32. Lanes 16..19 report enabled,
  deformation, refreshed density and refreshed lighting. Density stays in
  moving feature space. CPU rebuilds describe authoring topology separately.

All rendering uses the installed public graph, with no private attachments.
"""
from pathlib import Path

SHADERS = Path(__file__).resolve().parent / 'shaders'
GRANTS = {'gpu.channels','gpu.frame','gpu.render','gpu.storage','gpu.scene','gpu.compute'}


def graph():
    # Private packed 3D atlases. Eight slots, each 8 x 8 slices of 64 x 40.
    # Alpha is never repurposed in the engine's HDR scene.
    def texture(width=384, height=216, fmt='rgba16float'):
        return dict(kind='texture', format=fmt, extent=[width, height])

    def buffer(size, fmt='vec4f', **kw):
        return dict(kind='buffer', format=fmt, bytes=size, **kw)

    count = 12288 + 2048 + 2048 + 1024  # drops, impacts, entrained particles, arcs
    resources = dict(
        storm=buffer(4096,channel='storm'), stormTravel=buffer(2304,channel='travel'),
        stormNoise3D=texture(512,512,'rgba8unorm'),
        stormShape3D=texture(512,2560,'rgba8unorm'),
        stormLight3D=texture(512,2560,'rgba8unorm'),
        stormPlan=texture(), stormLayers=texture(), stormMask=texture(), stormMetrics=texture(), stormRadiance=texture(),
        stormDome=texture(128,64), stormCache=buffer(8*5*16),
        stormStats=buffer(128,'atomic'), stormReceivers=buffer(512),
        stormSprites=buffer(count*48))
    shaders, passes = {}, []

    def stage(name, mode, pieces, reads, writes=(), groups=None, workgroup=(8,8,1), **draw):
        shaders[name] = '\n'.join((SHADERS / (part+'.wgsl')).read_text(encoding='utf8')
                                  for part in [*pieces.split(), name])
        bindings = []
        for ref in reads.split() + list(writes):
            res, _, local = ref.partition(':')
            access = 'read'
            if ref in writes:
                access = 'write' if resources[res]['kind']=='texture' else 'readWrite'
            bindings.append(dict(resource=res,name=local or res,access=access))
        desc = dict(id=name,stage=mode,shader=name,bindings=bindings,**draw)
        if groups:
            desc.update(groups=list(groups),workgroup=list(workgroup))
        passes.append(desc)

    stage('stormNoise','init','hash','',['stormNoise3D'],(64,64,1))
    stage('stormShape','update','common hash atlas noise3d cache','storm stormCache stormNoise3D @clamp:linearClamp',
          ['stormShape3D'],(64,40,8))
    stage('stormLight','compute','common atlas cache','storm stormCache stormShape3D @clamp:linearClamp',
          ['stormLight3D'],(64,40,8))
    stage('stormSky','compute','common','storm @sky:dome @repeat:tile',
          ['stormDome'],(16,8,1))
    stage('stormSurvey','compute','common atlas volumes surfaces',
          'storm stormLight3D @clamp:linearClamp @scene:background @depth:zbuffer',
          ['stormPlan','stormMask','stormLayers'],(48,27,1))
    stage('stormIntegrate','compute','common hash atlas noise3d',
          'storm stormPlan stormLayers stormNoise3D stormLight3D @clamp:linearClamp',
          ['stormMetrics','stormRadiance'],(192,216,1),(64,2,1))
    stage('stormCensus','compute','common hash atlas volumes surfaces field cache',
          'storm stormLight3D @clamp:linearClamp',
          ['stormStats','stormReceivers','stormCache'],(1,1,1),(32,1,1))
    stage('stormMotion','compute','common hash surfaces field','storm stormTravel @scene:background @depth:zbuffer',
          ['stormStats','stormSprites'],(count//64,1,1),(64,1,1))
    stage('stormResolve','post','common surfaces noise3d',
          'storm stormMetrics stormRadiance @scene:background @depth:zbuffer '
          'stormMask stormNoise3D @clamp:linearClamp stormDome @repeat:tile',
          vertices=3,lighting=dict(version=1,directional=True,local=True))
    stage('stormDraw','draw','common','storm stormMetrics stormLayers stormSprites stormNoise3D '
          '@repeat:tile',vertices=6,instances=count,depth='test',blend='alpha',
          lighting=dict(version=1,directional=True,local=True))
    # Resolve the cloud volume before water reflections. Draw foreground
    # precipitation after the water depth pass. Both guests work in isolation.
    order=dict(version=1,edges=[
        {"pass":"stormResolve","before":"ocean.surfaceDraw","optional":True},
        {"pass":"stormDraw","after":"ocean.sprayDraw","optional":True}])
    return dict(resources=resources,shaders=shaders,passes=passes,order=order)
