"""Check the installed heat-to-light reduction against direct integration.

The oracle uses the public observer fit, units and heat calibration. It
does not read the Wasm table or its interpolation code. No network needed.
"""
from lab import *
import math,struct,argparse,subprocess
from incandescence import OBSERVER
from hearth import firelight

def near(x,y,absolute=3e-5,relative=0.):
    assert abs(x-y)<=absolute+relative*abs(y),(x,y)

def integral(k):
    """Integrate in x=hc/(lambda*kT) for total watts. Visible flux uses
    high-resolution 0.25 nm trapezoids of the photopic observer."""
    h,c,kb=6.62607015e-34,299792458,1.380649e-23
    power=2*math.pi*(kb*k)**4/(h**3*c*c)*math.fsum(
        x**3/math.expm1(x)*.01 for x in [(i+.5)*.01 for i in range(6000)])
    def visible(i):
        nm=360+i/4
        wave=nm*1e-9
        efficiency=math.fsum(g*math.exp(-((nm-p)*(a if nm<p else b))**2/2)
                      for g,p,a,b in OBSERVER[1])
        return (0.5 if i in (0,1880) else 1)*efficiency/(
            wave**5*math.expm1(h*c/(wave*kb*k)))
    lumens=683*2*math.pi*h*c*c*.25e-9*math.fsum(visible(i) for i in range(1881))
    return power,lumens

def gas(n=1,temperature=1600,area=.002,level=.7,size=(2,2,2),dims=(4,4,4),
        enabled=True,center=(0,0,0),solver=2,interval=1,priority=7):
    return [call('create',solver=solver,region=n,mode=3,initialConcentration=level,
            initialHeat=1,resolution=dims,size=size,center=center,interval=interval),
        call('material',region=n,buoyancy=0,cooling=0,dissipation=0),
        call('radiator',region=n,enabled=enabled,ambientK=300,areaPerM3=area,
             fullHeatK=temperature,emissivity=.75,priority=priority)]

def dense(p,solver,res,lights,angle=0):
    rows=gas(dims=res,size=res,solver=solver,enabled=lights)
    rows[0]['args'].update(iterations=1,initialHeat=.91)
    rows[1]['args'].update(viscosity=.1)
    for j in range(1,5):
        rows.extend([call('field',kind=4 if angle==0 else 5,strength=.7,id=j,half=[18]*3),
                   call('emitter',id=j,shape=2,velocity=[1,0,0],flowM3s=.2,half=[i*.45 for i in res]),
                   call('collider',id=j,center=[80+j*2,0,1])])
    rows.extend([call('profile',17),call('radiation',17)])
    r=p.call('plugin.run',id='fluids',case=dict(ticks=17,calls=rows))['report']
    assert all(v['result'].get('accepted',True)for v in r['methods'])
    a,b=r['methods'][-2]['result'],r['methods'][-1]['result']
    return dict(solver=solver,res=res,lights=lights,peak=max(h['postPhysics']['fuel']for h in r['hooks']),profile=a,radiation=b,field=r['channels']['field']['digest'])

