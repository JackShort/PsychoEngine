"""Confirm the emitted cue, independent of guest event prediction, at exactly 343 m."""
from pathlib import Path
import argparse,os,json,math,hashlib
from browser import read,stage,install,observe,game,ROOT,PRESETS
from guestbuild import sandbox,write
def capture(p,revision,data,dim):
    label='reduced' if dim else 'regular'
    run,observations=observe(p,revision,label,[2,3,4,5,62,63,64],[(1,'shade')] if dim else [])
    states={x['tick']:x for x in observations}
    evt=states[5]['state']['peakStrike']
    assert evt['soundId']==states[4]['state']['strike']['soundId']
    print(label,'at strike',states[4]['state']['strike']['flash'],'peak',evt['flash'],flush=True)
    assert evt['tick']==3 and evt['thunderTick']==63
    gain=.08 if dim else 1
    assert math.isclose(evt['flash'],gain*.8,abs_tol=1e-5)
    assert states[62]['state']['storm']['thunder']['played']==0
    assert states[63]['state']['storm']['thunder']['played']==1
    assert not states[64]['state']['storm']['thunder']['late']
    previous=64
    rows=[]
    for i,tick in enumerate((64,62,63,64,3,64)):
        if i:
            result=p.call('run.seek',run=run,expectedTick=previous,tick=tick,requestKey=label+'/revisit/'+str(i))
            assert result['digest']==states[tick]['digest']
        state=p.call('play.inspect',run=run)['state']
        assert state==states[tick]['state']
        previous=tick
        if tick<62:continue
        snd=p.call('audio.render',run=run,fromTick=61,requestKey=label+'/sound/'+str(i))
        mix=snd['report']
        assert mix['clipped']==mix['dropped']==0
        assert mix['scheduled']==int(tick>=63) and mix['rate']==48000
        if tick>=63:
            assert len(mix['voices'])==1 and mix['voices'][0]['id']=='thunder-'+str(evt['soundId'])+'-3'
            assert mix['voices'][0]['start']==1600 and mix['firstSignal']==1601 and mix['peak']>0
        rows.append(dict(tick=tick,state=states[tick]['digest'],mix=mix,
                   cue=state['storm']['thunder'],pcmBytes=snd['artifact']['bytes']))
    assert rows[0]==rows[3]==rows[4]
    return dict(gain=gain,event=evt,seek=[64,62,63,64,3,64],observations=rows)
def main():
    data=read(PRESETS/'harbour.json')
    eye=[17,10,31];point=[360,10,31]
    assert math.dist(eye,point)==data['audio']['speed']==343
    data['audio']['code']=4
    data['strikes']=[dict(issue=2,startTick=3,id=17,point=point,seed=9,height=80,intensity=.8,attack=1,decay=8)]
    parser=argparse.ArgumentParser()
    parser.add_argument('report',type=Path)
    args=parser.parse_args()
    with sandbox() as p:
        archive=p.call('plugin.package.inspect',path=str(ROOT))['release']['sha256']
        rev=stage(p,data)
        g=game(data,True).replace('if(weather.strike)s.strike=weather.strike','''if(weather.strike)s.strike=weather.strike
 if(t===5)s.peakStrike=f.extension("atmosphere").methods.events({from:3,to:3})''')
        rev=p.call('scene.patch',base=install(p,rev),requestKey='read-peak',
                   ops=[dict(op='script.set',id='game',source=g)])['revision']
        runs=[capture(p,rev,data,dim) for dim in (False,True)]
        assert all(a['mix']==b['mix'] for a,b in zip(*[x['observations'] for x in runs]))
        assert all(runs[0]['event'][k]==runs[1]['event'][k] for k in ('tick','point','flashId','soundId','branchId','thunderTick'))
        result=dict(archive=archive,sdk=os.environ.get('PIN','unavailable'),revision=rev,preset=data,
                    gameplay=hashlib.sha256(g.encode()).hexdigest(),eye=eye,point=point,meters=343,
                    sequences=runs,scope='Native game sensor and 48 kHz graph mix. The first nonzero sample follows the trigger by one sample.')
        write(args.report,result)
        print('Confirmed',result['revision'],[x['event']['flash'] for x in runs],runs[0]['observations'][0]['mix']['digest'])
if __name__=='__main__':main()
