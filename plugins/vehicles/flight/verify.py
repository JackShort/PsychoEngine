"""Exercise the installed Vehicles assembly on a public blank project."""
from pathlib import Path
import argparse, base64, json, math, os, subprocess, sys
HERE=Path(__file__).resolve().parent
ROOT=HERE.parent
SDK=Path(os.environ['ENGINE_HOME'])
sys.path.insert(0,str(ROOT))
sys.path.insert(0,str(SDK/'scripts'))
from build import guestbuild, install
from author import with_libraries, engine_record

def resolve(p,preset='aircraft',**patch):
    d=ROOT/'recipes'
    data=dict(schema=json.loads((d/'schema.json').read_text()),
              presets={preset:json.loads((d/(preset+'.json')).read_text())},
              recipe=dict(preset=preset,**patch))
    src=(d/'author.psy').read_text()+'\n'+(d/'resolve.psy').read_text()
    result=p.call('script.run',source=src,input=data,requestKey='resolve/'+preset)['result']
    assert result['ok'],result
    return result

def launch(folder,preset='aircraft'):
    folder.mkdir(parents=True)
    sdk_hash=guestbuild.sha((SDK/'sdk.json').read_bytes())
    if os.environ.get('PIN'):
        assert sdk_hash==os.environ['PIN'],sdk_hash
    p=guestbuild.Project(folder)
    install(p)
    plane=resolve(p,preset)
    if preset=='aircraft':
        config=dict(aircraft=plane,gameplay=(HERE/'controller.psy').read_text(),modules={})
        program='\n'.join((HERE/name).read_text()for name in ('model.psy','airfield.psy','valley.psy'))+'\n'+with_libraries(HERE/'author.psy')
        ui_name='game'
    else:
        config=dict(preset=preset,assembly=plane,gameplay=(HERE/'docks.game.psy').read_text(),modules={})
        program=(HERE/'hangar.psy').read_text()+'\n'+with_libraries(HERE/'docks.psy')
        ui_name='docks'
    program=(HERE/'assemble.psy').read_text()+'\n'+program
    r=p.call('script.run',source=program,input=config,requestKey='field')['result']
    ui=dict(version=1,initial=dict(saved=False),fonts=dict(numbers='builtin:mono'),
            hotKeys=dict(Escape='back',Back='back'),jsx=with_libraries(HERE/(ui_name+'.jsx')),css=with_libraries(HERE/'game.css'))
    rev=p.call('ui.set',base=r['revision'],source=ui,requestKey='instruments')['revision']
    p.call('workspace.sync',base=rev,requestKey='sync')
    dist=p.export(rev)
    authored=json.loads((p.root/'game.json').read_text())
    package=authored['play']['plugins']['vehicles']
    a=dict(build=p.build,sdkSha256=sdk_hash,preset=preset,plugin=authored['packageLock']['vehicles'],
           wasmSha256=guestbuild.sha(base64.b64decode(package['wasm'])),revision=rev,project=str(p.root),session=p.session,export=str(dist),
           runtime=engine_record(p.binary,dist,program,config,ui),assembly=plane['revision'])
    guestbuild.write(folder/'author.json',a)
    guestbuild.write(folder/'resolved.json',plane)
    print('exported',p.build,flush=True)
    return p,a

def wing_sweep(p,assembly):
    """Freeze one authored wing at constant speed relative to a crosswind."""
    foil=assembly['components']['Parts']
    wing=assembly['bindings']['wingLeft']
    i=wing['index']
    area,stall,_,incidence=foil['tuning'][i]
    lift,drag=foil['lift'][i],foil['drag'][i]
    induced=foil['extra'][i][2]
    # Rotate the incoming flow. Keep density, airspeed, incidence, curves
    # and area fixed. The test uses the actual left-wing recipe unmodified.
    v=32.
    pressure_area=.5*1.225*v*v*area
    samples=[]
    near=[-.54,-.30,-stall-.001,-stall+.001,-.12,0,.1,stall-.001,stall,stall+.001,
          2*stall,.75,1.2,1.54]
    for request in near:
        slope=request-incidence
        thrust=[4,-v*math.sin(slope),-2-v*math.cos(slope)]
        props={k:[foil[k][i]]*12 for k in ('tuning','extra','lift','drag','axes','up')}
        props.update(count=1,ids=[wing['id']]+[0]*11,kind=[2]+[0]*11,wind=[4,0,-2])
        actor=dict(id='testWing',at=[0,300,0],body=dict(mass=1000,gravityScale=0,velocity=thrust,
            shape=dict(type='box',halfExtents=[1,.3,1.4]),angularDamping=0,linearDamping=0,canSleep=False),
            components=dict(Vehicle=dict(count=0,aero=[0,0]),Parts=props))
        case=dict(ticks=2,entities=[actor],terrain=dict(form='void',water='dry'),calls=[
            dict(tick=2,method='part',args=dict(target='testWing',id=wing['id']))])
        result=p.call('plugin.run',id='vehicles',case=case)['report']
        a=result['methods'][0]['result']
        assert a['active'] and a['available'] and a['tick']==1 and a['provider']==1
        assert math.isclose(a['speed'],v,abs_tol=1e-4) and abs(a['attack']-request)<3e-5
        if abs(abs(request)-stall)>1e-5:
            assert a['stall']==(abs(request)>stall)
        def interpolate(curve):
            for j,maximum in enumerate([stall,2*stall,math.pi/2]):
                if abs(request)<=maximum:
                    minimum=[0,stall,2*stall][j]
                    weight=(abs(request)-minimum)/(maximum-minimum)
                    return curve[j]+weight*(curve[j+1]-curve[j])
        expected_lift=math.copysign(interpolate(lift),request)
        expected_drag=interpolate(drag)+induced*expected_lift**2
        x,y,z=a['force']
        cl=(math.cos(slope)*y-math.sin(slope)*z)/pressure_area
        cd=(math.sin(slope)*y+math.cos(slope)*z)/pressure_area
        assert abs(x)<.0001 and cd>0 and abs(cl-expected_lift)<1e-4 and abs(cd-expected_drag)<1e-4
        samples.append(dict(requestedRad=request,measuredRad=a['attack'],stall=a['stall'],
            measuredCL=cl,expectedCL=expected_lift,measuredCD=cd,expectedCD=expected_drag,forceN=a['force']))
    assert samples[8]['measuredCL']>samples[10]['measuredCL']>samples[-1]['measuredCL']
    summary=dict(airspeedMps=v,density=1.225,area=area,stallRad=stall,incidenceRad=incidence,
        lift=lift,drag=drag,induced=induced,maxCLError=max(abs(r['measuredCL']-r['expectedCL'])for r in samples),
        maxCDError=max(abs(r['measuredCD']-r['expectedCD'])for r in samples),samples=samples)
    guestbuild.write(p.temp/'sweep.json',summary)
    print('Lift sweep',len(samples),'angles, largest CL/CD error',summary['maxCLError'],summary['maxCDError'],flush=True)
    return summary

