"""Original articulated courier, indexed gaits and a luminous morph display."""
import base64
import json
from math import pi, sin, cos
import struct

TARGETS = ('open', 'round', 'spread', 'seal', 'smile', 'frown', 'brows',
           'squint', 'lidL', 'lidR', 'pupilX', 'pupilY')
CYCLES = [('pause', 2.0, 0., 0., 0., 8), ('stride', 1.08, 1.25, .34, 0., 24),
          ('dash', .68, 2.90, .61, 0., 20), ('spring', 1.08, 1.25, .36, 1., 22),
          ('veer', 1.0, 1.25, .32, 0., 22)]


def character():
    cloud, gold, blue, joint, metal = '#e4e9db','#fba82b','#177f8a','#1b3340','#546475'
    parts, bones, zones, clips, index = [], [], {}, [], {}

    def bone(name, parent, x, y, z=0, **kw):
        if parent:
            kw['parent'] = parent
        bones.append(dict(name=name, position=[x,y,z], **kw))

    def body(b, kind, at, size, color, **kw):
        zones.setdefault(b, []).append(len(parts))
        parts.append(dict(kind=kind, translation=at, size=size, color=color,
                          **dict(dict(segments=20, roughness=.36,
                                      metallic=.48 if color in [metal,joint] else .12), **kw)))

    bone('hip', None, 0,.900, radius=.2)
    bone('spine','hip',0,1.055)
    bone('neck','spine',0,1.437)
    bone('head','neck',0,1.600, tip=[0,1.946,0])
    body('hip','box',[0,.923,0],[.45,.196,.322],joint,bevel=.25)
    body('hip','box',[0,.918,.156],[.198,.084,.022],gold,bevel=.16)
    body('spine','capsule',[0,1.211,0],[.508,.546,.354],blue)
    body('spine','box',[0,1.254,.103],[.428,.322,.192],cloud,bevel=.28)
    body('spine','box',[0,1.254,.195],[.181,.101,.034],joint,bevel=.24)
    for i in range(3):
        body('spine','box',[-.044+.044*i,1.254,.213],[.022,.045,.008],
             '#56fafa' if i<2 else gold, emission=.59, bevel=.2)
    body('spine','box',[0,1.20,-.189],[.385,.397,.182],gold,bevel=.2)
    body('neck','cylinder',[0,1.465,0],[.175,.152,.175],joint)
    body('neck','cylinder',[0,1.48,0],[.239,.054,.239],gold)
    body('head','box',[0,1.743,0],[.675,.47,.536],cloud,bevel=.28)
    body('head','box',[0,1.78,-.047],[.725,.421,.457],gold,bevel=.32)
    body('head','box',[0,1.742,.192],[.624,.359,.192],blue,bevel=.24)
    body('head','box',[0,1.742,.237],[.58,.319,.133], '#102530',bevel=.22, roughness=.54)
    body('head','box',[0,1.925,.112],[.677,.064,.395],gold,bevel=.37)
    for sign, side in ((1,'L'),(-1,'R')):
        arm, elbow, hand, thigh, calf, ankle = [b+'.'+side for b in ('arm','elbow','wrist','thigh','knee','ankle')]
        bone(arm,'spine',.312*sign,1.358)
        bone(elbow,arm,.384*sign,1.11,.018)
        bone(hand,elbow,.401*sign,.873,.042,tip=[.401*sign,.79,.058])
        bone(thigh,'hip',.14*sign,.864)
        bone(calf,thigh,.145*sign,.487,.03)
        bone(ankle,calf,.149*sign,.13,0,tip=[.149*sign,.094,.184])
        body('head','sphere',[.347*sign,1.737,0],[.134,.266,.243],joint)
        body('head','sphere',[.375*sign,1.737,0],[.119,.218,.207],blue)
        body('head','sphere',[.411*sign,1.737,0],[.061,.104,.104],gold)
        body(arm,'sphere',[.319*sign,1.345,0],[.205,.221,.236],gold)
        body(arm,'capsule',[.357*sign,1.224,.01],[.16,.252,.155],cloud)
        body(elbow,'sphere',[.383*sign,1.11,.018],[.15,.149,.148],joint)
        body(elbow,'capsule',[.393*sign,.988,.026],[.174,.226,.168],blue)
        body(elbow,'cylinder',[.399*sign,.923,.036],[.167,.056,.164],gold)
        body(hand,'sphere',[.401*sign,.832,.052],[.178,.185,.183],joint)
        body(hand,'sphere',[.355*sign,.842,.112],[.09,.11,.094],metal)
        body(thigh,'capsule',[.144*sign,.671,.013],[.215,.396,.204],cloud)
        body(calf,'sphere',[.145*sign,.488,.02],[.195,.194,.216],joint)
        body(calf,'capsule',[.148*sign,.309,.013],[.193,.312,.197],blue)
        body(calf,'cylinder',[.149*sign,.213,.009],[.188,.07,.197],gold)
        body(ankle,'box',[.149*sign,.104,.071],[.229,.153,.364],cloud,bevel=.24)
        body(ankle,'box',[.149*sign,.036,.073],[.237,.072,.376],joint,bevel=.19)

    for name,period,speed,amplitude,style,_ in CYCLES:
        channels=[]
        times=[period*i/36 for i in range(37)]
        def channel(node, axis, fn):
            angles=[fn(t*2*pi/period) for t in times]
            if axis=='position':
                path, values='translation',angles
            else:
                path='rotation'
                values=[[sin(x/2) if i==axis else 0. for i in range(3)]+[cos(x/2)] for x in angles]
            channels.append(dict(node=node,path=path,times=times,values=values))
        contacts={}
        for sign, side in ((1,'L'),(-1,'R')):
            offset = 2.60 if name=='dash' else 0.
            swing = lambda t: sign * sin(t+offset)
            lift = lambda t: max(0.,-sign*cos(t+offset))
            flex = lambda t: .045+amplitude*(1.24+.7*style)*lift(t)
            channel('thigh.'+side,0,lambda t: amplitude*swing(t)-.46*flex(t))
            channel('knee.'+side,0,flex)
            channel('ankle.'+side,0,lambda t: -amplitude*swing(t)-.54*flex(t)+.17*lift(t)*amplitude)
            channel('arm.'+side,0,lambda t: .17*amplitude-(1.07+style*.38)*amplitude*swing(t))
            channel('elbow.'+side,0,lambda t: -.12-amplitude*(.52+.39*lift(t)+.43*style))
            if not speed:
                times_on=[[0,period]]
            else:
                center=((0 if sign==1 else .5) - offset/(2*pi))%1
                width=.115 if name=='dash' else .19
                times_on=[[max(0.,k+center-width)*period,min(1.,k+center+width)*period]
                          for k in (-1,0,1) if k+center+width>0 and k+center-width<1]
            contacts['ankle.'+side]=times_on
        channel('hip','position',lambda t: [0.,.90+(.008*sin(t) if not speed else
                                    (.022+.025*style)*sin(t)**2),0.])
        channel('spine',1,lambda t: .22*amplitude*cos(t))
        clips.append(dict(name=name,channels=channels))
        item=dict(kind='cycle' if speed else 'idle',contacts=contacts)
        if name=='veer':
            item['path']=[[t,1.25*(1-cos(t)),1.25*sin(t),t] for t in [0,.25,.5,.75,1.]]
        elif speed:
            item['velocity']=[0,speed]
        index[name]=item
    rig=dict(type='custom',joints=bones,testPose=False,softness=.15,smooth=1,
             zones=[dict(pieces=pieces,joints=[name]) for name,pieces in zones.items()])
    settings=dict(rig=rig,animations=clips,triangles=28000,coarseTriangles=5600,threshold=62,
                  locomotion=dict(fps=30,pelvis='hip',features=['wrist.L','wrist.R'],
                                  feet=[dict(node='ankle.'+s,sole=.13) for s in ['L','R']], clips=index),
                  markers={'stride':[dict(time=.31,name='stepL'),dict(time=.85,name='stepR')]})
    return dict(id='body',geometry=dict(parts=parts),settings=settings,
                author='Animation fixture',license='Original test geometry',distribute=True)


