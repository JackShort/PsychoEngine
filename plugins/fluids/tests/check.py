"""Installed guest acceptance. The only project mutations are public engine calls."""
from lab import *
from math import exp,hypot,isclose,isfinite
from copy import deepcopy
from time import perf_counter
import argparse

def near(a,b,tolerance=1e-5):
    assert abs(a-b)<=tolerance,(a,b,tolerance)

class Test:
    def __init__(self,p):
        self.p=p
        self.data=dict(package=release())
        self.cost={}
    def record(self,name,**kw):
        self.data[name]=kw
        print('PASS',name,flush=True)
    def try_case(self,ticks,rows,failures=0,**kw):
        body=dict(ticks=ticks,calls=rows,**kw)
        s=perf_counter()
        report=self.p.call('plugin.run',id='fluids',case=body)['report']
        elapsed=perf_counter()-s
        assert report['tick']==ticks
        timings=report['methods']
        results=[a['result']for a in timings]
        rejected=[a for a in results if a.get('accepted')is False]
        assert len(rejected)==failures,(rejected,rows[:4])
        for rec in timings:
            key=rec['method']
            self.cost[key]=max(self.cost.get(key,0),rec['cost']['fuel'])
        self.peak=max(h['postPhysics']['fuel']for h in report['hooks'])
        self.cost['postPhysics']=max(self.cost.get('postPhysics',0),self.peak)
        self.elapsed=round(1000*elapsed,2)
        return results
    def install(self):
        p=self.p
        perms={'fluids':sorted(CPU|GPU)}
        args=dict(path=str(ROOT),base=p.base)
        plan0=p.call('plugin.package.install',**args,dryRun=True)['details']
        assert plan0['required']==perms
        refused=p.call('plugin.package.install',**args,allow={'fluids':sorted(CPU|GPU-{'gpu.compute'})},
                requestKey='denied',reject='grant for fluids')
        assert p.call('session.attach')['revision']==p.base
        self.rev=open_package(p)
        assert p.call('session.attach')['revision']==self.rev
        examples=p.call('plugin.package.test',id='fluids',examples=True)
        assert examples['ok'],str(examples)[:380]
        self.record('install',revision=self.rev,refusal=refused['message'],dryRun=plan0.get('required'),examples=examples.get('examples'))
    def prepare(self):
        p=self.p
        rows={}
        for name in ('fountain','flood','fire','volcano','vortex'):
            proposal=plan(p,recipe(name),name)
            assert proposal['ok'],proposal['issues']
            rows[name]=dict(regions=proposal['regions'],allocation=proposal['allocation'],hash=proposal['recipe'])
        problems={}
        for name,patch in [('resolution',{'resolution':[24,24,24]}),('entity',{'colliders':[{'id':'gate','target':'missing'}]}),
           ('wall',{'colliders':[{'id':'gate','half':[.005,.3,.3]}]}),('support',{'required':4}),
           ('provider',{'requires':['atmosphere']}),('speed',{'maxSpeed':100})]:
            r=recipe('fire')
            r['regions'][0].update(patch)
            out=plan(p,r,'bad'+name)
            assert not out['ok'],name
            problems[name]=out['issues']
        d=recipe('fountain');d['regions'][0]['initialVolume']=.001
        proposal=plan(p,d,'short')
        assert not proposal['ok']
        problems['short']=proposal['issues']
        assert p.call('session.attach')['revision']==self.rev
        self.record('dryRun',recipes=rows,rejections=problems,revision=self.rev)
    def uniform(self):
        r=self.try_case(4,[call('create',solver=2,size=[2,2,2],resolution=[4]*3,initialConcentration=1),
             call('material',extinction=.5,buoyancy=0,dissipation=0),
             call('visibility',4,start=[-1,0,0],end=[1,0,0],steps=32),
             call('sampleBatch',4,points=[[0,0,0],[3,0,0],[0,.49,.25],[-.51,0,-.41]]),
             call('flux',4,axis=[1,0,0]),call('profile',4)])
        v,batch,flux,prof=r[2:]
        near(v['transmittance'],exp(-1),1e-4)
        near(v['opticalDepth'],1)
        assert v['samples']==32 and v['available']
        assert batch['available']==[27,0,27,27] and batch['concentration']==[1.,0.,1.,1.]
        assert flux['available'] and flux['samples']==16 and abs(flux['rate'])<1e-6
        assert prof['residual']==0 and prof['clipped']==0
        self.record('uniformGas',sample=v,expected=exp(-1),batch=batch,flux=flux,profile=prof)
    def fields(self):
        r=recipe('vortex')
        a=plan(self.p,r,'vortex2')
        ids=a['ids']
        rows=[call(c['method'],**c['args'])for c in a['calls']]
        reads=[]
        for region in [ids['spiral'],ids['ribbon']]:
            for x,y,z in [[0,0,0],[.41,0,0],[-.41,0,0],[0,.22,.46]]:
                reads.append(call('fieldAt',5,id=ids['eddy'],region=region,point=[1.82*x,1.8+1.82*y,.99*z]))
        values=self.try_case(5,rows+reads)[len(rows):]
        assert values[:4]==values[4:]
        v=[x['acceleration']for x in values]
        assert v[0]==[0.,0.,0.] and v[1][1]>0 and v[1][1]==-v[2][1]
        expected=10.5*.41*1.82*(1-.41**2)/(1+.5*.41**2)
        near(v[1][1],expected)
        self.record('angular',probes=v[:4],expected=expected,projection='XY')
    def handling(self):
        rows=[call('validate',solver=2,resolution=[12,8,16]),call('validate',required=16),
          call('validate',maxSpeed=120),call('create',size=[4,2,5],resolution=[6,1,8]),
          call('collider',half=[.1,1,1]),call('create'),call('setFlow',source=4),
          call('boundary',provider=4),call('create',region=2,size=[2,2,2],resolution=[6,1,8],mode=1),
          call('sample',2,point=[0,0,0]),call('sample',2,region=2,point=[0,0,0]),call('volume',2,region=2),
          call('visibility',2,start=[-1,0,0],end=[1,0,0])]
        r=self.try_case(2,rows,7)
        assert [r[i]['code']for i in [0,1,2,4,5,6,7]]==[4,5,6,2,8,3,2]
        dry,visual,vol,ray=r[-4:]
        assert dry['available']==71 and dry['inside'] and not dry['wet']
        assert visual['available']==0 and visual['inside'] and not vol['liquid'] and not ray['available']
        self.record('unsupported',methods=r)
    def gate(self):
        p=self.p
        source=(EX/'gate.psy').read_text()+'\nreturn {step(f){return {state:releaseGate(f)}}}'
        ops=[dict(op='game.set',field='play.sdk',value={'version':1}),dict(op='game.set',field='play.state',value={'live':False}),
             dict(op='script.set',id='game',source=source)]
        rev=p.call('scene.patch',base=self.rev,ops=ops,requestKey='gate')['revision']
        r=run(p,rev)
        before,h0=advance(p,r,0,19,'gate')
        snapshot=p.call('run.snapshot',run=r,expectedTick=19,requestKey='gateSnap')['snapshot']
        pending,h1=advance(p,r,19,20,'gate')
        after,h2=advance(p,r,20,30,'gate')
        assert not pending['open'] and not before['open'] and after['open']
        near(before['source']['contained'],2.0)
        near(after['source']['contained'],0.)
        near(after['receiver']['contained'],2.)
        q=after['receipt']
        assert q['tick']==20 and q['found'] and q['stamp']==19
        near(q['debited'],q['credited']+q['spill'])
        p.call('run.restore',run=r,snapshot=snapshot,expectedTick=30,requestKey='gateRestore')
        replay,h3=advance(p,r,19,30,'gateReplay')
        assert replay==after and h3==h2
        self.record('gateSignal',receipt=q,pending=pending['open'],before=before['source'],after=after['receiver'],snapshot=h0,digest=h2,replay=h3)
    def projection(self):
        from projection import projection
        projection(self)
    def transfer(self):
        records=[]
        for spill in [False,True]:
            pool=dict(size=[2,2,2],resolution=[4,1,4])
            spec=dict(event=13,stamp=1,source=1,destination=2,gate=12,spill=spill)
            create=[call('create',region=1,initialVolume=2,**pool),call('create',region=2,initialVolume=7.5,**pool),
                call('collider',id=12,center=[-.73,0,0],half=[.26,1,1])]
            ops=[call('release',2,**spec),call('release',3,**spec),call('transfer',4,event=13),
                 call('volume',4,region=1),call('volume',4,region=2)]
            receipt,src,dst=self.try_case(4,create+ops)[-3:]
            assert receipt['found'] and receipt['duplicates']==1
            near(receipt['credited'],.5)
            near(receipt['debited'],.5+1.5*spill)
            near(src['contained']+dst['contained']+receipt['spill'],9.5)
            near(dst['contained'],8.)
            records.append(dict(policy='spill'if spill else 'retain',transfer=receipt,source=src,destination=dst))
        self.record('backPressure',cases=records)
    def retries(self):
        """The same one-shot transfer must be retryable after removing its collider."""
        pool=dict(size=[2,2,2],resolution=[4,1,4])
        create=[call('create',region=1,initialVolume=2,**pool),call('create',region=2,initialVolume=7.,**pool),
                call('collider',id=12,center=[-.73,0,0],half=[.26,1,1])]
        results=[]
        for spill in (False,True):
            spec=dict(event=13,stamp=1,source=1,destination=2,gate=12,spill=spill,volume=1.5)
            # Two representable f32 values differ by one ULP. Both would clip to
            # the same received volume, but only the exact request can retry.
            changes=dict(gate=14,volume=1.5000001192092896,spill=not spill,stamp=2,source=3,destination=3)
            ops=[call('release',2,**spec)]
            for tick,(key,value) in enumerate(changes.items(),3):
                ops.append(call('release',tick,**dict(spec,**{key:value})))
            ops.extend([call('transfer',9,event=13),call('release',10,**dict(spec,volume=1.50000001)),
                        call('transfer',11,event=13),call('volume',11,region=1),call('volume',11,region=2)])
            data=self.try_case(11,create+ops,failures=len(changes))[len(create):]
            assert data[0]['accepted']
            conflicts=dict(zip(changes,data[1:1+len(changes)]))
            assert all(q['code']==8 and q['limit']==13 and not q['accepted'] for q in conflicts.values())
            prior,retry,receipt,src,dst=data[-5:]
            assert prior['duplicates']==0 and retry['accepted'] and receipt==dict(prior,duplicates=1)
            assert prior['tick']==2 and prior['gate']==12 and prior['requested']==1.5 and prior['spillAllowed']==spill
            near(src['transferOut'],1.+.5*spill)
            near(dst['transferIn'],1.)
            near(receipt['spill'],.5*spill)
            near(src['contained']+dst['contained']+receipt['spill'],9.)
            results.append(dict(input=spec,conflicts=conflicts,prior=prior,retry=receipt,source=src,destination=dst))
        self.record('releaseRetries',cases=results)
    def full_receiver(self):
        p=self.p
        source=(EX/'gate.psy').read_text()+'\nreturn {step(f){return {state:releaseGate(f)}}}'
        ops=[dict(op='game.set',field='play.sdk',value={'version':1}),
             dict(op='game.set',field='play.state',value=dict(live=False,gateFill=7,gateSpill=True)),
             dict(op='script.set',id='game',source=source)]
        rev=p.call('scene.patch',base=p.call('session.attach')['revision'],ops=ops,requestKey='fullReceiver')['revision']
        r=p.call('run.start',seat=0,revision=rev,requestKey='capacityRun')['run']
        s,h=advance(p,r,0,22,'receiver')
        q=s['receipt']
        assert s['open'] and q['spillAllowed'] and q['gate']==7 and q['requested']==0
        near(q['debited'],2.)
        near(q['credited'],1.)
        near(q['spill'],1.)
        near(s['receiver']['contained'],8.)
        self.record('receiverAtCapacity',transfer=q,source=s['source'],destination=s['receiver'],digest=h)
    def panel(self):
        rows=[call('create',region=1,solver=3,resolution=[6,1,8],size=[4,2,5],center=[0,1,0],initialVolume=10),
           call('collider',id=1,center=[-1.51,.53,.25],half=[.41,.48,.43],velocity=[1.12,0,0]),
           call('watch',id=2,center=[1.16,.18,1.77],half=[.049,.034,.042])]
        for t in [2,19,41,71,96]:
            rows.extend([call('volume',t),call('profile',t),call('contact',t,id=2)])
        rows.extend([call('collider',96,id=1,remove=True),call('drain',97,id=1,flowM3s=11,shape=2,half=[2,1,2.5],center=[0,.2,0]),
          call('volume',193),call('profile',193),call('contact',193,id=2)])
        data=self.try_case(193,rows)
        values=[data[3+i*3:6+i*3]for i in range(5)]+[data[-3:]]
        assert values[0][0]['displaced']>.01 and values[1][1]['solidCells']>0
        for v,prof,entry in values[:-1]:
            near(v['contained'],10.,3e-5)
            assert entry['enters']==1 and not entry['exits']
        assert values[-1][2]['exits']==1 and values[-1][1]['solidCells']==0
        near(values[-1][0]['contained'],0.)
        self.record('movingFlood',samples=values,peakFuel=self.peak)
    def stress(self):
        probes=[]
        for key in ('fire','fountain','flood','volcano','vortex'):
            recipe0=recipe(key)
            prepared=plan(self.p,recipe0,key+'Limits')
            if key=='fire':
                # A kinematic proxy is moved directly by this probe. The
                # exported project instead supplies the actual moving body.
                target=next(x['args']for x in prepared['calls']if x['method']=='collider')
                del target['target']
                target.update(center=[-1.26,1.54,0],velocity=[1.15,0,0])
            rows=[call(row['method'],**row['args'])for row in prepared['calls']]
            ticks={'fire':56,'fountain':74,'flood':72,'vortex':73,'volcano':70}[key]
            rows.extend(call('profile',ticks,region=region['region']) for region in prepared['regions'])
            result=self.try_case(ticks,rows)
            reports=result[-len(prepared['regions']):]
            assert all(not p['missingBody'] and not p['saturated'] for p in reports)
            probes.append(dict(recipe=key,ticks=ticks,work=prepared['allocation']['work'],
                measuredPeakFuel=self.peak,profiles=reports,hostWithLaunchMs=self.elapsed))
        self.record('profiles',measurements=probes)
    def stability(self):
        # A source is primed then capped. Coverage is conservative even as
        # contributions from a blocked cell move to its neighbours.
        pool=dict(size=[2,2,2],resolution=[4,1,4],initialVolume=7.7)
        region=[call('create',**pool),call('emitter',id=1,flowM3s=24,shape=2,half=[1,1,1]),
            call('setFlow',4,source=1,flowM3s=0),call('inspect',5,source=1),call('volume',5)]
        state,volume=self.try_case(5,region)[-2:]
        near(state['sourceRequested'],1.2);near(volume['contained'],8.)
        near(volume['overflow'],.9);near(volume['numericalLoss'],0.)
        jets=[call('create',solver=4,size=[2,2,.4],resolution=[4,4,1],particles=4),
            call('emitter',velocity=[1,1,0],flowM3s=.012),call('volume',14),call('profile',14)]
        observed,performance=self.try_case(14,jets)[-2:]
        assert performance['particleCount']==4 and performance['rejected']==9
        near(observed['overflow'],9*.012/60)
        steps=self.try_case(7,[call('create',solver=1,size=[2,2,.4],resolution=[6,6,1],maxSpeed=12,interval=2,
            maxSubsteps=3),call('profile',5),call('move',5,center=[.05,.12,0]),
            call('inspect',6),call('sample',6,point=[0,.12,0])])
        assert steps[1]['substeps']==2
        self.record('constraints',capped=volume,sources=state,parcelOverflow=observed,rejections=performance,
            subcycling=steps[1],motion=steps[-1])
    def viscosity(self):
        travel=[]
        for i,viscosity in enumerate([.018,.21,.82]):
            r=recipe('volcano');r['regions']=r['regions'][:1]
            r['regions'][0]['response']=dict(viscosity=viscosity)
            setup=plan(self.p,r,'flow'+str(i))
            assert setup['ok']
            region=setup['ids']['channel']
            rows=[call(c['method'],**c['args'])for c in setup['calls']]
            count=len(rows)
            for t in (26,47,72,103,142):
                for start in range(0,70,16):rows.append(call('slice',t,region=region,start=start))
                rows.extend([call('volume',t,region=region),call('profile',t,region=region)])
            data=self.try_case(142,rows)[count:]
            series=[]
            for step in range(5):
                chunks=data[7*step:7*step+5]
                records=[v for c in chunks for v in c['values'][:c['count']]]
                assert len(records)==70
                wet=[j for j,row in enumerate(records)if row[3]>=.004]
                front=max((j%14+.5)*5/14 for j in wet)
                v,p=data[step*7+5:step*7+7]
                near(v['contained'],.28*v['tick']/60,1e-5)
                series.append(dict(tick=v['tick'],front=front,wet=len(wet),peakSpeed=p['maxVelocity'],
                                meanDepth=v['meanDepth'],contained=v['contained']))
            travel.append(dict(viscosity=viscosity,peakFuel=self.peak,frames=series))
        peaks=[s['frames'][3]['front']for s in travel]
        assert peaks[0]>peaks[1]>peaks[2],peaks
        self.record('incline',threshold=.004,dimensions=[14,1,5],length=5,travel=travel)
    def detailed(self):
        # The detail packet is outside the work estimate. The fullest regions
        # with every input, a nozzle each and a light must stay in the fuel cap.
        cap=read(ROOT/'plugin.json')['resources']['fuel']
        trials=[]
        def full(n,solver,res,share):
            half=[i*.45 for i in res]
            rows=[call('create',region=n,solver=solver,size=res,resolution=res,center=[40*n-40,0,0],initialConcentration=.3,
                       initialHeat=.91,particles=96 if solver==5 else 0),call('material',region=n,viscosity=.1)]
            if solver==2:rows.append(call('radiator',region=n,enabled=True,fullHeatK=1500,areaPerM3=.002))
            rows.append(call('detail',region=n,enabled=True,share=share,capacity=200 if solver>2 else 0))
            for j in range(1,5):
                shape=dict(region=n,id=j,half=[18,18,18],center=[40*n-40,0,0])
                source=dict(region=n,shape=2,velocity=[1,0,0],half=half,center=[40*n-40,0,0])
                rows.extend([call('field',kind=4,strength=.7,**shape),call('emitter',id=j,flowM3s=.2,**source),
                    call('nozzle',source=j,**source),call('collider',region=n,id=j,center=[80+j*2,0,1])])
                if solver>2:rows.append(call('watch',**shape))
            return rows
        for name,layout in [('gas',[(2,[5,8,4])]),('shallow',[(3,[16,1,16])]),('liquid',[(5,[5,6,5])]),
                            ('two',[(3,[16,1,8]),(2,[4,5,3])])]:
            rows=[row for i,(solver,res) in enumerate(layout)for row in full(i+1,solver,res,len(layout))]
            self.try_case(27,rows+[call('detailInfo',27)])
            work=self.try_case(27,rows+[call('profile',27)])[-1]['work']
            assert self.peak<.96*cap,(name,self.peak,cap)
            trials.append(dict(case=name,peak=self.peak,reserved=work,cap=cap))
        self.record('detailedLoad',trials=trials)
    def reserve(self):
        trials=[]
        for solver,res in [(1,[13,14,1]),(2,[5,8,4]),(3,[16,1,16]),(4,[13,13,1]),(5,[5,6,5])]:
            rows=[call('create',solver=solver,size=res,resolution=res,initialConcentration=.3,
                       particles=96 if solver>=4 else 0),call('material',viscosity=.1)]
            for j in range(1,5):
                shape=dict(id=j,half=[18,18,18])
                rows.extend([call('field',kind=4,strength=.7,**shape),
                   call('emitter',id=j,shape=2,velocity=[1,0,0],flowM3s=.2,half=[i*.45 for i in res]),
                   call('collider',id=j,center=[80+j*2,0,1])])
                if solver>2:rows.append(call('watch',**shape))
            rows.append(call('profile',27))
            profile=self.try_case(27,rows)[-1]
            assert self.peak<profile['work'],(self.peak,profile)
            trials.append(dict(solver=solver,resolution=res,peak=self.peak,reserved=profile['work']))
        denied=self.try_case(1,[call('validate',solver=2,size=[5,8,5],resolution=[5,8,5])],1)[0]
        assert denied['code']==7 and denied['limit']==3520000
        self.record('saturatedInputs',measured=trials,excessRejected=denied)

def check(dest):
    with guestbuild.sandbox()as p:
        suite=Test(p)
        for method in ['install','prepare','uniform','fields','handling','stability','stress','projection','panel',
                       'transfer','retries','viscosity','reserve','detailed','gate','full_receiver']:
            getattr(suite,method)()
            save(dest,dict(**suite.data,peakFuel=suite.cost))
    return suite.data

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('report',type=Path)
    check(parser.parse_args().report)
