"""Regenerate explicitly versioned solve profiles and SDK bindings."""
from api import *
from posture import rigs
from dialogue import SCORE
from coverage import ROUTE

def generate():
    for preset in rigs():
        build.guestbuild.write(ROOT/'profiles'/(preset['name']+'.json'),preset)
    with build.guestbuild.sandbox() as p:
        p.call('plugin.install',base=p.base,requestKey='types',**build.guestbuild.guest_payload(ROOT))
        types=p.call('plugin.inspect',id=build.NAME,sdk='typescript')['host']['simulation']['files']['extensions.d.ts']
        (ROOT/'gameplay'/'animation.d.ts').write_text(types)
    manifest=dict(version=1,author='OuterEngine procedural fixture generators',
        distribution='Original fixtures for local engine qualification. No external assets.',
        models={'guide':'tests/fixture.py / character + display',
                'horse':'tests/fleet.py / mounts',
                'lynx':'tests/posture.py / animal',
                'walker':'tests/posture.py / animal'},
        recording=dict(type='Original source-filter synthetic courier language',seconds=30,
            sampleRate=12000,channels=1,generator='tests/dialogue.py / record',transcript=SCORE),
        motion=dict(source='tests/coverage.py / collection',columns=['name','currentClip','seconds',
            'velocityXZ','facingXZ','style','action'],route=ROUTE),
        isolated='Each qualification project is generated from a blank project in a new folder')
    build.guestbuild.write(ROOT/'profiles'/'fixtures.json',manifest)

if __name__=='__main__':generate()

