"""Public installed-package authoring helpers. No runtime access to the source tree."""
from pathlib import Path
import json,os,sys
HERE=Path(__file__).resolve().parent
ROOT=HERE.parent
SDK=Path(os.environ['ENGINE_HOME'])
sys.path.insert(0,str(ROOT))
sys.path.insert(0,str(SDK/'scripts'))
from build import guestbuild, install, CPU, GPU, schema
from author import with_libraries, engine_record
EX=ROOT/'examples'
RECIPES=ROOT/'templates'

def read(p):
    return json.loads(p.read_text())

def save(p,v):
    guestbuild.write(p,v)

def digest(p):
    return guestbuild.sha(p.read_bytes())

def release():
    sdk=digest(SDK/'sdk.json')
    if os.environ.get('PIN'):assert os.environ['PIN']==sdk
    pkg=read(ROOT/'plugin.json')
    return dict(sdk=sdk,guest=digest(ROOT/pkg['wasm']['entry']),manifest=digest(ROOT/'plugin.json'),
        permissions=pkg['permissions'],gpu=pkg['wasm']['manifest'].get('gpu',{}).get('budget'),
        passes=len(pkg['wasm']['manifest'].get('gpu',{}).get('passes',[])))

def open_package(p):
    return install(p,cpu=not bool(release()['gpu']))

def call(name,t=1,**args):
    return dict(method=name,tick=t,args=args)

def recipe(name):
    return read(RECIPES/(name+'.json'))

def plan(p,r,label):
    conf=release()
    request=dict(recipe=r,materials=recipe('materials'),entities=['baffle'],
                 graphics=dict(gpu=conf['gpu'],grants=conf['permissions'],passes=conf['passes']))
    return p.call('script.run',source=(RECIPES/'prepare.psy').read_text(),requestKey='recipe/'+label,
                  input=request)['result']

def camera(eye,target,fov=43):
    return dict(eye=eye,target=target,fov=fov)
def settings(name):
    e=dict(sun=[-.43,.59,.79],sunStrength=3.9,exposure=1.02,vegetation=0,fog=.09,clouds=.21)
    if name in ('fire','volcano','vortex'):
        e.update(sky=dict(tint='#324568' if name!='volcano' else '#875859',ambient=1.34,brightness=.51),sunStrength=.66)
    if name=='campfire':
        e=dict(sun=[-.62,.16,.55],sunStrength=.5,exposure=1.05,vegetation=0,fog=.12,clouds=.1,sky=dict(tint='#3a4a72',ambient=.62,brightness=.4))
        c=[camera([1.9,1.25,3.0],[0,.85,0],44),camera([.75,.62,1.35],[0,.5,0],46),camera([-2.6,2.3,2.4],[0,.7,0],44)]
    elif name=='blaze':
        e=dict(sun=[-.52,.62,.45],sunStrength=3.4,exposure=.95,vegetation=0,fog=.1,clouds=.15)
        c=[camera([15,6.5,24],[1.4,8.2,0],50),camera([5.5,3.2,10.5],[-.2,5.2,1],52),camera([-19,21,21],[3,5.5,0],52)]
    elif name=='burst':
        e=dict(sun=[.42,.72,.4],sunStrength=3.1,exposure=1,vegetation=0,fog=.08,clouds=.2)
        c=[camera([3.3,3.7,4.6],[-.1,.95,-.1],50),camera([1.5,1.75,2.5],[-.5,.75,-.2],50),camera([-4.2,3.0,3.4],[0,.8,0],48)]
    elif name=='mud':
        e=dict(sun=[.55,.6,.35],sunStrength=2.8,exposure=1,vegetation=0,fog=.1,clouds=.3)
        c=[camera([3.9,3.7,6.4],[-.1,1.05,.2],48),camera([1.7,1.9,2.9],[-.35,1.15,-.1],48),camera([-3.4,5.6,3.4],[0,1,.2],48)]
    elif name=='fountain': c=[camera([1.58,1.49,2.94],[0,.57,0]),camera([.93,.78,1.52],[.08,.54,.09]),camera([.01,3.51,.03],[0,.2,0],48)]
    elif name=='flood':c=[camera([3.61,3.15,4.97],[0,.39,0],55),camera([1.23,.94,1.86],[-.39,.49,-.12],55),camera([0,6.1,.01],[0,.12,0],58)]
    elif name=='fire':c=[camera([1.65,1.78,4.29],[0,1.37,0],46),camera([.02,.9,.28],[0,1.28,-.9],68),camera([-2.7,1.52,2.19],[0,1.16,0],42)]
    elif name=='volcano':c=[camera([3.01,2.78,5.85],[-.43,1.06,0],48),camera([2.62,1.48,1.72],[-.5,1.16,0],53),camera([.1,7.32,.17],[0,.4,0],52)]
    else:c=[camera([.09,1.89,4.44],[0,1.8,0],50),camera([1.68,1.47,2.23],[0,1.84,0],56),camera([-.26,2.34,2.79],[0,1.79,0],59)]
    return e,c

def author(p,name,definition=None):
    rev=open_package(p)
    raw=definition if definition else recipe(name)
    prepared=plan(p,raw,name)
    assert prepared['ok'],prepared
    env,cameras=settings(name)
    data=dict(name=name,environment=env,cameras=cameras,plan=prepared,gameplay=(EX/'director.psy').read_text(),modules={})
    source=with_libraries(EX/'author.psy')
    if (EX/'scenery.psy').exists():source=(EX/'scenery.psy').read_text()+'\n'+source
    rev=p.call('script.run',source=source,input=data,requestKey='scene')['result']['revision']
    ui={}
    if (EX/'game.jsx').exists():
        ui=dict(version=1,initial={},fonts=dict(mono='builtin:mono'),hotKeys=dict(Escape='back',Back='back'),
                jsx=with_libraries(EX/'game.jsx'),css=with_libraries(EX/'game.css'))
        rev=p.call('ui.set',source=ui,base=rev,requestKey='hud')['revision']
    return rev,source,data,ui

def run(p,revision):
    return p.call('run.start',seat=0,revision=revision,requestKey='start')['run']

def advance(p,r,t,end,prefix="step"):
    while t<end:
        nxt=min(end,t+480)
        receipt=p.call('run.step',run=r,expectedTick=t,ticks=nxt-t,requestKey=prefix+str(nxt))
        assert receipt['tick']==nxt,receipt.get('error',str(receipt)[:240])
        t=nxt
    s=p.call('play.inspect',run=r)['state']
    assert not s.get('rejected'),s.get('rejected')
    return s,receipt['digest']

def fresh(folder):
    """Keep isolated sessions while sharing a verified generic player encode."""
    import shutil
    folder.mkdir(parents=True)
    source=os.environ.get('FLUID_PLAYER_CACHE')
    if source and Path(source).is_file():
        target=folder/'state/transfer-cache/player.bin'
        target.parent.mkdir(parents=True,mode=0o700)
        # core-174 docs/startup.md describes digest checks and fallback.
        shutil.copyfile(source,target)
    return guestbuild.Project(folder)
