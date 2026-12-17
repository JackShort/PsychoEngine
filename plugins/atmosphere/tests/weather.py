"""Reproducible acceptance checks on an installed Atmosphere release.

Set ENGINE to the reviewed SDK launcher. Use --report to retain the readings.
All projects and engine state are private to this process.
"""
from pathlib import Path
import argparse
import hashlib
import itertools
import json
import math
import struct
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import build
import guestbuild

EPS=1e-4
ORIGIN=[0,0,0]
WIND=[12,0,3]
ENV={'rain':.2,'wind':-2,'clouds':.3}
APP='atmosphere'

def near(actual,expected,tol=EPS):
    if isinstance(expected,(list,tuple)):
        assert len(actual)==len(expected),(actual,expected)
        for a,b in zip(actual,expected):
            near(a,b,tol)
    else:
        assert math.isfinite(actual) and abs(actual-expected)<=tol,(actual,expected,tol)

def m(name,t=1,**args):
    return dict(method=name,tick=t,args=args)

def cfg(**args):
    return m('configure',resolution=args.pop('resolution',[3,3,3]),**args)

def region(k=1,t=1,**args):
    return m('setRegion',t,id=k,**args)

def sample(t=2,x=0,y=0,z=0):
    return m('sample',t,point=[x,y,z])

def batch(points,t=2):
    return m('sampleBatch',t,size=len(points),points=points+[ORIGIN]*(4-len(points)))

def field(t=2,x=0,y=0,z=0):
    return m('field',t,point=[x,y,z])

def digest_id(name):
    ans=2166136261
    for c in name.encode():
        ans=((ans^c)*16777619)&0xffffffff
    return ans

