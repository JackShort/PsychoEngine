"""Scale control with 200 original articulated guards and 40 four-footed mounts.
This independent gameplay fixture exercises ordinary Visual bindings.
The SDK's compatibility-renderer Four Banners route is audited separately.
"""
from math import pi,cos,sin
from api import *
from coverage import collection
from posture import animal
from author.database import database,intent
from voyage import create,extension

def soldiers():
    obj,clips=collection()
    parts=obj['geometry']['parts'];nodes=obj['settings']['rig']
    compact=[]
    for zone in nodes['zones']:
        root=zone['joints'][0].split('.')[0]
        choices=[parts[i] for i in zone['pieces']]
        piece=max(choices,key=lambda v:v['size'][0]*v['size'][1]*v['size'][2])
        zone['pieces']=[len(compact)]
        color='#edbd6e' if root=='head' else '#4678a4' if root in ('spine','hip') else piece['color']
        compact.append(dict(kind='box',size=piece['size'],translation=piece['translation'],color=color))
    obj['geometry']['parts']=compact
    obj['settings'].update(triangles=900,coarseTriangles=100)
    return obj,clips

def mounts():
    spec=animal('bay',4,.27,1.4,1.68)
    data=spec['rig'];names=spec['joints'];bones=[];zones=[];parts=[]
    for j,name in enumerate(names):
        row=data['bind'][j]
        p=row[:3]
        bone=dict(name=name,position=p)
        if row[3]>0:bone['parent']=names[row[3]-1]
        if name.startswith('tip'):bone['tip']=[p[0],0,p[2]+.11]
        if name in ['neck','tailTip']:bone['tip']=[p[0],p[1]+.18,p[2]]
        bones.append(bone)
        pos=list(p)
        if name=='trunk':size=[.62,.64,2.08]
        elif name=='neck':size=[.42,.65,.72];pos[1]+=.2
        elif name.startswith('tip'):size=[.20,.15,.32]
        elif name.startswith('tail'):size=[.11,.18,.38]
        else:size=[.16,.7,.18];pos[1]-=.31
        zones.append(dict(joints=[name],pieces=[len(parts)]))
        parts.append(dict(kind='box',translation=pos,size=size,
                         color='#bd7248' if name in ('trunk','neck') else '#613528'))
    feet=[n for n in names if n.startswith('tip')]
    tracks={};clips=[]
    for k,(duration,speed,name) in enumerate([(1.2,1.25,'amble'),(.79,2.90,'trot')]):
        times=[duration*j/36 for j in range(37)]
        channels=[];anchors={}
        for i,t in enumerate(feet):
            sign=-1 if i in (1,2) else 1
            swing=.24+.12*k
            for j,node in enumerate(['root','fold','tip']):
                values=[]
                for time in times:
                    phase=sign*sin(2*pi*time/duration)
                    lift=max(0,-sign*cos(2*pi*time/duration))
                    angle=[swing*(phase-.37*lift),swing*.91*lift,-swing*(phase+.54*lift)][j]
                    values.append([sin(.5*angle),0,0,cos(.5*angle)])
                channels.append(dict(node=t.replace('tip',node),path='rotation',times=times,values=values))
            anchors[t]=[[0,duration*.2],[duration*.8,duration]] if sign>0 else [[.3*duration,.7*duration]]
        clips.append(dict(name=name,channels=channels))
        tracks[name]=dict(kind='cycle',velocity=[0,speed],contacts=anchors)
    return dict(id='bay',geometry=dict(parts=parts),settings=dict(
           rig=dict(type='custom',joints=bones,zones=zones,testPose=False),animations=clips,
           locomotion=dict(fps=45,pelvis='trunk',clips=tracks,feet=[dict(node=x,sole=.076) for x in feet]),
           triangles=900,coarseTriangles=100),author='Animation fixture',license='Original',distribute=True),feet


