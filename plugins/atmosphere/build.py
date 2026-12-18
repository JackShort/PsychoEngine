"""Generate the installed schema and build Atmosphere through a pinned public SDK."""
from pathlib import Path
import argparse
import sys
ROOT=Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/'tools'))
import guestbuild

BASE_GRANTS={'time.tick','transform.read','weather.sample','channel.write','method.read','method.write'}
STORM_GRANTS={'gpu.channels','gpu.frame','gpu.render','gpu.storage','gpu.scene','gpu.compute'}
U,I,F,V,Q,B,W='u32','i32','f32','vec3','quat','bool','vec4'
MAX_ID=16777215

def arg(t,default=None,lo=None,hi=None,*,count=None):
    d=dict(type=t)
    if default is not None: d['default']=default
    if lo is not None: d.update(min=lo,max=hi)
    if count: d['count']=count
    return d

def fields(**decl):
    return {k:arg(v) if isinstance(v,str) else v for k,v in decl.items()}

def command(**decl):
    return dict(mode='command',params=fields(**decl),
                results=fields(accepted=B,code=U,field=U,limit=U))

def query(params=None,**results):
    return dict(mode='query',params=params or {},results=fields(**results))

def simulation():
    def unit(v=0): return arg(F,v,0,1)
    def vector(v=0,n=100000): return arg(V,[v]*3,-n,n)
    ident=arg(U,None,1,MAX_ID)
    owner=arg(U,0,0,MAX_ID)
    cursor=arg(U,0,0,9)
    effect=fields(effects=arg(U,63,0,63),flashGain=unit(1),layers=arg(U,1,1,2))
    box=fields(center=vector(),radii=arg(V,[50]*3,0,100000),rotation=Q)
    loc=fields(point=vector())
    wind=vector(n=120)
    profile=fields(size=arg(V,[.025,.05,.04],.0001,2),speed=arg(V,[8,2,12],.01,200),
                   response=arg(V,[.8,1,.35],0,4),impact=unit(1),splash=unit(1))
    flow=fields(axis=arg(V,[0,1,0],-1,1),radius=arg(F,50,0,100000),radial=arg(F,0,-120,120),
                swirl=arg(F,0,-120,120),falloff=arg(F,1,.05,20))
    region=fields(**box,shape=arg(U,1,1,3),priority=arg(I,0,-32768,32767),fade=arg(F,0,0,100000),
        density=arg(F,1,0,4),extinction=unit(),wind=wind,coverage=unit(),rain=unit(),snow=unit(),
        direct=arg(F,1,0,4),ambient=arg(F,1,0,4),hail=unit(),gust=wind,
        turbulence=arg(F,0,0,120),scale=arg(F,50,.1,100000),period=arg(F,6,.05,3600))
    cloud=fields(center=vector(),extent=arg(V,[100,40,100],0,100000),shape=arg(U,3,1,4),
        seed=arg(U,9,0,MAX_ID),coverage=unit(.85),density=arg(F,1,0,4),anvil=unit(),
        erosion=unit(.25),softness=unit(.2),deformation=unit(.1),drift=wind,
        shadow=unit(.55),procedural=arg(B,False),layer=arg(U,1,1,2))
    surf=fields(**box,wetness=unit(),standing=unit(),snowCover=unit(),shelter=arg(B,False))
    page=fields(id=owner,cursor=cursor)
    listing=dict(found=B,tick=U,id=U,next=U,more=B)
    readings=dict(mean=V,gust=V,flow=V,wind=V,windAvailable=B,rain=F,snow=F,hail=F,coverage=F,
                  density=F,extinction=F,direct=F,ambient=F,cloud=F,shadow=F,wetness=F,
                  standing=F,snowCover=F,surfaceAvailable=B,sheltered=B,clipped=U)
    methods=dict(
        configure=command(seed=arg(U,73,0,MAX_ID),center=arg(V,[0,40,0],-100000,100000),
            span=arg(V,[800,240,600],.01,200000),resolution=arg(V,[7,5,7],1,8),
            fade=arg(F,0,0,100000),lanes=arg(U,251,1,255),windAxis=vector(n=1),**effect),
        attach=command(id=ident,kind=arg(U,1,1,3),target='entity',offset=vector(),orient=arg(B,True)),
        attachment=query(fields(id=ident,kind=arg(U,1,1,3)),tick=U,id=U,kind=U,found=B,attached=B,
            available=B,target='entity',offset=V,orient=B),
        enabled=command(active=B),effects=command(**effect),
        setRegion=command(id=owner,mask=arg(U,0,0,524287),clear=arg(U,0,0,8191),**region),
        removeRegion=command(id=ident),
        setFlow=command(id=ident,**flow),setPrecip=command(id=owner,**profile),
        setCloud=command(id=ident,mask=arg(U,0,0,16383),**cloud),removeCloud=command(id=ident),
        setSurface=command(id=ident,mask=arg(U,0,0,127),**surf),removeSurface=command(id=ident),
        transition=command(id=owner,field=arg(U,None,1,262144),cloud=arg(B,False),value=vector(n=MAX_ID),
            duration=arg(U,0,0,MAX_ID),easing=arg(U,0,0,1),switchTick=arg(U,0,0,MAX_ID)),
        strike=command(id=ident,**loc,startTick=arg(U,0,0,MAX_ID),seed=arg(U,9,0,MAX_ID),
            height=arg(F,80,.01,100000),intensity=unit(1),attack=arg(U,1,0,3600),
            decay=arg(U,15,1,3600),listener=vector(),speed=arg(F,343,1,10000),cue=owner,
            lightLumens=arg(F,0,0,200000),lightRadius=arg(F,32,.1,100)),
        sample=query(loc,tick=U,active=B,**readings,scriptWind=F,seed=U,version=U,unsupported=U),
        sampleBatch=query(fields(points=arg(V,count=4),size=arg(U,4,1,4)),tick=U,active=B,
            size=U,**{k:arg(t,count=4) for k,t in readings.items()}),
        field=query(loc,tick=U,inside=B,weight=F,mask=U,density=F,extinction=F,wind=F,
                    clouds=F,rain=F,snow=F,direct=F,ambient=F,clipped=U),
        status=query(tick=U,published=U,active=B,regions=U,clouds=U,surfaces=U,events=U,cells=U,
            seed=U,version=U,mask=U,effects=U,layers=U,rebuilds=U,windAxis=V,requested=V,resolution=V,
            center=V,span=V,spacing=V,fade=F,clipped=U,script=W,flashGain=F,unsupported=U,owner=U),
        budget=query(tick=U,steps=U,cells=U,updates=U,work=U,climateBytes=U,stormBytes=U,travelBytes=U,lightBytes=U,
            rebuilds=U,activeTransitions=U,hostCalls=U,rendererCostAvailable=B,limited=B),
        events=query(fields(**{'from':arg(U,0)},to=arg(U,2147483647),cursor=cursor),
            **listing,point=V,seed=U,intensity=F,flash=F,thunderTick=U,cue=U,branchId=U,
            flashId=U,soundId=U,height=F,attack=U,decay=U,lightLumens=F,lightRadius=F,emittedLumens=F),
        branch=query(fields(id=ident,index=arg(U,0,0,7)),found=B,id=U,tick=U,seed=U,branchId=U),
        inspect=query(page,**listing,mask=U,seed=U,**{k:v['type'] for k,v in dict(region,**flow).items()}),
        profile=query(page,**listing,authored=B,**{k:v['type'] for k,v in profile.items()}),
        cloud=query(page,**listing,rebuilds=U,featureSeed=U,**{k:v['type'] for k,v in cloud.items()}),
        surface=query(page,**listing,**{k:v['type'] for k,v in surf.items()}),
        contribution=query(fields(**loc,cursor=cursor,kind=arg(U,1,1,3)),**listing,kind=U,mask=U,priority=I,weight=F,
            flow=V,mean=V,seed=U,rain=F,snow=F,hail=F,cloud=F,shadow=F,
            sheltered=B,wetness=F,standing=F,snowCover=F))
    import budgets
    budgets.apply(methods)
    return dict(systems=['postPhysics'],stateBytes=16384,methods=methods,
                channels=dict(climate=dict(maxBytes=8240),storm=dict(maxBytes=4096),travel=dict(maxBytes=2304),
                              bolts=dict(maxBytes=512)),
                lights=dict(version=1,channel="bolts",capacity=8),
                providers={'atmosphere.field':dict(version=1,channel='climate')})

