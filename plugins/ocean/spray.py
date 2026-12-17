"""Ocean spray presentation for the public GPU extension ABI.

The four particle pools are disjoint. Aborting one emitter leaves the random
sequence, slot assignments and living particles of every other pool intact.
Use a source-mask change to stop births and observe decay. A renderer reset
clears the particles and cumulative statistics independently of gameplay.

Read sprayStats as 64 little-endian u32 values. Groups of 16 correspond to
crest, rock, bow and stern. Indices into sprayDrops are one-based in witness
fields, zero means no witness. Each 64-byte record stores 16 floats in order:
  [x,y,z,age_s], [vx,vy,vz,life_s], [release_x,release_y,release_z,tick],
  [source_0_to_3,mist_0_or_1,size_random,emission_strength].
A zero life denotes a retired or unused slot. Launch positions are on the
surface. Energy sums use equal-weight tracers (0.5*speed² per tracer in J/kg),
not the unmeasured mass of entrained water. Airborne counts include returns
until impact with the resolved water or local bed, or expiry of the tracer.
"""
from pathlib import Path

SOURCES = ('crest', 'rock', 'bow', 'stern')
MASKS = (16, 32, 64, 128)
POOLS = (6144, 1536, 3072, 1536)
CAPACITY = sum(POOLS)
FIELDS = ('born', 'live', 'expired', 'returned', 'energyCenti', 'oldestMs',
          'peakRiseMm', 'mistLive', 'birthWitness', 'liveWitness',
          'horizontalTravelMm', 'launchEnergyCenti', 'retiredAgeSumMs',
          'bornTotal', 'expiredTotal', 'returnedTotal')
STATS_BYTES = 4 * len(SOURCES) * len(FIELDS)
_SHADERS = Path(__file__).resolve().parent / 'shaders'


def _source(name):
    return (_SHADERS / ('spray_' + name + '.wgsl')).read_text(encoding='utf8')


def graph():
    from ocean_shared import sea_binding
    from spectrum import wave_bindings, wave_wgsl
    from coast import coast_bindings, coast_wgsl
    return _graph([sea_binding, *wave_bindings, *coast_bindings],
                  wave_wgsl + '\n' + coast_wgsl)


def _graph(bindings, surface):
    """Also used by the controlled moving-front test in tests/spray.py."""
    assert all(count % 64 == 0 for count in POOLS)
    splits = [sum(POOLS[:i]) for i in range(1, 5)]
    stats = dict(resource='sprayStats', name='counters', access='readWrite')
    drops = dict(resource='sprayDrops', name='drops')
    resources = dict(sprayDrops=dict(kind='particles', capacity=CAPACITY),
                     sprayStats=dict(kind='buffer', format='atomic', bytes=STATS_BYTES))
    shaders = dict(sprayClear=_source('clear'),
                   sprayFlight=surface + '\n' + _source('flight'),
                   sprayDraw=_source('draw'))
    passes = [
        dict(id='sprayClear', shader='sprayClear', stage='update',
             groups=[1, 1, 1], workgroup=[64, 1, 1], bindings=[stats]),
        dict(id='sprayFlight', shader='sprayFlight', stage='particle',
             groups=[CAPACITY // 64, 1, 1], workgroup=[64, 1, 1], params=splits,
             bindings=[*bindings, stats, dict(drops, access='readWrite')]),
        dict(id='sprayDraw', shader='sprayDraw', stage='draw',lighting=dict(version=1,directional=True,local=True),
             vertices=6, instances=CAPACITY, depth='test', blend='alpha', bindings=[drops])
    ]
    return dict(resources=resources, shaders=shaders, passes=passes)
