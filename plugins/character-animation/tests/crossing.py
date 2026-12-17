"""Build the deck crossing from a blank project and record actual player inputs."""
from api import *
from author.bind import bind,key
from author.database import intent
from coverage import prepare
from posture import human
from voyage import create,body,panel,extension,audio_cues
import fixture,dialogue,proof
import hashlib,os,subprocess,argparse
from contextlib import contextmanager
from contact_path import read,write,assess,compare,reconcile,skin
HERE=Path(__file__).resolve().parent
HAND=[.394,1.233,.411]
INPUT=[
    (1,1,0,0,0),
    (87,0,0,0,0),
    (94,0,1,0,0),
    (102,0,1,1,0),
    (139,0,1,1,1),
    (178,0,0,1,1),
    (189,-1,0,1,0),
    (222,0,0,1,0)]
def commands():
    return [dict(id='event'+str(tick),action='input',tick=tick,input=dict(pace=pace,hand=h,talk=v,focus=g))
            for tick,pace,h,v,g in INPUT]
def mount(p):
    tmp=p.root/'assets'/'display.gltf'
    tmp.parent.mkdir(parents=True,exist_ok=True)
    fixture.display(tmp)
    face=p.call('asset.import',id='visor',base=p.rev,requestKey='visor',path='assets/display.gltf',
        author='Animation fixture',license='Original test geometry',distribute=True,
        settings=dict(visual=True,triangles=6400,coarseTriangles=2250))
    assert face['details']['report']['morphTargets']==len(fixture.TARGETS)
    assembled=p.call('models.assemble',base=face['revision'],requestKey='mount-visor',
        source='body',id='courier',profile=dict(sockets=dict(visor=dict(
          role='head',offset=[0,.141,.321],accepts=['display']))),
        parts=dict(face=dict(asset='visor',socket='visor',kind='display')))
    p.rev=assembled['revision']
