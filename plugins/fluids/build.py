"""Compile the portable Fluids package using an installed public SDK."""
import argparse
import json
from pathlib import Path
import sys
ROOT=Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/'tools'))
import guestbuild

CPU={'method.read','method.write','time.tick','channel.write','lights.write','body.read','transform.read','terrain.sample'}
GPU={'gpu.channels','gpu.compute','gpu.frame','gpu.render','gpu.scene','gpu.storage'}
LIMITS=dict(fuel=3_900_000,memoryPages=8,hostCalls=256,outputs=128)
STATE=40960
CELLS=320
PARCELS=96
HEADER=16
CHANNEL=2*(HEADER+2*(CELLS+PARCELS))*16
U,F,B,V,W,Q,T='u32','f32','bool','vec3','vec4','quat','entity'

def arg(t,default=None,lo=None,hi=None,count=None):
    a=dict(type=t)
    if default is not None:a['default']=default
    if lo is not None:a.update(min=lo,max=hi)
    if count:a['count']=count
    return a

def fields(**kw):
    return {k:arg(t) if isinstance(t,str) else t for k,t in kw.items()}

def command(fuel=50000,**params):
    return dict(mode='command',fuel=fuel,params=fields(**params),results=fields(accepted=B,code=U,field=U,limit=U))

def query(params=None,fuel=60000,**results):
    return dict(mode='query',fuel=fuel,params=params or {},results=fields(**results))