def display(path):
    """Generate a rigid glTF face with paired eyes, brows and a rounded lip loop."""
    points, triangles, shapes = [], [], [[] for _ in TARGETS]
    def grid(nx,ny,vertex):
        start=len(points)
        for i in range(nx+1):
            for j in range(ny+1):
                p=vertex(i/nx,j/ny,'')
                points.append(p)
                for k,name in enumerate(TARGETS):
                    q=vertex(i/nx,j/ny,name)
                    shapes[k].append([q[a]-p[a] for a in range(3)])
                if i and j:
                    d=start+i*(ny+1)+j
                    a,b,c=d-ny-2,d-1,d-ny-1
                    triangles.extend([a,b,d,a,d,c])

    for side,sign in (('L',1),('R',-1)):
        def eye(u,v,key):
            a,h=2*pi*u,pi*v
            x=sin(a)*sin(h)
            y=-cos(h)
            lid=key=='lid'+side
            return [.125*sign+.032*x+(.037 if key=='pupilX' else 0.),
                    .022+(.004 if lid else .044)*y+(.007*(1-x*x) if lid else 0.)
                    +(.017 if key=='pupilY' else 0.),.008*cos(a)*sin(h)]
        def eyebrow(u,v,key):
            x=2*u-1
            return [sign*(.124+.053*x),.094+.009*(1-x*x)
                    +(.018-.015*x if key=='brows' else 0.)+(-.013+.012*x if key=='squint' else 0.)
                    +.0055*cos(2*pi*v),-.006*sin(2*pi*v)]
        grid(22,12,eye)
        grid(20,8,eyebrow)
    def mouth(u,v,key):
        t,p=2*pi*u,2*pi*v
        x,y=cos(t),sin(t)
        width={'round':.043,'spread':.109,'seal':.069}.get(key,.078)
        gap={'open':.035,'round':.019,'seal':0.}.get(key,.001)
        bend={'smile':.046,'frown':-.033}.get(key,0.)
        return [(width+.007*cos(p))*x,-.064+(gap+.007*cos(p))*y+bend*(x*x-.4),.007*sin(p)]
    grid(48,10,mouth)
    raw=bytearray()
    views,acc=[],[]
    def add(data,index=False):
        while len(raw)%4:
            raw.append(0)
        start=len(raw)
        if index:
            raw.extend(struct.pack('<%dH'%len(data),*data))
        else:
            for v in data:
                raw.extend(struct.pack('<3f',*v))
        item=dict(bufferView=len(views),componentType=5123 if index else 5126,count=len(data),
                  type='SCALAR' if index else 'VEC3')
        if not index:
            item.update(min=list(map(min,zip(*data))),max=list(map(max,zip(*data))))
        views.append(dict(buffer=0,byteOffset=start,byteLength=len(raw)-start))
        acc.append(item)
        return len(acc)-1
    primitive=dict(attributes=dict(POSITION=add(points)),indices=add(triangles,True),
                   targets=[dict(POSITION=add(s)) for s in shapes],material=0)
    doc=dict(asset=dict(version='2.0'),scene=0,scenes=[dict(nodes=[0])],
             nodes=[dict(mesh=0,name='screen')],meshes=[dict(primitives=[primitive],
                 weights=[0]*len(TARGETS),extras=dict(targetNames=TARGETS))],accessors=acc,bufferViews=views,
             materials=[dict(pbrMetallicRoughness=dict(baseColorFactor=[.21,.94,.88,1],
                 metallicFactor=.02,roughnessFactor=.4),doubleSided=True,emissiveFactor=[.16,.99,.91])],
             buffers=[dict(byteLength=len(raw),uri='data:application/octet-stream;base64,'+
                            base64.b64encode(raw).decode())])
    path.write_text(json.dumps(doc,separators=(',',':')))


