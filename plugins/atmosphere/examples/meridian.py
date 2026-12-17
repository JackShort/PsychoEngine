"""Original fantasy court and wind-driven luminous plumes. No runtime changes."""
from pathlib import Path
from tempfile import TemporaryDirectory
import json,sys
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tests'))
from browser import Project, write, install
from document import arguments, bind, artifact, emit
from locations import Location, rot, xyz
from watch import interface
from math import sin,cos,pi,tau
from random import Random

# Public SI units, XYZ, metres and m/s. The game samples the field at four
# positions on the positive X axis through the spindle, never guest memory.
DECK=dict(
    configure=dict(seed=340,center=[0,5,0],span=[28,24,28],resolution=[5,5,5],fade=2,lanes=251,effects=1),
    region=dict(id=1,mask=8192+16384+32768+262144+4+2,
                center=[0,4.5,0],radii=[8,10,8],shape=3,fade=2.8,wind=[0,0,0],extinction=.011),
    flow=dict(id=1,axis=[0,1,0],radius=6.8,swirl=5.2,radial=0,falloff=.45),
    cloud=dict(id=4,mask=16383,center=[-12,8,-52],extent=[46,32,12],shape=3,seed=731,
               coverage=.65,density=.049,anvil=.42,erosion=.36,softness=.25,
               deformation=0,drift=[0,0,0],shadow=.42,procedural=True,layer=1),
    probes=[[r,4.5,0] for r in [.62,1.08,1.74,2.42]],
    seats=[[[.45,3.4,15.8],[0,4.2,0],42],[[5.45,2.66,6.78],[0,4.16,0],62],[[2,13.2,1.6],[0,2,0],58]])
ACTIONS=[('reverse','KeyR','Reverse'),('calm','KeyX','Still wind'),('veil','KeyD','Show dust'),('view','KeyC','View')]
KEYS=[(4,'calm'),(6,'veil'),(8,'veil'),(10,'calm'),(43,'reverse'),(81,'view'),(85,'view'),(89,'view')]
TICKS=[2,4,5,7,9,11,22,43,44,61,79,82,86,90]
SEA='#48eccf'
GOLD='#ffb961'
STONE='#4f566a'
BRONZE='#b58753'
DEEP='#243348'
INK='#132339'
def spiral(i,radius):
    """Batch low-poly flecks and narrow, tapered accents in local space."""
    rng=Random(780+i*131)
    groups=[]
    def cloud(count,color,energy,mean,loose):
        mesh=dict(kind='mesh',positions=[],indices=[],color=color,emission=energy,castsShadow=False,gi=False)
        def diamond(p,w,h):
            x,y,z=p; ids=mesh['indices']; pts=mesh['positions']; start=len(pts)
            pts.extend([xyz([x+w,y,z]),xyz([x,y,z+w]),xyz([x-w,y,z]),xyz([x,y,z-w]),
                        xyz([x,y+h,z]),xyz([x,y-h,z])])
            for j in range(4):
                a,b=start+j,start+(j+1)%4
                ids.extend([start+4,b,a,start+5,a,b])
        for _ in range(count):
            t=rng.random()
            a=t*tau*(1.8-.14*i)+i*1.54+.21*sin(9*t+i)+rng.gauss(0,.1*loose)
            r=radius*(.79+.14*cos(8*t+i)+.24*(2*t-1)**2)+rng.gauss(0,.084*loose)
            h=.92+t*6.6+rng.gauss(0,.102*loose)
            size=mean*(.47+rng.random()**2*1.16)
            diamond([r*cos(a),h,r*sin(a)],size,size*(1.1+rng.random()*1.72))
        groups.append(mesh)
    tone=[GOLD,'#ffe6ae',SEA,'#52beff'][i]
    cloud(186,tone,4.8,.018,1)
    cloud(94,'#ffdfb0' if i%2==0 else '#78ffee',3.5,.014,3.15)
    cloud(36,tone,8.6,.036,1.3)
    return dict(op='create',id='ribbon'+str(i),at=[0,0,0],
                components={'Visual':dict(kind='group',parts=groups,castsShadow=False,gi=False),'Driver':{}})

