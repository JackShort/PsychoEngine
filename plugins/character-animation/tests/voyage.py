"""Combined public SDK scene. Deck, prompts, a base reader, voice, sweeps and a physical hinge."""
from math import dist,sin,cos,sqrt
from api import *
import fixture,posture,dialogue,physical
from author.bind import bind,key
from author.profiles import frame_to_local
from ensemble import rotate

def extension(**components):
    return {'Extensions':{build.NAME:components}}

def body(kind,size,**kw):
    return dict(kind=kind,shape=dict(type='box',halfExtents=[x*.5 for x in size]),**kw)
def create(name,p,**components):return dict(op='create',id=name,at=p,components=components)
def panel(size,color,**opts):return dict(kind='box',size=size,color=color,**opts)

def audio_cues():
    return dict(op='game.set',field='play.audio',value=dict(
        cues={key:dict(file=key,bus='dialogue') for key in ['welcome']}))

def scene(p,read,profile,track,overrides=False):
    profile.update(jointWrites=overrides,controlFeet=True,constraints=dict(rail=12),gripIds=dict(round=5),
        face=fixture.profile([])['morphs'],attention=[dict(node='head',y=1.6,weight=.86,limit=.7)])
    palm=dict(actor='pilot',part=read['part'],asset=read['asset'],mesh=read['mesh'],
              node=read['nodes'][profile['joints'].index('wrist.L')])
    src=(ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(profile)+         '\nconst palm='+json.dumps(palm)+'\n'+(ROOT/'tests/voyage.psy').read_text()
    phase=physical.fixture()
    rig=phase[0]['components']['Puppet']
    physical_nodes=[]
    for node in phase[1:]:
        q=node['rotation'];name=node['id'];node['at'][0]+=12
        node["components"]["Drive"]["puppet"]="recovery"
        physical_nodes.append(create(name,node['at'],Body=node['body'],
            Transform=dict(translation=node['at'],rotation=q),**extension(**node['components'])))
    visual=dict(kind='model',asset='courier',clip='pause')
    ops=[audio_cues(),dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#4c6766')),
         dict(op='game.set',field='play.physics',value=dict(joints=[
               dict(a='pelvis',b='arm',anchorA=[.21,0,0],anchorB=[-.21,0,0],kind=dict(
                 type='hinge',axisA=[0,1,0],axisB=[0,1,0]))])),
         dict(op='script.set',id='game',source=src),
         dict(op='component.set',entity='camera',component='Transform',value=dict(translation=[2.65,1.93,3.72])),
         dict(op='component.set',entity='camera',component='Camera',value=dict(target=[0,1.43,0],fov=35)),
         create('pilot',[0,.4,0],Driver={},Visual=visual,**extension(Rig=profile['rig'],PoseInput=read,
            Posture=dict(rig='pilot',plantMask=3),Dialogue=dict(line='welcome',requested=2,instance=key('narrator')))),
         create('recovery',[12,0,0],Driver={},**extension(Puppet=rig)),
         *physical_nodes]
    for row in track['entities']:ops.append(create(row['id'],[0,0,0],**extension(**row['components'])))
    deck_size=[3.25,.24,2.11]
    ops.append(create('deck',[0,.28,0],Body=body('kinematic',deck_size),Visual=panel(deck_size,'#445969',bevel=.03)))
    def child(name,at,size,color,**opts):
        ops.append(dict(**create(name,at,Visual=panel(size,color,**opts)),parent='deck'))
    child('railtop',[.75,1.235,.46],[1.28,.061,.061],'#e6b568',bevel=.48)
    for i,x in enumerate([.16,1.36]):
        child('post'+str(i),[x,.68,.46],[.042,1.10,.042],'#2c3947',bevel=.27)
    for i,x in enumerate([-.9,-.45,0,.45,.9]):
        child('board'+str(i),[x,.118,0],[.442,.005,2.06],'#7b919a')
    for k in [-1,1]:
        child('trim'+str(k+1),[k*1.47,.12,0],[.066,.01,2.03],'#d9a35e')

    for j,name in enumerate(('clear','block','steps')):
        x=-12+j*3
        data=dict(point=[x,.50 if j!=2 else .74,0],window=[1,61,2,1],heading=[1,0],
                  bounds=[3.2,2,1.5,.012])
        ops.append(create(name,[x,.5,-2],Body=dict(kind='kinematic',shape=dict(
                   type='capsule',radius=.17,halfHeight=.33)),**extension(Warp=data)))
    ops.append(create('wall',[-9,.8,-1],Body=body('static',[1,1.6,.15])))
    ops.append(create('tread',[-6,.06,-1.05],Body=body('static',[1,.12,.75])))
    ops.append(create('rise',[-6,.12,-.11],Body=body('static',[1,.24,1.13])))
    for i in range(12):
        ops.append(create('beam'+str(i),[-4+i*.72,2.,-4],Visual=panel([.44,4,.4],
                   '#32495b' if i%2==0 else '#42596b',bevel=.13)))
    ops.append(create('wallBack',[0,2.1,-4.36],Visual=panel([16,4.4,.25],'#27384b')))
    save(p,'ops',ops)
    p.rev=p.call('scene.patch',base=p.rev,requestKey='set-deck',ops=ops)['revision']
    assert p.call('audio.inspect')['files']['expectedLoadedFiles']==1
    save(p,'bindings',p.call('plugin.animation.inspect',revision=p.rev,asset='courier'))

def probe(p,end=86,tag='voyage'):
    dist_path=p.export(p.rev,tag)
    game=p.call('run.start',build=p.build,requestKey=tag+'-play')['run']
    stamp=0;rows={}
    try:
        for n in [1,2,5,12,15,21,24,27,35,37,45,53,61,65,71,80,86]:
            if n>end:break
            update=p.call('run.step',run=game,expectedTick=stamp,ticks=n-stamp,requestKey='go-'+str(n))
            stamp=update['tick']
            assert stamp==n,update
            frame=p.call('play.inspect',run=game)
            pilot=p.call('play.actors',run=game,id='pilot')['rows'][0]
            ext=pilot['extensions'][build.NAME]
            state=frame['state'];posture=ext['Posture'];source=ext['PoseInput']
            rows[n]=dict(state=state,digest=update['digest'],posture=posture,source=source,
                         voice=ext['Dialogue'],controls=pilot['animation'],written=frame.get('jointControls'),
                         clock=frame['soundCursors']['narrator'])
            assert source['status']==1 and source['observed']==n and posture['solvedTick']==n
            assert source['written']==15 and source['finalTick']==n
            assert len(frame['jointControls']['rows'])==15
            assert all(r['owner']==build.NAME and r['sourceTick']==n for r in frame['jointControls']['rows'])
            assert ext['Dialogue']['sample']==frame['soundCursors']['narrator']['sourceSample']
            assert state['solved']==state['base']==n-1
            print(n,state['mask'],round(state['worst'],5),state['root'],state['sweep'],state['remaining'],flush=True)
        if end>=86:
            assert [rows[n]['state']['root'] for n in [5,15,37,65]]==[0,1,2,0]
            assert rows[35]['state']['sweep']==[False,True,False]
            clear,wall,step=rows[86]['state']['remaining']
            assert max(clear,step)<.012 and wall>1.2
            assert max(rows[n]['posture']['worst'] for n in [12,27,35,53,71])<.01
        save(p,'voyage',dict(build=p.build,export=str(dist_path),checks=rows))
    finally:
        p.call('run.stop',run=game,expectedTick=stamp,requestKey=tag+'-stop')
    return rows

def prepare(p):
    p.rev=fixture.prepare(p,p.rev)
    profile=posture.human()
    read,meta=bind(p,'courier',profile,'pilot',feed=True,stage='beforeIK',weights={'head':0})
    read['capture']=True
    save(p,'cooked',meta)
    track=dialogue.prepare(p)
    scene(p,read,profile,track,overrides=True)
    return profile,track

if __name__=='__main__':
    p=session();prepare(p);probe(p)

