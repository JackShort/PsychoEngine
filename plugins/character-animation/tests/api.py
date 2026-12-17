"""Isolated public client for package qualification. Tests never load an engine source tree."""
import sys, time, json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT))
import build

def session(output=None,compile_guest=False):
    folder=Path(output or sys.argv[1]).resolve()
    folder.mkdir(exist_ok=False,parents=True)
    p=build.guestbuild.Project(folder)
    payload=build.build(p,write_files=False) if compile_guest else build.guestbuild.guest_payload(ROOT)
    p.rev=p.call('plugin.install',base=p.base,requestKey='install',**payload)['revision']
    p.payload=payload
    return p

def save(p,name,x):build.guestbuild.write(p.temp/(name+'.json'),x)

def actor(name,at=None,body=None,rotation=None,**components):
    row=dict(id=name,components=components)
    if at is not None:row['at']=at
    if body is not None:row['body']=body
    if rotation is not None:row['rotation']=rotation
    return row

def method(t,method,**args):return dict(tick=t,method=method,args=args)

def run(p,entities,ticks=1,calls=None,**opts):
    case=dict(entities=entities,ticks=ticks,calls=calls or [],seed=1978,**opts)
    t=time.perf_counter_ns()
    result=p.call('plugin.run',id=build.NAME,case=case)['report']
    result['elapsedUs']=(time.perf_counter_ns()-t)*.001
    return result

def result(report,id,component='Posture'):return report['entities'][id]['components'][component]
def query(report,j=-1):return report['methods'][j]['result']

def reopen(path=None,name='blank'):
    """Resume only an explicitly named, previously generated isolated proof."""
    import os
    folder=Path(path or sys.argv[1]).resolve()
    p=build.guestbuild.Project.__new__(build.guestbuild.Project)
    p.binary=build.guestbuild.cli();p.temp=folder;p.root=p.temp/name
    p.env={**os.environ,"ENGINE_STATE":str(folder/'state')};p.env.pop("ENGINE_SOCKET",None)
    p.session=None
    opened=p.call('session.open',project=str(p.root),branch='main',
        capabilities=['read','execute','stage','commit','acquire'],requestKey='resume-'+str(time.time_ns()))
    p.session=opened['session'];p.base=p.rev=opened['revision']
    return p