def reference(spec):
    """Render the same field declarations used by plugin.inspect."""
    import json
    default={'entity':None,'quat':[0,0,0,1],'bool':False,'vec3':[0,0,0]}
    notes={
      'configure':'Reset the domain, clear features, and enable the selected publications.',
      'enabled':'Withdraw or resume publication without replacing project weather.',
      'attach':'Follow a live entity pose or detach with a null target. Kinds 1, 2 and 3 select a region, cloud or surface.',
      'attachment':'Read the committed attachment, including whether a pose was available.',
      'effects':'Replace the presentation flags, flash gain and permitted layer count.',
      'setRegion':'Patch selected values and clear individual inherited lanes. ID 0 is global.',
      'setCloud':'Patch a seeded deck, bank, cumulus or tower by ID.',
      'setSurface':'Patch a world-space receiver or occupied shelter volume by ID.',
      'setFlow':'Replace a local radial and rotational velocity contribution.',
      'setPrecip':'Replace the entire precipitation profile. Vectors are ordered rain, snow and hail.',
      'transition':'Schedule one masked control. Scalar targets use value.x. Discrete controls switch at an absolute tick.',
      'strike':'Schedule a flash, an optional scene point light and a listener-relative thunder tick.',
      'sample':'Evaluate continuous weather and exposed surface values.',
      'sampleBatch':'Evaluate up to four points. Supply four positions and consume the first size results.',
      'field':'Reconstruct the delivered trilinear field, including the host boundary fade.',
      'inspect':'Find a region by ID or enumerate from the global fallback.',
      'cloud':'Inspect a cloud including evaluated drift and structural revisions.',
      'profile':'Read the selected or inherited precipitation profile.',
      'surface':'Inspect an oriented receiver box and its three independent material inputs.',
      'contribution':'Enumerate active spatial inputs at one position.',
      'events':'Filter lightning history by an inclusive tick interval and cursor.',
      'branch':'Inspect a deterministic event branch key by index.',
      'status':'Inspect ownership, the actual published domain and the requested resolution.',
      'budget':'Read work and storage counters. GPU costs require renderer instrumentation.',
    }
    lines=['# Installed Atmosphere methods','',
      'Generated from the same declarations as `plugin.json`. Read [the package guide](README.md) for units, mask bits, error codes, cross-field validation and examples. The SDK validates bounds per coordinate. A missing control with a selected bit uses the listed wire default. An unselected bit retains the previous value.','',
      'Every command returns `accepted: bool`, `code: u32`, `field: u32` and `limit: u32`. Results arrive on the next tick. Queries return the current committed snapshot.','']
    def kind(row):
        return row['type']+('['+str(row['count'])+']' if 'count'in row else '')
    for name,method in spec['methods'].items():
        lines.extend(['## '+name+' · '+method['mode'],'',notes.get(name,'Remove the named feature and its pending transitions.'),'',
                      f"Fuel reservation per invocation is {method['fuel']:,}.",''])
        if method['params']:
            lines.extend(['| Parameter | Type | Default | Inclusive range |',
                          '|---|---|---|---|'])
            for k,r in method['params'].items():
                v=r.get('default',default.get(r['type'],0))
                required=r.get('min',0)>0 and 'default' not in r
                if 'count'in r:v=[v]*r['count']
                display='required' if required else '`'+json.dumps(v,separators=(',',':'))+'`'
                span=(str(r['min'])+' to '+str(r['max']))if'min'in r else 'SDK type'
                lines.append('| `'+k+'` | `'+kind(r)+'` | '+display+' | '+span+' |')
            lines.append('')
        else:
            lines.extend(['No arguments.',''])
        if method['mode']=='query':
            lines.append('Returns '+', '.join('`'+k+': '+kind(v)+'`'for k,v in method['results'].items())+'.')
            lines.append('')
    return '\n'.join(lines)

