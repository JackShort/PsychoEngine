"""Reproducible controls for the browser cost of independent pose clocks.

The five controls use the same meshes and camera as the fully queried route.
The stationary controls separate baseline playback from active movement. The
moving variants preserve the roster and placements. Some share matching
and phase clocks, and the kinematic variant quantizes visible playback rates.
"""
from api import *
import argparse,subprocess
import fleet

MODES=('core','hooks','active','cohort','palette','kinematic')
def prepare(p,mode):
    fleet.stage(p,variant=mode)
    fleet.preflight(p)
    if mode in ('active','cohort','palette','kinematic'):
        fleet.capture(p)
    else:
        path=p.export(p.rev,'fleet')
        save(p,'fleet',dict(build=p.build,export=str(path)))
    return p.build

def native(p):
    data=json.loads((p.temp/'fleet.json').read_text())
    key='cost-'+str(time.time_ns())
    run=p.call('run.start',build=data['build'],requestKey=key)['run']
    t=0
    try:
        r=p.call('run.step',run=run,expectedTick=0,ticks=48,requestKey=key+'/advance')
        t=r['tick'];assert t==48,r.get('error')
        result=p.call('run.profile',run=run,center=24,radius=24)
        save(p,'native',result)
        print(p.temp.name,str(result.get('metrics'))[:175],flush=True)
        return result
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey=key+'/stop')
    
def profile(p,theme='standard',seconds=8):
    data=json.loads((p.temp/'fleet.json').read_text())
    result=p.call('profile.measure',requestKey=theme+'-'+str(time.time_ns()),
                  profile=theme,seconds=seconds,warm=True,build=data['build'])
    save(p,'profile-'+theme,result)
    print(theme,data['build'],result['verdict'],result['metrics'],flush=True)
    return result

if __name__=='__main__':
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument('out',type=Path)
    args.add_argument('--existing',action='store_true')
    args.add_argument('--groups',nargs='+',choices=MODES,default=list(MODES))
    args.add_argument('--seconds',type=int,default=8)
    config=args.parse_args()
    runs={name:(reopen if config.existing else session)(config.out/name) for name in config.groups}
    if not config.existing:
        for name,p in runs.items():prepare(p,name)
    subprocess.run(['node',ROOT/'tests/cost.mjs',*(p.temp for p in runs.values())],check=True)
    for name,p in runs.items():
        native(p)
        for theme in ['standard','compact']:
            profile(p,theme,config.seconds)