def prepare(p,rev):
    tmp=p.root/'assets'/'display.gltf'
    tmp.parent.mkdir(parents=True,exist_ok=True)
    display(tmp)
    face=p.call('asset.import',id='visor',base=rev,requestKey='visor',path='assets/display.gltf',
        author='Animation fixture',license='Original test geometry',distribute=True,
        settings=dict(visual=True,triangles=6400,coarseTriangles=2250))
    assert face['details']['report']['morphTargets']==len(TARGETS)
    body=p.call('models.prepare',base=face['revision'],requestKey='create-rig',**character())
    assembled=p.call('models.assemble',base=body['revision'],requestKey='mount-visor',
        source='body',id='courier',profile=dict(sockets=dict(visor=dict(
          role='head',offset=[0,.141,.321],accepts=['display']))),
        parts=dict(face=dict(asset='visor',socket='visor',kind='display')))
    return assembled['revision']


def index_request():
    return dict(id='courier',feet=['ankle.L','ankle.R'],hands=['wrist.L','wrist.R'],
        clips=[dict(name=name,style=style,samples=count) for name,_,_,_,style,count in CYCLES])


def profile(clips):
    return dict(clips=clips, head=dict(node='head',height=1.6),
        torso=dict(node='spine',height=1.055), arms=[
          dict(root='arm.'+side,joint='elbow.'+side,end='wrist.'+side,pole=[.62*sign,.92,-.38])
          for side,sign in [('L',1),('R',-1)]],
        morphs=[dict(group=['mouth','expression','eyes'][i//4],index=i%4,
                      target=name,node='part.face.0') for i,name in enumerate(TARGETS)])


def scene(p, rev):
    from pathlib import Path
    baseline=(Path(__file__).parent/'control.psy').read_text()
    ops=[
        dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#385162')),
        dict(op='game.set',field='play.sdk',value=dict(version=1)),
        dict(op='script.set',id='game',source=baseline),
        dict(op='component.set',entity='camera',component='Transform',value=dict(translation=[1.45,1.48,3.2])),
        dict(op='component.set',entity='camera',component='Camera',value=dict(target=[0,1.05,-.8],fov=38)),
        dict(op='create',id='pilot',at=[0,0,-1.6],components={
            'Driver':{},'Visual':dict(kind='model',asset='courier',clip='pause')})]
    def panel(name,at,size,color,**kw):
        visual=dict(kind='box',size=size,color=color,roughness=.58,**kw)
        ops.append(dict(op='create',id=name,at=at,components={'Visual':visual}))
    panel('studio',[0,-.02,0],[30,.06,25],'#455761')
    panel('back',[0,2.83,-5.25],[22,6.0,.32],'#334b5e')
    panel('wing',[-4.3,2.6,0],[.25,5.3,12],'#274b54')
    for i in range(10):
        panel('fin'+str(i),[-4+i*1.12,2.35,-5.0],[.08,5.2,.17],'#415f70',bevel=.14)
    for i in range(7):
        panel('inset'+str(i),[-4.10,1.9,-4.6+1.54*i],[.115,3.1,.2],'#a0e3eb',emission=.36,bevel=.16)
    for i,sign in enumerate([-1,1]):
        panel('lip'+str(i),[1.31*sign,.016,0],[.035,.006,14],'#ffd473')
        panel('rail'+str(i),[1.36*sign,.016,0],[.024,.006,14],'#6c8f97')
    for i in range(12):
        panel('mark'+str(i),[-1.14,.017,-4.8+i*.79],[.19,.008,.028],'#e5dbb4')
    return p.call('scene.patch',base=rev,requestKey='stage',ops=ops)['revision']