def payload():
    return guestbuild.guest_payload(ROOT)

def declarations(graphics):
    """Resolve this version's declarations in an isolated SDK project."""
    with guestbuild.sandbox() as preview:
        direct=build(preview,graphics=graphics,write_files=False)
        preview.call('plugin.install',base=preview.base,requestKey='types',**direct)
        reply=preview.call('plugin.inspect',id='atmosphere',sdk='typescript')
        if [p['id'] for p in reply['plugins']]!=['atmosphere']:
            raise ValueError('Expected only Atmosphere in the declaration project')
        return reply['host']['simulation']['files']['extensions.d.ts']

def build(p, *,graphics=True,write_files=True):
    spec=simulation()
    if write_files:
        import json
        wire=ROOT/'cook/wire.json'
        controls=json.loads(wire.read_text())
        controls['strike']=spec['methods']['strike']['params']
        wire.write_text(json.dumps(controls,indent=2,sort_keys=True)+'\n',encoding='utf-8')
        typings=declarations(graphics)
        (ROOT/'api').mkdir(exist_ok=True)
        (ROOT/'api/extensions.d.ts').write_bytes(typings.encode('utf-8'))
        (ROOT/'METHODS.md').write_text(reference(spec),encoding='utf-8')
    provider_grants={'atmosphere.write','lights.write'}
    grants=BASE_GRANTS | provider_grants
    gpu=None
    if graphics:
        from effects import graph
        gpu=guestbuild.graph(graph())
        grants|=STORM_GRANTS
    files=sorted(str(f.relative_to(ROOT)) for d in ('presets','examples','tests')
                 for f in (ROOT/d).iterdir() if f.suffix in {'.psy','.md','.json','.py','.mjs'})
    return guestbuild.package(p,ROOT, license_id="MIT", name='atmosphere',title='Atmosphere',version='0.5.5',
        description='Seeded clouds, weather regions, local wind, timed lightning and surface inputs.',
        features=['atmosphere.regions','atmosphere.clouds','atmosphere.wind','atmosphere.precipitation',
                  'atmosphere.lightning','atmosphere.surfaces'],simulation=spec,grants=grants,
        providers=provider_grants,limits=dict(fuel=1500000,memoryPages=4,hostCalls=64,outputs=48),
        gpu=gpu,files=['api/extensions.d.ts','METHODS.md','effects.py','build.py','budgets.py',*files,
            *sorted('shaders/'+f.name for f in (ROOT/'shaders').glob('*.wgsl'))],write_files=write_files)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu-only',action='store_true')
    opts=parser.parse_args()
    with guestbuild.sandbox() as project:
        build(project,graphics=not opts.cpu_only)
