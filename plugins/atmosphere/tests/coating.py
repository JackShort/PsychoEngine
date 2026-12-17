"""Publish a co-moving plate using only the installed-source package and SDK."""
from pathlib import Path
import argparse
from hashlib import sha256
import json
import os
import shutil
import subprocess
from browser import ROOT, TESTS, read
from guestbuild import sandbox, write

def stage(p):
    play=dict(sdk=dict(version=1),controls=dict(move=False,look=False),state=dict(time=0,errors=0))
    env=dict(sun=[-.18,.97,.15],sunStrength=1.5,wind=0,vegetation=0,fog=0,clouds=0,exposure=.83)
    ops=[dict(op='game.set',field=k,value=v) for k,v in
         [('name','Floating deck'),('rules','game'),('environment',env),('play',play)]]
    ops.extend([dict(op='terrain.configure',value=dict(form='void',water='dry')),
      dict(op='create',id='board',at=[0,.75,0],components={'Visual':dict(kind='box',size=[22,.5,20],color='#4e3027',roughness=.82),'Driver':{}}),
      dict(op='script.set',id='game',source='return {step(f){return {state:f.state}}}'),
      dict(op='set',entity='camera',component='Transform',field='translation',value=[0,9,2.7]),
      dict(op='set',entity='camera',component='Camera',field='target',value=[0,1,0])])
    return p.call('scene.patch',base=p.base,ops=ops,requestKey='board')['revision'],(TESTS/'coating.psy').read_text()


def main(folder):
    folder.mkdir(parents=True,exist_ok=False)
    manifest=read(ROOT/'plugin.json')
    declared=sorted(manifest['permissions'])
    with sandbox() as p:
        start,script=stage(p)
        source=p.call('plugin.package.inspect',path=str(ROOT))['release']
        if sorted(source['permissions'])!=declared:
            raise ValueError('Unexpected permissions')
        # These tests exercise the full local package, including the documented lights.write grant.
        added=p.call('plugin.package.install',base=start,path=str(ROOT),sha256=source['sha256'],
                     allow={'atmosphere':declared},requestKey='module')
        assert added['details']['lock']['atmosphere']['sha256']==source['sha256']
        revision=p.call('scene.patch',base=added['revision'],requestKey='coatings',
                     ops=[dict(op='script.set',id='game',source=script)])['revision']
        run=p.call('run.start',revision=revision,seat=0,requestKey='play')['run']
        rows=[]
        previous=0
        for tick in (1,2,3,5,7,10,15,20):
            step=p.call('run.step',run=run,expectedTick=previous,ticks=tick-previous,requestKey='t'+str(tick))
            assert step['tick']==tick,step.get('failure')
            state=p.call('play.inspect',run=run)['state']
            assert state['time']==tick and not state['errors']
            rows.append(dict(tick=tick,digest=step['digest'],state=state))
            previous=tick
        for tick in (2,10,3,20):
            target=next(row for row in rows if row['tick']==tick)
            restored=p.call('run.seek',run=run,expectedTick=previous,tick=tick,requestKey='seek'+str(tick))
            assert restored['digest']==target['digest']
            previous=tick
        dist=p.export(revision,'plate')
        target=folder/p.build
        shutil.move(dist,target)
        seal=json.loads(subprocess.check_output([p.binary,'verify',target],env=p.env))
        assert seal['build']==p.build
        shader=ROOT/manifest['wasm']['manifest']['gpu']['shaderFiles']['stormResolve']
        entry=ROOT/manifest['wasm']['entry']
        out=dict(sdk=os.environ.get('PIN','unavailable'),source=source['sha256'],version=source['version'],
                 build=p.build,verification=seal,guest=sha256(entry.read_bytes()).hexdigest(),
                 grants=declared,observations=rows,seek=[2,10,3,20],code=sha256(script.encode()).hexdigest(),
                 shader=sha256(shader.read_bytes()).hexdigest())
        write(folder/'route.json',out)
        print('Verified moving receiver',out['version'],out['build'],flush=True)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    main(parser.parse_args().output.resolve())
