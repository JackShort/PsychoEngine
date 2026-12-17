"""Ask the public renderer for same-camera poses, skin joint rows and a labelled sheet."""
from api import *
import base64

def evidence(p,tag,tick):
    proof=json.loads((p.temp/(tag+'.json')).read_text())
    token='compare-'+tag+'-'+str(time.time_ns())
    run=p.call('run.start',build=proof['build'],requestKey=token)['run'];stamp=0
    try:
        step=p.call('run.step',run=run,expectedTick=0,ticks=tick,requestKey=token+'/go')
        stamp=step['tick'];assert stamp==tick
        data=p.call('view.diagnose',build=proof['build'],run=run,entity='pilot',tick=tick,
            camera=dict(eye=[-1.55,1.98,4.63],target=[.12,1.45,0],fov=34),width=576,height=448,
            passes=['color','depth','ids'],overlays=['skeleton','joints'],
            requestKey=token+'/pose')
        assert data['verdict']=='pass' and all(data['unchanged'].values()),str(data)[:600]
        record=p.call('view.records',evidence=data['evidence'],table='joints',limit=64)
        save(p,'overlay-'+tag,dict(data=data,joints=record['rows']))
        assert p.call('run.inspect',run=run)['digest']==step['digest']
        return data['captures']
    finally:p.call('run.stop',run=run,expectedTick=stamp,requestKey=token+'/stop')

def comparison(p,tags):
    tiles=[]
    for tag in tags:
        capture=evidence(p,tag,45)
        for key,label in [('context-color','Beauty'),('context-skeleton','Joint pose')]:
            tiles.append(dict(artifact=capture[key],label=tag+' / '+label))
    sheet=p.call('view.sheet',tiles=tiles,columns=2,tileWidth=510,requestKey='pair-'+str(time.time_ns()))
    blob=bytearray();ref=sheet['image'];i=0
    while True:
        part=p.call('artifact.read',id=ref,offset=i,bytes=262144)
        blob.extend(base64.b64decode(part['data']))
        i=part.get('next')
        if i is None:break
    (p.temp/'comparison.png').write_bytes(blob)
    save(p,'sheet',sheet)
    print('paired report',len(blob))
if __name__=='__main__':comparison(reopen(),['voyage',sys.argv[2]])

