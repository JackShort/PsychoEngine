"""Public SDK proof. Requires the plugin workspace, its tools and a pinned SDK.

Set ENGINE_HOME, ENGINE and PIN, then run
    python3 -B tests/proof.py NEW_OUTPUT_DIRECTORY [--browser]
The browser path uses only the public exported app and the SDK test harness.
"""
import argparse
import hashlib
import json
from pathlib import Path
import os
import subprocess
import sys

HERE=Path(__file__).resolve().parent
ROOT=HERE.parent
sys.path.insert(0,str(ROOT))
from build import NAME, VERSION, GRANTS, guestbuild
import fixture
from measure import probes

CHECKS = (8,15,23,29,40,54,65,78,89,110,130,144,161,183,192)
BASE_CHECKS = (8,54,89,144,183,192)


def pin():
    sdk=Path(os.environ['ENGINE_HOME'])
    cmd=[sys.executable,'-B',sdk/'scripts/plugin-sdk.py',sdk,'--verify','--expect',os.environ['PIN']]
    return json.loads(subprocess.check_output(cmd))


def install(p, rev):
    kwargs=dict(base=rev,path=str(ROOT))
    plan=p.call('plugin.package.install',dryRun=True,**kwargs)['details']
    allow={NAME:sorted(GRANTS)}
    assert plan['status']=='review_permissions' and plan['required']==allow
    assert p.call('session.attach')['revision']==rev
    release=plan['plan']['releases'][0]
    assert release['id']==NAME and release['version']==VERSION
    installed=p.call('plugin.package.install',requestKey='install',allow=allow,
                     sha256=release['sha256'],**kwargs)
    audited=p.call('plugin.package.test',id=NAME,examples=True)
    assert audited['ok'] and audited['examples']['passed']==1
    loaded=p.call('plugin.inspect',id=NAME,sdk='typescript')
    assert len(loaded['plugins'])==1 and loaded['plugins'][0]['id']==NAME
    types=loaded['host']['simulation']['files']['extensions.d.ts']
    for term in [NAME,'MotionBank','Performer','inspect','speak','articulate',
                 'AttentionMember','AttentionStyle','gazeState','ContactIndex','headingHistory','eligible','historyTick','pairs','radius','watchers']:
        assert term in types
    assert (ROOT/'gameplay/animation.d.ts').read_bytes()==types.encode('utf8'), (
        'Generated declarations differ from plugin.inspect sdk=typescript. '
        'Use host.simulation.files["extensions.d.ts"] from this isolated SDK and rebuild.')
    wasm=(ROOT/'lib'/(NAME+'.wasm')).read_bytes()
    guestbuild.write(p.temp/'package.json',dict(release=release,checks=audited,
        sha256=hashlib.sha256(wasm).hexdigest(),bytes=len(wasm)))
    return installed['revision']


def stage(p,rev,index):
    profile=fixture.profile(index['clips'])
    source=(ROOT/'gameplay/performer.psy').read_text()+'\nconst profile='+json.dumps(profile)+'\n'
    source+=(HERE/'route.psy').read_text()
    ops=[dict(op='script.set',id='game',source=source),
         dict(op='component.set',entity='pilot',component='Extensions',
              value={NAME:dict(MotionBank=index['bank'],Performer=dict(bank='pilot'))})]
    return p.call('scene.patch',base=rev,requestKey='drive',ops=ops)['revision']


def remove(p,rev):
    # The specialized script explicitly depends on the package. Rebind the
    # previous game first, then release the package and check discovery.
    ops=[dict(op='component.remove',entity='pilot',component='Extensions'),
         dict(op='script.set',id='game',source=(HERE/'control.psy').read_text())]
    detached=p.call('scene.patch',base=rev,requestKey='unbind',ops=ops)['revision']
    cleared=p.call('plugin.package.remove',base=detached,id=NAME,requestKey='remove')
    assert p.call('plugin.inspect')['plugins']==[]
    return cleared['revision']


