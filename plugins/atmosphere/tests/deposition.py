"""Measure committed receiver values, scripted sinks, aligned and remote gauges, and rewind."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
from browser import read,stage,install,game,PRESETS,ROOT
from guestbuild import sandbox,write

KEYS=['wetness','standing','snowCover']
SITES={'on':[0,2,0],'remote':[12,2,0],'offshore':[400,2,0]}

def setup(site):
    data=read(PRESETS/'harbour.json')
    data['point']=SITES[site]
    data['open'].update(id=1 if site=='remote' else 4,wetness=.56,standing=.27,snowCover=.49)
    data['strikes']=[]
    data['region'].update(center=[0,40,0],rain=.84,snow=.33,hail=.21,wind=[1,0,-1],gust=[0,0,0])
    data['rates'].update(rain=.6,ponding=.22,snow=.3,drying=0,runoff=0,melt=0)
    def cut(section,t,**fields):
        return dict(section=section,start=t,ticks=0,ease='cut',fields=fields)
    data['tracks']=[cut('region',4,rain=0,snow=0,hail=0),cut('rates',7,drying=3.6),
                    cut('rates',10,drying=0,runoff=2.4),cut('rates',13,runoff=0,melt=3.6),
                    cut('rates',16,drying=100,runoff=100,melt=100)]
    return data

def exercise(site,p,base):
    data=setup(site)
    src=game(data,True)
    inject='''if(t===1)weatherCheck(weatherData)
 const ar=f.extension("atmosphere").methods
 s.deck=ar.sample({point:weatherData.open.center})
 s.stored=ar.surface({id:weatherData.open.id})
 if(t===5)ar.setSurface("coverShift",{id:2,mask:1,center:[0,4.35,0]})
 if(t===8)ar.setSurface("coverReturn",{id:2,mask:1,center:[12,4.35,0]})
 '''
    assert src.count('const open=weatherData.name')==1
    src=src.replace('const open=weatherData.name',inject+'const open=weatherData.name')
    rev=p.call('scene.patch',base=base,requestKey='route/'+site,ops=[dict(op='script.set',id='game',source=src)])['revision']
    run=p.call('run.start',revision=rev,seat=0,requestKey='play/'+site)['run']
    rows=[]
    reference=[data['open'][k] for k in KEYS]
    for tick in range(1,19):
        frame=p.call('run.step',run=run,expectedTick=tick-1,ticks=1,requestKey='tick/'+site+'/'+str(tick))
        assert frame['tick']==tick,frame.get('failure')
        state=p.call('play.inspect',run=run)['state']
        deck=state['deck']
        assert not state['storm']['rejected']
        before=list(reference)
        if tick>=2:
            assert deck['tick']==tick-1 and state['stored']['found']
            assert deck['sheltered']==(6<=tick<=8)
            rain,snow=deck['rain'],deck['snow']
            assert abs(rain-(.84 if tick<=4 else 0))<.0001
            assert abs(snow-(.33 if tick<=4 else 0))<.0001
            rates=dict(data['rates'])
            for c in data['tracks']:
                if c['section']=='rates' and c['start']<=tick:rates.update(c['fields'])
            change=[rain*rates['rain']-rates['drying'],rain*rates['ponding']-rates['runoff'],snow*rates['snow']-rates['melt']]
            reference=[min(1,max(0,x+y/60)) for x,y in zip(reference,change)]
        shown=[state['storm'][k] for k in KEYS]
        actual=[state['stored'][k] for k in KEYS]
        mask=[deck[k] for k in KEYS]
        # When a higher-ID shelter covers this point, its mask takes precedence.
        # The original surface can still be queried directly by its ID.
        hidden=site=='remote' and deck['sheltered']
        assert mask==([0,0,0] if hidden else actual)
        rows.append(dict(tick=tick,digest=frame['digest'],shelter=deck['sheltered'],rain=deck['rain'],snow=deck['snow'],
                  probe=[state['reading'][k] for k in ('rain','snow','sheltered')],expected=reference,committed=actual,
                  state=shown,mask=mask,readError=max(abs(x-y) for x,y in zip(before,actual)) if tick>=2 else 0,
                  writeError=max(abs(x-y) for x,y in zip(shown,reference))))
    previous=18
    for j,t in enumerate([2,8,18]):
        target=p.call('run.seek',run=run,tick=t,expectedTick=previous,requestKey='seek/'+site+'/'+str(j))
        assert target['digest']==rows[t-1]['digest']
        previous=t
    peak=max(max(x['readError'],x['writeError']) for x in rows)
    print(site,'start',rows[1]['committed'],'next',rows[1]['state'],'peak error',peak,flush=True)
    return rev,dict(revision=rev,preset=data,gameplay=hashlib.sha256(src.encode()).hexdigest(),rows=rows,peak=peak)

def run():
    p=argparse.ArgumentParser()
    p.add_argument('report',type=Path)
    args=p.parse_args()
    release=read(ROOT/'plugin.json')
    out=dict(version=release['version'],manifest=hashlib.sha256((ROOT/'plugin.json').read_bytes()).hexdigest(),
             sdk=os.environ.get('PIN','unavailable'),keys=KEYS,scenarios={})
    with sandbox() as p:
        base=install(p,stage(p,setup('on')))
        lock=p.call('plugin.package.inspect',path=str(ROOT))['release']
        out['archive']=lock['sha256']
        for site in SITES:
            base,rec=exercise(site,p,base)
            out['scenarios'][site]=rec
            write(args.report,out)
    assert all(r['peak']<.0001 for r in out['scenarios'].values())
    assert len({json.dumps([r['state'] for r in s['rows']]) for s in out['scenarios'].values()})==1

if __name__=='__main__':run()
