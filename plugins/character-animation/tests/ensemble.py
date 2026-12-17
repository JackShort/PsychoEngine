"""Rider, moving prop, staggered exits and rewind-safe occurrence ledger."""
from math import sin,cos,dist
from api import *

def rotate(q,p):
    x,y,z,w=q
    u,v,d=p
    a,b,c=2*(y*d-z*v),2*(z*u-x*d),2*(x*v-y*u)
    return [u+w*a+y*c-z*b,v+w*b+z*a-x*c,d+w*c+x*b-y*a]

def endpoint(body,point):
    return [x+y for x,y in zip(body['translation'],rotate(body['rotation'],point))]

def setup(carry=False):
    people=['west','east'] if carry else ['horse','rider']
    owner='case' if carry else 'horse'
    offsets=[[-.68,.2,0,0],[.68,.2,0,3]] if carry else [[0,0,0,1],[0,1.37,-.08,0]]
    blank=[[0,0,0,0]]*2
    rows=[actor('duet',Ensemble=dict(people=people+[None,None],anchors=[owner,owner,None,None],
          clips=[3,7,0,0],seconds=[2.4,1.75,0,0],duration=90,
          windows=[[0,90,2,5],[12,80,4,5]]+blank,offsets=offsets+blank,
          markers=[[3,1,3,0],[12,2,2,0],[36,3,3,0],[64,4,3,0],[80,5,2,0]]+[[0]*4]*19))]
    for person in people:
        rows.append(actor(person,Role=dict(group='duet',contact=[
            [-.31,-.52,.13,1],[.31,-.52,.13,1],[0,0,0,0],[0,0,0,0]])))
    if carry:rows.append(actor('case'))
    node=next(n for n in rows if n['id']==owner)
    node.update(at=[0,.86,0],rotation=[sin(.083),0,0,cos(.083)],
        body=dict(kind='kinematic',shape=dict(type='box',halfExtents=[.4,.45,.68]),
             velocity=[.84,.083,.47],angularVelocity=[0,.72,0]))
    return rows

def start(t=1,n=1):return method(t,'enter',group='duet',occurrence=n)
def retime(t,speed,seek=-1):return method(t,'retime',group='duet',occurrence=1,tick=seek,speed=speed)

def qualify(p):
    report={}
    for carry in [False,True]:
        stage=setup(carry)
        owner='case' if carry else 'horse'
        follower='east' if carry else 'rider'
        partner='west' if carry else 'horse'
        controls=[start(),retime(30,1.45),retime(48,.85)]
        measured=[]
        for t in (18,27,34,49,61):
            probe=run(p,stage,t,[c for c in controls if c['tick']<=t])
            r=result(probe,follower,'Role');other=result(probe,partner,'Role')
            b=probe['entities'][owner]['body']
            target=endpoint(b,[.68,.2,0] if carry else [0,1.37,-.08])
            assert r['lock']==1 and r['owner']==owner and r['active']
            assert other['driver']!=carry and not r['driver']
            assert abs(other['seconds']/2.4-r['seconds']/1.75)<1e-5
            assert all(c[3]==1 for c in r['reached'][:2])
            assert dist(r['goal'],target)<.020
            measured.append(dict(tick=t,anchorM=dist(r['goal'],target),phase=r['seconds']/1.75))
        trace=run(p,stage,130,controls+[retime(50,1,23),retime(53,0),retime(57,1.5)])
        e=result(trace,'duet','Ensemble')
        assert e['status']==3 and e['events']==8 and e['seen']==[13,31,0,0],e
        assert not result(trace,follower,'Role')['active'] and result(trace,follower,'Role')['raised']==0
        removed=[]
        for stop in [7,23]:
            trial=run(p,stage,stop+16,[start(),method(stop,'interrupt',group='duet',occurrence=1)])
            end=result(trial,'duet','Ensemble')
            assert end['status']==4 and max(end['held'])==0
            for name in [partner,follower]:
                row=result(trial,name,'Role')
                assert row['lock']==0 and not row['active'] and not row['owner']
            removed.append((stop,end['events']))
        report[follower]=dict(samples=measured,afterSeek=e['seen'],events=e['events'],interrupted=removed)
    incomplete=setup();del incomplete[2]['components']['Role']
    rejected=run(p,incomplete,2,[start()])
    assert query(rejected)==dict(accepted=False,code=2)
    save(p,'ensemble',report);print('shared motion',report)
    return report

if __name__=='__main__':qualify(session())

