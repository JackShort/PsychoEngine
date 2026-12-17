"""A denied grant, a stale rig and an exhausted stage all leave no partial tick."""
from copy import deepcopy
from api import *
from author.bind import bind
from posture import human
from fixture import character
from voyage import create,extension

def isolate(p):
    current=p.call('plugin.inspect',id=build.NAME)['plugins'][0]['digest']
    denied=deepcopy(p.payload);denied['grants'].remove('animation.read')
    refused=p.call('plugin.install',base=p.rev,expected=current,dryRun=True,
                   reject='capability denied: animation.read',**denied)
    assert p.call('session.attach')['revision']==p.rev
    p.rev=p.call('models.prepare',base=p.rev,requestKey='rig',**character())['revision']
    profile=human()
    reader,meta=bind(p,'body',profile,'pilot')
    invalid=deepcopy(reader);invalid['mesh'][0]^=1
    ops=[dict(op='script.set',id='game',source='return {step(f){return {state:{partial:f.tick}}}}'),
         dict(op='game.set',field='play.sdk',value=dict(version=1)),
         create('pilot',[0,0,0],Driver={},Visual=dict(kind='model',asset='body',clip='stride'),
                **extension(Rig=profile['rig'],Posture=dict(rig='pilot'),PoseInput=invalid))]
    p.rev=p.call('scene.patch',base=p.rev,requestKey='attach',ops=ops)['revision']
    def attempt(key,ok=False):
        initial=p.call('run.start',revision=p.rev,requestKey='open-'+key)
        report=p.call('run.step',run=initial['run'],expectedTick=0,ticks=1,requestKey='commit-'+key)
        if ok:
            assert report['tick']==1,report
        else:
            assert report['tick']==0 and report['digest']==initial['digest'],report
        p.call('run.stop',run=initial['run'],expectedTick=report['tick'],requestKey='stop-'+key)
        return report.get('error')
    stale=attempt('stale');assert 'status 45' in str(stale),stale
    fix=[dict(op='set',entity='pilot',component='Extensions',
              field=build.NAME+'.PoseInput.mesh',value=reader['mesh'])]
    p.rev=p.call('scene.patch',base=p.rev,requestKey='correct',ops=fix)['revision']
    attempt('corrected',True)
    limited=deepcopy(p.payload)
    limited['manifest']['simulation']['systemFuel']['animation']=2400
    p.rev=p.call('plugin.install',base=p.rev,requestKey='short-budget',expected=current,**limited)['revision']
    exhausted=attempt('fuel')
    assert 'fuel' in str(exhausted).lower(),exhausted
    report=dict(denied=refused['message'],stale=stale,exhausted=exhausted,rolledBack=True,corrected=True)
    save(p,'isolation',report);print('isolation',report)
    return report
if __name__=='__main__':isolate(session())