def court(stage):
    p=stage.part
    def disk(x,h,z,d,y,colour,**props):p([x,h,z],[d,y,d],colour,'cylinder',segments=36,**props)
    def arc(at,d,w,colour,slope=0,**props):
        p(at,[d,d,d],colour,'torus',segments=48,tube=w/d,rotation=rot(0,slope),**props)
    for i in range(4):
        disk(0,.055+i*.115,0,10.2-i*.66,.195,[INK,DEEP,STONE,INK][i])
    for j in range(28):
        a=tau*j/28; x=sin(a);z=cos(a)
        p([3.61*x,.48,3.61*z],[.63,.09,1.74],STONE if j%3 else DEEP,yaw=a)
        p([4.16*x,.555,4.16*z],[.06,.035,.45 if j%4==0 else .22],BRONZE,yaw=a)
    for d in [2.8,5.23,5.48,8.65,8.89]:arc([0,.529,0],d,.024,BRONZE,emission=.34)
    disk(0,.53,0,5.07,.13,INK)
    disk(0,.57,0,2,.31,BRONZE)
    disk(0,.82,0,1.76,.22,DEEP)
    arc([0,.963,0],1.72,.045,SEA,emission=2.6)
    stage.light('heart',[0,1.42,0],380,5,SEA)
    stage.flush('astrolabe')
    for side in [-1,1]:
        for j in range(9):
            x,z=side*.99,4.18+j*.98
            p([x,.355,z],[1.953,.25,.96],STONE if j%2==1 else DEEP)
            p([1.93*side,.488,z],[.057,.019,.96],BRONZE,emission=.26)
            if j%3==1:
                disk(side*2.28,.42,z,.7,.86,INK)
                disk(side*2.28,.94,z,.76,.26,BRONZE)
                disk(side*2.28,1.12,z,.47,.18,GOLD,emission=2.6)
                p([side*2.28,1.45,z],[.4,.55,.4],GOLD,'cone',emission=2.25)
                stage.light('votive'+str(j)+('W' if side==1 else 'E'),[side*2.28,1.46,z],125,3.3,GOLD)
    stage.flush('approach')
    # Raised bronze halo aligned to the horizon, with individual hour marks.
    for d,w,c in [(12,.17,INK),(11.84,.036,GOLD),(11.35,.1,BRONZE),(10.87,.024,SEA)]:
        arc([0,4.25,-4.8],d,w,c,pi/2,emission=2 if w<.04 else 0)
    for j in range(60):
        a=j*tau/60; major=j%5==0; r=5.22 if major else 5.48
        p([r*sin(a),4.25+r*cos(a),-4.74],[.12 if major else .048,.79 if major else .26,.092],
          GOLD if major else BRONZE,rotation=rot(2,-a),emission=1.3 if major else .4)
    stage.flush('dial')
    for side in [-1,1]:
        for j,(x,z,h) in enumerate([(5.27,1.9,4.95),(5.15,-4.8,7.05),(8.4,-8,9.6),(11,-2.1,5.2),(14,-11.45,11.4)]):
            x*=side
            for yy,d,y,c in [(.22,1.59,.85,INK),(.74,1.22,.29,BRONZE),((h+.76)/2,.94,h-.76,STONE),(h-.39,1.2,.34,DEEP),(h-.14,1.3,.17,BRONZE),(h+.03,1.44,.19,DEEP)]:
                disk(x,yy,z,d,y,c)
            for k in range(7):
                a=k*tau/7
                p([x+.463*sin(a),(h+.6)/2,z+.463*cos(a)],[.055,h-1.44,.067],BRONZE,yaw=a)
            p([x,h+.97,z],[.78,1.8,.78],BRONZE,'cone')
            p([x,h+1.91,z],[.19,.51,.19],SEA,'sphere',emission=2.25)
        stage.flush('west' if side==1 else 'east')
    stage.light('azur',[0,4.7,-3],810,8.5,SEA)
    stage.light('lantern',[0,6.6,-.5],390,6.5,GOLD)
    rng=stage.rng
    slopes=[(rng.uniform(-69,69),-6,rng.uniform(-69,-37),rng.uniform(4,13),rng.uniform(9,35),rng.uniform(7,12)) for _ in range(18)]
    slopes +=[(side*rng.uniform(15,24),-5,rng.uniform(-31,13),rng.uniform(4,9),rng.uniform(9,29),rng.uniform(5,11)) for side in [-1,1] for _ in range(6)]
    stage.boulders('ridge',slopes)
def scene():
    stage=Location('harbour')
    court(stage)
    env=dict(sun=[-.45,-.46,-.75],sunStrength=3.2,wind=0,vegetation=0,
             fog=.78,clouds=.095,exposure=.96,atmosphere=dict(sight=True,
             optics=dict(aerosolDepth=.12,moonLux=.24,nightGain=23500),
             volumes=[dict(id='veil',kind='mist',center=[0,3,-20],radii=[66,7,22],density=.019,
                        seed=316,scale=5,erosion=.45,velocity=[0,0,0],albedo=[.32,.66,1])]))
    terrain=dict(form='void',water='dry',waterColor='#145667',
                 hydrology=dict(bodies=[dict(id='still',kind='ocean',height=.074,waves=[
                    dict(direction=[.66,.73],amplitude=.027,wavelength=4,speed=.48)])]))
    play=dict(sdk={'version':1},controls=dict(move=False,look=False,actions=[
        dict(id=a,key=k,label=l,button=i) for i,(a,k,l) in enumerate(ACTIONS)]),
        ui=dict(title='Meridian',style='precision',eyebrow='The sky court',start='Read the wind',
                accent='#62edd2',tips='R reverses the wind. X calms it. D shows or hides the dust. C changes the view.'),
        state=dict(view=0,calm=False,visible=True,sign=1,faults=0,phase=[0,0,0,0]))
    eye,target,fov=DECK['seats'][0]
    ops=[dict(op='game.set',field=k,value=v) for k,v in
       [('name','Meridian'),('environment',env),('rules','game'),('play',play)]]
    ops.extend([dict(op='terrain.configure',value=terrain),
         dict(op='set',entity='camera',component='Transform',field='translation',value=eye),
         dict(op='set',entity='camera',component='Camera',field='target',value=target),
         dict(op='set',entity='camera',component='Camera',field='fov',value=fov)])
    return ops+stage.ops+[spiral(i,p[0]) for i,p in enumerate(DECK['probes'])]
