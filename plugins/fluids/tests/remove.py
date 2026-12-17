"""Verify the base water, weather and particle paths after uninstalling Fluids."""
from lab import *
import argparse,subprocess

def probe(p,rev):
    particles=p.call('particles.inspect',revision=rev,seconds=4)
    water=p.call('water.sample',revision=rev,tick=120,points=[[2.2,0,-.2]])
    air=p.call('sky.inspect',revision=rev,seconds=2,directions=[[0,1,0]])
    assert particles['active']==256 and particles['drops']==272
    return dict(emitters=particles['active'],drops=particles['drops'],water=water,sky=air)

def clean(d):
    p=fresh(d)
    source=with_libraries(SDK/'tests/fixtures/particles.psy')
    config=dict(gameplay="""return {step(f){
       f.state.ticks=f.tick
       f.state.water=f.hits.pond||null
       return {state:f.state,weather:{rain:.32,wind:1.42},
              queries:{pond:{type:"water",point:[2.2,-.21,-.2]}}}
    }}""")
    rev=p.call('script.run',source=source,input=config,requestKey='fixture')['result']['revision']
    before=probe(p,rev)
    p.base=rev
    installed=open_package(p)
    active=p.call('plugin.inspect')['plugins']
    assert [r['id'] for r in active]==['fluids']
    removed=p.call('plugin.package.remove',base=installed,id='fluids',requestKey='remove')['revision']
    absent=p.call('plugin.inspect')
    assert not absent['providers'] and not absent['plugins']
    after=probe(p,removed)
    for k,v in before.items():
        if isinstance(v,dict):v.pop('revision',None);after[k].pop('revision',None)
    assert after==before,(str(before)[:280],str(after)[:280])
    r=run(p,removed)
    s,h=advance(p,r,0,162)
    assert s['water']['height']>-.05 and s['ticks']==162
    dist=p.export(removed)
    report=dict(plugin=release(),installed=installed,revision=removed,build=p.build,export=str(dist),
         fixture=after,digest=h,water=s['water'],owners=absent['providers'],plugins=absent['plugins'])
    save(d/'author.json',report)
    print('PASS restored core fixture',p.build,flush=True)
    return report

if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument('folder',type=Path)
    a.add_argument('--browser',action='store_true')
    a.add_argument('--existing',action='store_true')
    args=a.parse_args()
    folder=args.folder.resolve()
    if not args.existing:clean(folder)
    if args.browser:subprocess.run([SDK/'scripts/with-env','node',HERE/'remove.mjs',folder],check=True,timeout=240)
