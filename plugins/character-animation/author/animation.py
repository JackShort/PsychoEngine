"""Composable authoring and audit helpers over the public SDK and portable data."""
from collections import defaultdict
from math import dist
from statistics import mean
from .database import database
from .speech import speech
from .articulation import articulation,measure_track
from .bake import bake
from .contact_bake import bake_contacts, footprint
from .profiles import joint_index

def inspect(p,asset):
    def table(name):
        rows=[];cursor=None
        while True:
            view=p.call('models.inspect',id=asset,revision=p.rev,table=name,limit=250,
                        **({'cursor':cursor} if cursor else {}))
            rows.extend(view['rows']);cursor=view.get('cursor')
            if not cursor:return rows
    return {key:table(key) for key in ['nodes','bones','clips','morphs']}

def pose(p,asset,clip,seconds,*,table='bones',animation=None):
    page=p.call('models.pose',id=asset,clip=clip,revision=p.rev,seconds=seconds,
                animation=animation or {},table=table,limit=250)
    return dict(source='cooked',space='fitted',stage='sampled',seconds=seconds,
                clip=clip,table=table,rows=page['rows'],summary=page['summary'])

def retarget(p,source,target,mapping,clips,*,id,commit=False,fps=60):
    """Estimate end-point offsets on shared clips and preserve an explicit mapping."""
    src,dst=inspect(p,source),inspect(p,target)
    from collections import Counter
    source_count=Counter(n['name'] for n in src['nodes'])
    target_count=Counter(n['name'] for n in dst['nodes'])
    source_names={n['name']:n for n in src['nodes']}
    target_names={n['name']:n for n in dst['nodes']}
    missing=sorted(set(clips)-{r['name'] for r in src['clips']})
    unknown=[(a,b) for a,b in mapping.items() if source_count[a]!=1 or
             b is not None and target_count[b]!=1]
    result=dict(unsupported=unknown,missing=missing,estimate={},committed=False)
    if unknown or missing:return result
    for a,b in mapping.items():
        if b is None:continue
        result['estimate'][a]=dict(target=b,bindDistanceM=dist(source_names[a]['position'],target_names[b]['position']))
    data=dict(base=p.rev,id=id,source=target,settings=dict(retarget=dict(
             source=source,clips=clips,map=mapping,prefix='remap-',fps=fps)))
    plan=p.call('models.prepare',**data,dryRun=True)
    result['preview']=plan['details']['report']['preparation']['retarget']
    result['skipped']=[a for a,b in mapping.items() if b is None]
    result['previewSpace']='fitted bind pose'
    result['endpoints']={a:v['bindDistanceM'] for a,v in result['estimate'].items()
        if not any(n['parent']==source_names[a]['index'] for n in src['nodes'])}

    if commit:
        result['change']=p.call('models.prepare',**data,requestKey='retarget-'+id)
        p.rev=result['change']['revision'];result['committed']=True
    return result

def match(p,case,actor):
    query=dict(method='match',tick=1,args=dict(actor=actor))
    value=p.call('plugin.run',id='character-animation',case=dict(case,calls=[query]))
    return value['report']['methods'][0]

def preview(p,take,frames,*,width=320,labels=('shot','frame','timecode'),columns=3,key='preview'):
    return p.call('film.preview',**take,frames=frames,requestKey=key,
        contactSheet=dict(width=width,columns=columns,labels=list(labels)))

def compare(p,left,right,frames):
    return p.call('film.compare',left=left,right=right,frames=frames,decode=True)

def relative(support,point):
    """World point to the support frame. Preserve rotations as well as travel."""
    x,y,z,w=support.get('rotation',[0,0,0,1]);x,y,z=-x,-y,-z
    a,b,c=[u-v for u,v in zip(point,support['translation'])]
    i,j,k=2*(y*c-z*b),2*(z*a-x*c),2*(x*b-y*a)
    return [a+w*i+y*k-z*j,b+w*j+z*i-x*k,c+w*k+x*j-y*i]