def create(here):
    with TemporaryDirectory(prefix='meridian-',dir=here) as td:
        p=Project(Path(td))
        rev=p.base
        ops=[dict(op='script.set',id='game',source='return {step(f){return {state:f.state}}}')]+scene()
        for i in range(0,len(ops),8):
            rev=p.call('scene.patch',base=rev,ops=ops[i:i+8],requestKey='scene/'+str(i))['revision']
        rev=install(p,rev)
        n='atmosphere'
        release=p.call('plugin.tools',id=n,method='create')['rows'][0]['sha256']
        # No scripted rain or lightning is armed. We select only the four
        # relevant requests from the compiled weather source.
        patch={k:{f:v for f,v in DECK[k].items() if f!='mask'} for k in ['configure','region','flow','cloud']}
        patch['region'].update(rain=0,snow=0,hail=0,wind=[0,0,0],gust=[0,0,0],turbulence=0,coverage=.095,density=1,direct=1,ambient=1)
        patch.update(name='meridian',point=DECK['probes'][0],tracks=[],strikes=[])
        rev,approved=bind(p,n,rev,release,'weather','dust',dict(preset='harbour',patch=patch))
        compiled=p.call('plugin.cook',id=n,method='compile',sha256=release,files=[dict(id='source',document='dust')],
            args=dict(start=1,count=1),requestKey='directions')
        product=artifact(p,compiled['files']['commands'])
        table={row['name']:row['args'] for row in product['rows'][0]['commands']}
        sceneData=dict(configure=table['configure'],region=table['setRegion'],flow=table['setFlow'],
                        cloud=table['setCloud'],seats=DECK['seats'],probes=DECK['probes'])
        code='const deck='+json.dumps(sceneData,separators=(',',':'))+'\n'+(ROOT/'examples/meridian.game.psy').read_text()
        ui=interface()
        ui['jsx']=ui['jsx'].split('function view(u){')[0]+(ROOT/'examples/meridian.ui.psy').read_text()
        ui['css']=ui['css'].replace('--accent:#ffd58a','--accent:#7ce5ce')+'\n.station-action { min-height:43px; }'
        rev=p.call('scene.patch',base=rev,ops=[dict(op='script.set',id='game',source=code),
            dict(op='ui.set',source=ui)],requestKey='bind')['revision']
        layouts=[]
        for w,h in [(390,742),(1120,630)]:
            keys=[row[0] for row in ACTIONS]
            args=dict(viewport=dict(size=[w,h]),model=dict(phase='playing'),
                       inputs=[dict(type='activate',node=k) for k in keys])
            sample=p.call('ui.test',**args)
            assert sample==p.call('ui.test',**args)
            assert not sample['draw']['dropCount'] and [x['name'] for x in sample['commands']]==keys
            buttons=[x for x in sample['ui']['rows'] if x.get('id') in keys]
            assert len(buttons)==4 and all(b['hitPoint'] for b in buttons)
            layouts.append(dict(size=[w,h],buttons=buttons,events=sample['commands'],digest=sample['ui']['digest']))
        run=p.call('run.start',revision=rev,seat=0,requestKey='run')['run']
        cmd=[]
        for t,name in KEYS:
            for dt,val in [(0,{name:1}),(1,{})]:
                c=dict(action='input',tick=t+dt,id='event'+str(t+dt),input=val)
                p.call('run.input',run=run,expectedTick=0,command=c,requestKey=c['id']);cmd.append(c)
        rows=[];prev=0
        for t in TICKS:
            step=p.call('run.step',run=run,expectedTick=prev,ticks=t-prev,requestKey='advance'+str(t))
            if step['tick']!=t:raise RuntimeError(step.get('failure',step))
            s=p.call('play.inspect',run=run)['state']
            print(t,'wind',s['speed'][0],'phase',s['phase'][0],s['visible'],flush=True)
            assert s['active'] and s['sourceTick']==t-1 and not s['faults'],s
            rows.append(dict(tick=t,digest=step['digest'],state=s));prev=t
        states={x['tick']:x['state'] for x in rows}
        assert states[5]['speed']==[0]*4 and states[4]['phase']==states[7]['phase']==states[9]['phase']
        assert not states[7]['visible'] and states[9]['visible']
        assert all(a>0 and abs(a+b)<1e-5 for a,b in zip(states[43]['speed'],states[44]['speed']))
        assert max(map(abs,states[79]['phase']))<1e-4
        emit(here,sceneData,p,rev,rows,'meridian')
        write(here/'meridian'/'recipe.json',dict(release=release,document=approved['digest'],requests=list(table),
              used=['configure','setRegion','setCloud','setFlow'],cost=compiled['cost'],layouts=layouts))
        write(here/'meridian'/'commands.json',cmd)
if __name__=='__main__':create(arguments())
