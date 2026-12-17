"""Run a private Four Banners qualification on an inventory-checked project copy.

The package contains no project data. Keep output, recordings and captures in
the same private environment as the source. Use a fresh directory per run.
"""
from api import *
from math import dist,hypot
from collections import Counter
import argparse,hashlib,os,subprocess
import proof

TICKS=(1,8,9,34,35,56,57,70)

def source_copy(source,target,inventory):
    files=inventory['inventory']
    digest=hashlib.sha256(json.dumps(files,sort_keys=True,separators=(',',':')).encode()).hexdigest()
    if digest!=inventory['sha256']:raise ValueError('Invalid inventory digest')
    if source==target or source in target.parents:raise ValueError('Choose an isolated output')
    target.mkdir(exist_ok=False,parents=True)
    for name,sha in files.items():
        here=(source/name).resolve()
        dest=(target/'game'/name).resolve()
        if not here.is_relative_to(source) or not dest.is_relative_to(target/'game'):
            raise ValueError('Invalid inventory path')
        data=here.read_bytes()
        if hashlib.sha256(data).hexdigest()!=sha:raise ValueError('Changed input '+name)
        dest.parent.mkdir(exist_ok=True,parents=True)
        dest.write_bytes(data)
    return reopen(target,'game')

def pages(p,op,**opts):
    cursor=None;rows=[]
    while True:
        page=p.call(op,limit=86,**opts,**({'cursor':cursor} if cursor else {}))
        rows.extend(page['rows'])
        cursor=page['cursor']
        if cursor is None:
            assert len(rows)==page['total']
            return rows

def placements(p):
    return pages(p,'plugin.animation.inspect',part='Cast',revision=p.rev)

def prepare(p,*,capture=True,filter_ids=None,plan=None):
    initial=p.call('plugin.inspect')
    assert initial['mode']=='available'
    models=placements(p)
    assert Counter(row['kind'] for row in models)==dict(human=200,horse=40)
    assert len({r['entity'] for r in models})==240
    profiles={}
    for row in models:
        asset=row['asset']
        if asset in profiles:continue
        p.rev=p.call('plugin.animation.bind',base=p.rev,asset=asset,meshId=row['sourceDigest'],
                     requestKey='pin/'+asset)['revision']
        binding=p.call('plugin.animation.inspect',revision=p.rev,asset=asset,limit=1)['binding']
        keys=binding['poseKeys']
        head=next(v for v in keys if v['name'].lower()=='head')
        parent=next(v for v in keys if v['poseKey']==head['parent'])
        assert 'neck' in parent['name'].lower()
        human=row['kind']=='human'
        options=dict(capture=capture,limits=[.38,.27] if human else [.14,.086],
            response=[12.,2.25] if human else [9.,1.4],noise=.011,point=[2.,2.5,-1.])
        profiles[asset]=dict(joint=parent['name'],tip=head['name'],options=options)
    p.rev=proof.install(p,p.rev)
    assert p.call('plugin.inspect')['mode']=='passive'
    print('Installed',build.NAME,'in existing controller host',flush=True)
    source=(ROOT/'author/attention.psy').read_text()
    request=dict(profiles=profiles,cadences=[1,2,5])
    if filter_ids:request['actors']=filter_ids
    if plan:request['plan']=plan
    expected=len(filter_ids) if filter_ids else len(models)
    def issue(apply):
        return p.call('script.run',source=source,input=dict(request,apply=apply),
                      requestKey='setup/'+str(apply))['result']
    preview=issue(False)
    assert preview['count']==expected and p.call('session.attach')['revision']==p.rev
    commit=issue(True);p.rev=commit['revision']
    subjects=pages(p,'plugin.subjects',type='controller',plugin=build.NAME,revision=p.rev)
    assert len(subjects)==commit['count']==expected
    assert {r['entity'] for r in subjects}==set(filter_ids or [r['entity'] for r in models])
    updated=placements(p)
    save(p,'attention',dict(original=p.base,revision=p.rev,placements=updated,settings=request))
    print('Bound',len(subjects),'controllers with detail cadences',request['cadences'],flush=True)
    return updated

def data(p,name):
    return json.loads((p.temp/(name+'.json')).read_text())

