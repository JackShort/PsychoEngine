"""30s original synthetic recording, authored cue timing and signal-only analysis."""
from math import pi,sin,cos,exp,dist
from array import array
from statistics import mean
import random,wave
from api import *
from author.speech import speech

# Original procedural courier language. The WAV is synthesized from voiced
# pulses, three formants and unvoiced bursts, never recorded from a person.
SCORE=[
 'MBP EE TL AA SZ OO FV OH MBP AA TL EE',
 'SZ AE MBP OH TL OO TL AA MBP EE SZ OO',
 'MBP OO TL AE FV EE MBP AA TL OH SZ EE',
 'FV AA MBP AE TL OH MBP OO SZ EE MBP AA',
 'TL EE SZ OO MBP AA TL OH FV EE MBP OH',
 'MBP OH FV EE SZ AE MBP OO TL AA MBP EE',
 'SZ AA MBP OO TL EE MBP OH FV EE TL AE',
 'TL OH MBP EE FV AE TL AA SZ OO MBP AA',
 'MBP AE TL AA SZ EE MBP OO FV OH TL AA',
 'FV EE MBP OO TL AA MBP EE SZ OH MBP OO']
FORMANTS={'AA':(760,1210,2600),'AE':(650,1840,2580),'EE':(300,2370,2960),
          'OH':(550,840,2670),'OO':(350,765,2240),'TL':(420,1750,2430),
          'MBP':(205,315,650),'FV':(1240,1860,2810),'SZ':(2330,3270,4310)}

def record(path):
    path.parent.mkdir(parents=True,exist_ok=True)
    rate=12000;pcm=array('h',[0])*(rate*30);cues=[]
    rng=random.Random(1701)
    for line,text in enumerate(SCORE):
        for i,label in enumerate(text.split()):
            # Cue centres are exact simulation ticks, independent of analysis.
            center=(line*180+15+12*i)/60;length=.167 if label!='MBP' else .125
            cues.append([center,label,.152])
            hz=146+23*sin(1.2*line+i*.7)+13*cos(.32*i)
            n=round(length*rate)
            formants=FORMANTS[label];amp=.18 if label=='MBP' else 1
            harmonics=[]
            for f,weight in zip(formants,[.60,.43,.28]):
                base=max(1,round(f/hz))
                harmonics.append((base*hz,weight))
                harmonics.append(((base+1)*hz,.17*weight))
            start=round(center*rate-n*.5)
            for j in range(n):
                edge=min(1,j/(.13*n),(n-j)/(.24*n));t=j/rate
                value=sum(w*sin(2*pi*h*t*(1+.12*t)) for h,w in harmonics)
                if label in ('SZ','FV'):value=.43*value+.57*rng.uniform(-1,1)
                if label=='TL' and j<n*.15:value+=.45*rng.uniform(-1,1)
                pcm[start+j]=round(14700*value*edge*amp)
    if sys.byteorder!='little':pcm.byteswap()
    with wave.open(str(path),'wb')as dest:
        dest.setparams((1,2,rate,len(pcm),'NONE','not compressed'));dest.writeframes(pcm.tobytes())
    return cues

def prepare(p):
    path=p.root/'assets'/'welcome.wav'
    labels=record(path)
    track=speech(path,labels,id='welcome')
    save(p,'welcome-face',track)
    rev=p.call('asset.import',base=p.rev,id='welcome',path='assets/welcome.wav',
           settings={'cue':'welcome'},author='Original procedural courier',
           license='Original synthetic test recording',distribute=True,requestKey='welcome')
    p.rev=rev['revision']
    save(p,'voice-import',rev)
    return track


def qualify(p):
    track=prepare(p);rows=track['entities']
    def voice(name,**kw):return actor(name,Dialogue=dict(line='welcome',**kw))
    actors=rows+[voice('full'),voice('partial',channels=9),voice('jaw',channels=1),
                 voice('strict',channels=1,allowed=4)]
    checks=[method(1,'expression',actor='full',mood=[.81,.16,0,0],blink=0),
            method(1,'gaze',actor='full',aim=[.85,.12,1],headWeight=.65),
            method(5,'direct',actor='full',channel=1,value=[0,.91,0,0],ticks=10,fadeTicks=5,mask=3)]
    checks+=[method(t,'face',actor='full') for t in range(3,233,2)]
    probe=run(p,actors,233,checks)
    quality={name:result(probe,name,'Dialogue') for name in ('full','partial','jaw','strict')}
    assert [r['delivered'] for r in quality.values()]==[3,2,1,0],quality
    states=[r['result'] for r in probe['methods'] if 'mouth' in r['result']]
    assert states[1]['expression'][0]>.75 and states[3]['expression'][1]>.9
    assert states[12]['expression'][0]>.65
    assert max(r['eyes'][0] for r in states)>.8 and max(r['focus'][0] for r in states)>.25
    assert max(r['mouth'][1] for r in states)>.5
    assert quality['jaw']['mouth'][1:]==[0,0,0]
    frames=track['frames']
    staged=rows+[voice('face',requested=2)]
    observed=[];audio=[];covered=[]
    # Every authored label across three independent 10 s windows including
    # frames separated by a page transition. Each probe begins with a seek.
    for first in (0,10,20):
        seek=method(1,'transport',actor='face',source=first,speed=1,pause=False)
        req=[seek]
        labels=[(i,c) for i,c in enumerate(track['cues']) if first<=c[0]<first+10]
        req+=[method(round((c[0]-first)*60)+2,'face',actor='face') for i,c in labels]
        report=run(p,staged,600,req)
        for (i,c),item in zip(labels,report['methods'][1:]):
            v=item['result'];expected=round(c[0]*60)
            assert v['cue']==i+1 and abs(v['source']-c[0])<=1/60,(c,v)
            assert dist(v['mouth'],frames[expected][0])<.002,(c,v)
            if c[1]=='MBP':
                assert v['mouth'][3]>.995 and v['mouth'][0]<.005
            observed.append(abs(v['source']-c[0])*60);covered.append(expected//64)
            # Signal-only nearest acoustic activity, never the authored lane.
            if c[1] in ('AA','EE','OH','OO'):
                neighbourhood=range(expected-5,expected+6)
                above=[j for j in neighbourhood if frames[j][2][0]>.45]
                if above:audio.append(abs(mean(above)-expected))
    assert len(observed)>64 and len(audio)>36
    controls=[method(t,'transport',actor='face',source=source,speed=rate,pause=pause)
              for t,source,rate,pause in [(1,12.1,1,False),(9,-1,1,True),(15,-1,2,False),(24,2.9,.5,False)]]
    checks=[method(t,'face',actor='face') for t in (10,15,16,21,25,29)]
    state=run(p,staged,29,controls+checks)
    times=[v['result']['source'] for v in state['methods'] if 'source' in v['result']]
    assert times[0]==times[1] and abs(times[3]-times[2]-10/60)<1e-4
    assert abs(times[4]-2.9)<1e-4 and abs(times[5]-2.9-2/60)<1e-4
    test=dict(quality=quality,observed=len(observed),maxAuthoredTickError=max(observed),
        analysis=track['processor'],meanSignalNucleusOffsetTicks=mean(audio),waveWindows=len(audio),
        activePageCount=len(set(covered)),sampleTimes=times,samples=states)
    save(p,'dialogue',test)
    print('speech',len(observed),max(observed),mean(audio),len(audio))
    return track

if __name__=='__main__':qualify(session())