def fly(p,a):
    run=p.call('run.start',revision=a['revision'],seat=0,requestKey='flight-test')['run']
    entries=[]
    t=0
    for stop in (580,1040,1520,2090,2650,3060,3330,3410):
        r=p.call('run.step',run=run,expectedTick=t,ticks=stop-t,requestKey='segment'+str(stop))
        assert r['tick']==stop,r.get('error',r)
        t=stop
        world=p.call('play.inspect',run=run)
        s=world['state']
        assert not s.get('rejected'),s
        entries.append(dict(tick=t,digest=r['digest'],state=s))
        print(t,s['phase'],'speed',round(s['groundSpeed'],2),'height',round(s['h'],2),
              'bank',round(math.degrees(s['bank']),2),'contacts',s['contacts'],flush=True)
        if t==1520:
            snapshot=p.call('run.snapshot',run=run,expectedTick=t,requestKey='at-bank')['snapshot']
    assert entries[0]['state']['contacts']==4 and not entries[1]['state']['contacts']
    assert abs(entries[1]['state']['bank'])>.15 and entries[2]['state']['windAtWing'][0]==5
    assert entries[2]['state']['h']>25 and 0<s['liftOff']<s['airborne']<s['touchdown']
    assert s['contacts']==4 and s['groundSpeed']<.1 and -1.8<s['sink']<0
    recording=p.call('run.recording',run=run)['recording']
    guestbuild.write(p.temp/'recording.json',recording)
    guestbuild.write(p.temp/'samples.json',entries)
    p.call('run.seek',run=run,expectedTick=t,tick=1520,requestKey='seek-bank')
    same=p.call('run.seek',run=run,expectedTick=1520,tick=t,requestKey='seek-final')
    assert same['digest']==entries[-1]['digest']
    p.call('run.restore',run=run,snapshot=snapshot,expectedTick=t,requestKey='restore-bank')
    new=p.call('run.step',run=run,expectedTick=1520,ticks=570,requestKey='second-descent')
    assert new['digest']==entries[3]['digest']
    compare_trace(p,a,recording,entries,same,new)
    subprocess.run(['node',HERE/'contacts.mjs',p.temp],env=p.env,timeout=260,check=True)

def compare_trace(p,a,recording,entries,same,new):
    base=next(Path(a['export']).rglob('world.json')).parent
    env=dict(p.env,TRACE=str(SDK/'target/debug/examples/trace'),CLIENT=str(base))
    compare=subprocess.run(['node',SDK/'tests/plugins/trace.mjs',base,p.temp/'recording.json'],
        env=env,text=True,capture_output=True,timeout=360)
    assert compare.returncode==0 and entries[-1]['digest']in compare.stdout,(compare.stdout,compare.stderr[-1500:])
    print(compare.stdout.strip(),flush=True)
    guestbuild.write(p.temp/'parity.json',dict(recording=recording['digest'],native=entries[-1]['digest'],
        trace=compare.stdout.strip(),seek= same['digest'],restore=new['digest'],body=a['assembly']))

def browser(folder):
    report=json.loads((folder/'author.json').read_text())
    key=report.get('preset','aircraft')
    frames=folder/'full'
    env=dict(os.environ,REPORT=str(folder),FRAMES=str(frames),PRESET=key)
    script=HERE/('play.mjs' if key=='aircraft' else 'docks.mjs')
    subprocess.run([SDK/'scripts/with-env','node',script],env=env,check=True,timeout=300)
    if (folder/'parity.json').exists() and not os.environ.get('QUICK'):
        from instruments import correlate
        correlate(folder,key)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path,help='Fresh output directory for a private project and its evidence')
    parser.add_argument('--preset',default='aircraft',choices=['aircraft','hovercraft','spacecraft'])
    parser.add_argument('--browser',action='store_true',help='After the numerical tests, run the exported WebGPU game')
    parser.add_argument('--browser-only',action='store_true',help='Exercise an existing export')
    parser.add_argument('--export-only',action='store_true',help='Export without running numerical tests')
    args=parser.parse_args()
    folder=args.folder.resolve()
    if not args.browser_only:
        p,report=launch(folder,args.preset)
        if not args.export_only:
            if args.preset=='aircraft':
                wing_sweep(p,json.loads((folder/'resolved.json').read_text()))
                fly(p,report)
            else:
                from docktest import trials
                trials(p,report,compare_trace)
    if args.browser or args.browser_only:
        browser(folder)
