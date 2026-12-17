"""Core dynamics, ownership transitions, support and blocked recovery."""
from math import dist,sqrt
from api import *

def fixture(face_up=True,blocked=False):
    stage=[actor('guide',Puppet=dict(count=2,bodies=['pelvis','arm']+[None]*14,recoveryClips=[11,12]))]
    q=[(-1 if face_up else 1)*sqrt(.5),0,0,sqrt(.5)]
    for i,name in enumerate(['pelvis','arm']):
        p=[i*.42,.42,0]
        b=dict(kind='dynamic',mass=2.5 if not i else .7,layer=2,mask=1,canSleep=False,
               shape=dict(type='sphere',radius=.18 if not i else .1))
        stage.append(actor(name,p,b,q,Drive=dict(puppet='guide',joint=2*i,point=p,orientation=q)))
    if blocked:
        stage.append(actor('hood',[0,1.12,0],dict(kind='static',layer=1,
                          shape=dict(type='box',halfExtents=[1,.16,1]))))
    return stage

def take(t,mask,strength=1,ticks=4):
    return method(t,'physical',actor='guide',mask=mask,strength=strength,ticks=ticks,
                  linear=[.25,.21,0],angular=[0,.45,0])

def qualify(p):
    partial=take(2,2,.78)
    full=take(10,3)
    recover=method(35,'recover',actor='guide',ticks=22)
    controls=[partial,full,recover]
    trail={}
    for up,blocked in [(True,False),(False,False),(True,True)]:
        case=fixture(up,blocked)
        calls=[*controls]+[method(t,'physicalState',actor='guide') for t in (3,9,15,35,36,45,58,61)]
        test=run(p,case,61,calls)
        phases=[c['result'] for c in test['methods'] if 'mode' in c['result']]
        body=result(test,'guide','Puppet')
        assert phases[0]['owner']==phases[1]['owner']==0
        assert phases[2]['owner']==phases[3]['owner']==1
        if blocked:
            assert body['blocked']==2 and body['owner']==1 and body['mode']==5,body
            assert result(test,'pelvis','Drive')['weight']==1
        else:
            assert body['owner']==0 and body['mode']==0 and not body['blocked'],body
            assert body['faceUp']==up and body['clip']==(11 if up else 12),body
            assert phases[4]['owner']==2
            assert result(test,'pelvis','Drive')['weight']==0
        trail[str(up)+'-'+str(blocked)]=phases
    stage=fixture()
    arm=run(p,stage,8,[partial])
    assert abs(result(arm,'arm','Drive')['weight']-.78)<1e-5
    assert result(arm,'pelvis','Drive')['weight']==0
    assert dist(result(arm,'arm','Drive')['spin'],[0,.45,0])<1e-5
    assert dist(result(arm,'arm','Drive')['handoff'],[.25,.21,-.189])<1e-5
    samples=[]
    for t in [34,35,36,37,44,50,56,57,58]:
        test=run(p,stage,t,[c for c in controls if c['tick']<=t])
        state=result(test,'pelvis','Drive');samples.append(dict(tick=t,solved=state['solved'],weight=state['weight']))
    assert dist(samples[0]['solved'],samples[1]['solved'])<.05
    assert dist(samples[1]['solved'],samples[2]['solved'])<.02
    assert dist(samples[-1]['solved'],samples[-2]['solved'])<.02
    bad=run(p,stage,2,[take(1,1)])
    assert not query(bad)['accepted'] and query(bad)['code']==4
    save(p,'physical',dict(ownership=trail,handoff=samples))
    print('physical entry and recovery',samples[:3],samples[-2:])
if __name__=='__main__':qualify(session())

