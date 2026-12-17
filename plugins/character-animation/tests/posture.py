"""Four original rig mappings, moving supports, unreachable goals and bounded secondary motion."""
from math import dist,sin,cos,isfinite
from copy import deepcopy
from api import *
from fixture import character
from author.profiles import profile,frame_to_local

def human(*, support_flex=0.):
    chains=[]
    for side,sign in [('L',1),('R',-1)]:
        chains.append(dict(id='sole'+side,nodes=[s+'.'+side for s in ['thigh','knee','ankle']],
                           kind='support',tip=[0,-.13,.072],bend=[0,0,1],swing=1.33,flex=[support_flex,2.91]))
    for side,sign in [('L',1),('R',-1)]:
        chains.append(dict(id='palm'+side,nodes=[s+'.'+side for s in ['arm','elbow','wrist']],
                           kind='palm',tip=[0,-.04,.03],bend=[sign*.4,-.85,-.42],swing=2.30))
    joints=character()['settings']['rig']['joints']
    return profile('guide',joints,spine='spine',chains=chains,roles={'eyes':'eye','face':'head','seat':'hip'},
                   pairs=[(j['name'],j['name'][:-1]+'R') for j in joints if j['name'].endswith('.L')],
                   optional=['eyes'],grips={'round':[.81,.84,.92,.75,.73]},
                   sockets={'chin':dict(node='head',offset=[0,.03,.18])})