def schema():
    region=arg(U,1,1,16777215)
    ident=arg(U,1,1,16777215)
    point=arg(V,[0]*3,-10000,10000)
    velocity=arg(V,[0]*3,-120,120)
    unit=arg(F,0,0,1)
    unit1=arg(F,1,0,1)
    ext=arg(V,[.5]*3,.001,10000)
    rate=arg(F,0,0,10000)
    slot=fields(region=region,id=ident)
    loc=fields(region=region,point=point)
    period=fields(start=U,end=U)
    pos=fields(center=point,rotation=Q,velocity=velocity,target=T)
    box=fields(**pos,half=ext)
    emitter=fields(**slot,**period,**box,shape=arg(U,1,1,4),flowM3s=rate,heat=unit,concentration=arg(F,1,0,1),
                   rampTicks=U,pulseTicks=U,duty=arg(F,1,0,1),seed=U,supply=arg(U,0,0,1),remove=B)
    sample=dict(inside=B,available=U,wet=B,surfaceY=F,depthM=F,flow=V,density=F,concentration=F,
                heat=F,occupancy=F,pressure=F,bedY=F,solid=B,clipped=B)
    head=dict(found=B,region=U,material=U,solver=U,mode=U,tick=U,age=U,resolution=V,spacing=V)
    limits=fields(solver=arg(U,3,1,5),size=arg(V,[4,2,5],.01,1000),
                  resolution=arg(V,[8,1,10],1,24),particles=arg(U,0,0,65536),iterations=arg(U,3,1,16),
                  interval=arg(U,1,1,12),maxSubsteps=arg(U,1,1,8),maxSpeed=arg(F,8,.001,1000),
                  required=U)
    methods={
      'validate':query(fields(region=region,**limits),accepted=B,code=U,field=U,limit=U,work=U,
                       cells=U,capacity=U,substeps=U,available=U,stateBytes=U,channelBytes=U,fieldBytes=U,lightBytes=U),
      'create':command(520000,region=region,**limits,mode=arg(U,3,1,3),material=ident,
               center=point,rotation=Q,seed=U,openFaces=arg(U,0,0,63),terrain=B,
               slope=arg(V,[0]*3,-4,4),initialVolume=arg(F,0,0,1e8),returnTicks=arg(U,0,0,1000000),
               initialConcentration=unit,initialHeat=unit,gravity=arg(V,[0,-9.81,0],-30,30)),
      'move':command(region=region,center=point,rotation=Q),
      'cacheFrame':command(240000,region=region,
            **{k:arg(W,count=212) for k in ['first','second','third','fourth']}),
      'material':command(region=region,density=arg(F,1000,.01,30000),viscosity=arg(F,1e-6,0,100),
             drag=arg(F,.05,0,50),dissipation=arg(F,.15,0,100),cooling=arg(F,.25,0,100),
             buoyancy=arg(F,3,-50,50),vorticity=arg(F,.4,0,10),extinction=arg(F,1,0,200),
             absorption=arg(V,[.35,.16,.08],0,100),tint=arg(V,[.13,.58,.74],0,30),scattering=arg(F,.7,0,1),
             roughness=arg(F,.17,0,1),ior=arg(F,1.33,1,3),emission=arg(F,0,0,100)),
      'radiator':command(region=region,enabled=B,ambientK=arg(F,293.15,150,500),
                fullHeatK=arg(F,2100,600,3200),emissivity=arg(F,.75,0,1),areaPerM3=arg(F,.01,0,100),
                cutoffLux=arg(F,1,.01,500),maxRadius=arg(F,12,.1,100),scattering=arg(F,.35,0,4),
                priority=arg(U,5,0,65535)),
      'radiation':query(fields(region=region),found=B,enabled=B,published=B,limited=B,outOfBounds=B,
                tick=U,lightId=U,cells=U,powerW=F,effectiveAreaM2=F,peakK=F,rawLumens=F,lumens=F,
                color=V,position=V,previous=V,previousLumens=F,radius=F,priority=U,scattering=F),
      # Presentation only. No query and no force ever reads the detailed state.
      'detail':command(90000,region=region,enabled=arg(B,True),share=arg(U,1,1,2),follow=arg(F,.6,0,20),
                shadow=unit1,turbulence=arg(F,0,0,40),fuelRatio=arg(F,0,0,20),ignition=arg(F,.15,0,1),
                burnRate=arg(F,3,0,60),coolingGain=arg(F,1,0,50),buoyancyGain=arg(F,1,0,10),heatRelease=arg(F,1.6,0,20),expansion=arg(F,.8,0,10),
                soot=arg(F,.6,0,10),flameK=arg(F,1900,800,6000),cohesion=arg(F,0,0,50),
                yieldStress=arg(F,0,0,5000),splash=arg(F,.95,0,1),foam=arg(F,.6,0,4),
                capacity=arg(F,0,0,1e6)),
      'nozzle':command(region=region,source=ident,**box,shape=arg(U,2,1,4),remove=B),
      'detailInfo':query(fields(region=region),found=B,enabled=B,liquid=B,share=U,generation=U,cells=V,
                compactCells=V,cellSize=V,compactCellSize=V,particles=U,compactParticles=U,capacityM3=F,
                compactCapacityM3=F,channelBytes=U),
      'emitter':command(**emitter),'drain':command(**emitter),
      'setFlow':command(region=region,source=ident,flowM3s=rate),
      'collider':command(**slot,**box,shape=arg(U,1,1,3),remove=B),
      'field':command(**slot,**period,center=point,half=ext,axis=arg(V,[0,1,0],-1,1),
                      vector=velocity,strength=arg(F,0,-120,120),falloff=arg(F,1,0,12),
                      kind=arg(U,1,1,9),operation=arg(U,1,1,2),priority=arg(U,0,0,65535),remove=B),
      'fieldAt':query(fields(**loc,id=arg(U,0)),acceleration=V,heat=F,density=F,tick=U,found=B),
      'watch':command(**slot,**box,enter=arg(F,.6,0,1),exit=arg(F,.4,0,1),remove=B),
      'boundary':command(region=region,face=arg(U,0,0,5),height=arg(F,0,-10000,10000),velocity=velocity,
                         stamp=U,provider=arg(U,0,0,4),wind=velocity),
      'release':command(480000,source=region,destination=region,gate=ident,event=U,stamp=U,
                        volume=arg(F,0,0,1e8),spill=B),
      'transfer':query(fields(event=U),found=B,event=U,source=U,destination=U,stamp=U,tick=U,
                       debited=F,credited=F,spill=F,duplicates=U,gate=U,requested=F,spillAllowed=B),
      'sample':query(loc,**head,**sample),
      'sampleBatch':query(fields(region=region,points=arg(V,count=4)),100000,**head,
                          **{k:arg(t,count=4) for k,t in sample.items()}),
      'volume':query(fields(region=region),**head,initial=F,contained=F,reservoir=F,transit=F,emitted=F,
                     returned=F,requested=F,admitted=F,removed=F,overflow=F,escaped=F,displaced=F,transferIn=F,
                     transferOut=F,numericalLoss=F,meanDepth=F,liquid=B,particles=U,wetCells=U),
      'inspect':query(fields(region=region,source=arg(U,0)),**head,center=V,size=V,rotation=Q,active=B,
             particleCapacity=U,iterations=U,maxSubsteps=U,interval=U,maxSpeed=F,work=U,channels=U,
             sourceFound=B,flowM3s=F,sourcePosition=V,sourceVelocity=V,sourceActive=B,drain=B,
             sourceRequested=F,sourceAdmitted=F,sourceRemoved=F,sourceOverflow=F,
             density=F,viscosity=F,extinction=F,provider=U,stamp=U,wind=V,
             openFaces=U,surfaceOwner=U,buoyancyOwner=U,frameVelocity=V,cached=B,cacheTick=U),
      'profile':query(fields(region=region),**head,activeCells=U,solidCells=U,particleCount=U,reseeded=U,
             rejected=U,substeps=U,clipped=U,saturated=U,residual=F,divergence=F,maxVelocity=F,
             work=U,steps=U,stateBytes=U,channelBytes=U,fieldBytes=U,lightBytes=U,missingBody=U,unavailable=U),
      'contact':query(slot,found=B,id=U,tick=U,fraction=F,displaced=F,area=F,active=B,event=U,
                     eventTick=U,enters=U,exits=U,samples=U),
      'visibility':query(fields(region=region,start=point,end=point,steps=arg(U,16,1,32)),180000,
                         found=B,tick=U,available=B,transmittance=F,opticalDepth=F,samples=U),
      'flux':query(fields(region=region,center=point,axis=arg(V,[1,0,0],-1,1),extent=ext),150000,
                   found=B,tick=U,available=B,rate=F,area=F,samples=U),
      'slice':query(fields(region=region,start=arg(U,0),particles=B),100000,**head,count=U,next=U,more=B,
                    values=arg(W,count=16),detail=arg(W,count=16))}
    return dict(systems=['postPhysics'],stateBytes=STATE,channels={'field':dict(maxBytes=CHANNEL),'lamps':dict(maxBytes=128),
                          'detail':dict(maxBytes=2*80*16),'ground':dict(maxBytes=2*1024*4)},
                lights=dict(version=1,channel='lamps',capacity=2),methods=methods)

