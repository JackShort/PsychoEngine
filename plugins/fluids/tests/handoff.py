"""An optional installed Ocean plugin supplies a physically moving water edge."""
from lab import *
import argparse

def experiment(with_patch):
    with guestbuild.sandbox() as p:
        rev=open_package(p)if with_patch else p.base
        package=ROOT.parent/'ocean'
        grants=read(package/'plugin.json')['permissions']
        assert sorted(grants)==sorted(read(ROOT.parents[1]/'permissions.json')['ocean'])
        rev=p.call('plugin.package.install',path=str(package),base=rev,allow={'ocean':grants},requestKey='ocean')['revision']
        selected=p.call('plugin.inspect')['providers']
        for kind in ['water.render','water.surface']:
            assert selected[kind]['owner']=='ocean'
        row=dict(Driver={},Body=dict(kind='dynamic',mass=138000,canSleep=False,buoyancy=0,terrain=False,
             shape=dict(type='box',halfExtents=[8,3,2.5])),Extensions=dict(ocean=dict(Hull={})),
             Visual=dict(kind='box',size=[16,6,5],color='#546877'))
        ops=[dict(op='game.set',field='play.sdk',value={'version':1}),
             dict(op='game.set',field='play.state',value={'patch':with_patch}),
             dict(op='terrain.configure',value={'form':'flat','elevation':-12,'water':'dry'}),
             dict(op='game.set',field='environment.vegetation',value=0),
             dict(op='create',id='packet',at=[0,12,0],components=row),
             dict(op='script.set',id='game',source=(EX/'shore.game.psy').read_text())]
        rev=p.call('scene.patch',base=rev,ops=ops,requestKey='handoff')['revision']
        r=run(p,rev)
        t=0;states=[]
        for end in (4,20,60,120,180):
            s,digest=advance(p,r,t,end,'edge')
            assert s['hulls']==1 and not s.get('edgeError'),s
            states.append(s)
            t=end
        return dict(providers=selected,states=states,digest=digest,ocean=digestfile(package/'plugin.json'))
digestfile=digest

def proof():
    a=experiment(False);b=experiment(True)
    assert [s['motion']for s in a['states']]==[s['motion']for s in b['states']]
    assert len(set(s['motion']['translation'][1]for s in a['states']))>=4
    for s in b['states']:
        assert not s.get('ownerMismatch') and s['count']>0,s
        assert s['maxHeightError']<1e-4 and s['maxVelocityError']<1e-4
    result=dict(package=release(),alone=a,paired=b,identicalMotion=True,tolerance=1e-4)
    print('PASS same hull motion, matched samples',s['count'],s['maxHeightError'],s['maxVelocityError'])
    return result

if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument('report',type=Path)
    save(a.parse_args().report,proof())