def stage(p,*,variant="active"):
    guards,spec=soldiers()
    horse,feet=mounts()
    for asset in (guards,horse):
        response=p.call('models.prepare',base=p.rev,requestKey='cook-'+asset['id'],**asset)
        p.rev=response['revision']
    a,_=database(p,'body',p.rev,[d for d in spec if d['name'] in ['stride','dash']],
                ['ankle.L','ankle.R','wrist.L','wrist.R'],['ankle.L','ankle.R'],fallback='stride',prefix='foot')
    b,_=database(p,'bay',p.rev,[dict(name='amble',style=1,action=2),dict(name='trot',style=1,action=2)],
                feet,feet,fallback='amble',prefix='hoof')
    ids=[f'{g}{i:03}' for g,n in [('f',200),('m',40)] for i in range(n)]
    source='const batches='+json.dumps([ids[i:i+32] for i in range(0,224,32)]+[ids[224:]+[None]*16])+'\n'
    source+='const labels='+json.dumps([a['clips'],b['clips']])+'\n'
    source+='const slow='+json.dumps(intent((0,1.25),action=2,pages=1,cadence=4))+'\n'
    source+='const fast='+json.dumps(intent((0,2.90),action=2,pages=1,cadence=4))+'\n'
    source+=(ROOT/'tests/fleet.psy').read_text()
    if variant=='cohort':
        groups=[]
        for prefix,total,n in [('f',200,12),('m',40,4)]:
            for j in range(n):
                groups.append([[prefix+f'{i:03}',0 if i<n else (i%8)/8] for i in range(j,total,n)])
        source=source.split('function step')[0]
        source+='const groups='+json.dumps(groups)+'\n'
        source+='const leaders='+json.dumps([g[0][0] for g in groups]+[None]*16)+'\n'
        source+=(ROOT/'tests/cohort.psy').read_text()
    if variant in ('palette','kinematic'):
        groups=[[prefix+f'{i:03}' for i in range(j,total,8)]
                for prefix,total in [('f',200),('m',40)] for j in range(8)]
        source=source.split('function step')[0]
        source+='const groups='+json.dumps(groups)+'\n'
        source+='const drivers='+json.dumps([g[0] for g in groups]+[None]*16)+'\n'
        source+='const kinematic='+json.dumps(variant=='kinematic')+'\n'
        source+=(ROOT/'tests/palette.psy').read_text()
    if variant in ('hooks','core'):
        source='return {step(f){return {state:{tick:f.tick}}}}'
    ops=[dict(op='terrain.configure',value=dict(form='flat',water='dry',turf='#455863')),
         dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='script.set',id='game',source=source),
         dict(op='component.set',entity='camera',component='Transform',value=dict(translation=[13,19,25])),
         dict(op='component.set',entity='camera',component='Camera',value=dict(target=[0,0,-4],fov=47))]
    if variant=='core':
        p.rev=p.call('plugin.remove',base=p.rev,id=build.NAME,requestKey='remove-package')['revision']
    for target in ([] if variant=='core' else a['entities']+b['entities']):
        ops.append(create(target['id'],[0,0,0],**extension(**target['components'])))
    for group,total,leaders,bank,model,base in [('f',200,12,a,'body','stride'),('m',40,4,b,'bay','amble')]:
        if variant in ('palette','kinematic'):leaders=1
        for i in range(total):
            name=f'{group}{i:03}'
            if i<leaders:
                ext=extension(Mover=dict(library=bank['id'],input=intent((0,1.25),action=2,pages=1,cadence=4)),
                              MotionDetails={})
            else:
                ext=extension(Follower=dict(leader=f'{group}{i%leaders:03}',phase=(i%8)/8,detail=2+i%3))
            if variant=='core' or variant in ('palette','kinematic') and i>=8:ext={}
            x=(i%20-9.5)*1.16
            z= -(i//20)*1.28-2 if group=='f' else 1.4-3.1*(i//20)+2.1
            if variant=='kinematic':
                ext['Body']=dict(kind='kinematic',terrain=False,layer=2,mask=1,
                    shape=dict(type='sphere',radius=.17))
            else:ext['Driver']={}
            ops.append(create(name,[x,0,z],Visual=dict(kind='model',clip=base,asset=model),**ext))
    for n in range(0,len(ops),70):
        p.rev=p.call('scene.patch',base=p.rev,requestKey='patch-'+str(n),ops=ops[n:n+70])['revision']
    return p.rev

def preflight(p):
    run=p.call('run.start',revision=p.rev,requestKey='preflight')['run']
    check=p.call('run.step',run=run,expectedTick=0,ticks=14,requestKey='check-traffic')
    p.call('run.stop',run=run,expectedTick=check['tick'],requestKey='close-preflight')
    assert check['tick']==14,check.get('error')
    print('fleet preflight',check.get('script'),flush=True)

def capture(p):
    path=p.export(p.rev,'fleet')
    info=dict(export=str(path),build=p.build,checks={})
    run=p.call('run.start',build=p.build,requestKey='march')['run'];t=0
    try:
        for n in (2,6,12,18,22,28,36,48):
            record=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey='advance-'+str(n))
            t=record['tick'];assert t==n,record
            state=p.call('play.inspect',run=run)['state']
            assert state['count']==240 and state['tick']==n and state['sample']==n-1,state
            info['checks'][n]=dict(digest=record['digest'],state=state)
            print('fleet',n,state)
        save(p,'fleet',info)
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey='halt')

if __name__=='__main__':
    p=session();stage(p);preflight(p);capture(p)

