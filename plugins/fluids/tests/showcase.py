"""Author, export and compare a template with its independently replayed player."""
import argparse,base64,subprocess
from lab import *

ROUTES={
    'fountain':[(5,'prime'),(108,'stream'),(108,'nozzle',1),(108,'basin',2),(600,'steady'),(601,'requested'),(602,'ack'),(666,'still')],
    'flood':[(2,'empty'),(350,'resident'),(600,'full'),(600,'inside',1),(600,'plan',2),(601,'requested'),(602,'ack'),(878,'draining'),(1240,'dry')],
    'fire':[(12,'ignition'),(68,'plume'),(102,'baffle'),(102,'inside',1),(102,'hearth',2),(146,'draft'),(201,'hot'),(378,'cool')],
    'volcano':[(10,'vent'),(54,'rush'),(171,'slope'),(171,'close',1),(171,'top',2),(302,'flow')],
    'campfire':[(30,'kindle'),(90,'flame'),(180,'steady'),(180,'close',1),(180,'side',2),(300,'late')],
    'blaze':[(40,'ignite'),(150,'spread'),(300,'rolling'),(300,'close',1),(300,'aerial',2),(420,'late')],
    'burst':[(20,'rupture'),(90,'jet'),(240,'flood'),(240,'close',1),(420,'rising'),(420,'side',2)],
    'mud':[(60,'slide'),(180,'around'),(300,'heap'),(300,'close',1),(480,'settled'),(480,'above',2)],
    'vortex':[(14,'source'),(74,'outbound'),(115,'prograde'),(115,'inclined',1),(115,'interior',2),(123,'polarity'),(194,'retrograde')]
}
# Scenes with a detailed GPU layer. tests/detail.mjs steps them tick by tick.
DETAILED=('campfire','blaze','burst','mud')
def launch(p,key,quick=False,definition=None):
    rev,program,config,ui=author(p,key,definition)
    p.call('workspace.sync',base=rev,requestKey='sync')
    dist=p.export(rev)
    manifest=read(p.root/'game.json')
    report=dict(**release(),name=key,build=p.build,project=str(p.root),session=p.session,export=str(dist),
        revision=rev,lock=manifest['packageLock']['fluids'],plan=config['plan'],views=config['cameras'],
        runtime=engine_record(p.binary,dist,program,config,ui))
    assert report['guest']==guestbuild.sha(base64.b64decode(manifest['play']['plugins']['fluids']['wasm']))
    route=ROUTES[key]
    if quick:route=[row for row in route if row[0]==route[2][0]]
    report['route']=route
    save(p.temp/'author.json',report)
    print(key,'build',p.build,flush=True)
    return report

def rehearse(p,report,quick=False):
    r=run(p,report['revision'])
    ticks=sorted(set(row[0]for row in report['route']))
    restore=ticks[len(ticks)//2]
    t=0
    samples=[]
    for stop in ticks:
        s,h=advance(p,r,t,stop)
        t=stop
        samples.append(dict(tick=t,digest=h,state=s))
        print(t,s['phase'],s['profile']['activeCells'],s['volume']['contained'],flush=True)
        if t==restore:snap=p.call('run.snapshot',run=r,expectedTick=t,requestKey='snap')['snapshot']
    recording=p.call('run.recording',run=r)['recording']
    save(p.temp/'recording.json',recording)
    save(p.temp/'samples.json',samples)
    if quick:return
    p.call('run.seek',run=r,expectedTick=t,tick=restore,requestKey='seek')
    same=p.call('run.seek',run=r,expectedTick=restore,tick=t,requestKey='replay')
    assert same['digest']==samples[-1]['digest']
    p.call('run.restore',run=r,snapshot=snap,expectedTick=t,requestKey='restore')
    s2,h2=advance(p,r,restore,t,"restored")
    assert h2==same['digest'] and s2==samples[-1]['state']
    base=next(Path(report['export']).rglob('world.json')).parent
    env=dict(p.env,TRACE=str(SDK/'target/debug/examples/trace'),CLIENT=str(base))
    test=subprocess.run(['node',SDK/'tests/plugins/trace.mjs',base,p.temp/'recording.json'],
            env=env,text=True,capture_output=True,timeout=360)
    assert test.returncode==0 and h2 in test.stdout,(test.stdout[-800:],test.stderr[-1200:])
    save(p.temp/'parity.json',dict(take=recording['digest'],native=h2,trace=test.stdout.strip(),seek=same['digest'],restore=h2))
    print(test.stdout.strip(),flush=True)

def browser(folder,quick=False):
    subprocess.run([SDK/'scripts/with-env','node',HERE/'browser.mjs',folder],
        env=dict(os.environ,QUICK=str(int(quick))),check=True,timeout=450)

if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument('folder',type=Path)
    a.add_argument('name',choices=sorted(ROUTES))
    a.add_argument('--quick',action='store_true')
    a.add_argument('--browser',action='store_true')
    a.add_argument('--existing',action='store_true')
    opt=a.parse_args()
    folder=opt.folder.resolve()
    if not opt.existing:
        p=fresh(folder)
        report=launch(p,opt.name,opt.quick)
        rehearse(p,report,opt.quick)
    if opt.browser:browser(folder,opt.quick)
