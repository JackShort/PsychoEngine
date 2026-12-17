"""Build the character-animation ABI 2 guest with the pinned public engine."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1] / 'tools'))
import guestbuild

NAME = 'character-animation'
VERSION = '0.4.1'
GRANTS = {'time.tick', 'world.seed', 'components.read', 'components.write',
          'method.read', 'method.write','transform.read','scene.query','body.read','body.actuate','animation.read','animation.write','audio.read'}
LIMITS = dict(fuel=3900000, hostCalls=8192, memoryPages=5, outputs=3072)


def field(kind, lo=None, hi=None, default=None, count=None):
    desc = dict(type=kind)
    if lo is not None:
        desc.update(min=lo, max=hi)
    if default is not None:
        desc['default'] = default
    if count is not None:
        desc['count'] = count
    return desc


def fields(**kwargs):
    return {key: field(item) if isinstance(item, str) else item for key, item in kwargs.items()}


def simulation():
    bank = fields(count=field('u32', 0, 96), **{k: field('vec4', -512, 512, count=256) for k in ('first', 'middle', 'last')})
    direction = fields(velocity=field('vec2', -48, 48), facing=field('vec2', -1, 1, [0, 1]),
                       style=field('f32', 0, 1), holdFeet=field('u32', 0, 3))
    phonemes = field('vec4', 0, 86400, count=8)
    controls = fields(
        bank='entity', **direction, manualPath='bool', path=field('vec2', -64, 64, count=3),
        weights=field('vec4', 0, 20, [1, 1, 1, 1]), interval=field('u32', 1, 24, 4),
        grounded=field('bool', default=True), gaze=field('vec3', -100, 100, [0, 0, 1]),
        reachL=field('vec4', -32, 32), reachR=field('vec4', -32, 32),
        mood=field('vec4', -1, 1), blink=field('f32', 0, 1), autoBlink=field('bool', default=True),
        speech=phonemes, speechTick='u32', speechRate=field('f32', .1, 4, 1))
    outputs = fields(
        status='u32', solvedTick='u32', clip='u32', seconds='f32', period='f32', phase='f32',
        rate='f32', contacts='u32', sample='u32', searched='u32', costs='vec4', switches='u32',
        transition='bool', handL='vec4', handR='vec4', torso='vec3', focus='vec3',
        mouth='vec4', expression='vec4', eyes='vec4', inertia='vec4')
    success = fields(accepted='bool')
    methods = dict(
        steer=dict(mode='command', params=fields(actor='entity', **direction), results=success),
        speak=dict(mode='command', params=fields(actor='entity', speech=phonemes,
                  speechRate=controls['speechRate']), results=success),
        reset=dict(mode='command', params=fields(actor='entity'), results=success),
        articulate=dict(mode='query', params=fields(seconds=field('f32', 0, 86400), speech=phonemes),
                        results=fields(mouth='vec4', active='u32', valid='bool')),
        inspect=dict(mode='query', params=fields(actor='entity'),
                     results=fields(available='bool', **outputs)))
    components=dict(MotionBank=dict(fields=bank), Performer=dict(fields={**controls, **outputs}))
    from declarations import expand
    expand(components,methods,field,fields)
    return dict(systems=['prePhysics','animation','postPhysics'], stateBytes=131072,
                systemFuel=dict(prePhysics=3300000,animation=3700000,postPhysics=1400000),
                components=components,methods=methods)


def build(p, write_files=True):
    return guestbuild.package(p, ROOT, license_id="MIT",  name=NAME, title='Advanced Character Animation',
        description='Rig-aware contact solving, shared pose search, physical and paired motion, spoken '
                    'expression and portable baking tools for fitted characters.',
        version=VERSION, features=['animation.matching', 'animation.procedural', 'animation.face',
            'animation.contacts', 'animation.physical', 'animation.interaction','animation.bake'],
        simulation=simulation(), grants=GRANTS, limits=LIMITS, write_files=write_files,
        files=('build.py','declarations.py',
               *('tests/'+x.name for x in sorted((ROOT/'tests').iterdir()) if x.suffix in ['.py','.psy','.mjs']),
               'author/index.psy', 'author/tools.psy','author/attention.psy', 'gameplay/performer.psy','gameplay/animation.psy',
               'author/profiles.py','author/database.py','author/animation.py','author/speech.py','author/articulation.py',
               'author/bake.py','author/contact_bake.py','author/bind.py','author/physics.py','gameplay/animation.d.ts',
               *('profiles/'+x.name for x in sorted((ROOT/'profiles').glob('*.json')))))


if __name__ == '__main__':
    with guestbuild.sandbox() as project:
        build(project)
