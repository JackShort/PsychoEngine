"""Continuous two-capsule near misses inside a real open fabric aperture."""
from pathlib import Path
from math import hypot,sin,cos,tau,dist
from recovery import input_rows
from numerics import ZERO,probe,method
from verify import add,guestbuild,verify_sdk,PUBLIC_KIT
import os,sys,json

def radial_lower(vertices,faces):
    # Every point of each triangle is a convex combination of its corners.
    # Pick a common radial direction from the midpoint of that triangle's
    # sector. The minimum corner projection bounds the whole face.
    lower=10.
    for i in range(0,len(faces),3):
        indexes=faces[i:i+3]
        mid=tau*(faces[i]%16+.5)/16
        lower=min(lower,*[vertices[k][0]*cos(mid)+(vertices[k][1]-2.45)*sin(mid)for k in indexes])
    return lower

def test(p,offset,half=.02,radius=.02):
    _,asset,rows=input_rows(256,0.,radius)
    for x,support in zip((offset-.048,offset),rows[1:]):
        support["at"]=[x,2.45,-.2]
        support['components']['SupportStart']['translation']=support["at"]
        support['body']['shape']['halfHeight']=half
    first=probe(p,rows,1,[],gravity=ZERO)
    calls=[method(2,k)for k in ('contacts','nodes')]
    impact=probe(p,rows,2,calls,gravity=ZERO)
    c,n=impact['observed']
    no_body=dict(rows[0],components={**rows[0]['components']})
    no_body['components']['Fabric']={**no_body['components']['Fabric'],'supports':[None,None]}
    untouched=probe(p,[no_body],2,calls,gravity=ZERO)
    expected=untouched['observed'][1]['positions'][:96]
    actual=n['positions'][:96]
    s=asset['records']['Surface']
    shell=max(v[1]for v in asset['records']['Textile']['fabric'][:96])
    faces=s['faces'][:480]
    initial=[[x,y+3,z]for x,y,z in s['rest'][:96]]
    lower=min(radial_lower(x,faces)for x in (initial,expected))
    extent=0.
    for target in rows[1:]:
        b=first['entities'][target['id']]['body']
        assert b['translation'][2]>.18
        # Bound the entire rotating capsule by evaluating the two start
        # direction spine tips at both centres and adding a quaternion
        # rotation bound, skin and ordinary floating point guard.
        q0=target['rotation']
        q1=b['rotation']
        spin=4*half*dist(q0,q1)/hypot(*(a+z for a,z in zip(q0,q1)))
        for x,y,z in [target['at'],b['translation']]:
            extent=max(extent,hypot(x,abs(y-2.45)+half)+spin+radius+shell+5e-6)
    clearance=lower-extent
    assert clearance>.001,clearance
    return dict(x=offset,half=half,radius=radius,padding=shell,aperture=lower,envelope=extent,
       margin=clearance,maxMotionErrorM=max(dist(a,b)for a,b in zip(actual,expected)),hits=c['hits'],
       coupledHits=c.get('coupledHits',0),displaced=sum(a!=b for a,b in zip(actual,expected)),
       peak=max(first['peak'],impact['peak']),checks=c['checks'])

def run(path):
    assert not path.exists()
    sdk=verify_sdk(Path(os.environ['ENGINE_HOME']),PUBLIC_KIT)
    with guestbuild.sandbox()as p:
        rev=add(p,p.base,'aperture')
        lock=p.call('plugin.package.list')['lock']['cloth']['sha256']
        tests=[]
        for offset in (.024,.079,.103,.107,.109,.11):
            row=test(p,offset)
            tests.append(row)
            print(offset,row['margin'],row['hits'],row['coupledHits'],row['maxMotionErrorM'],flush=True)
            guestbuild.write(path,dict(package=lock,sdk=sdk,rows=tests))
        assert p.call('session.attach')['revision']==rev
    assert all(row['hits']==0 and row['maxMotionErrorM']<1e-7 for row in tests)

if __name__=='__main__':run(Path(sys.argv[1]))