def build(p,*,cpu=False,write=True):
    gpu=None
    grants=set(CPU)
    if not cpu:
        from render import graph
        gpu=guestbuild.graph(graph())
        grants|=GPU
    # Derive public tool inputs from this package's actual graph and ABI.
    # Capture the graph before guestbuild converts inline programs to files.
    if write:
        sim=schema()
        methods=('create','material','emitter','drain','field','watch','collider','radiator','detail','nozzle')
        derived={'fields':{name:sim['methods'][name]['params'] for name in methods},
                 'resources':dict(gpu=gpu['budget'] if gpu else None,passes=len(gpu['passes']) if gpu else 0,
                    stateBytes=sim['stateBytes'],channelBytes=sum(c['maxBytes'] for c in sim['channels'].values()),
                    fieldBytes=sim['channels']['field']['maxBytes'],
                    lightBytes=sim['channels']['lamps']['maxBytes'],lightCapacity=sim['lights']['capacity'])}
        for key,values in derived.items():
            (ROOT/'cook'/(key+'.json')).write_text(json.dumps(values,indent=2,sort_keys=True)+'\n')
    files=[]
    for folder in ['tests','examples','shaders','templates']:
        for f in (ROOT/folder).rglob('*'):
            if f.is_file() and f.suffix in {'.md','.psy','.jsx','.css','.mjs','.wgsl','.json','.py'}:
                files.append(f.relative_to(ROOT).as_posix())
    for name in ['build.py','incandescence.py','render.py','fluids.d.ts','METHODS.md','DETAIL.md']:
        if (ROOT/name).is_file():files.append(name)
    return guestbuild.package(p,ROOT, license_id="MIT", name='fluids',version='0.4.0',title='Fluids',
        description='Local grid gas, shallow water and FLIP liquid with deterministic queries, plus optional detailed GPU fire, smoke, water and mud.',
        features=['fluids.gas2d','fluids.gas3d','fluids.shallow','fluids.flip2d','fluids.flip3d',
                  'fluids.thermal','fluids.visibility','fluids.contacts','fluids.transfer','fluids.detail'],
        simulation=schema(),grants=grants,providers=("lights.write",),limits=LIMITS,gpu=gpu,files=sorted(files),write_files=write)

def install(p,cpu=False):
    allow={'fluids':sorted(CPU if cpu else CPU|GPU)}
    args=dict(path=str(ROOT),base=p.base,allow=allow)
    assert p.call('plugin.package.install',path=str(ROOT),base=p.base,dryRun=True)['details']['required']==allow
    return p.call('plugin.package.install',**args,requestKey='install')['revision']

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cpu',action='store_true')
    parser.add_argument('--types',action='store_true')
    parser.add_argument('--check-types',action='store_true')
    opts=parser.parse_args()
    with guestbuild.sandbox() as project:
        build(project,cpu=opts.cpu)
        if opts.types or opts.check_types:
            install(project,opts.cpu)
            sdk=project.call('plugin.inspect',id='fluids',sdk='typescript')['host']['simulation']
            api=sdk['files']['extensions.d.ts']
            if opts.types:(ROOT/'fluids.d.ts').write_text(api)
            if (ROOT/'fluids.d.ts').read_text()!=api:raise SystemExit('Run build.py --types to refresh installed declarations')
            print('Verified installed TypeScript '+guestbuild.sha(api.encode()))
    if opts.types:
        with guestbuild.sandbox() as project:
            build(project,cpu=opts.cpu)
