"""Capture committed source states for a loss-measured plugin-independent bake."""
from api import *
from ensemble import rotate
from math import dist

def collect(p,tag='voyage',end=96):
    info=json.loads((p.temp/(tag+'.json')).read_text())
    case='trace-'+str(time.time_ns())
    start=p.call('run.start',build=info['build'],requestKey=case)
    game=start['run'];stamp=0;frames=[]
    try:
        for tick in range(1,end+1):
            step=p.call('run.step',run=game,expectedTick=stamp,ticks=1,requestKey=case+str(tick))
            stamp=step['tick']
            assert stamp==tick,step
            row=p.call('play.actors',run=game,id='pilot')['rows'][0]
            ext=row['extensions'][build.NAME];post=ext['Posture'];voice=ext['Dialogue']
            base=ext['PoseInput']
            assert base['capture'] and base['finalTick']==tick
            channels=row['animation'].get('morphs',[])
            morphs=[v['weight'] for v in channels] if channels else [0.]*12
            assert len(morphs)==12
            held=[i for i,r in enumerate(post['targets']) if r[3]>=.999]
            frames.append(dict(tick=tick,digest=step['digest'],positions=base['finalPose'],
                           rotations=base['finalOrientation'],held=held,
                           morphs=morphs,sample=voice['sample'],sourceTick=tick-1,
                           pelvis=post['pelvis'],status=post['status'],residuals=post['residuals'],
                           translation=row['translation'],rotation=row['rotation']))
        save(p,'trace',frames)
        recording=p.call('run.recording',run=game)
        save(p,'recording',recording['recording'])
    finally:p.call('run.stop',run=game,expectedTick=stamp,requestKey=case+'-stop')
    return frames

if __name__=='__main__':print('stored',len(collect(reopen())))