def run(p):
    lock=p.call('plugin.package.inspect',path=str(ROOT))['release']['sha256']
    refused=p.call('plugin.package.install',base=p.base,path=str(ROOT),
        allow={'fluids':sorted((CPU|GPU)-{'lights.write'})},requestKey='no-lights',
        reject='grant for fluids')
    assert 'lights.write' in refused['message'] and p.call('session.attach')['revision']==p.base
    open_package(p)
    demo=p.call('script.run',source=(EX/'light.psy').read_text(),requestKey='example')['result']
    assert len(demo)==3 and [s['published']for s in demo]==[True,True,False]
    assert demo[0]['position']==demo[1]['previous']
    assert math.dist(demo[1]['position'],[.5,0,0])<2e-6
    published=p.call('plugin.inspect',id='fluids',sdk='typescript')['host']['simulation']['files']
    assert (ROOT/'fluids.d.ts').read_text()==published['extensions.d.ts']
    manifest=read(ROOT/'plugin.json')['wasm']['manifest']
    sim=manifest['simulation']
    assert sim['lights']==dict(channel='lamps',capacity=2,version=1)
    assert sim['channels']['lamps']['maxBytes']==2*64
    runs=[]
    def case(label,t,rows,rejections=0):
        trial=p.call('plugin.run',id='fluids',case=dict(ticks=t,calls=rows))['report']
        bad=[m for m in trial['methods']if m['result'].get('accepted')is False]
        assert len(bad)==rejections,(bad,label)
        cost=max(s['postPhysics']['fuel'] for s in trial['hooks'])
        assert cost<=3_900_000
        signal=trial['channels'].get('lamps',dict(used=0,tick=None,neverPublished=True))
        assert signal['used'] in (0,64,128)
        reads=[m['result'] for m in trial['methods']if m['method']=='radiation']
        cells=[(a[3],b[0])for m in trial['methods']if m['method']=='slice'
               for a,b in zip(m['result']['values'],m['result']['detail'])if a[3]>0]
        runs.append(dict(case=label,peak=cost,thermalCells=cells,field=trial['channels'].get('field',{}).get('digest'),
                  lights=signal,digest=trial['digest'],observations=reads))
        return reads
    dark=case('no source',3,gas()[:2]+[call('radiation',3)])[-1]
    assert not dark['enabled'] and runs[-1]['lights']['used']==0
    background=integral(300)[0]
    integral_rows=[]
    for k in [600,804,1000,1202,1403,1600,1662,1907,2138,2571,2893,3200]:
        first,r=case('uniform '+str(k),3,gas(temperature=k)+[call('radiation',2),call('radiation',3)])
        watts,raw=integral(k)
        area=8*.7*.002*.75
        flux=raw*area
        near(r['powerW'],(watts-background)*area,relative=5e-6)
        near(r['rawLumens'],flux,absolute=3e-9,relative=.0028)
        assert r['limited']==(flux>200000) and r['published']==(flux>=.01)
        assert first['previousLumens']==0 and first['lumens']==r['previousLumens']
        assert runs[0]['field']==runs[-1]['field']
        if r['published']:
            assert r['position']==first['previous'] and max(r['color'])==1
            assert math.dist(r['position'],[0]*3)<3e-6
            near(r['radius'],max(.1,min(12,math.sqrt(r['lumens']/(4*math.pi)))))
        else:assert r['lumens']==0 and runs[-1]['lights']['used']==0
        integral_rows.append(dict(kelvin=k,watts=(watts-background)*area,flux=flux,
            relativeFluxError=abs(r['rawLumens']/flux-1),reported=r['rawLumens'],emitted=r['lumens']))
    for label,kw in [('grid',dict(dims=[5,5,5])),('slab',dict(dims=[8,8,1],solver=1)),
            ('empty',dict(level=0)),('zero area',dict(area=0)),('disabled',dict(enabled=False))]:
        q=case(label,2,gas(**kw)+[call('radiation',2)])[0]
        if label in ('grid','slab'):near(q['lumens'],integral_rows[5]['flux'],relative=3e-5)
        else:assert not q['published'] and q['lumens']==0
    q=case('moved',3,gas(n=17,center=[4,1,-3],interval=3)+[
        call('move',2,region=17,center=[6,2,0]),
        call('radiation',3,region=17)])[0]
    assert q['lightId']==17 and q['previousLumens']>0
    assert math.dist(q['previous'],[4,1,-3])<3e-6 and math.dist(q['position'],[6,2,0])<3e-6
    q=case('two sources',2,gas(n=17,center=[4,0,0])+gas(n=3,priority=15,center=[-4,0,0])+[
        call('radiation',2,region=17),call('radiation',2,region=3)])
    assert [r['lightId']for r in q]==[17,3]
    signal=runs[-1]['lights']
    assert signal['used']==128 and struct.unpack_from('<II',bytes(signal['preview']))==(3,15)
    q=case('turn off',4,gas()+[call('radiator',2,enabled=False),call('radiation',3)])
    assert not q[0]['published'] and runs[-1]['lights']['used']==0
    assert runs[-1]['lights']['tick']==2
    for mode,solver in ((2,2),(1,2),(3,3)):
        case('unsupported '+str((mode,solver)),2,[call('create',mode=mode,solver=solver,
            resolution=([4,1,4] if solver==3 else [4,4,4])),call('radiator',enabled=True)],1)
    r=case('cooling',33,gas(temperature=2180)+[call('material',buoyancy=0,cooling=4,dissipation=0)]+
           [call('radiation',i)for i in range(2,34)])
    assert all(a['powerW']>b['powerW']and a['lumens']>=b['lumens'] for a,b in zip(r,r[1:]))
    assert r[0]['published'] and not r[-1]['published']
    # A single point injector in a 2 m cube occupies one known 0.5 m cell.
    # Project the brightness centroid into world space before checking the
    # public limits. The rest of this region stays empty and unheated.
    def spot(x):
        init=gas(center=[x,0,0],level=0,temperature=1800)
        init[0]['args']['initialHeat']=0
        init.append(call('emitter',center=[x+.34,-.34,.34],heat=1,
               flowM3s=7.5,shape=1,id=1,velocity=[0,0,0]))
        return init+[call('radiation',2)]+[call('slice',2,start=i*16)for i in range(4)]
    lit=case('one cell',2,spot(7.))[0]
    assert lit['cells']==1 and math.dist(lit['position'],[7.25,-.25,.25])<1e-5
    # Flux exchanges warm neighboring cells before the first publication.
    # Reconstruct each incandescent contribution from the public slices.
    coords=runs[-1]['thermalCells']
    near(sum(d for d,h in coords),1)
    visible=sum(d*integral(300+1500*h)[1]for d,h in coords if 300+1500*h>=600)
    near(lit['rawLumens'],visible*.125*.002*.75,relative=.0003)
    # An attached source can move beyond the legal domain. Keep the control
    # point inside the host range while the cell midpoint crosses the edge.
    overflow=spot(9999.875)
    overflow[3]['args']['center'][0]=9999.965
    clipped=case('outside world',2,overflow)[0]
    assert clipped['outOfBounds'] and not clipped['published'] and clipped['rawLumens']>0
    for key in ['powerW','lumens','rawLumens','radius']:assert math.isfinite(clipped[key])
    # Compare all derived charges to the linked runtime and public script.
    app=firelight()
    source=plan(p,app,'hearth')
    assert source['ok'],source['issues']
    def tool(key,name,args):
        return p.call('plugin.cook',id='fluids',method=name,sha256=lock,args=args,requestKey=key)
    request=dict(source=app,entities=['baffle'])
    proposal=tool('radiating','compile',request)
    estimate=proposal['report']['allocation']
    graph=manifest['gpu']
    assert estimate['gpu']==graph['budget'] and estimate['passes']==len(graph['passes'])
    assert estimate['channelBytes']==sum(c['maxBytes'] for c in sim['channels'].values())
    assert estimate['fieldBytes']==27136 and estimate['lightBytes']==128 and estimate['lightCapacity']==2
    for k in ('stateBytes','channelBytes','fieldBytes','lightBytes','lightCapacity','passes','gpu','work','project'):
        assert estimate[k]==source['allocation'][k],k
    direct=json.loads(subprocess.check_output(['node',ROOT.parents[1]/'tools/cookcheck.mjs',
       ROOT,'compile',json.dumps(request,separators=(',',':'))]))
    assert direct['files']['plan']['calls']==source['calls']
    limit=dict(bytes=192*1024*1024,passes=128,invocations=134217728,vertices=16777216)
    remaining={k:limit[k]-estimate['project'][k]for k in limit}
    full=tool('at-limit','budget',dict(**request,active=remaining))
    assert full['report']['allocation']['project']==limit
    errors={}
    for k in limit:
        overload=dict(remaining);overload[k]+=1
        try:tool('over-'+k,'budget',dict(**request,active=overload))
        except RuntimeError as err:
            assert 'limit' in str(err) and k in str(err)
            errors[k]=str(err)
        else:raise AssertionError('missing rejection '+k)
    cost=[]
    for solver,dims in [(1,[13,16,1]),(2,[4,4,11])]:
        for angle in (0,1):
            dark,lit=[dense(p,solver,dims,lit,angle) for lit in (False,True)]
            assert dark['field']==lit['field']
            assert dark['profile']==lit['profile']
            status=lit['profile']
            # The guest counts what it publishes, the plan what is reserved.
            assert status['channelBytes']==estimate['fieldBytes']+estimate['lightBytes']<estimate['channelBytes']
            assert status['fieldBytes']==estimate['fieldBytes']
            assert status['lightBytes']==estimate['lightBytes']
            assert lit['peak']<=status['work']==3_520_000
            assert lit['radiation']['cells']==math.prod(dims)
            cost.append(dict(solver=solver,fieldKind=5 if angle else 4,lit=lit,dark=dark,
                 additionalPeak=lit['peak']-dark['peak']))
    peak=max([r['peak']for r in runs]+[pair[n]['peak']for pair in cost for n in ('lit','dark')])
    return dict(package=release(),lock=lock,example=demo,dense=cost,denied=refused['message'],installedBudget=estimate,
         projectRefusals=errors,absolutePeak=peak,
         reference=integral_rows,cases=runs)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out',type=Path)
    args=parser.parse_args()
    with guestbuild.sandbox()as p:
        result=run(p)
    save(args.out,result)
    print(result['lock'],len(result['cases']),'trials',result['absolutePeak'],'peak fuel')
