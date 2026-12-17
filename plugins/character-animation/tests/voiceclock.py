"""Trace the actual decoder cursor and playback-controlled curves over 30s."""
from api import *
import dialogue,fixture
from voyage import create,extension,audio_cues
from author.bind import key
from math import dist

def prepare(p):
    p.rev=fixture.prepare(p,p.rev)
    track=dialogue.prepare(p)
    centers=[round(c[0]*60) for c in track['cues']]
    src=(ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(dict(
        face=fixture.profile([])['morphs']))+'\nconst centers='+json.dumps(centers)+'\n'+SOURCE
    ops=[audio_cues(),dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='script.set',id='game',source=src),
         create('pilot',[0,0,0],Driver={},Visual=dict(kind='model',asset='courier',clip='pause'),
               **extension(Dialogue=dict(line='welcome',requested=2,instance=key('narrator'))))]
    for row in track['entities']:ops.append(create(row['id'],[0,0,0],**extension(**row['components'])))
    p.rev=p.call('scene.patch',base=p.rev,requestKey='speak',ops=ops)['revision']
    return track

SOURCE="""
function step(f) {
  const n=f.tick
  const face=f.extension("character-animation").read("pilot","Dialogue")
  const voice=f.soundCursor("narrator")
  const cue=f.state.checked||0
  let checked=cue
  if(n>1&&n<=1802) {
    const source=Math.min(n-2,1800)
    if(!voice||face.sourceTick!==n-1||face.sample!==source*200||face.sourceRate!==12000)
      throw Error("Source phase mismatch at "+n+" / "+face.sample)
    if(source===centers[cue]) {
      if(face.cue!==cue+1)throw Error("Missing mouth cue "+(cue+1)+" at "+n)
      checked++
    }
  }
  if(n===1||n===1802)f.sound("welcome",{instance:"narrator",bus:"dialogue"})
  if(n===1811)f.soundControl("narrator","pause")
  if(n===1824)f.soundControl("narrator","seek",{sourceSample:115800})
  if(n===1837)f.soundControl("narrator","resume")
  if(n===1841)f.soundControl("narrator","rate",{rate:1.333333})
  if(n===1856)f.soundControl("narrator","seek",{sourceSample:201200})
  if(n===1868)f.soundControl("narrator","rate",{rate:.5})
  if(n===1877)f.soundControl("narrator","stop")
  if(n===1879)f.sound("welcome",{instance:"narrator",sourceSample:359800,loop:true})
  const pilot=animate(f,"pilot",profile,{})
  return {actors:{pilot},state:{checked,cue:face.cue,tick:n,
    committed:face.sourceTick,source:face.sample,heard:voice?voice.sourceSample:0}}
}
return {step}
"""


def verify(p,track):
    token='voice-'+str(time.time_ns())
    run=p.call('run.start',revision=p.rev,requestKey=token)['run']
    tick=0;rows={}
    try:
        for n in (2,16,17,18,120,380,660,917,1100,1360,1600,1799,1801,1802,
                  1811,1818,1824,1825,1837,1841,1843,1844,1856,1868,1877,1879,1880,1885):
            step=p.call('run.step',run=run,expectedTick=tick,ticks=n-tick,requestKey=token+'-'+str(n))
            tick=step['tick'];assert tick==n,(tick,n,step.get('error'))
            pose=p.call('play.actors',run=run,id='pilot')['rows'][0]
            scan=p.call('play.inspect',run=run)
            state=scan['state']
            face=pose['extensions'][build.NAME]['Dialogue']
            cursor=scan['soundCursors']['narrator']
            assert cursor['tick']==face['sourceTick']==tick
            for a,b in [('sample','sourceSample'),('sampleRemainder','sampleRemainder'),
                        ('generation','generation'),('sourceRate','sourceRate'),('revision','revision')]:
                assert face[a]==cursor[b],(tick,a,face[a],cursor[b])
            phase=(cursor['sourceSample']+cursor['sourceFraction'])/cursor['sourceRate']
            assert abs(phase-face['source'])*60<.001,(tick,phase,face['source'])
            if n in (17,1825):
                # Center of an authored lip closure. Morph writes pass through
                # the script snapshot on the immediately following tick.
                weights=[v['weight'] for v in pose['animation']['morphs']]
                assert weights[3]>.995 and weights[0]<.001,(n,weights[:4])
            rows[n]=dict(digest=step['digest'],cursor=cursor,face=face,state=state)
            if n in (17,380,917,1799,1802,1824,1843,1885):
                print('clock',n,'checked',state['checked'],'cue',face['cue'],'sample',face['sample'],flush=True)
            if n==1843:
                snapshot=p.call('run.snapshot',run=run,expectedTick=tick,requestKey=token+'-save')['snapshot']
        assert state['checked']==len(track['cues'])>64
        assert rows[1811]['face']['sample']==rows[1818]['face']['sample']
        assert rows[1824]['face']['cue']==39 and rows[1824]['cursor']['paused']
        assert rows[1843]['face']['sampleRemainder']>0
        assert not rows[1877]['face']['active'] and rows[1880]['face']['sample']==0
        resumed=p.call('run.restore',run=run,expectedTick=tick,snapshot=snapshot,requestKey=token+'-restore')
        tick=resumed['tick'];assert resumed['digest']==rows[1843]['digest']
        repeat=p.call('run.step',run=run,expectedTick=tick,ticks=1885-tick,requestKey=token+'-again')
        tick=repeat['tick'];assert repeat['digest']==rows[1885]['digest']
        save(p,'voice-cursor',dict(samples=rows,cues=state['checked'],restoredFrom=1843,replayedTo=tick))
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey=token+'-stop')

if __name__=='__main__':
    p=session()
    verify(p,prepare(p))
