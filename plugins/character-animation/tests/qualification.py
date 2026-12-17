"""Repeat the private qualification with a reviewed SDK in fresh directories."""
from pathlib import Path
import argparse,hashlib,subprocess,sys,time,json
from api import ROOT,build,session
import adaptive,attention,attention_budget,authority,bake,carry,company,cones,contracts,correction,coverage,diagnostics,dialogue
import ensemble,equivalence,fleet,isolation,observer,physical,posture,proof,retarget,shared,spoken,trace,voiceclock,voyage

GROUPS=('cases','actors','speech','deck','crowd','legacy')

def check(group,path,webgpu):
    def project(name):
        return session(path/name)
    def client(script,*args):
        subprocess.run(['node',ROOT/'tests'/script,path,*args],check=True)
    if group=='cases':
        contracts.probe(path/'discovery')
        p=project('selection')
        posture.qualify(p);posture.capacities(p)
        ensemble.qualify(p);physical.qualify(p);diagnostics.qualify(p)
        coverage.adaptation(p,coverage.qualify(p))
        subprocess.run(['node',ROOT/'tests/query-cost.mjs',p.temp],check=True)
        isolation.isolate(project('rollback'))
        agent=project('agents')
        observer.measure(agent);observer.moving(agent)
        adaptive.trial(project('terrain'))
        retarget.verify(project('mapping'))
        attention.verify(project('attention'))
        attention_budget.check(path/'budget')
    if group=='actors':
        cones.check()
        for stop in (0,7,31):
            p=project('ride' if not stop else 'ride-'+str(stop))
            shared.stage(p,stop);shared.measure(p,stop)
        carry.verify(path/'carry')
        p=project('company');company.stage(p);company.trial(p)
        for name,up,blocked in [('front',False,False),('back',True,False),('roof',True,True)]:
            authority.trial(path/name,up,blocked)
    if group=='speech':
        dialogue.qualify(project('levels'))
        p=project('clock');voiceclock.verify(p,voiceclock.prepare(p))
    if group=='deck':
        p=session(path);voyage.prepare(p);voyage.probe(p)
        trace.collect(p);correction.check(p)
        bake.prepare(p);bake.clearance(p);bake.detach(p);bake.replay(p);spoken.measure(p)
        if webgpu:
            for name in ('voyage','baked'):client('voyage.mjs',name)
            equivalence.compare(path)
            for script in ['overlay.py','films.py']:
                subprocess.run([sys.executable,'-B',ROOT/'tests'/script,path,'baked'],check=True)
    if group=='crowd':
        p=session(path);fleet.stage(p);fleet.preflight(p);fleet.capture(p)
        correction.check(p,'fleet','f000')
        if webgpu:client('fleet.mjs')
    if group=='legacy':
        subprocess.run([sys.executable,'-B',ROOT/'tests/proof.py',path,
                       *(['--browser'] if webgpu else [])],check=True)

def execute():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--groups',nargs='+',choices=GROUPS,default=list(GROUPS))
    parser.add_argument('--webgpu',action='store_true')
    args=parser.parse_args()
    base=args.output.resolve()
    base.mkdir(exist_ok=False,parents=True)
    module=(ROOT/'lib/character-animation.wasm').read_bytes()
    report=dict(pin=proof.pin(),wasmSha256=hashlib.sha256(module).hexdigest(),
                wasmBytes=len(module),webgpu=args.webgpu,groups={})
    for name in args.groups:
        print('Checking',name,flush=True)
        start=time.monotonic()
        try:check(name,base/name,args.webgpu)
        except Exception as exc:
            report['groups'][name]=dict(status='failed',message=str(exc)[:900])
            raise
        else:report['groups'][name]=dict(status='passed',seconds=time.monotonic()-start)
        finally:build.guestbuild.write(base/'qualification.json',report)
    assert proof.pin()==report['pin']
    print('Qualified',list(report['groups']))

if __name__=='__main__':execute()
