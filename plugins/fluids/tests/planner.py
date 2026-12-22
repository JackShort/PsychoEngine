"""Compare both planners with the installed guest on every preset and on random detailed regions."""
from lab import *
import random,subprocess,argparse
REPO=ROOT.parents[1]

def tool(method,**args):
    r=subprocess.run(['node',REPO/'tools/cookcheck.mjs',ROOT,method,json.dumps(args,separators=(',',':'))],text=True,capture_output=True)
    if r.returncode:raise AssertionError(r.stderr[-1500:])
    return json.loads(r.stdout)

def near(a,b):
    if isinstance(a,list):return len(a)==len(b) and all(map(near,a,b))
    return abs(a-b)<=2e-6*max(1e-3,abs(b))

def region(rng):
    solver=rng.choice(['gas3d','shallow','flip3d'])
    size=[round(10**rng.uniform(-.3,1.6),3) for _ in range(3)]
    detail=dict(enabled=True)
    row=dict(id='tank',solver=solver,material='water',mode='visual',size=size,resolution=[4,1 if solver=='shallow' else 4,4],
             maxSpeed=.05,detail=detail)
    if solver=='flip3d':row['particles']=8
    room=size[0]*size[1]*size[2]
    if solver!='gas3d'and rng.random()<.7:detail['capacity']=round(room*rng.uniform(.02,1),4)
    if solver=='shallow'and rng.random()<.5:row['initialVolume']=round(room*rng.uniform(.05,.9),4)
    if rng.random()<.3:detail['share']=2
    return row

def compare(p,recipe,label):
    made=tool('compile',source=recipe,entities=['baffle'])
    mine=plan(p,recipe,label)
    assert mine['ok'],mine['issues']
    theirs=made['files']['plan']
    assert mine['calls']==theirs['calls'],label
    a,b=mine['allocation'].get('detail',[]),theirs['allocation'].get('detail',[])
    assert len(a)==len(b)
    calls=[dict(tick=1,**c) for c in theirs['calls']]
    calls+=[dict(tick=2,method='detailInfo',args=dict(region=x['region'])) for x in b]
    case=dict(ticks=2,seed=1,calls=calls)
    if theirs['requiredEntities']:return a
    rows=p.call('plugin.run',id='fluids',case=case)['report']['methods']
    info=[r['result'] for r in rows if r['method']=='detailInfo']
    for x,y,z in zip(a,b,info):
        assert z['enabled'],(label,z)
        for profile,prefix in (('standard',''),('compact','compact')):
            for key in ('cells','cellSize','particles','capacityM3'):
                real=z[prefix+key[0].upper()+key[1:] if prefix else key]
                want=[x[profile][key],y[profile][key]]
                assert all(near(w,real) for w in want),(label,profile,key,want,real,recipe['regions'][0])
    return a

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path,nargs='?')
    output=parser.parse_args().output
    found={}
    rng=random.Random(71)
    with guestbuild.sandbox() as p:
        open_package(p)
        presets=tool('describe')['report']['presets']
        for name in presets:
            rows=compare(p,recipe(name),name)
            if rows:found[name]=rows
        for i in range(40):compare(p,dict(schema=1,name='case',regions=[region(rng)]),'case%d'%i)
        # A source between cell centers is reported by both planners.
        miss=recipe('campfire')
        miss['regions'][0]['emitters'][0].update(center=[.2,.5,.2],half=[.05,.05,.05])
        assert 'covers no cell' in tool('validate',source=miss)['report']['warnings'][0]
        assert 'Covers no cell' in plan(p,miss,'miss')['warnings'][0]['message']
        for patch,where in [({'follow':-1},'follow'),({'share':3},'share'),({'glow':1},'glow'),({'enabled':1},'enabled')]:
            bad=recipe('campfire');bad['regions'][0]['detail'].update(patch)
            report=tool('validate',source=bad)['report']
            assert not report['ok']and where in report['issues'][0],report
            mine=plan(p,bad,'bad'+where)
            assert not mine['ok']and any(where in x['path'] for x in mine['issues']),mine['issues']
        if output:save(output,dict(presets=found,random=40))
        print('PASS planners match the guest for',len(presets),'presets and 40 random regions')
