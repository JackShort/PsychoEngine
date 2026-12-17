"""An isolated full-trajectory check of sail forces, lever arms and wind inputs."""
from pathlib import Path
from tempfile import TemporaryDirectory
import math
import os
import struct
import sys
from numerics import actor,probe,method,sail,ZERO,RIG
from verify import guestbuild, verify_sdk, add


def loads(p,wind,mode,frames=18):
    enabled=mode!="disabled"
    cloth=sail(threshold=0,automatic=enabled,rows=5)
    record=cloth["records"]
    # Acceleration in a rotated frame does not change a cube's inertia.
    h=1.2
    body={**RIG,"shape":dict(type="box",halfExtents=[h]*3)}
    record['Fabric'].update(wind=wind if mode!='external' else [4.,-2.,-.5],climate=ZERO,advection=0)
    obj=actor(cloth,body)
    target=list(cloth["ids"]["attachments"].values())
    calls=[]
    if mode=="external":
        calls.append(method(1,"airflow",enabled=True,mean=[1.5,0,4.5],gust=[.5,0,1.],sourceTick=0,responseTicks=0))
    first=probe(p,[obj],frames,calls,gravity=ZERO)
    channels=first["channels"]
    hull=first["entities"]["rig"]["body"]
    prior=len(calls)
    for t in range(2,frames+2):
        calls.extend(method(t,"attachment",attachment=k) for k in target)
    allsteps=probe(p,[obj],frames+1,calls,gravity=ZERO)
    observations=allsteps['observed'][prior:]
    assert len(observations)==frames*len(target)
    for i,row in enumerate(observations):
        assert row["available"] and row["tick"]==i//3+1 and row["id"]==target[i%3]
        assert row["automatic"]==enabled and row["submitted"]==enabled
    mass=body['mass']
    inertia=mass*2*h*h/3
    def momentum(name,m):
        return [x*m for x in hull[name]]
    def integrated(name):
        return [math.fsum(a[name][j] for a in observations)/60 for j in range(3)]
    linear=momentum('velocity',mass)
    angular=momentum('angularVelocity',inertia)
    impulse=integrated('reaction')
    torque=integrated('torque')
    result=dict(frames=frames,inputs=wind,authority=enabled,massKg=mass,inertiaKgM2=inertia,
        velocity=hull['velocity'],angularVelocity=hull['angularVelocity'],linearNs=linear,angularNms=angular,
        attachmentNs=impulse,momentNms=torque,errorNs=math.dist(linear,impulse) if enabled else None,
        errorNms=math.dist(angular,torque) if enabled else None,loads=observations,
        deformation=channels['deformation']['revision'],fuel=first['peak'])
    print(mode,wind,linear,angular,result['errorNs'],result['errorNms'],flush=True)
    return result


def trial(p):
    samples={}
    for mode,wind in [("direct",[2.,0.,5.5]),("external",[2.,0.,5.5]),("reverse",[-2.,0.,-5.5]),("disabled",[2.,0.,5.5])]:
        samples[mode]=loads(p,wind,mode)
    return samples


def f32(v):
    return struct.unpack("<f",struct.pack("<f",v))[0]


def boundary(x):
    # This is a measured property of the 197 rigid solver. Refuse the
    # comparison if either independent no-force calibration disagrees.

    scale=1<<20
    fixed=f32(x)*scale
    return math.copysign(math.floor(abs(fixed)+.5)/scale,fixed)


def coast(p):
    entries=[]
    for count in (1,4):
        linear=[.145036,-.0620036,.00694992]
        angular=[-.04280309,.001341321,.216923]
        body={**RIG,'velocity':linear,'angularVelocity':angular,
              'shape':dict(type='box',halfExtents=[1.2]*3)}
        owner=dict(id='inertia',at=[0.,5.,0.],components={'ReactionBody':dict(accept=False)},body=body)
        r=probe(p,[owner],count,[],gravity=ZERO)['entities']['inertia']['body']
        for prop,initial in [('velocity',linear),('angularVelocity',angular)]:
            expected=list(map(boundary,initial))
            entry=dict(ticks=count,field=prop,supplied=initial,actual=r[prop],expected=expected)
            print('Unforced',entry,flush=True)
            entries.append(entry)
    return entries



def compensate(a):
    # Apply the boundary once at the next integration, then the three
    # post-step impulses. Keep the unadjusted discrepancy and bound it
    # by the worst-case half-step in all axes plus 1e-5 for float sums.

    for prop,out,m in [('reaction','linearNs',a["massKg"]),('torque','angularNms',a["inertiaKgM2"])]:
        v=[0.]*3
        for i,row in enumerate(a['loads']):
            if i%3==0:v=list(map(boundary,v))
            v=[f32(u+f32(f32(x*f32(1./60))*f32(1./m))) for x,u in zip(row[prop],v)]
        actual=a[out]
        model=[x*m for x in v]
        tolerance=(a["frames"]-1)*math.sqrt(3)*.5*m/(1<<20)+1e-5
        observed=a["errorNs" if prop=="reaction" else "errorNms"]
        a[prop+"Control"]=dict(expectedFromAppliedLoads=model,modelError=math.dist(model,actual),
                            rawError=observed,rawBound=tolerance)


def evaluate(p,lock,sdk,out):
    calibration=coast(p)
    cases=trial(p)
    for name,s in cases.items():
        if s["authority"]:compensate(s)
    guestbuild.write(out,dict(package=lock,sdk=sdk,coast=calibration,cases=cases))
    for row in calibration:assert row["actual"]==row["expected"],row
    for name,a in cases.items():
        if name!="disabled":
            for k in ("reaction","torque"):
                ref=a[k+"Control"]
                print(name,k,ref["modelError"],ref["rawError"],ref["rawBound"])
                assert ref["modelError"]<1e-5 and ref["rawError"]<=ref["rawBound"],ref
            assert math.dist(a["velocity"],ZERO)>.015 and math.dist(a["angularVelocity"],ZERO)>.02
        else:
            assert a["linearNs"]==a["angularNms"]==ZERO and math.dist(a["attachmentNs"],ZERO)>1
    for key in ("loads","linearNs","angularNms","deformation"):
        assert cases["external"][key]==cases["direct"][key],key
    assert cases["direct"]["linearNs"][2]>0 and cases["reverse"]["linearNs"][2]<0

if __name__=="__main__":
    out=Path(sys.argv[1])
    assert not out.exists()
    sdk=verify_sdk(Path(os.environ["ENGINE_HOME"]),os.environ["PIN"])
    with TemporaryDirectory(dir=out.resolve().parent) as folder:
        p=guestbuild.Project(Path(folder))
        add(p,p.base,"install")
        lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        evaluate(p,lock,sdk,out)
