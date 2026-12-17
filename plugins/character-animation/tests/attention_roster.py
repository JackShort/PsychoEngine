"""Compare a planned cast against a fully sampled private control.

Use the same private input inventory and SDK pin as tests/roster.py. All
inputs, output snapshots and generated media must stay in private folders.
"""
import argparse,statistics,subprocess
from math import dist
from api import *
import proof,roster

def prepare(p,control,*,paired=False,radius=0.,history=False):
    source=json.loads((control/'native.json').read_text())
    settings=json.loads((control/'attention.json').read_text())
    pairs={v['entity']:v['partner'] for v in settings['placements'] if v['kind']=='human' and v['partner']}
    sample=source['frames']['8']['actors']
    pilot=min(pairs,key=lambda key:dist(sample[key]['solved'],[0,0,0]))
    plan=dict(owner=pilot,anchor=pilot,keep=[pilot,pairs[pilot]],slots=12,changes=3,
              interval=12,fade=8,margin=.45,point=[0,0,0])
    if paired:plan['pairs']=[list(item) for item in pairs.items()]
    if radius:plan['radius']=radius
    if history:plan['headingHistory']=True
    roster.prepare(p,plan=plan)
    roster.publish_local(p)
    return plan

def native(p,control):
    source=json.loads((control/'native.json').read_text())
    install=roster.data(p,'attention')
    plan=install['settings']['plan']
    build_id=roster.data(p,'roster')['build']
    pilot=plan['owner']
    token='observe-'+str(time.time_ns())
    run=p.call('run.start',build=build_id,seat=255,requestKey=token)['run']
    t=0;frames={};fixed=[];full=[];holds=[];seen=set()
    try:
        identity=p.call('battle.roster',run=run,links=True)['identityDigest']
        assert identity==source['roster']
        for n in roster.TICKS:
            result=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey=token+'/'+str(n))
            t=result['tick'];assert t==n,result.get('error')
            if t==8:checkpoint=p.call('run.snapshot',run=run,expectedTick=t,requestKey=token+'/snapshot')['snapshot']
            basis=source['frames'][str(t)]['actors']
            owner=p.call('play.actors',run=run,id=pilot,fields=['extensions'])['rows'][0]
            budget=owner['extensions'][build.NAME]['AttentionPlan']
            assert budget['population']==len(basis)==240
            assigned={v for v in budget['active'] if v}
            dynamic=bool(plan.get('radius') or plan.get('pairs'))
            if not dynamic:assert len(assigned)==plan['slots']
            assert len(assigned)<=plan['slots'] and all(k in assigned for k in plan['keep'])
            controls=p.call('play.inspect',run=run)['jointControls']
            gains={c['entity']:c['weights'][1] for c in controls['rows']}
            assert len(assigned)<=len(gains)<=plan['slots']+plan['changes']
            assert budget['watchers']==len(gains)
            for a,b in plan.get('pairs',[]):
                assert gains.get(a,0)==gains.get(b,0)
                for field in ('active','entering','leaving'):
                    assert (a in budget[field])==(b in budget[field])
            assert assigned<=set(gains)
            if not dynamic and t>=plan['fade']:assert abs(sum(gains.values())-plan['slots'])<.0001
            if t-budget['sampleTick']>=budget['blendTicks']-1:
                assert set(gains)==assigned and abs(sum(gains.values())-len(assigned))<.0001
            seen.update(gains)
            # Query all subjects to ensure skipped actors have no current
            # solved marker from this guest. Their palette reference comes
            # from the uncoupled JOINT_CORE position in the full run.
            rows=roster.pages(p,'play.actors',run=run,fields=['extensions'])
            actual={row['id']:row['extensions'][build.NAME]['Attention'] for row in rows if row['id'] in basis}
            assert len(actual)==240
            assert {k for k,v in actual.items() if v['observedTick']==t}==set(gains)
            expected={}
            for name,original in basis.items():
                current=actual[name];point=original['incoming']
                if name in gains:
                    assert dist(current['incoming'],point)<.00001
                    point=current['solved']
                    if gains[name]>=.99999:
                        err=dist(point,original['solved'])
                        full.append(err)
                        if name in plan['keep']:fixed.append(err)
                expected[name]=dict(node=original['node'],tag=original['tag'],solved=point,
                                    incoming=original['incoming'])
            frames[t]=dict(digest=result['digest'],actors=expected,gains=gains,assigned=sorted(assigned))
            holds.append(len(gains));print('budget',t,len(gains),'peak',max(full,default=0),flush=True)
        restored=p.call('run.restore',run=run,expectedTick=t,snapshot=checkpoint,requestKey=token+'/reset')
        t=restored['tick'];assert t==8
        end=p.call('run.step',run=run,expectedTick=t,ticks=62,requestKey=token+'/repeat')
        t=end['tick'];assert t==70 and end['digest']==frames[70]['digest']
        save(p,'native',dict(build=build_id,roster=identity,frames=frames,scheduled=True,pilot=pilot))
        summary=dict(population=240,pairedUnits=len(plan.get('pairs',[])),radiusM=plan.get('radius',0),priorities=len(plan['keep']),slots=plan['slots'],minControls=min(holds),
            maxControls=max(holds),distinct=len(seen),reservedErrorM=max(fixed),fullErrorM=max(full),
            fullSamples=len(full),p50ErrorM=statistics.median(full),restored=8,replayed=70)
        save(p,'budget',summary)
        print(summary,flush=True)
        assert max(fixed)<.00001 and max(full)<.005
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey=token+'/stop')