def contacts(frames):
    open={};records=[]
    for f in frames:
        for joint,item in list(open.items()):
            if f.get('contacts',{}).get(joint)!=item['support']:open.pop(joint)
        for joint,owner in f.get('contacts',{}).items():
            if joint not in f['points']:continue
            local=relative(f['supports'][owner],f['points'][joint])
            if joint not in open:
                row=dict(joint=joint,support=owner,space='support',first=f['tick'],
                         local=local,maxDriftM=0,clearanceM=local[1],samples=[])
                records.append(row);open[joint]=row
            row=open[joint];drift=dist(row['local'][::2],local[::2])
            row.update(last=f['tick'],maxDriftM=max(row['maxDriftM'],drift),
                       clearanceM=min(row['clearanceM'],local[1]))
            row['samples'].append([f['tick'],drift,local[1]])
    return records

def trajectory(frames):
    return [dict(tick=r['tick'],space='world',requested=r['desired'],accepted=r['root'],
                 driftM=dist(r['desired'],r['root'])) for r in frames if 'desired' in r]


def validate(actor,clip,frames,*,required=(),loop=False,markers=None,expected=None,
             slip=.01,penetration=.002,seam=.015,spike=.15,drift=.012):
    """Report distinct defects in the declared observation space and source ticks."""
    if len(frames)<2:raise ValueError('validation needs at least two observations')
    failures=[]
    def fail(check,first,last,channel,space,value,threshold):
        failures.append(dict(check=check,actor=actor,clip=clip,channel=channel,space=space,
                        ticks=[first,last],measured=value,threshold=threshold,
                        reproduce=dict(actor=actor,clip=clip,tick=first)))
    def local(f,j):
        p=f['points'][j]
        if 'root' not in f:return p
        return relative(dict(translation=f['root'],rotation=f.get('rotation',[0,0,0,1])),p)
    nodes=set(required).union(*(f['points'] for f in frames))
    for name in sorted(nodes):
        absent=[f['tick'] for f in frames if name not in f['points']]
        if absent and name in required:
            fail('incomplete-coverage',absent[0],absent[-1],name,'joint',len(absent),0)
        if loop and not absent:
            offset=dist(local(frames[0],name),local(frames[-1],name))
            if offset>seam:fail('loop-seam',frames[0]['tick'],frames[-1]['tick'],name,'root',offset,seam)
        for a,b,c in zip(frames,frames[1:],frames[2:]):
            if not all(name in f['points'] for f in (a,b,c)):continue
            left,at,right=[local(f,name) for f in (a,b,c)]
            if dist(left,right)>spike:continue
            residual=dist(at,[(x+y)/2 for x,y in zip(left,right)])
            if residual>spike:fail('joint-spike',b['tick'],b['tick'],name,'root',residual,spike)
    for interval in contacts(frames):
        for check,index,bound,sign in [('planted-slide',1,slip,1),('penetration',2,penetration,-1)]:
            outliers=[(v[0],v[index]*sign) for v in interval['samples'] if v[index]*sign>bound]
            if outliers:fail(check,outliers[0][0],outliers[-1][0],interval['joint'],
                             interval['support'],max(v[1] for v in outliers),bound)
    root=[row for row in trajectory(frames) if row['driftM']>drift]
    if root:fail('root-drift',root[0]['tick'],root[-1]['tick'],'root','world',max(r['driftM'] for r in root),drift)
    for name,tick in (expected or {}).items():
        actual=(markers or {}).get(name)
        difference=abs(actual-tick) if actual is not None else None
        if difference is None or difference>1:
            fail('marker',min(tick,actual or tick),max(tick,actual or tick),name,'simulation',difference,1)
    return dict(passed=not failures,defects=failures,samples=len(frames))

def profile(run,report=None):
    hooks=run['hooks']
    costs={name:{key:dict(mean=mean(h[name][key] for h in hooks),peak=max(h[name][key] for h in hooks))
                 for key in ('fuel','hostCalls','transferBytes','outputs','queries')}
                 for name in ('prePhysics','animation','postPhysics')}
    return dict(hooks=costs,stateBytes=run['stateBytes'],stageUs=run.get('elapsedUs'),
                gpu=report if report else dict(available=False,reason='No renderer in isolated headless probe'),
                searchCalls=sum(item.get('method')=='match' for item in run.get('methods',[])))


