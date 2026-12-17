"""Preview and bind a known trajectory through public Psychoscript on ordinary actors.
Run this file with a fresh output folder and the package's shared SDK helper.
"""
from api import *
from fixture import character
from voyage import create
from copy import deepcopy
import json

positions={'owner':-23.,'far1':32.,'near':0.,'far2':45.,'second':4.,'peer':12.,'third':7.,'far3':29.}
trajectory=[0.,4.,7.,0.]
pairs=[['near','peer'],['far1','far2']]
checkpoints=(1,5,7,8,12,13,18,19,20,24)
def request():
    positions3={k:[x,0,0]for k,x in positions.items()}
    return dict(part='Visual',actors=list(positions),cadences=[2,4,1,3,6,5,7,8],
        profiles={'body':dict(joint='neck',tip='head',
            options=dict(capture=True,noise=0.,point=[1.2,3.,2.],response=[15,2.3]))},
        plan=dict(owner='owner',anchor='beacon',radius=.62,margin=.23,interval=6,fade=4,
                  pairs=pairs,keep=['owner'],slots=3,changes=2,headingHistory=True),
        route=dict(through=24,padding=.12,
            samples=[dict(tick=1+6*i,focus=[x,0.,0.],positions=positions3.copy())
                  for i,x in enumerate(trajectory)]))

def bind(p,optional,shared=False,inspect=False):
    p.rev=p.call('models.prepare',base=p.rev,requestKey='body',**character())['revision']
    mesh=p.call('models.mesh',id='body',table='nodes',revision=p.rev,limit=1)
    p.rev=p.call('plugin.animation.bind',base=p.rev,asset='body',meshId=mesh['meshId'],requestKey='pin')['revision']
    program="""return {step(f) {
      const path=PATH
      const x=path[Math.floor((f.tick-1)/6)]
      const result={actors:{beacon:{translation:[x,0,0]}}}
      if(INSPECT){
        const e=f.extension("character-animation")
        const prior={}
        for (const id of CAST)prior[id]=e.methods.gazeState({actor:id})
        result.state={prior}
      }
      return result
    }}""".replace('PATH',json.dumps(trajectory)).replace('INSPECT',json.dumps(inspect)).replace('CAST',json.dumps(list(positions)))
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1,actorView='none')),
        dict(op='terrain.configure',value=dict(form='flat',water='dry')),
        dict(op='script.set',id='game',source=program),create('beacon',[0,0,0],Driver={})]
    for name,x in positions.items():
        ops.append(create(name,[x,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='pause')))
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='open')['revision']
    cfg=request()
    if shared:cfg['shared']=True
    script=(ROOT/'cook/attention.psy').read_text()
    if not optional:del cfg['route']
    def apply(inp,key,**opts):return p.call('script.run',input=inp,source=script,requestKey=key,**opts)
    preview=apply(cfg,'preview')['result']
    assert preview['mode']=='preview' and preview['count']==(5 if optional else 8)
    if optional:
        for n,issue in enumerate(('tick','actor','order','unbounded')):
            invalid=deepcopy(cfg);samples=invalid['route']['samples']
            if issue=='tick':samples.pop()
            elif issue=='actor':del samples[2]['positions']['far2']
            elif issue=='order':samples[2]['tick']+=1
            else:invalid['plan']['radius']=0
            apply(dict(invalid,apply=True),'reject'+str(n),reject='Route' if n!=3 else 'bounded radius')
            assert p.call('session.attach')['revision']==p.rev
        route=preview['route']
        assert route['limit']>.969 and route['pairs']==1 and route['ranks']==4
        assert set(route['actors'])=={'owner','near','second','peer','third'}
    else:assert 'route'not in preview
    placed=apply(dict(cfg,apply=True),'attach')['result']
    assert placed['mode']=='attached' and placed['count']==preview['count']
    assert placed.get('route')==preview.get('route')
    if shared:
        assert placed['shared']==preview['shared'] and placed['shared']['styles']==1
    p.rev=placed['revision']
    return preview

def record(p,optional):
    preview=bind(p,optional)
    run=p.call('run.start',revision=p.rev,requestKey='boot')['run']
    now=0
    frames=[]
    try:
        for t in checkpoints:
            n=p.call('run.step',run=run,expectedTick=now,ticks=t-now,requestKey='sample/'+str(t))
            now=n['tick'];assert now==t,n.get('error')
            state=p.call('play.inspect',run=run)
            table=p.call('play.actors',run=run,limit=16,fields=['extensions'])['rows']
            cast={r['id']:r.get('extensions',{}).get(build.NAME,{})for r in table if r['id'] in positions}
            assert len(cast)==8
            plan=cast['owner']['AttentionPlan']
            controls=state['jointControls']['rows']
            assert plan['focus']==[trajectory[(t-1)//6],0,0]
            assert plan['sampleTick']==1+6*((t-1)//6)
            assert plan['population']==preview['count']
            fields=('focus','sampleTick','active','entering','leaving','epoch','eligible')
            pose={k:v['Attention']for k,v in cast.items()if 'Attention'in v}
            assert len(pose)==preview['count']
            frames.append(dict(tick=t,plan={k:plan[k]for k in fields},controls=controls,pose=pose))
        return dict(count=preview['count'],route=preview.get('route'),frames=frames)
    finally:p.call('run.stop',run=run,expectedTick=now,requestKey='close')

def compare(full,small):
    route=small['route']
    cadence=dict(zip(route['actors'],route['cadences']))
    n=0;active=set()
    assert len(full['frames'])==len(small['frames'])==len(checkpoints)
    for a,b in zip(full['frames'],small['frames']):
        assert a['plan']==b['plan']
        assert a['controls']==b['controls']
        active.update(r['entity']for r in b['controls'])
        for k,pose in b['pose'].items():
            assert a['pose'][k]==pose and pose['cadence']==cadence[k]
        n+=len(b['controls'])
    assert active==set(route['actors'])
    return dict(roster=full['count'],retained=small['count'],through=route['through'],paired=route['pairs'],
        controls=n,poses=small['count']*len(checkpoints),checks=list(checkpoints),cadences=cadence,invalid=4)

if __name__=='__main__':
    root=Path(sys.argv[1]);root.mkdir(exist_ok=False,parents=True)
    a,b=[record(session(root/('bounded'if use else'full')),use)for use in (False,True)]
    checks=compare(a,b)
    build.guestbuild.write(root/'bounds.json',dict(full=a,bounded=b,summary=checks))
    print(checks)