def actor_source(profile):
    return ((ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(profile)+
            '\nconst marker='+json.dumps(HAND)+'\n'+(HERE/'crossing.psy').read_text())

def environment():
    deck_size=[3.4,.24,5.8]
    ops=[create('deck',[0,.28,0],Body=body('kinematic',deck_size),Visual=panel([3.4,.20,5.8],'#253b49',bevel=.03))]
    def mounted(name,at,size,color,**opts):
        ops.append(dict(**create(name,at,Visual=panel(size,color,**opts)),parent='deck'))
    def fixed(name,at,size,color,**opts):
        ops.append(create(name,at,Visual=panel(size,color,**opts)))
    for j in range(13):
        mounted('strip'+str(j),[0,.112,(j-6)*.44],[3.25,.014,.425],'#42606c' if j%2 else '#385766',bevel=.28)
    for sign,label in [(-1,'L'),(1,'R')]:
        mounted('run'+label,[1.41*sign,.121,0],[.036,.006,5.66],'#83eee3',emission=.66)
        mounted('trim'+label,[1.643*sign,.119,0],[.094,.022,5.76],'#ed9a43',bevel=.22)
        for j in range(8):
            mounted('tab'+label+str(j),[.91*sign,.121,(j-3.5)*.678],[.08,.004,.035],'#89cdc8')
    mounted('rail',[.762,1.218,.411],[1.0,.073,.081],'#ed9b36',bevel=.40)
    mounted('led',[.792,1.224,.454],[.93,.026,.008],'#ffe3aa',emission=.84,bevel=.25)
    for j,x in enumerate((.60,1.18)):
        mounted('bar'+str(j),[x,.66,.411],[.054,1.09,.076],'#213844',bevel=.15)
        mounted('brace'+str(j),[x,.19,.411],[.148,.139,.144],'#ec9f37',bevel=.26)
    fixed('wall',[0,2.2,-4.8],[15,4.85,.32],'#223542')
    for j in range(11):
        fixed('rib'+str(j),[(j-5)*1.19,1.95,-4.57],[.093,4.2,.186],'#34515d',bevel=.18)
    for j,y in enumerate((.61,3.4)):
        fixed('band'+str(j),[0,y,-4.54],[15,.036,.065],'#4fd4c6',emission=.7)
    for sign in (-1,1):
        fixed('column'+str(sign),[2.88*sign,1.8,-1.8],[.27,3.6,.31],'#526877',bevel=.21)
        fixed('louvre'+str(sign),[2.88*sign,2.22,-1.63],[.125,1.4,.058],'#ffac4a',emission=.78)
    return ops
def stage(p,b):
    mount(p)
    track=dialogue.prepare(p)
    # Reserve a little knee flex on this moving support. Other profiles keep their authored limits.
    rig=human(support_flex=.25)
    write(p.temp/'profile.json',rig)
    profile=dict(**rig,components=['Posture','PoseInput','Mover','Dialogue'],clips=b['clips'],
        constraints=dict(rail=7),jointWrites=True,controlFeet=True,
        attention=[dict(node='head',y=1.62,weight=.85,limit=.62)],
        face=fixture.profile([])['morphs'])
    reader,_=bind(p,'courier',rig,'pilot',feed=True,stage='beforeIK',weights={'head':0})
    reader['capture']=True
    src=actor_source(profile)
    root=[0,.400,-86*1.25/60]
    extension_props=dict(Rig=profile['rig'],PoseInput=reader,Posture=dict(rig='pilot',plantMask=3),
            Dialogue=dict(line='welcome',requested=2,instance=key('narrator')),
            Mover=dict(library=b['id'],input=intent((0,1.25),style=1,action=2,pages=2,cadence=1)),
            MotionDetails={},
            Adaptation=dict(owned=3,landmarks=[1,2]+[0]*10,
               shift=[[0,.13,0,.224]]*2+[[0]*4]*10,mix=1,applyContacts=True))
    ops=[audio_cues(),dict(op='game.set',field='play.sdk',value=dict(version=1,actorView=dict(fields=['translation','rotation','clip'],components=[]))),
         dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#334d54')),
         dict(op='script.set',id='game',source=src),
         dict(op='component.set',entity='camera',component='Transform',value=dict(translation=[-1.5,1.92,3.7])),
         dict(op='component.set',entity='camera',component='Camera',value=dict(target=[0,1.42,-.52],fov=37))]
    for item in b['entities'][1:]+track['entities'][1:]+[b['entities'][0],track['entities'][0]]:
        ops.append(create(item['id'],[0,0,0],**extension(**item['components'])))
    ops.append(create('pilot',root,Driver={},Visual=dict(kind='model',asset='courier',clip='pause'),**extension(**extension_props)))
    ops.extend(environment())
    for i in range(0,len(ops),54):
        token='patch-'+str(i)
        p.rev=p.call('scene.patch',base=p.rev,requestKey=token,ops=ops[i:i+54])['revision']
    write(p.temp/'stage.json',dict(revision=p.rev,transaction=hashlib.sha256(
        json.dumps(ops,sort_keys=True,separators=(',',':')).encode()).hexdigest(),source=hashlib.sha256(src.encode()).hexdigest(),
        inputs=commands(),ops=len(ops)))
    print('staged',p.rev,len(ops),flush=True)
@contextmanager
def playing(p,build=None):
    tag='cross-'+str(time.time_ns())
    game=p.call('run.start',requestKey=tag,**({'build':build} if build else {'revision':p.rev}))['run']
    record=dict(game=game,tick=0,tag=tag)
    try:
      for i,command in enumerate(commands()):
        p.call('run.input',run=game,expectedTick=0,command=command,requestKey=tag+'-input-'+str(i))
      yield record
    finally:
      try:p.call('run.stop',run=game,expectedTick=record['tick'],requestKey=tag+'-stop')
      except RuntimeError:
        a=p.call('play.inspect',run=game)
        p.call('run.stop',run=game,expectedTick=a['tick'],requestKey=tag+'-force-stop')

# Every camera tick and transition is sampled in the native export. The
# standalone Wasm check inspects all 234 ticks through the public ledger.
MARKS=[1,4,10,16,24,34,42,50,60,70,82,87,92,96,102,107,111,118,120,130,
       144,150,154,166,178,188,189,190,192,198,199,205,206,211,222,232,234]

def native(p,build_id):
    rows=[]
    with playing(p,build_id) as r:
        for tick in MARKS:
            event=p.call('run.step',run=r['game'],expectedTick=r['tick'],ticks=tick-r['tick'],
                         requestKey=r['tag']+'-step-'+str(tick))
            r['tick']=event['tick']
            assert r['tick']==tick,event.get('error')
            pilot=p.call('play.actors',run=r['game'],id='pilot')['rows'][0]
            deck=p.call('play.actors',run=r['game'],id='deck',fields=['translation','rotation'])['rows'][0]
            e=pilot['extensions'][build.NAME]
            pose=e['PoseInput']
            assert pose['finalTick']==tick and pose['written']==15
            assert e['Mover']['sourceTick']==e['Dialogue']['sourceTick']==e['Posture']['solvedTick']==tick
            rows.append(dict(tick=tick,digest=event['digest'],clip=pilot['clip'],seconds=pilot['seconds'],
                translation=pilot['translation'],rotation=pilot['rotation'],
                deck=dict(translation=deck['translation'],rotation=deck['rotation']),
                joints=pose['finalPose'][:16],q=pose['finalOrientation'][:16],
                status=e['Posture']['status'],mask=e['Adaptation']['plantMask'],
                morphs=[v['weight'] for v in pilot.get('animation',{}).get('morphs',[])]))
            write(p.temp/'native-markers.json',rows)
            print('committed',tick,pilot['clip'],e['Posture']['status'],flush=True)
        recording=p.call('run.recording',run=r['game'])['recording']
        write(p.temp/'recording.json',recording)

def qualify(folder,webgpu=False):
    sdk=proof.pin()
    folder.mkdir(parents=True)
    p=build.guestbuild.Project(folder)
    p.rev=proof.install(p,p.base)
    bank,_=prepare(p)
    stage(p,bank)
    destination=p.export(p.rev,'crossing')
    receipt=dict(revision=p.rev,build=p.build,export=str(destination),sdk=os.environ['PIN'],
      release=read(p.temp/'package.json')['release']['sha256'],inputs=commands(),scene=read(p.temp/'stage.json'))
    write(p.temp/'build.json',receipt)
    native(p,p.build)
    cmd=['node',HERE/'crossing.mjs',p.temp]
    subprocess.run(cmd+(['--browser'] if webgpu else []),check=True)
    verify(folder,webgpu)
    assert proof.pin()==sdk

def verify(folder,webgpu):
    report,series=assess(read(folder/'wasm.json'))
    report['native']=reconcile(folder)
    if webgpu:report['gpu']=compare(folder)
    write(folder/'series.json',series)
    if not (folder/'skin.json').exists():skin(folder)
    mesh=read(folder/'skin.json')
    write(folder/'measure.json',report)
    assert report['status']=={0:234},report['status']
    assert report['driftMm']['high']<10 and report['palmMm']['high']<15
    assert report['reach']['errors']['n']==142 and report['palmMm']['n']>=70
    assert report['clockSeconds']['high']<1/48000 and report['faceError']['high']<.00001
    assert report['peakMorph']['seal']>.9 and report['peakMorph']['lidL']>.95
    assert report['gazeDeg']['low']<-10 and report['gazeDeg']['high']>10
    assert mesh['held']['low']>-.1 and mesh['held']['high']<.1
    assert mesh['swing']['low']>-.5
    if webgpu:
        view=report['gpu']
        assert not view['mismatch'] and view['jointMm']['high']<.01 and view['face']['high']<.00001
    print('hold mm',report['driftMm']['high'],'palm mm',report['palmMm']['high'],
          'swing low mm',mesh['swing']['low'],flush=True)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('--webgpu',action='store_true')
    args=parser.parse_args()
    qualify(args.folder.resolve(),args.webgpu)