def numerical(out,control):
    # The comparison links the exact guest identities. Names, transforms and
    # other private project data are deliberately excluded from this summary.
    def read(folder,name):return json.loads((folder/(name+'.json')).read_text())
    result=read(out,'budget')
    result['guest']=read(out,'package')['sha256']
    result['reference']=read(control,'package')['sha256']
    if (out/'receipt.json').is_file():
        receipt=read(out,'receipt')
        assert result['guest']==receipt['wasm'] and result['reference']==receipt['reference']
        result['sdk']=receipt['pin']['sha256']
    result['profiles']={}
    for profile in ('standard','compact'):
        if not (out/profile/'roster.json').exists():continue
        data=read(out,profile+'/roster')
        assert data['build']==read(out,'roster')['build']
        result['profiles'][profile]=dict(frames=data['frames'],
           markers=sum(draw['markers'] for draw in data['draws']),
           maxJointM=data['maxJointM'],maxSeatM=data['maxSeatM'])
    build.guestbuild.write(out/'numerical.json',result)
    return result

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ('project','manifest','control','out'):parser.add_argument('--'+key,type=Path,required=True)
    parser.add_argument('--webgpu',action='store_true')
    parser.add_argument('--paired',action='store_true',help='Keep each controller partner together')
    parser.add_argument('--radius',type=float,default=0,help='Interest radius in metres, zero is unlimited')
    parser.add_argument('--history',action='store_true',help='Reconstruct stationary target bearings from root samples')
    args=parser.parse_args()
    pin=proof.pin()
    inventory=json.loads(args.manifest.read_text())
    reference=json.loads((args.control/'package.json').read_text())['sha256']
    prior=args.control/'receipt.json'
    if prior.is_file():
        basis=json.loads(prior.read_text())
        assert basis['pin']==pin and basis['inventory']==inventory['sha256'] and basis['wasm']==reference
    project=roster.source_copy(args.project.resolve(),args.out.resolve(),inventory)
    prepare(project,args.control,paired=args.paired,radius=args.radius,history=args.history)
    native(project,args.control)
    if args.webgpu:subprocess.run(['node',ROOT/'tests/roster.mjs',project.temp],check=True)
    assert proof.pin()==pin
    save(project,'receipt',dict(pin=pin,inventory=inventory['sha256'],webgpu=args.webgpu,
        wasm=roster.data(project,'package')['sha256'],reference=reference))
    numerical(project.temp,args.control)