def animal(name,n,radius,height,span):
    joints=[dict(name='trunk',position=[0,height,0]),
            dict(name='neck',position=[0,height+.15,span*.75],parent='trunk')]
    chains=[];pairs=[]
    for i in range(n//2):
        z=span*(.5-i/(n//2-1))
        for side,sign in [('L',1),('R',-1)]:
            nodes=[a+str(i)+'.'+side for a in ('root','fold','tip')]
            for j,node in enumerate(nodes):
                bend=1 if i%2==0 else -1
                p=[radius*sign*(1+j*.13),height-(height-.076)*j*.5,z+(bend*.09 if j==1 else 0)]
                joints.append(dict(name=node,parent=nodes[j-1] if j else 'trunk',position=p))
                if sign==1:pairs.append((node,node[:-1]+'R'))
            chains.append(dict(id='hoof'+str(i)+side,nodes=nodes,kind='support',
                               tip=[0,-.076,.03],bend=[.26*sign,0,bend]))
    joints+=[dict(name='tailBase',position=[0,height+.10,-span*.50],parent='trunk'),
             dict(name='tailTip',position=[0,height+.06,-span*.74],parent='tailBase')]
    return profile(name,joints,chains=chains,pairs=pairs,springs=[dict(joint='tailTip')],
                   colliders=[dict(joint='trunk',radius=.25)],roles={'seat':'trunk'})

def rigs():
    return [human(),animal('horse',4,.27,1.4,1.68),animal('lynx',4,.18,.61,.83),
            animal('walker',6,.52,.84,1.22)]

def deck(v=(.22,0,0),yaw=.31):
    return actor('deck',[0,-.12,0],dict(kind='kinematic',velocity=list(v),
        angularVelocity=[0,yaw,0],shape=dict(type='box',halfExtents=[4,.12,4])))

def reach(t,x=.405,z=.46,slot=2,owner='deck',actor='guide',identifier=1,space=2):
    return method(t,'reach',actor=actor,slot=slot,id=identifier,space=space,relativeTo=owner,
                  point=[x,1.235,z],orientation=[0,0,0,1],priority=55,weight=1,
                  tolerance=.015,fadeTicks=4,releaseTicks=4)
def stage(asset,mask=3,**args):
    return [actor('rig',Rig=asset['rig']),actor(asset['name'],Posture=dict(rig='rig',plantMask=mask,**args))]


def qualify(p):
    profiles=rigs();assembly=[deck(v=[.12,0,0],yaw=.2)]
    save(p,'profiles',profiles)
    for i,r in enumerate(profiles):
        n=2 if i==0 else r['rig']['count']
        assembly+=[actor('rig'+str(i),Rig=r['rig']),
                   actor(r['name'],Posture=dict(rig='rig'+str(i),plantMask=2**n-1))]
    trial=run(p,assembly,19)
    summary={}
    for i,r in enumerate(profiles):
        n=2 if i==0 else r['rig']['count']
        row=result(trial,r['name'])
        assert row['active']==2**n-1 and row['owners'][:n]==['deck']*n
        assert row['worst']<.01 and row['status']==0,(r['name'],row['worst'],row['status'])
        summary[r['name']]=dict(held=n,errorM=row['worst'],joints=r['joints'],
                        skipped=r['skipped'],active=row['active'],iterations=row['used'])
    assert summary['guide']['skipped']==['eyes']
    neg=[]
    for kwargs,expect in [
        (dict(chains=[dict(id='test',nodes=['body','knee','foot'])]),'broken.chains[0].nodes'),
        (dict(chains=[],pairs=[('body','body')]),'ambiguous symmetry'),
        (dict(chains=[],joints=[dict(name='a',parent='b'),dict(name='b',parent='a')]),'cyclic chain')]:
        kwargs.setdefault('joints',[dict(name='body',position=[0,0,0])])
        try:profile('broken',**kwargs);raise AssertionError('unvalidated bad profile')
        except ValueError as e:
            assert expect in str(e);neg.append(str(e))
    h=profiles[0]
    # Queries are returned from committed n–1. Point is relative to the same
    # rotating support as the athlete's stance, not an interpolated proxy.
    calls=[reach(1),method(2,'grip',actor='guide',id=1,name=6,fingers=[.8,.8,.85,.67],thumb=.7),
           reach(27,z=3.1),method(36,'release',actor='guide',id=1,fadeTicks=4)]
    calls+=[method(t,'constraint',actor='guide',slot=i) for t in range(6,42) for i in range(3)]
    case=stage(h)+[deck()]
    test=run(p,case,42,calls)
    rows=[r['result'] for r in test['methods'] if 'goal' in r['result']]
    feet=[r for r in rows if r['slot']<2]
    hand=[r for r in rows if r['slot']==2 and r['tick']<27]
    far=[r for r in rows if r['slot']==2 and 27<=r['tick']<36]
    worst=max(r['error'] for r in feet);palm=max(r['error'] for r in hand)
    assert worst<=.01 and palm<=.015,(worst,palm)
    assert all(r['grip']==6 and r['owner']=='deck' for r in hand)
    assert all(.5<r['error']<3.3 and r['limit']>0 and not r['converged'] for r in far)
    assert result(test,'guide')['active']==3 and not rows[-1]['found']
    assert dist(feet[0]['achieved'],feet[-2]['achieved'])>.07
    assert max(dist(r['local'],feet[r['slot']]['local']) for r in feet)<1e-5
    source=stage(h)+[deck()]
    both=run(p,source,23,[reach(1),reach(1,-.405,slot=3,identifier=2)])
    assert result(both,'guide')['active']==15 and result(both,'guide')['worst']<.015
    # Measure against a persistent moving anchor in an explicit owner socket.
    held=stage(h,socket=[[0,0,0,0]]*2+[[0,0,-.05,1]]+[[0,0,0,0]]*9)+[deck()]
    probe=run(p,held,7,[reach(1,space=3),method(7,'constraint',actor='guide',slot=2)])
    assert query(probe)['error']<.015
    rejected=run(p,source,3,[reach(1),reach(2,slot=3),
                 method(3,'release',actor='guide',id=8,fadeTicks=0)])
    assert [r['result']['code'] for r in rejected['methods']]==[0,3,5]
    assembly=[actor('r',Rig=h['rig']),deck(v=[.17,0,0])]
    assembly += [actor('a'+str(i),Posture=dict(rig='r',plantMask=3)) for i in range(16)]
    stress=run(p,assembly,9,[reach(1+i//4,actor='a'+str(i)) for i in range(16)])
    assert all(result(stress,'a'+str(i))['active']==7 for i in range(16))
    peak=max(stress['hooks'],key=lambda x:x['animation']['fuel'])['animation']
    report=dict(supports=summary,rejected=neg,deck=dict(soleMaxM=worst,palmMaxM=palm,
        doubleGripMaxM=result(both,'guide')['worst'],limitingJoint=h['joints'][far[0]['limit']-1],
        unreachableResidualM=far[0]['error'],samples=rows),peak16=peak)
    save(p,'posture',report)
    print('soles',worst,'palm',palm,'far',far[0]['error'],'fuel16',peak['fuel'])
    return report




def capacities(p):
    twelve=animal('many',12,.5,.77,3.1)
    all_down=run(p,stage(twelve,4095)+[deck(v=[0,0,0],yaw=0)],7)
    assert result(all_down,'many')['active']==4095 and result(all_down,'many')['worst']<.01
    data=character()['settings']['rig']['joints']
    data.extend(dict(name=f'digit{i}',parent='wrist.L',position=[.35+i*.02,.834,.13])
                for i in range(5))
    hand=profile('guide',data,spine='spine',chains=[dict(id='palm',kind='palm',bend=[.4,-.85,-.42],
                    nodes=['arm.L','elbow.L','wrist.L'])],
                 digits=[dict(hand='palm',finger=i,joint=f'digit{i}',curl=1.13) for i in range(5)])
    led=[reach(1,slot=0),method(2,'grip',actor='guide',id=1,name=5,fingers=[0,.25,.50,.75],thumb=1)]
    pose=result(run(p,stage(hand,0)+[deck()],7,led),'guide')
    rotations=[pose['orientation'][i] for i in range(16,21)]
    angles=[abs(q[0]) for q in rotations]
    assert all(a<b for a,b in zip(angles,angles[1:])),rotations
    horse=animal('spring',4,.27,1.4,1.68)
    def sample(t,reset=False):
        record=result(run(p,stage(horse,0,reset=reset),t),'spring')
        rows=record['achieved']
        return [rows[horse['joints'].index(n)][:3] for n in ['tailBase','tailTip']]
    a,b=sample(1);c,d=sample(42);e,f=sample(42,True)
    assert d[1]<b[1]-.01 and abs(dist(a,b)-dist(c,d))<1e-5 and dist(b,f)<1e-6
    extra=dict(effectorCount=12,independentDigitCurl=angles,initial=b,settled=d,reset=f)
    save(p,'capacity',extra);print('capacity and springs',extra)
    return extra


if __name__=='__main__':
    p=session();qualify(p);capacities(p)
