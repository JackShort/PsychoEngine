"""Measure the private release player with controlled changes to animation.

All 200 people and 40 mounts remain in each scene. A controller subject
without the guest's gaze layer still uses the default engine pose.
"""
import argparse,json,time
from pathlib import Path
from api import *
import proof,roster

MODES=('core','pinned','focus','all','instrumented')

def stage(p,mode):
    placements=roster.placements(p)
    if mode=='pinned':
        pins={r['asset']:r['sourceDigest'] for r in placements}
        for name,digest in pins.items():
            p.rev=p.call('plugin.animation.bind',base=p.rev,asset=name,meshId=digest,
                         requestKey='pin/'+name)['revision']
    if mode in ('focus','all','instrumented'):
        selection=None
        if mode=='focus':
            mounted=[v for v in placements if v['kind']=='human' and v['partner']]
            pairs=[r for i,r in enumerate(mounted) if i%10==0]
            selection=[v for pair in pairs for v in (pair['entity'],pair['partner'])]
            walkers=[r['entity'] for r in placements if r['kind']=='human' and not r['partner']]
            selection+=walkers[::20]
            assert len(selection)==16
        roster.prepare(p,capture=mode=='instrumented',filter_ids=selection)
    job=p.call('build.create',revision=p.rev,requestKey='cook')['id']
    while True:
        response=p.call('job.wait',job=job,timeoutMs=240000)
        if response['state'] not in ('pending','queued','running'):break
    assert response['state']=='succeeded',response.get('error')
    sealed=response['build']
    p.call('build.verify',build=sealed)
    initial=p.call('run.start',build=sealed,seat=255,requestKey='preflight')['run']
    n=0
    try:
        record=p.call('run.step',run=initial,expectedTick=0,ticks=8,requestKey='pose')
        n=record['tick'];assert n==8,record.get('error')
        count=0
        if mode in ('focus','all','instrumented'):
            view=p.call('play.inspect',run=initial)
            count=view['jointControls']['count']
            assert count==(16 if mode=='focus' else 240)
        roster_info=p.call('battle.roster',run=initial,links=True)
        assert roster_info['people']==200 and roster_info['riderMountLinks']==40
        save(p,'release',dict(build=sealed,controls=count,roster=roster_info['identityDigest'],
             digest=record['digest'],mode=mode,pin=proof.pin()['sha256']))
    finally:p.call('run.stop',run=initial,expectedTick=n,requestKey='end')

def native(p):
    case=roster.data(p,'release')
    key='profile/'+str(time.time_ns())
    run=p.call('run.start',build=case['build'],seat=255,requestKey=key)['run']
    cursor=0
    try:
        result=p.call('run.step',run=run,expectedTick=0,ticks=12,requestKey=key+'/start')
        cursor=result['tick'];assert cursor==12,result.get('error')
        summary=p.call('run.profile',run=run,center=6,radius=6)
        save(p,'native',summary)
        print(case['mode'],'native p50 ms',
              {k:round(v['p50'],4) for k,v in summary['metrics'].items() if k.startswith('cpu.')},flush=True)
    finally:p.call('run.stop',run=run,expectedTick=cursor,requestKey=key+'/stop')

def measure(p,view):
    case=roster.data(p,'release')
    result=p.call('profile.measure',build=case['build'],profile=view,seconds=8,warm=True,
                  requestKey='measure/'+view+'/'+str(time.time_ns()))
    save(p,'profile-'+view,result)
    print(case['mode'],view,case['controls'],result['verdict'],
          {k:result['metrics'].get(k) for k in ('frames','ticks','p95','gpu','vm','simulation')},flush=True)

def status(base,groups):
    # Numeric summary only. The private route and all images stay in the job.
    out={};expected=None;pin=None
    for name in groups:
        path=base/name
        config=json.loads((path/'release.json').read_text())
        if expected is None:
            pin=config['pin'];expected=config['roster']
        assert config['roster']==expected and config['pin']==pin
        item=dict(controls=config['controls'],profiles={})
        if (path/'native.json').exists():
            native_profile=json.loads((path/'native.json').read_text())
            assert native_profile['build']==config['build']
            item['native']={key:{n:row[n] for n in ('count','p50','p95')}
                for key,row in native_profile['metrics'].items() if key.startswith('cpu.')}
        for profile in ('standard','compact'):
            target=path/('profile-'+profile+'.json')
            if not target.exists():continue
            observed=json.loads(target.read_text())
            assert observed['build']==config['build']
            item['profiles'][profile]=dict(verdict=observed['verdict'],
               metrics={k:observed['metrics'].get(k) for k in ('frames','ticks','p50','p95','p99','simulation','gpu','vm','rate')})
        out[name]=item
    return dict(pin=pin,variants=out)

if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('out',type=Path)
    cli.add_argument('--project',type=Path)
    cli.add_argument('--manifest',type=Path)
    cli.add_argument('--groups',choices=MODES,nargs='+',default=list(MODES))
    cli.add_argument('--existing',action='store_true')
    cli.add_argument('--native',action='store_true')
    cli.add_argument('--summary',action='store_true')
    cli.add_argument('--measure',choices=['standard','compact'],nargs='+')
    args=cli.parse_args()
    if args.summary:
        print(json.dumps(status(args.out,args.groups),indent=2,allow_nan=False));sys.exit(0)
    if not args.existing and not (args.project and args.manifest):cli.error('Supply project and manifest')
    for group in args.groups:
        folder=args.out.resolve()/group
        if args.existing:p=reopen(folder,'game')
        else:
            p=roster.source_copy(args.project.resolve(),folder,json.loads(args.manifest.read_text()))
            stage(p,group)
        if args.native:native(p)
        for view in (args.measure or []):measure(p,view)