def publish_local(p):
    path=p.export(p.rev,'roster')
    save(p,'roster',dict(build=p.build,export=str(path)))

def monitor(p,run,n,profiles,last):
    controls=p.call('play.inspect',run=run)['jointControls']
    assert controls['count']==controls['placements']==240
    assert all(c['sourceTick']==n and c['owner']==build.NAME for c in controls['rows'])
    rows=pages(p,'play.actors',run=run,fields=['subject','extensions'])
    audit={}
    for row in rows:
        name=row['id']
        if name not in profiles:continue
        detail=row['extensions'][build.NAME]['Attention']
        assert detail['sourceTick']==detail['observedTick']==n
        delay=n-detail['sampleTick']
        assert 0<=delay<detail['cadence']
        y,z,xv,yv=detail['motion']
        assert abs(y)<=detail['limits'][0]+1e-5 and abs(z)<=detail['limits'][1]+1e-5
        assert hypot(xv,yv)<=detail['response'][1]+1e-4
        if last:assert dist(last[name]['solved'],detail['prior'])<1e-5
        binding=profiles[name]
        point=detail['solved']
        audit[name]=dict(node=detail['placement'][3],tag=binding['tag'],solved=point,
                         motion=detail['motion'],prior=detail['prior'],incoming=detail['incoming'],
                         cadence=detail['cadence'],delay=delay,effectM=dist(point,detail['incoming']))
    assert len(audit)==240
    assert Counter(v['cadence'] for v in audit.values())=={1:80,2:80,5:80}
    return audit

def native(p):
    build_info=data(p,'roster')
    settings=data(p,'attention')
    profiles={e['entity']:e for e in settings['placements']}
    frames={};cursor=0
    request='sample-'+str(time.time_ns())
    run=p.call('run.start',build=build_info['build'],seat=255,requestKey=request)['run']
    try:
        before=p.call('battle.roster',run=run,links=True)
        assert before['people']==200 and before['riderMountLinks']==40
        for n in TICKS:
            step=p.call('run.step',run=run,expectedTick=cursor,ticks=n-cursor,requestKey=request+'/'+str(n))
            cursor=step['tick'];assert cursor==n,step.get('error')
            if n==8:snapshot=p.call('run.snapshot',run=run,expectedTick=n,requestKey=request+'/checkpoint')['snapshot']
            last=frames[n-1]['actors'] if n-1 in frames else None
            actors=monitor(p,run,n,profiles,last)
            changed=sum(d['effectM']>.0001 for d in actors.values())
            maximum=max(d['effectM'] for d in actors.values())
            frames[n]=dict(digest=step['digest'],actors=actors,changed=changed,maxOffsetM=maximum)
            print(n,'active',changed,'peak metres',maximum,flush=True)
            if n>=8:assert changed>=200 and maximum<.15
        after=p.call('battle.roster',run=run)
        assert before['identityDigest']==after['identityDigest']
        restore=p.call('run.restore',run=run,snapshot=snapshot,expectedTick=cursor,requestKey=request+'/restore')
        cursor=8
        for start in (8,34):
            if start!=cursor:
                p.call('run.seek',run=run,tick=start,expectedTick=cursor,requestKey=request+'/seek')
                cursor=start
            result=p.call('run.step',run=run,expectedTick=cursor,ticks=TICKS[-1]-cursor,
                          requestKey=request+'/replay-'+str(start))
            cursor=result['tick'];assert cursor==TICKS[-1] and result['digest']==frames[cursor]['digest']
        save(p,'native',dict(roster=before['identityDigest'],frames=frames,build=build_info['build'],
                             snapshot=8,seek=34))
    finally:p.call('run.stop',run=run,expectedTick=cursor,requestKey=request+'/stop')

