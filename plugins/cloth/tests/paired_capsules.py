"""Two moving cylindrical supports on one prepared sheet. Independent interval bounds."""
import json,math,os,sys
from itertools import product
from pathlib import Path
from contact_bounds import bound
from capsule import gap,sub
from recovery import input_rows
from numerics import method,probe,ZERO
from verify import guestbuild,add,verify_sdk,PUBLIC_KIT

def samples(mode):
    old=list(product((0.,.29,.52,.81,1.12,1.35,1.51),(.05,.11,.14,.18),(24.,)))
    old.extend(product((.11,.66,1.17,1.51),(.13,.19),(31.,)))
    if mode=='target':
        old=[old[i] for i in (20,24,29,31,33,35)]
    elif mode!='all':raise ValueError('expected target or all')
    return [(a,r,v,-.2) for a,r,v in old]+[(a,r,v,-.24) for a,r,v in old if r==.19]

def measure(p,angle,radius,speed,start):
    _,asset,rows=input_rows(256,angle,radius,speed)
    for item in rows[1:]:
        item["at"][2]=start
        item["components"]["SupportStart"]["translation"][2]=start
    spec=asset['records']['Surface']
    faces=spec['faces'][:480]
    rest=spec['rest'][:96]
    panel=dict(angle=angle,radius=radius,speed=speed,start=start,vertices=96,triangles=160,budget=256)
    extent=(-.55*math.sin(angle),.55*math.cos(angle),0.)
    begins=[]
    for item in rows[1:]:
        lo,hi=[tuple(z+t*w for z,w in zip(item['at'],extent)) for t in (-1,1)]
        vertices=[(x,y+3,z)for x,y,z in rest]
        clearance=min(gap(lo,hi,*[vertices[faces[j+k]]for k in range(3)])-radius for j in range(0,len(faces),3))
        begins.append(clearance)
    panel.update(initial=begins)
    try:
        first=probe(p,rows,1,[],gravity=ZERO)
        read=probe(p,rows,2,[method(2,key) for key in ('contacts','budget','nodes')],gravity=ZERO)
    except RuntimeError as error:
        if 'fuel' in str(error).lower():
            return dict(panel,status='fuel',reason=str(error)[:320])
        raise
    c,b,n=read['observed']
    panel.update(peak=max(first['peak'],read['peak']),work=b['work'],contacts={k:v for k,v in c.items()if k!='depth'})
    delta=dict(panel,entities=[first['entities'][key] for key in ('left','right')],positions=n['positions'][:96],
               faces=faces,rest=rest)
    physical=bound(json.loads(json.dumps(delta)))
    surfaces=physical['physical']+physical['projected']
    justified=all(test['lowerM']>0 and not test['unresolved'] and not test['penetrated'] for test in surfaces)
    separated=all(test['finalM']>0 for test in surfaces)
    invalid=min(begins)<0
    if c['exhausted'] or c['residual']>1e-6: status='saturation'
    elif invalid and separated:status='initial'
    elif justified and separated:status='clear'
    else:status='crossing'
    panel.update(status=status,lower=min(t['lowerM']for t in surfaces),end=min(t['finalM']for t in surfaces),
       physical=physical['physical'],projected=physical['projected'],packet=read['channels']['deformation']['revision'])
    return panel

def trial(folder,mode):
    target=folder/(mode+'.json')
    folder.mkdir(parents=True,exist_ok=True)
    assert not target.exists()
    sdk=verify_sdk(Path(os.environ["ENGINE_HOME"]),PUBLIC_KIT)
    with guestbuild.sandbox() as p:
        rev=add(p,p.base,'test-pair')
        lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        rows=[]
        report=dict(sdk=sdk,package=lock,mode=mode,rows=rows)
        for args in samples(mode):
            row=measure(p,*args);rows.append(row)
            c=row.get('contacts',{})
            print(row['status'],args,row.get('peak'),c.get('hits'),c.get('coupledHits'),c.get('initialOverlaps'),
                  row.get('lower'),row.get('end'),flush=True)
            guestbuild.write(target,report)
        assert p.call('session.attach')['revision']==rev
        assert all(r['status'] in ('clear','initial') for r in rows)
        assert sum(r['status']=='initial' for r in rows)==4
        assert all(r['contacts']['initialTests']==2*r['vertices'] for r in rows)
        assert all((r['contacts']['initialOverlaps']>0)==(r['status']=='initial') for r in rows)

if __name__=='__main__':
    trial(Path(sys.argv[1]),sys.argv[2] if len(sys.argv)>2 else 'target')
