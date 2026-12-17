"""Mount and dismount through a pinned animated socket and public role clock."""
from api import *
from fleet import mounts
from fixture import character
from voyage import create,extension
from author.bind import bind
from ensemble import setup

def stage(p,stop=0):
    bay,_=mounts()
    for obj in (bay,character()):
        p.rev=p.call('models.prepare',base=p.rev,requestKey='cook-'+obj['id'],**obj)['revision']
    seat=[0,.32,-.04]
    contact=[[.389,-.536,.208,1],[-.389,-.536,.208,1]]
    sockets={'saddle':dict(node='trunk',offset=seat)}
    for side,position in zip(('L','R'),contact):
        sockets['stirrup'+side]=dict(node='trunk',offset=[a+b for a,b in zip(seat,position)])
    p.rev=p.call('models.assemble',base=p.rev,source='bay',id='saddled',parts={},requestKey='seat',
        profile=dict(sockets=sockets))['revision']
    def sample(asset,actor,joints):
        data,_=bind(p,asset,dict(joints=joints),actor)
        return [dict(actor=actor,part=data['part'],asset=data['asset'],mesh=data['mesh'],node=key)
                for key in data['nodes'][:len(joints)]]
    attach,*stirrups=sample('saddled','horse',['socket.'+k for k in sockets])
    hip,*boots=sample('body','rider',['hip','ankle.L','ankle.R'])
    links=dict(source='horse',part=attach['part'],asset=attach['asset'],mesh=attach['mesh'],
               nodes=[attach['node']]+[0]*11,mask=1,role=True)
    profile=dict(clips={'7':'pause'},seatOffset=[0,.9,0],contacts=[])
    for i,s in enumerate(['L','R']):
        chain=[name+'.'+s for name in ('thigh','knee','ankle')]
        profile['contacts'].append(dict(root=chain[0],joint=chain[1],end=chain[2],
                                       contact=i,pole=[(-1 if i else 1)*.4,.69,.75]))
    src=(ROOT/'gameplay/animation.psy').read_text()
    for name,data in [('saddle',attach),('pelvis',hip),('rider',profile),
                      ('stop',stop),('stirrups',stirrups),('boots',boots)]:
        src+='\nconst '+name+'='+json.dumps(data)+'\n'
    src+=(ROOT/'tests/shared.psy').read_text()
    role=setup()[0]['components']['Ensemble']
    role['offsets'][1]=[0,0,0,0]
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#48645a')),
         dict(op='script.set',id='game',source=src),
         create('duet',[0,0,0],**extension(Ensemble=role)),
         create('horse',[0,.22,0],Driver={},Visual=dict(kind='model',asset='saddled',clip='amble'),
                **extension(Role=dict(group='duet'))),
         create('rider',[-.85,.18,-.21],Driver={},Visual=dict(kind='model',asset='body',clip='pause'),
             **extension(Role=dict(group='duet',contact=contact+[[0]*4,[0]*4]),Attachments=links))]
    p.rev=p.call('scene.patch',base=p.rev,requestKey='shared',ops=ops)['revision']


def measure(p,stop=0):
    run=p.call('run.start',revision=p.rev,requestKey='mount')['run'];t=0;frames={}
    try:
        ticks=[92] if stop else [1,3,12,14,17,18,19,21,31,33,34,38,41,48,51,57,62,69,72,77,82,92]
        for n in ticks:
            update=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey='at-'+str(n))
            t=update['tick'];assert t==n,update.get('error')
            state=p.call('play.inspect',run=run)['state']
            frames[n]=state
            print('mount',n,state['lock'],state['error'],state['mode'],flush=True)
        save(p,'ride',frames)
        end=frames[92]
        assert end['count']=={0:52,7:0,31:15}[stop]
        assert end['worst']<.02 and end['worstBoot']<.001,end
        assert end['mode']==(4 if stop else 3)
        assert not end['active'] and not end['lock'] and not end['raised']
        assert not end['owner'] and not any(end['contactWeights'])
        assert end['events']=={0:8,7:2,31:3}[stop]
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='stop')
if __name__=='__main__':
    stop=int(sys.argv[2]) if len(sys.argv)>2 else 0
    p=session();stage(p,stop);measure(p,stop)

