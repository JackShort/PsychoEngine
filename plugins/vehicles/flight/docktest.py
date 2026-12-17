"""Numerical and replay checks of the same blank projects as the browser."""
import json
import math
from pathlib import Path
import subprocess

def trials(p,report,compare_trace):
    from build import guestbuild
    key=report['preset']
    space=key=='spacecraft'
    run=p.call('run.start',revision=report['revision'],seat=0,requestKey='trial')['run']
    route=[61,200,324,485,680,870,1080,1180,1320] if space else [60,156,295,420,501,619,996,1440,1740]
    steps=[]
    t=0
    for end in route:
        r=p.call('run.step',run=run,expectedTick=t,ticks=end-t,requestKey='segment'+str(end))
        assert r['tick']==end,r.get('error',r)
        t=end
        state=p.call('play.inspect',run=run)['state']
        assert not state.get('rejected') and state['sourceTick']==end-1
        steps.append(dict(tick=t,state=state,digest=r['digest']))
        if end==route[2]:
            snapshot=p.call('run.snapshot',run=run,expectedTick=end,requestKey='snapshot')['snapshot']
        print(t,state['phase'],[round(v,3) for v in state['position']],round(state['speed'],4),
              'm/s',round(state['moment'] if space else state['lift'],1),'Nm' if space else 'N',flush=True)
    guestbuild.write(p.temp/'samples.json',steps)
    states=[r['state'] for r in steps]
    if space:
        assert abs(states[0]['velocity'][2]+1)<.001 and abs(states[0]['heading'])<1e-5
        assert states[2]['moment']>490 and states[3]['moment']<-490
        assert abs(states[4]['heading'])>math.pi-.002
        assert state['acquired'] and state['range']<.03 and state['speed']<.001
    else:
        assert states[0]['probes']==states[2]['probes']==states[5]['probes']==4
        assert abs(states[2]['platform']-.32)<.001 and abs(states[2]['gap']-1.3)<.01
        assert states[4]['probes']==0 and states[4]['lift']==0 and states[4]['velocity'][1]<-2
        assert abs(states[5]['gap']-1.3)<.01
        assert state['phase']=='Holding' and state['speed']<.04
    recording=p.call('run.recording',run=run)['recording']
    guestbuild.write(p.temp/'recording.json',recording)
    p.call('run.seek',run=run,expectedTick=t,tick=route[2],requestKey='seek')
    same=p.call('run.seek',run=run,expectedTick=route[2],tick=t,requestKey='seek-full')
    assert same['digest']==steps[-1]['digest']
    p.call('run.restore',run=run,expectedTick=t,snapshot=snapshot,requestKey='restore')
    restored=p.call('run.step',run=run,expectedTick=route[2],ticks=route[4]-route[2],requestKey='replay')
    assert restored['digest']==steps[4]['digest']
    compare_trace(p,report,recording,steps,same,restored)
    subprocess.run(['node',Path(__file__).with_name('alignment.mjs'),p.temp],env=p.env,timeout=220,check=True)