def rejection(p):
    name='limits-'+str(time.time_ns())
    def attempt(revision,tag):
        start=p.call('run.start',revision=revision,seat=255,requestKey=name+'/'+tag)
        run=start['run']
        outcome=p.call('run.step',run=run,expectedTick=0,ticks=1,requestKey=name+'/'+tag+'/step')
        try:
            if tag=='ready':
                assert outcome['tick']==1 and outcome['digest']==data(p,'native')['frames']['1']['digest']
            else:
                assert outcome['tick']==0 and outcome['digest']==start['digest']
                assert p.call('play.inspect',run=run)['jointControls']['count']==0
            return outcome.get('error')
        finally:p.call('run.stop',run=run,expectedTick=outcome['tick'],requestKey=name+'/'+tag+'/done')
    def limits(revision,budget,tag):
        return p.call('plugin.budget',base=revision,id=build.NAME,budget=budget,
                      requestKey=name+'/'+tag)['revision']
    low=limits(p.rev,dict(systemFuel=dict(postPhysics=1)),'short')
    exhausted=attempt(low,'late')
    assert 'postphysics' in exhausted.lower() and 'fuel' in exhausted.lower(),exhausted
    p.rev=limits(low,{},'restore')
    attempt(p.rev,'ready')
    settings=data(p,'attention')
    row=settings['placements'][-1]
    who=row['entity']
    stale=list(row['meshWords']);stale[-1]^=1
    state=data(p,'native')['frames']['1']['actors'][who]
    options=settings['settings']['profiles'][row['asset']]['options']
    def assign(words,action):
        binding=dict(mesh=words,cadence=state['cadence'],**options)
        tip=state['node']
        model=p.call('plugin.animation.inspect',asset=row['asset'],limit=1)['binding']
        node=next(j['parent'] for j in model['poseKeys'] if j['poseKey']==tip)
        binding['placement']=[row['partKey'],row['assetKey'],node,tip]
        return p.call('plugin.bind',base=p.rev,id=build.NAME,bindings={who:dict(Attention=binding)},
                      requestKey=name+'/'+action)['revision']
    p.rev=assign(stale,'invalidate')
    invalid=attempt(p.rev,'bad-asset')
    assert 'status 65' in invalid,invalid
    p.rev=assign(row['meshWords'],'repair')
    save(p,'rejection',dict(overrun=exhausted,mesh=invalid,entity=who))
    print('Rollback',exhausted,invalid,flush=True)

def detach(p):
    settings=data(p,'attention')
    p.rev=p.call('plugin.package.remove',base=p.rev,id=build.NAME,requestKey='detach')['revision']
    assert p.call('plugin.inspect')['mode']=='available'
    for asset in settings['settings']['profiles']:
        p.rev=p.call('plugin.animation.bind',base=p.rev,asset=asset,clear=True,
                     requestKey='unpin/'+asset)['revision']
    assert all(not r['bound'] for r in placements(p))
    checks={}
    before=settings.get('original')
    tests=[('original',before),('detached',p.rev)] if before else [('detached',p.rev)]
    for tag,revision in tests:
        run=p.call('run.start',revision=revision,seat=255,requestKey='start/'+tag)['run']
        step=p.call('run.step',run=run,expectedTick=0,ticks=12,requestKey='check/'+tag)
        assert step['tick']==12,step.get('error')
        roster=p.call('battle.roster',run=run,links=True)
        assert roster['people']==200 and roster['riderMountLinks']==40
        checks[tag]=dict(digest=step['digest'],identity=roster['identityDigest'])
        p.call('run.stop',run=run,expectedTick=12,requestKey='stop/'+tag)
    if before:assert checks['original']==checks['detached']
    save(p,'detach',checks)
    print('Core playback after removal',checks)

def verify(project,manifest,out,webgpu=False):
    import correction
    stamp=proof.pin()
    inventory=json.loads(manifest.read_text())
    p=source_copy(project.resolve(),out.resolve(),inventory)
    rows=prepare(p);publish_local(p);native(p)
    correction.check(p,'roster',rows[0]['source'])
    if webgpu:subprocess.run(['node',ROOT/'tests/roster.mjs',p.temp],check=True)
    rejection(p);detach(p)
    assert proof.pin()==stamp
    save(p,'receipt',dict(pin=stamp,webgpu=webgpu,inventory=inventory['sha256'],
                          wasm=hashlib.sha256((ROOT/'lib/character-animation.wasm').read_bytes()).hexdigest()))

if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    for item in ('project','manifest','out'):cli.add_argument('--'+item,type=Path,required=True)
    cli.add_argument('--webgpu',action='store_true')
    verify(**vars(cli.parse_args()))