class Suite:
    def __init__(self,p):
        self.p=p
        self.checks={}
        self.fuels=[]
        self.digests=[]
        self.reports=[]
        self.allow={APP:sorted(build.BASE_GRANTS|{'atmosphere.write','lights.write'}|build.STORM_GRANTS)}

    def record(self,name,**data):
        self.checks[name]=dict(status='pass',**data)
        print('pass',name,flush=True)

    def call(self,*args,env=None,replay=False,failures=0,entities=None):
        case=dict(ticks=max(a['tick']for a in args),calls=args,environment=ENV if env is None else env)
        if entities is not None: case["entities"]=entities
        api=self.p.call
        r=api('plugin.run',id=APP,case=case)['report']
        if replay:
            again=api('plugin.run',id=APP,case=case)['report']
            assert again==r,(again['stateDigest'],r['stateDigest'])
            self.digests.append(r['stateDigest'])
        self.fuels.extend(t['postPhysics']['fuel']for t in r['hooks'])
        self.reports.append(r)
        results=[a['result'] for a in r['methods']]
        assert len(results)==len(args)
        rejected=[a for a in results if a.get('accepted')is False]
        assert len(rejected)==failures,(rejected,failures,args)
        return results

    def install(self):
        p=self.p
        manifest=build.ROOT/'plugin.json'
        pkg=json.loads(manifest.read_text())
        wasm=(build.ROOT/pkg['wasm']['entry']).read_bytes()
        assert pkg['version']=='0.5.3'==pkg['wasm']['manifest']['version'] and len(wasm)<=70000
        spec=dict(base=p.base,path=str(build.ROOT))
        plan=p.call('plugin.package.install',**spec,dryRun=True)['details']
        assert plan['required']==self.allow
        denied={APP:[x for x in self.allow[APP] if x!='atmosphere.write']}
        msg=p.call('plugin.package.install',**spec,allow=denied,requestKey='deny',reject='grant for atmosphere')
        assert p.call('session.attach')['revision']==p.base
        rev=p.call('plugin.package.install',**spec,allow=self.allow,requestKey='activate')['revision']
        view=p.call('plugin.inspect')
        assert view['providers']=={'atmosphere.field':dict(owner=APP,version=1,channel='climate')}
        types=p.call('plugin.inspect',id=APP,sdk='typescript')['host']['simulation']['files']['extensions.d.ts']
        assert 'api/extensions.d.ts' in pkg['files']
        assert (build.ROOT/'api/extensions.d.ts').read_bytes()==types.encode('utf-8')
        actual=view['plugins'][0]
        self.activation=rev
        assert actual['id']==APP
        verified=p.call('plugin.package.test',id=APP,examples=True)
        assert verified['ok'] and verified['examples']['passed']>0
        refusal=p.call('plugin.install',base=rev,requestKey='compete',reject='provider conflict',**faulty())
        assert p.call('session.attach')['revision']==rev
        self.record('installed',manifestSha256=guestbuild.sha(manifest.read_bytes()),wasmBytes=len(wasm),
            wasmSha256=guestbuild.sha(wasm),pluginDigest=actual['digest'],methods=len(build.simulation()['methods']),
            release=rev,permissions=self.allow[APP],denied=msg['message'],competing=refusal['issues'][0]['message'],
            examples=verified['examples']['passed'])

    def regions(self):
        positions=[[x,0,0]for x in [50,40,30,70]]
        box=region(mask=262144|16,rain=1,fade=20)
        data=self.call(cfg(),region(0,mask=32,snow=.36),box,batch(positions),
            m('contribution',2,cursor=1,point=positions[1]),m('inspect',2,id=1),
            region(1,2,clear=16),sample(3),m('inspect',3,id=1),replay=True)
        near(data[3]['rain'],[.2,.6,1,.2]);near(data[3]['snow'],[.36]*4)
        near(data[4]['weight'],.5)
        assert data[4]['id']==1 and data[4]['seed']==data[5]['seed']==data[8]['seed']
        assert data[8]['mask']==0
        near(data[7]['rain'],.2)
        take=[]
        for order in [(7,9),(9,7)]:
            entries=[region(k,mask=131072|16,rain=.1*k,priority=2)for k in order]
            values=self.call(cfg(),*entries,sample(),m('inspect',2,cursor=1),
                region(7,2,mask=131072,priority=3),sample(3),
                region(7,3,mask=8192,center=[120,0,0]),sample(4),m('inspect',4,id=7))
            take.append([values[i]['rain']for i in (3,6,8)])
            assert values[4]['id']==7 and values[4]['seed']==values[9]['seed']
        near(take,[[.9,.7,.9]]*2)
        q=math.sqrt(.5)
        narrow=region(mask=16384|32768|65536|16,radii=[5,2,15],rotation=[0,q,0,q],shape=3,rain=1)
        readings=self.call(cfg(),narrow,batch([[10,0,0],[0,0,10],[10,1,0],[10,2,0]]),
            region(1,2,mask=32768,shape=2),batch([[4,0,0],[0,0,4],[0,0,6]],3))
        near(readings[2]['rain'],[1,.2,1,.2])
        near(readings[-1]['rain'][:3],[1,1,.2])
        self.record('regions',inwardMetres=[0,10,20],rain=data[3]['rain'][:3],snow=data[3]['snow'][:3],
            cleared=data[7]['rain'],priorityAndTie=take,ellipsoid=readings[2]['rain'])

    def ramps(self):
        def tween(t,end,duration,**kw):
            return m('transition',t,id=1,field=16,value=[end,0,0],duration=duration,**kw)
        result=self.call(cfg(),region(mask=48,rain=0,snow=.7),tween(1,1,120),
            tween(61,0,60),sample(62),sample(92),sample(122),tween(122,.8,0),sample(123),replay=True)
        seq=[r['rain']for r in result if 'rain'in r]
        near(seq,[.5,.25,0,.8]);near(result[-1]['snow'],.7)
        smooth=self.call(cfg(),region(mask=16,rain=0),tween(1,1,20,easing=1),sample(7))[-1]
        near(smooth['rain'],.15625)
        cut=self.call(cfg(),m('setCloud',id=3,mask=4,shape=1),
            m('transition',id=3,cloud=True,field=4,value=[4,0,0],duration=14,switchTick=9),
            m('cloud',9,id=3),m('cloud',10,id=3))
        assert [r['shape']for r in cut[-2:]]==[1,4]
        geometry=self.call(cfg(),region(mask=0),
            m('transition',id=1,field=262144,value=[40,0,0],duration=25),
            m('transition',id=1,field=16384,value=[10,10,10],duration=10),
            m('inspect',27,id=1),failures=1)
        assert geometry[3]['field']==digest_id('fade') and geometry[3]['limit']==10
        near(geometry[4]['fade'],40);near(geometry[4]['radii'],[50]*3)
        self.record('ramps',elapsedTicks=[60,90,120,121],rain=seq,smoothQuarter=smooth['rain'],
                    shapeBeforeAndAfter=[1,4],cutPreservedSnow=result[-1]['snow'])

    def wind(self):
        base=[cfg(),region(0,mask=4,wind=WIND),region(5,mask=0),
              m('setFlow',id=5,radius=50,swirl=14,axis=[0,1,0])]
        knots=[[0,0,0],[-20,0,0],[20,0,0],[0,10,0]]
        result=self.call(*base,batch(knots),m('contribution',2,cursor=1,point=knots[1]),
                         field(),replay=True)
        flow=result[4]['flow']
        near(flow[0],ORIGIN);near(flow[3],ORIGIN)
        near(flow[1],[-v for v in flow[2]])
        assert flow[1][2]>1
        near(flow[1],result[5]['flow'])
        near(result[6]['wind'],ENV['wind'])
        gust=region(5,mask=512|1024|2048|4096,gust=[4,0,2],turbulence=2,scale=10,period=5)
        first=self.call(*base,gust,sample(2,10),sample(31,10),replay=True)
        other=self.call(*base,gust,m('setCloud',id=19,mask=1,center=[200,0,200]),sample(2,10),sample(31,10))
        for a,b in zip(first[-2:],other[-2:]):
            for key in ('mean','gust','flow','wind'):
                assert a[key]==b[key]
            near(a['mean'],WIND)
            near(a['wind'],[sum(v)for v in zip(a['mean'],a['gust'],a['flow'])])
        assert first[-2]['gust']!=first[-1]['gust']
        clipped=self.call(cfg(lanes=255,windAxis=[1,0,0]),region(0,mask=4,wind=WIND),sample(),field())
        near(clipped[-2]['mean'],WIND)
        assert clipped[-2]['windAvailable'] and clipped[-1]['clipped']==4
        near(clipped[-1]['wind'],10)
        bad=self.call(*base,m('setFlow',2,id=5,radius=0),m('setFlow',2,id=5,axis=ORIGIN),
                      batch(knots,3),failures=2)
        assert [r['field'] for r in bad[-3:-1]]==[digest_id('radius'),digest_id('axis')]
        near(bad[-1]['flow'],flow)
        self.record('wind',tangents=flow,mean=first[-1]['mean'],gust=first[-1]['gust'],
            total=first[-1]['wind'],scalar=clipped[-1]['wind'],unselected=result[6]['wind'],
            unrelatedCloudChangedGust=False)

    def clouds(self):
        bank=m('setCloud',id=7,mask=16383,center=[0,20,0],extent=[60,30,60],shape=2,seed=18,
            coverage=1,density=1.5,erosion=.9,shadow=.7,drift=[6,0,0],procedural=False)
        path=[[0,10,0],[0,30,0],[16,36,0],[0,55,0]]
        r=self.call(cfg(),bank,m('cloud',2,id=7),batch(path),
            m('setCloud',2,id=7,mask=32,density=2),
            m('cloud',62,id=7),m('setCloud',62,id=7,mask=1,center=[50,50,0]),
            m('cloud',63,id=7),m('setCloud',63,id=7,mask=128,erosion=.1),
            m('cloud',64,id=7),m('removeCloud',64,id=7),m('cloud',65,id=7),replay=True)
        d=r[3]['cloud']
        assert d[0]==d[3]==0 and d[1]>.1 and d[2]>.1 and abs(d[1]-d[2])>.01
        near(r[3]['shadow'][0],.7);near(r[3]['direct'][0],.3)
        near(r[5]['center'],[6,20,0]);near(r[7]['center'],[50,50,0])
        assert [r[i]['rebuilds']for i in (2,5,7,9)]==[1,1,1,2]
        assert r[2]['featureSeed']==r[7]['featureSeed']==r[9]['featureSeed'] and not r[11]['found']
        alt=self.call(cfg(),m('setCloud',id=7,mask=8192,layer=2),sample(2,0,15),
            m('effects',2,layers=2),sample(3,0,15))
        assert alt[2]['cloud']==0 and alt[4]['cloud']>0
        self.record('clouds',points=path,density=d,shadow=r[3]['shadow'],driftMetres=r[5]['center'][0],
            rebuilds=[1,1,1,2],layer2=[alt[2]['cloud'],alt[4]['cloud']])

    def surfaces(self):
        exposed=[[4,2,0],[0,2,0],[0,8,0],[40,0,0]]
        setup=[cfg(),region(0,mask=16|32|256|2,rain=1,snow=.45,hail=.36,extinction=.025),
               m('setPrecip',id=0,size=[.01,.04,.05],speed=[12,2,20],response=[.8,1,.2],
                 impact=.7,splash=.4),
               m('setSurface',id=1,mask=59,center=[0,1,0],radii=[8,3,8],wetness=.9,
                 standing=.7,snowCover=.2),
               m('setSurface',id=2,mask=67,center=[0,2,0],radii=[2,2,2],shelter=True)]
        r=self.call(*setup,batch(exposed),m('profile',2),region(0,2,mask=16,rain=0),
            sample(3,4,2),m('setSurface',3,id=1,mask=8,wetness=.1),sample(4,4,2),
            m('surface',4,id=1),m('removeSurface',4,id=1),sample(5,4,2))
        wet=r[5]
        assert wet['sheltered']==[False,True,False,False]
        for name,expected in [('rain',1),('snow',.45),('hail',.36)]:
            near(wet[name],[expected,0,expected,expected])
        near(wet['extinction'],[.025]*4)
        near(r[6]['speed'],[12,2,20]);near(r[6]['splash'],.4)
        near(r[8]['rain'],0);near(r[8]['wetness'],.9)
        for name,expected in [('wetness',.1),('standing',.7),('snowCover',.2)]:
            near(r[10][name],expected);near(r[11][name],expected)
        assert not r[13]['surfaceAvailable']
        self.record('surfaces',rain=wet['rain'],hail=wet['hail'],snow=wet['snow'],
            sheltered=wet['sheltered'],profile=r[6],afterStopping=r[8]['wetness'],afterDrying=r[11])

    def strikes(self):
        def flash(gain):
            return self.call(cfg(flashGain=gain),m('strike',id=17,listener=[343,0,0],
                speed=343,cue=4,startTick=3,attack=1,decay=8,intensity=.8),
                m('events',3),m('events',5),m('events',13),m('branch',13,id=17),replay=True)
        regular,reduced=flash(1),flash(.25)
        assert regular[2]['flash']==regular[4]['flash']==0
        assert regular[3]['thunderTick']==63 and regular[3]['cue']==4
        assert regular[3]['branchId']==regular[5]['branchId']
        for k in ('soundId','branchId','flashId','thunderTick','tick'):
            assert regular[3][k]==reduced[3][k]
        near([regular[3]['flash'],reduced[3]['flash']],[.8,.2])
        self.record('strikes',event=regular[3],reduced=reduced[3],thunderDelayTicks=60)

    def field(self):
        # Independent reconstruction, including all eight scalar lanes, per-
        # region fading and field fading. Never use the guest as an oracle.
        domain=[100,80,60]
        grid=[5,4,3]
        knots=[[-50,-40,-30],[-47,-13,7],[18,13,-8],[2,-2,-2],[16,22,-13],
               [12,-7,4],[19,-34,6],[32,5,-23],[50,-1,9],[60,0,0]]
        args=[cfg(center=ORIGIN,span=domain,resolution=grid,fade=9,lanes=255,windAxis=[1,0,0]),
              region(0,mask=4,wind=[-2,0,0]),
              region(mask=255|8192|16384|262144,center=[4,3,0],radii=[42,30,28],
                fade=19,wind=[8,0,2],density=1.8,extinction=.05,coverage=.85,rain=.95,snow=.45,
                direct=.62,ambient=1.4)]
        default=[1,0,-2,.3,.2,0,1,1]
        target=[1.8,.05,8,.85,.95,.45,.62,1.4]
        def blend(t):
            t=min(1,max(0,t))
            return t*t*(3-2*t)
        def expectation(point):
            fade=blend(min(h/2-abs(q) for q,h in zip(point,domain))/9)
            ix=[(q/h+.5)*(n-1)for q,h,n in zip(point,domain,grid)]
            weight=0
            for bits in itertools.product((0,1),repeat=3):
                corners=[math.floor(x)+b for x,b in zip(ix,bits)]
                a=math.prod(1-abs(x-j)for x,j in zip(ix,corners))
                pos=[h*(j/(n-1)-.5)for j,h,n in zip(corners,domain,grid)]
                inward=min(r-abs(q-c)for q,c,r in zip(pos,[4,3,0],[42,30,28]))
                weight+=a*blend(inward/19)
            return [x+(y-x)*weight*fade for x,y in zip(default,target)]
        errs=[]
        labels=['density','extinction','wind','clouds','rain','snow','direct','ambient']
        probes=[field(2+i//5,*point)for i,point in enumerate(knots)]
        readings=self.call(*args,*probes,replay=True)[len(args):]
        for point,r in zip(knots,readings):
            v=[r[k]for k in labels]
            ref=expectation(point)
            near(v,ref)
            errs.extend(abs(x-y)for x,y in zip(v,ref))
        packet=self.reports[-1]['channels']['climate']
        header=struct.unpack('<4I3fI4f',bytes(packet['preview'][:48]))
        assert header==(1,*grid,-50,-40,-30,255,50,40,30,9)
        assert packet['used']==48+32*math.prod(grid)
        masked=self.call(cfg(resolution=[1,1,1],lanes=16),region(0,mask=48,rain=.9,snow=.7),
                         sample(),field(),m('budget',2))
        near(masked[2]['snow'],.7);near(masked[3]['snow'],0)
        assert masked[4]['climateBytes']==80
        self.record('trilinear',grid=grid,points=knots,maxAbsoluteError=max(errs),
                    lanes=labels,readings=readings,bytes=packet['used'],oneCellBytes=80)

    def limits(self):
        inactive=self.call(sample(1),field(1),m('setCloud',id=2,mask=1),failures=1)
        assert not inactive[0]['active'] and not inactive[0]['windAvailable']
        near(inactive[0]['rain'],.2);near(inactive[1]['wind'],-2)
        assert inactive[2]['code']==1
        bad=self.call(cfg(),region(mask=16,rain=.9),
            cfg(resolution=[8,8,8]),cfg(lanes=255,windAxis=ORIGIN),
            region(mask=16|16384,rain=.3,radii=ORIGIN),
            m('setPrecip',id=99),m('removeCloud',id=42),sample(),m('status',2),failures=5)
        assert [r['code']for r in bad[2:7]]==[2,2,2,3,3]
        assert bad[2]['limit']==256 and bad[-1]['version']==2
        near(bad[-2]['rain'],.9)
        rows=[cfg(span=[200,100,200],resolution=[8,4,8],layers=2)]
        for i in range(8):
            rows.append(region(i+1,1+i//2,mask=524287,radii=[400,300,500],
                wind=WIND,turbulence=6,gust=[15,2,1],rain=.8,shape=3))
            rows.append(m('setFlow',1+i//2,id=i+1,axis=[.1,.3,.5],radius=800,radial=20,swirl=10))
        rows.append(region(99,5,mask=16,rain=0))
        for i in range(8):
            rows.append(m('setCloud',6+i//4,id=i+1,mask=16383,center=[0,-50,0],extent=[500,200,500],
                anvil=.9,erosion=.9,layer=1+i%2,procedural=True))
        rows.extend([batch([[j,j,j]for j in range(4)],8),m('budget',8),m('status',8)])
        status=[]
        for wind in [False,True]:
            if wind: rows[0]['args'].update(lanes=255,windAxis=[1,0,0])
            r=self.call(*rows,failures=1)
            assert r[17]['code']==4 and r[17]['limit']==8
            assert r[-1]['regions']==r[-1]['clouds']==8 and r[-2]['limited']
            assert r[-2]['climateBytes']==48+32*r[-1]['cells'] and r[-2]['stormBytes']==4096
            assert r[-2]['travelBytes']==2304
            status.append(dict(windLane=wind,budget=r[-2],resolution=r[-1]['resolution']))
        self.record('limits',invalid=bad[2:7],full=status,overflow=r[17],peakReportedFuel=max(self.fuels))

    def attachments(self):
        actor=dict(id='tower',at=[25,3,0],rotation=[0,1,0,0],
                   body=dict(kind='static',shape=dict(type='box',halfExtents=[1,1,1])))
        args=[cfg(),region(mask=16,rain=.9),m('setCloud',id=1,mask=0),m('setSurface',id=1,mask=0)]
        for kind in range(1,4):
            args.append(m('attach',kind=kind,id=1,target='tower',offset=[2,1,0]))
        args.extend([m('attachment',2,id=1),m('inspect',2,id=1),m('cloud',2,id=1),m('surface',2,id=1),
                     region(1,2,mask=8192,center=ORIGIN),m('attach',2,id=1,target=None),
                     m('attachment',3,id=1),m('budget',3)])
        r=self.call(*args,entities=[actor],failures=1,replay=True)
        assert r[7]['target']=='tower' and r[7]['available']
        for k in (8,9,10):
            near(r[k]['center'],[23,4,0])
        assert r[11]['code']==2 and r[11]['field']==digest_id('target')
        assert r[13]['target']is None and not r[13]['attached']
        bodyless=self.call(*args[:5],entities=[dict(id='tower',at=ORIGIN)],failures=1)
        assert bodyless[-1]['code']==3
        groups=self.call(cfg(),m('setCloud',id=8,mask=0),m('setSurface',id=9,mask=72,wetness=.35,shelter=True),
            m('contribution',2,kind=2,point=[0,18,0]),m('contribution',2,kind=3,point=ORIGIN))
        assert groups[-2]['id']==8 and groups[-2]['cloud']>.1
        assert groups[-1]['id']==9 and groups[-1]['sheltered']
        near(groups[-1]['wetness'],.35)
        self.record('attachments',link=r[7],rotatedOffsetPosition=r[8]['center'],
            detached=r[13],unavailable=bodyless[-1],hostCalls=r[14]['hostCalls'])

    def runtime(self):
        c=self.p.call
        rev=author(self.p,self.activation,True)
        run=c('run.start',revision=rev,seat=0,requestKey='startWeather')['run']
        def step(start,end,label):
            r=c('run.step',run=run,expectedTick=start,ticks=end-start,requestKey=label)
            assert r['tick']==end
            return r['digest']
        step(0,4,'ramp')
        snap=c('run.snapshot',run=run,expectedTick=4,requestKey='save')['snapshot']
        final=step(4,15,'finish')
        game=c('play.inspect',run=run)
        rows=game['state']['rows']
        assert len(rows)==15 and not game['state']['rejected']
        for row in rows:
            t=row['tick']
            if t==1 or 6<=t<=9:
                assert not row['active']
                near(row['near']['rain'],row['scriptRain'])
                near(row['near']['snow'],row['scriptSnow'])
            else:
                assert row['active']
                near(row['near']['wind'],10)
                near(row['near']['rain'],1)
                near(row['mean'],WIND)
            near(row['far'],row['scriptRain'])
            for name,value in row['near'].items():
                near(row['query'][name],value)
        near(rows[-1]['scriptRain'],.8);near(rows[-1]['scriptSnow'],.45)
        c('run.seek',run=run,tick=3,expectedTick=15,requestKey='earlier')
        assert c('run.seek',run=run,tick=15,expectedTick=3,requestKey='again')['digest']==final
        c('run.restore',run=run,snapshot=snap,expectedTick=15,requestKey='restore')
        assert step(4,15,'replay')==final
        assert c('play.inspect',run=run)['state']==game['state']
        self.record('runtime',rows=rows,digest=final,seek=True,restore=True)
        # Unbind all script references. Removal and a newly authored blank
        # project must expose identical effective weather without a provider.
        revision=author(self.p,rev,False)
        clean=c('plugin.package.remove',base=revision,id=APP,requestKey='remove')['revision']
        inspected=c('plugin.inspect')
        assert not inspected['providers'] and not inspected['plugins']
        after=bare(self.p,clean,'removed')
        with guestbuild.sandbox() as reference:
            expected=bare(reference,author(reference,reference.base,False),'clean')
        assert after==expected
        self.record('uninstall',revision=clean,cleanWeather=True,providerCount=0,eligiblePassCount=0,
            lastSample=after['rows'][-1])
        # An isolated test-only provider submits one invalid optical multiplier.
        # The host rejects the publication and the live tick cannot advance.
        bad=c('plugin.install',base=clean,requestKey='fault',**faulty())['revision']
        msg=c('plugin.run',id='fixture',case=dict(ticks=2),reject='density')
        broken=c('run.start',revision=bad,seat=0,requestKey='faultStart')['run']
        before=c('play.inspect',run=broken)
        rejected=c('run.step',run=broken,ticks=1,expectedTick=0,requestKey='badTick')
        assert rejected['tick']==0 and 'density' in rejected['error']
        after=c('play.inspect',run=broken)
        assert before['tick']==after['tick']==0 and before['state']==after['state']
        assert before.get('extensions')==after.get('extensions')
        self.record('rollback',probe=msg['message'],live=rejected['error'],tick=after['tick'])

def author(p,rev,installed):
    source="""return {step(f){
    const t=f.tick, state=f.state, point=[3,1,2], away=[101,0,0]
    const weather=t===2?{rain:.8,wind:-.8,snow:.45,durationTicks:12}:null
    const [near,far]=f.scene([{type:"atmosphere",point,to:[3,1,-5]},
                              {type:"atmosphere",point:away,to:[101,1,-4]}])
    if(t===1){state.rows=[];state.rejected=false}
    const row={tick:t,near:near.sample,far:far.sample.rain,scriptRain:f.weather.rain,scriptSnow:f.weather.snow}
    /*DIRECTION*/
    state.rows.push(row)
    return {weather,state}
    }}"""
    direct="""
    const x=f.extension("atmosphere").methods
    if(t===1){
      x.configure("cfg",{resolution:[3,3,3],center:[0,0,0],span:[40,40,40],lanes:255,windAxis:[1,0,0]})
      x.setRegion("reg",{id:1,mask:20,wind:[12,0,3],rain:1})
    }
    if(t===5)x.enabled("off",{active:false})
    if(t===9)x.enabled("on",{active:true})
    for(const id of ["cfg","reg","off","on"]){
      if(f.results[id]&&!f.results[id].accepted)state.rejected=true
    }
    const sample=x.sample({point})
    row.mean=sample.mean
    row.active=sample.active
    row.query=x.field({point})
    """
    ops=[dict(op='game.set',field='play.sdk',value={'version':1}),
         dict(op='game.set',field='environment',value=ENV),
         dict(op='script.set',id='game',source=source.replace('/*DIRECTION*/',direct if installed else ''))]
    return p.call('scene.patch',base=rev,ops=ops,requestKey='author'+str(installed))['revision']

def bare(p,rev,label):
    run=p.call('run.start',revision=rev,seat=0,requestKey=label)['run']
    p.call('run.step',run=run,ticks=15,expectedTick=0,requestKey=label+'-steps')
    stage=p.call('play.inspect',run=run)
    assert not stage.get('extensions')
    return stage['state']
def faulty():
 data=struct.pack('<4I3fI4f8f',1,1,1,1,-1,-1,-1,1,1,1,1,0,5,0,0,0,0,0,1,1)
 payload=''.join(f'\\{b:02x}'for b in data)
 key=2166136261
 for x in b"field": key=((key^x)*16777619)&0xffffffff
 perms=['atmosphere.write','channel.write']
 manifest=dict(abi=2,version='0.1.0',profile='simulation-v2',targets=['headless','web'],
  imports=['psy_v2.publish'],capabilities=perms,limits=dict(fuel=20000,memoryPages=2,hostCalls=8,outputs=8),
  simulation={'systems':['postPhysics'],'channels':{'field':{'maxBytes':8240}},
    'providers':{'atmosphere.field':{'version':1,'channel':'field'}}})
 wat=f"""(module
 (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32)(result i32)))
 (memory (export "memory") 1 2)
 (data (i32.const 0) "{payload}")
 (func (export "step") (param i32) (result i32)
   (drop(call $publish(i32.const {key})(i32.const 0)(i32.const {len(data)})(i32.const 0)(i32.const 0)))
   i32.const 0))"""
 return dict(id='fixture',manifest=manifest,wat=wat,grants=perms)

def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--report',type=Path)
    opts=ap.parse_args()
    with guestbuild.sandbox() as p:
        suite=Suite(p)
        suite.install()
        suite.regions()
        suite.ramps()
        suite.wind()
        suite.clouds()
        suite.surfaces()
        suite.strikes()
        suite.field()
        suite.limits()
        suite.attachments()
        suite.runtime()
        record=dict(schema=1,checks=suite.checks,replayedStateDigests=suite.digests,
            maxReportedHookFuel=max(suite.fuels),tolerance=EPS)
        if opts.report:
            guestbuild.write(opts.report,record)
        print('verified',len(suite.checks),'checks, peak sampled hook fuel',max(suite.fuels))

if __name__=='__main__':
    main()
