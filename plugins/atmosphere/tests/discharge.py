"""Verify optional local flash lighting and fixed-camera surface responses."""
from pathlib import Path
import argparse, json, os, shutil, subprocess
from browser import ROOT, TESTS, PRESETS, digest, read, write
from harbor import scene
from guestbuild import sandbox
from weather import Suite, cfg, m, digest_id, near

def native(s):
    p=s.p
    event=dict(id=73,seed=72,point=[1,5,-.5],listener=[344,5,-.5],
               lightLumens=180000,lightRadius=23,intensity=1,attack=0,decay=4)
    def run(gain):
        return s.call(cfg(flashGain=gain),m('strike',**event),
                m('events',2),m('budget',2),m('events',4),m('events',6),m('budget',6),replay=True)
    normal,reduced=run(1),run(.25)
    for a,b in zip(normal[2:],reduced[2:]):
        if 'flash' in a:
            assert all(a[k]==b[k] for k in ['id','tick','flashId','branchId','soundId','thunderTick'])
            assert a['thunderTick']==61
            near(a['emittedLumens'],4*b['emittedLumens'])
    assert [normal[i]['emittedLumens'] for i in [2,4,5]]==[180000,90000,0]
    assert [normal[i]['lightBytes'] for i in [3,6]]==[64,0]
    failures=s.call(cfg(),m('strike',id=13,point=[10000.5,4,1],lightLumens=1),
         m('strike',id=13,point=[10000.5,4,1]),m('events',2),failures=1,replay=True)
    assert failures[1]==dict(accepted=False,code=2,field=digest_id('point'),limit=10000)
    assert failures[2]['accepted'] and failures[3]['lightLumens']==failures[3]['emittedLumens']==0
    flash=s.call(cfg(),*[m('strike',2,id=i,attack=0,decay=2,lightLumens=200000,lightRadius=100,
                           point=[10000,-10000,0]) for i in range(8,0,-1)],
                 m('budget',3),m('events',3),m('budget',5),replay=True)
    assert [flash[i]['lightBytes'] for i in [-3,-1]]==[512,0] and flash[-2]['id']==1
    return dict(reference=normal,reduced=reduced,invalid=failures,limit=flash[-3:],fuel=max(s.fuels))

def game(p,release,allow):
    rev=p.base
    book=read(PRESETS/'harbour.json')
    boxes=[book[k] for k in ['open','shed','covered']]
    program='const coast='+json.dumps(boxes)+'\n'+(TESTS/'discharge.psy').read_text()
    ops=[op for op in scene('return {step(f){return {state:f.state}}}') if 'Light' not in op.get('components',{})]
    for i in range(0,len(ops),10):
        rev=p.call('scene.patch',base=rev,ops=ops[i:i+10],requestKey='quay'+str(i))['revision']
    add=p.call('plugin.package.install',base=rev,path=str(ROOT),sha256=release,
               allow=allow,requestKey='activate')
    assert add['details']['lock']['atmosphere']['sha256']==release
    rev=p.call('scene.patch',base=add['revision'],ops=[dict(op='script.set',id='game',source=program)],
               requestKey='script')['revision']
    run=p.call('run.start',revision=rev,seat=0,requestKey='play')['run']
    rows=[]
    for t in range(1,28):
        result=p.call('run.step',run=run,expectedTick=t-1,ticks=1,requestKey='tick'+str(t))
        assert result['tick']==t,result.get('failure')
        state=p.call('play.inspect',run=run)['state']
        assert state['failures']==0
        rows.append(dict(tick=t,state=state,digest=result['digest']))
        if t==6:
            snapshot=p.call('run.snapshot',run=run,expectedTick=t,requestKey='save')['snapshot']
    p.call('run.restore',run=run,expectedTick=27,snapshot=snapshot,requestKey='restore')
    replay=p.call('run.step',run=run,expectedTick=6,ticks=21,requestKey='again')
    assert replay['digest']==rows[-1]['digest']
    def delivered(t):
        return rows[t]['state']
    assert [delivered(t)['event']['emittedLumens'] for t in (5,6,7,9,11)]==[0,300,600,300,0]
    assert [delivered(t)['work']['lightBytes'] for t in range(19,27)]==[64,0,64,0,64,0,0,0]
    for t in (4,7,10):
        a,b=delivered(t)['open'],delivered(t)['covered']
        near([a[k] for k in ('rain','snow','hail','extinction')],[.87,.71,.85,.004])
        assert b['sheltered'] and not (b['rain'] or b['snow'] or b['hail'])
    for t,values in [(12,[.76,0,0]),(13,[.76,.71,0]),(14,[.76,.71,.83]),
                     (15,[0,.71,.83]),(16,[0,0,.83]),(17,[0,0,0])]:
        a=delivered(t)['open']
        assert not (a['rain'] or a['snow'] or a['hail'])
        near([a[k] for k in ('wetness','standing','snowCover')],values)
    return rev,rows

def study(folder):
    folder.mkdir(parents=True,exist_ok=False)
    with sandbox() as p:
        s=Suite(p)
        release=p.call('plugin.package.inspect',path=str(ROOT))['release']
        assert 'lights.write' in release['permissions']
        previous=[x for x in release['permissions'] if x!='lights.write']
        refused=p.call('plugin.package.install',path=str(ROOT),base=p.base,
             allow={'atmosphere':previous},requestKey='denied',reject='grant for atmosphere')
        assert p.call('session.attach')['revision']==p.base
        s.install()
        results=native(s)
        strike=dict(issue=1,id=35,point=[2,3,-4],lightLumens=42000,lightRadius=18)
        def compile_event(value, key, reject=None):
            return p.call('plugin.cook',id='atmosphere',sha256=release['sha256'],method='create',
                          args=dict(preset='harbour',patch=dict(strikes=[value])),requestKey=key,reject=reject)
        good=compile_event(strike,'lamp')
        data=p.call('artifact.read',id=good['files']['source']['id'])['data']
        assert data['strikes']==[strike]
        denied=compile_event(dict(strike,point=[10001,0,0]),'invalid','strikes.point')
        write(folder/'native.json',dict(tests=results,grant=refused['message'],valid=data['strikes'],
                                       denied=denied['message'],release=release['sha256']))
    with sandbox() as p:
        rev,rows=game(p,release['sha256'],s.allow)
        web=p.export(rev,'flash')
        verify=json.loads(subprocess.check_output([p.binary,'verify',web],env=p.env))
        assert verify['build']==p.build
        shutil.move(web,folder/p.build)
        write(folder/'route.json',dict(revision=rev,archive=release['sha256'],sdk=os.environ['PIN'],
              guest=digest(ROOT/'lib/atmosphere.wasm'),build=p.build,verification=verify,checkpoints=rows))
        print('flash',p.build,'native ticks',len(rows),'replay',rows[-1]['digest'])

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('dest',type=Path)
    study(parser.parse_args().dest.resolve())