def native(p, rev, tag, index):
    dist=p.export(rev,tag)
    active=tag=='active'
    app=dist/('app-'+p.build)
    world=json.loads((app/'world.json').read_text())
    plugins=world['game']['play'].get('plugins',{})
    assert list(plugins)==([NAME] if active else [])
    run=p.call('run.start',build=p.build,requestKey=tag+'/start')['run']
    prior=0
    checks={}
    try:
        for tick in CHECKS if active else BASE_CHECKS:
            result=p.call('run.step',run=run,expectedTick=prior,ticks=tick-prior,
                          requestKey=tag+'/tick/'+str(tick))
            prior=tick
            row=p.call('play.actors',run=run,id='pilot')['rows'][0]
            info=p.call('play.inspect',run=run)
            state=info['state']
            assert state['tick']==tick
            checks[str(tick)]=dict(digest=result['digest'],translation=row['translation'],
                                   clip=row['clip'],seconds=row['seconds'])
            if active:
                assert state['applied']==tick-1
                assert row['clip']==index['clips'][state['clip']]
                assert abs((row['seconds']%state['period'])-state['stamp'])<.0001
                assert row['extensions'][NAME]['Performer']['solvedTick']==tick
                anim=row['animation']
                assert len(anim['ik'])==2 and len(anim['look'])==2
                assert anim['locomotion']['request']['mode']=='manual'
                assert len(anim['morphs'])==len(fixture.TARGETS)
                assert [m['target'] for m in anim['morphs']]==list(fixture.TARGETS)
                weights=sum(state['controls'],[])
                assert all(abs(m['weight']-w)<.00001 for m,w in zip(anim['morphs'],weights))
                checks[str(tick)].update(state=state)
                if tick==89:
                    save=p.call('run.snapshot',run=run,expectedTick=tick,requestKey=tag+'/save')
            else:
                assert NAME not in row.get('extensions',{})
        if active:
            assert {r['clip'] for r in checks.values()}==set(index['clips'])
            assert min(checks['23']['state']['controls'][2][:2])>.99
            restored=p.call('run.restore',run=run,expectedTick=prior,snapshot=save['snapshot'],
                            requestKey=tag+'/restore')
            assert restored['digest']==checks['89']['digest']
            again=p.call('run.step',run=run,expectedTick=89,ticks=prior-89,requestKey=tag+'/replay')
            assert again['digest']==checks[str(prior)]['digest']
    finally:
        p.call('run.stop',run=run,expectedTick=prior,requestKey=tag+'/stop')
    return dict(revision=rev,build=p.build,export=str(dist),checks=checks,
                snapshotTick=89 if active else None,
                runtime=hashlib.sha256((app/'player_bg.wasm').read_bytes()).hexdigest())


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('--browser',action='store_true')
    args=parser.parse_args()
    out=args.folder.resolve()
    out.mkdir(parents=True)
    provenance=pin()
    p=guestbuild.Project(out)
    base=fixture.prepare(p,p.base)
    prepare=(ROOT/'author/index.psy').read_text()
    for n in (0, 1.5):
        bad=fixture.index_request()
        bad['clips'][0]['samples']=n
        p.call('script.run',source=prepare,input=bad,reject='positive integer',
               requestKey='invalid-count-'+str(n))
    bad=fixture.index_request()
    bad['hands'][0]=bad['feet'][1]
    p.call('script.run',source=prepare,input=bad,reject='four different names',
           requestKey='duplicate-feature')
    assert p.call('session.attach')['revision']==base
    index=p.call('script.run',source=prepare,
                 input=fixture.index_request(),requestKey='prepare-index')['result']
    guestbuild.write(out/'index.json',index)
    base=fixture.scene(p,base)
    baseline=native(p,base,'baseline',index)
    print('baseline',baseline['build'],flush=True)
    rev=install(p,base)
    measured=probes(p,NAME,index)
    guestbuild.write(out/'measurement.json',measured)
    print('measured',measured['peakEightActors'],flush=True)
    rev=stage(p,rev,index)
    active=native(p,rev,'active',index)
    print('active',active['build'],flush=True)
    restored=native(p,remove(p,rev),'restored',index)
    assert baseline['runtime']==active['runtime']==restored['runtime']
    assert baseline['checks']==restored['checks']
    for t,ref in baseline['checks'].items():
        assert ref['translation']==active['checks'][t]['translation']
    guestbuild.write(out/'proof.json',dict(provenance=provenance,baseline=baseline,active=active,
                    restored=restored,targets=fixture.TARGETS))
    print('restored',restored['build'],flush=True)
    if args.browser:
        subprocess.run(['node',HERE/'proof.mjs',out],check=True)
    assert pin()==provenance


if __name__=='__main__':
    main()