def runtime_cost(snapshot,*,plugin='character-animation'):
    """Read timing distributions from one public run.profile receipt.

    Native replay uses instrumented CPU time. It cannot supply browser,
    resident GPU memory or display timing. The values include one another,
    so never add medians across hooks or host categories.
    """
    statistics=snapshot.get('metrics',{})
    wanted={
        'tick':'cpu.tick',
        'resolve':'cpu.resolveAndTrail',
        'subjects':'extension.@engine.subjects',
        'jointSolve':'extension.@engine.jointSolve'}
    for hook in ('prePhysics','animation','postPhysics'):
        prefix='extension.'+plugin+'.'+hook
        wanted[hook]=prefix
        for part in ('guestMs','exchangeMs','poseReadMs','poseWriteMs','otherHostMs','finishMs','bindMs','prepareMs'):
            wanted[hook+'.'+part]=prefix+'.'+part
    rows={}
    for part,source in wanted.items():
        metric=statistics.get(source)
        if not metric:
            rows[part]=dict(available=False,reason='No '+source+' measurement in this receipt')
        else:
            rows[part]=dict(available=True,metric=source,
                **{key:metric.get(key) for key in ('unit','count','p50','p95','p99')})
    return dict(source=snapshot.get('source','instrumented aggregate'),
        build=snapshot.get('build'),digest=snapshot.get('digest'),plugin=plugin,
        host=snapshot.get('host'),tick=snapshot.get('tick'),selection=snapshot.get('selection'),
        metrics=rows,overlap=True,gpu=dict(available=False,reason='Use profile.measure on the sealed browser build'))


def observation(actor,profile,tick,*,stage='final',supports=None,contacts=None,
                desired=None,joints=()):
    """Return world-space joint centres and effector tips from play.actors.

    Use the actor, named support frames and tick from the same committed
    snapshot. The source tick is verified before applying the actor transform.
    Support transforms place local y=0 on the contact plane. This samples
    skeleton tips. Test skinned vertices separately for visible penetration.
    """
    from .physics import rotate,vector
    from math import hypot
    rig=profile['rig']
    ext=actor['extensions']['character-animation']
    pose=ext['PoseInput']
    posture=ext['Posture']
    if not isinstance(tick,int) or tick<=0:
        raise ValueError('A committed positive simulation tick is required')
    if pose['source']!=actor['id'] or pose['status']!=1:
        raise ValueError('A resolved same-actor pose binding is required')
    if stage=='base' and pose['feed']:
        stamp,pos,orient=pose['observed'],posture['base'],posture['basis']
    elif stage=='solved':
        stamp,pos,orient=posture['solvedTick'],posture['achieved'],posture['orientation']
    elif stage=='final' and pose['capture']:
        stamp,pos,orient=pose['finalTick'],pose['finalPose'],pose['finalOrientation']
    else:raise ValueError('Choose an available stage (base needs feed, final needs capture)')
    if stamp!=tick:raise ValueError(f'Stale {stage} pose at tick {stamp}, expected {tick}')
    def rotation(v):
        q=vector(v,4)
        if abs(hypot(*q)-1)>.001:raise ValueError('Expected a unit quaternion')
        return q
    root=vector(actor['translation'],3)
    q=rotation(actor['rotation'])
    def point(index,tip):
        offset=rotate(rotation(orient[index]),tip)
        fitted=[a+b for a,b in zip(vector(pos[index][:3],3),offset)]
        return [a+b for a,b in zip(root,rotate(q,fitted))]
    points={}
    for joint in joints:
        index=profile['joints'].index(joint)
        points[joint]=point(index,(0,0,0))
    for name,slot in profile['effectors'].items():
        if name in points:raise ValueError('Ambiguous joint and tip '+name)
        end=joint_index(rig['chains'][slot][2],len(profile['joints']),f'chains[{slot}].end')
        points[name]=point(end,vector(rig['tips'][slot][:3],3))
    if set(contacts or {})-points.keys():raise ValueError('A contact has no declared tip or joint')
    if set((contacts or {}).values())-set(supports or {}):raise ValueError('Missing support frame')
    result=dict(tick=tick,sourceTick=stamp,stage=stage,points=points,root=list(root),rotation=list(q),
                supports=supports or {},contacts=contacts or {})
    if desired is not None:result['desired']=list(vector(desired,3))
    return result
