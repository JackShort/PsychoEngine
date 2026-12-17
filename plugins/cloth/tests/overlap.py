"""Require authoring diagnostics without mutating the scene or increasing any limit."""
import json,os,sys
from pathlib import Path
from recovery import input_rows,PLAN,RESERVE
from numerics import sheet,prepare,ZERO,actor
from verify import add,guestbuild,verify_sdk,PUBLIC_KIT

def run(path):
    assert not path.exists()
    sdk=verify_sdk(Path(os.environ['ENGINE_HOME']),PUBLIC_KIT)
    records={}
    with guestbuild.sandbox()as p:
        revision=add(p,p.base,'install-overlap')
        package=p.call('plugin.package.list')['lock']['cloth']['sha256']
        def inspect(tag,rows,**options):
            payload=dict(rows=rows,ceilings={'rig':256},options=dict(
                observeTicks=1,gravity=ZERO,terrain=dict(form='flat',water='dry'),**options))
            result=p.call('script.run',source=PLAN.read_text()+RESERVE,input=payload,requestKey=tag)['result']
            assert p.call('session.attach')['revision']==revision
            records[tag]=result
            guestbuild.write(path,dict(sdk=sdk,package=package,cases=records))
            print(tag,result['ok'],[x['resource']for x in result['before']['errors']],flush=True)
            return result
        for budget in (128,256):
            _,_,rows=input_rows(budget,1.51,.19,31.)
            bad=inspect('overlap-'+str(budget),rows,rejectInitialOverlap=True)
            assert not bad['ok'] and not bad['changes']
            hit=bad['before']['errors'][0]
            assert hit['resource']=='initial overlap' and hit['initialTests']==192
            assert hit['initialOverlaps']>0 and hit['initialDepth']>0
        assert inspect('advisory',rows)['ok']
        for item in rows[1:]:
            item["at"][2]=-.24
            item['components']['SupportStart']['translation'][2]=-.24
        ok=inspect('corrected',rows,rejectInitialOverlap=True,residualToleranceM=1e-6)
        assert ok['ok'] and not ok['changes']
        assert ok['before']['contacts'][0]['initialOverlaps']==0
        assert not inspect('type',rows,rejectInitialOverlap="yes")['ok']
        assert not inspect('invalid',rows,residualToleranceM=-.1)['ok']
        # A fixed point inside a stationary box cannot move away from the
        # obstacle. Its residual is meaningful even with free contact slots.
        patch=prepare(sheet(2,2),attachments=[dict(id='rail',group='rail')],
            fabric=dict(terrain=False,climate=ZERO,pressure=0,skin=0,supports=['ledge',None]),
            solver=dict(continuous=True,substeps=1,iterations=1,contactBudget=64))
        props=[actor(patch),dict(id='ledge',at=[0.,3.,0.],body=dict(kind='static',
            shape=dict(type='box',halfExtents=[.11,.08,.03])))]
        warning=inspect('pin-warning',props)
        assert warning['ok'] and warning['before']['contacts'][0]['residual']>.01
        failed=inspect('pin-conflict',props,residualToleranceM=.001)
        assert not failed['ok'] and not failed['changes']
        warning=failed['before']['errors'][0]
        assert warning['resource']=='projection residual' and warning['remaining']>0
        assert warning['initialTests']==0

if __name__=='__main__':run(Path(sys.argv[1]))
