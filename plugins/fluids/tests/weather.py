"""Use sampled Atmosphere gusts, divert exactly one second of rainfall, then retain the tank."""
from lab import *
import argparse
def proof():
    source=(EX/'catchment.game.psy').read_text()
    with guestbuild.sandbox() as p:
        rev=open_package(p)
        package=ROOT.parent/'atmosphere'
        grants=read(package/'plugin.json')['permissions']
        assert sorted(grants)==sorted(read(ROOT.parents[1]/'permissions.json')['atmosphere'])
        rev=p.call('plugin.package.install',path=str(package),base=rev,allow={'atmosphere':grants},requestKey='atm')['revision']
        ops=[dict(op='game.set',field='play.sdk',value={'version':1}),
            dict(op='game.set',field='play.state',value={'divert':True}),
            dict(op='game.set',field='environment.vegetation',value=0),
            dict(op='script.set',id='game',source=source)]
        rev=p.call('scene.patch',base=rev,ops=ops,requestKey='hand')['revision']
        r=run(p,rev)
        t=0
        rows=[]
        for tick in (5,35,61,83,100,121,181):
            s,d=advance(p,r,t,tick,'couple')
            t=tick
            rows.append(s)
            print(tick,s['flow'],s['tank']['admitted'],s['offered']['gust'])
            assert not s.get('stale') and s['maximumDelta']<1e-5,s
            expected=max(0,min(60,tick-61))*.015/60
            assert abs(s['tank']['admitted']-expected)<1e-6 and abs(s['tank']['contained']-expected)<1e-6,s
        assert s['paired']==179
        assert rows[2]['flow'][0]>.5 and rows[-1]['flow'][0]<-.5
        assert len(set(x['offered']['gust'][0]for x in rows))>=5
        return dict(package=release(),weather=digest(package/'plugin.json'),states=rows,
            digest=d,source=source,catchmentSquareMetres=900,rainLimitMillimetresHour=80)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('report',type=Path)
    save(p.parse_args().report,proof())
