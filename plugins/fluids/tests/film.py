"""Render a detailed scene offline with fixed-tick history, out of order and as a subset."""
from lab import *
from cinema import Project
import argparse

def film(folder,first=48,later=96):
    a=read(folder/'author.json')
    take=read(folder/'recording.json')
    p=Project(folder,a)
    shot=dict(id='still',range=[0,later+2],speed=1,startTick=0,camera='game')
    source=dict(version=1,title='Detail',sensorMm=36,fps=[60,1],aspect=[16,9],shutter=120,shots=[shot])
    out={}
    def render(key,frames,**extra):
        opts=dict(build=a['build'],recording=take,sequence=source,frames=frames,width=640,height=360,**extra)
        r=p.call('film.preview',requestKey='film/'+key,**opts,temporal=1,spatial=1,samplingSeed=7,
                 contactSheet=dict(columns=len(frames),width=640,labels=['frame']))
        audit=p.call('film.replay',plan=r['plan'],limit=0)
        assert audit['valid']and audit['stateHash']==r['stateHash']
        out[key]=dict(sha256=p.image('film-'+key,r['artifact']),plan=r['plan'],frames=frames,
                      history=r.get('pluginHistory')or r.get('estimate',{}).get('pluginHistory'))
        print(key,frames,out[key]['sha256'][:12],flush=True)
        return out[key]['sha256']
    history=dict(pluginHistory='ticks')
    both=render('both',[first,later],**history)
    again=render('again',[first,later],**history)
    assert both==again,'The same film rendered twice differs'
    alone=render('alone',[later],**history)
    # Without history the detailed state starts over at the first drawn tick.
    render('fresh',[later])
    save(folder/'film.json',out)
    return alone

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    film(parser.parse_args().folder.resolve())
