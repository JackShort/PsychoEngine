"""Compare the two ownership layouts on live rigs and a restored transfer."""
from api import *
from attention_route import bind,positions,checkpoints

def capture(p,shared):
    preview=bind(p,False,shared=shared,inspect=True)
    run=p.call('run.start',revision=p.rev,requestKey='boot')['run']
    now=0;frames=[];stamps={};replay=0
    try:
        for t in checkpoints:
            n=p.call('run.step',run=run,expectedTick=now,ticks=t-now,requestKey='sample/'+str(t))
            now=n['tick'];assert now==t,n.get('error')
            stamps[t]=n['digest']
            if t==8:snap=p.call('run.snapshot',run=run,expectedTick=now,requestKey='save')['snapshot']
            state=p.call('play.inspect',run=run)
            prior=state['state']['prior']; assert set(prior)==set(positions)
            for actor,row in prior.items():
                assert row['found'] and row.pop('shared')==shared and row['capture']
                style=row.pop('style',None)
                if shared:assert style==preview['shared']['refs'][actor]
                else:assert not style
                assert row['sourceTick']<=t-1 and row['observedTick']==row['sourceTick']
            controls=state['jointControls']['rows']
            assert controls
            frames.append(dict(tick=t,controls=controls,filters=prior))
        now=p.call('run.restore',run=run,expectedTick=now,snapshot=snap,requestKey='restore')['tick']
        assert now==8
        for t in checkpoints:
            if t<=8:continue
            n=p.call('run.step',run=run,expectedTick=now,ticks=t-now,requestKey='again/'+str(t))
            now=n['tick'];assert now==t and n['digest']==stamps[t]
            replay+=1
    finally:p.call('run.stop',run=run,expectedTick=now,requestKey='close')
    return dict(frames=frames,replay=replay)
def compare(a,b):
    assert len(a['frames'])==len(b['frames'])==len(checkpoints)
    assert a['replay']==b['replay']==6
    outputs=active=0
    for u,v in zip(a['frames'],b['frames']):
        assert u['controls']==v['controls'],u['tick']
        for actor,row in u['filters'].items():
            other=v['filters'][actor]
            assert row==other,(u['tick'],actor,row,other)
            active+=int(u['tick']>1 and row['sourceTick']==u['tick']-1)
        outputs+=len(u['controls'])
    assert active>10 and outputs==32
    return dict(cast=len(positions),ticks=checkpoints[-1],checkpoints=len(checkpoints),filterReads=len(positions)*len(checkpoints),
        activeReads=active,controls=outputs,replayChecks=a['replay']+b['replay'])
if __name__=='__main__':
    root=Path(sys.argv[1]);root.mkdir(parents=True)
    a,b=[capture(session(root/('shared'if shared else'full')),shared)for shared in (False,True)]
    counts=compare(a,b)
    build.guestbuild.write(root/'shared.json',dict(outcome=counts,observed=b))
    print(counts)
