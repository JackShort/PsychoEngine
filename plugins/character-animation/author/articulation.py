"""Compare source-timed mouth controls with independent, editable landmarks.

The four normalized lanes are jaw opening, rounding, spread and lip seal.
This helper measures the supplied control geometry. It does not infer words,
estimate presentation latency or establish perceived speech quality.
"""
from math import floor,isfinite
from statistics import mean

CHANNELS=('jaw','round','spread','seal')

def articulation(samples,fps,landmarks,*,radius=1/60,strong=.8,leak=.2,source='observed'):
    """Score mouth vectors on a uniform clock. Each landmark names a second
    and a kind (closure, vowel, pause or other). Labels are for inspection.
    Supply seconds from the source clip, even after seeking or rate changes.
    """
    if not isfinite(fps) or fps<=0 or not isfinite(radius) or radius<0 or not 0<=leak<strong<=1:
        raise ValueError('Require positive fps, nonnegative radius and 0 <= leak < strong <= 1')
    if len(samples)<2:raise ValueError('Supply at least two uniformly spaced samples')
    for i,row in enumerate(samples):
        if len(row)!=4 or any(not isfinite(v) or not 0<=v<=1 for v in row):
            raise ValueError('Invalid mouth vector at frame '+str(i))
    if not landmarks:raise ValueError('Supply at least one source landmark')
    rows=[]
    width=floor(fps*radius+.5)
    for mark in landmarks:
        t=mark['time'];kind=mark['kind']
        if kind not in ('closure','vowel','pause','other'):
            raise ValueError('Unsupported landmark kind '+str(kind))
        if not isfinite(t) or not 0<=t<=(len(samples)-1)/fps+1e-9 or rows and t<=rows[-1]['time']:
            raise ValueError('Order landmarks strictly within the source span')
        center=floor(t*fps+.5)
        start,end=max(0,center-width),min(len(samples)-1,center+width)
        values=[mean(r[k] for r in samples[start:end+1]) for k in range(4)]
        rows.append(dict(time=t,frame=center,kind=kind,label=mark.get('label'),fromFrame=start,toFrame=end,
            jaw=values[0],round=values[1],spread=values[2],seal=values[3],strong=values[3]>=strong))
    def span(a,b):
        left=rows[a]['frame'];right=rows[b]['frame']
        return [i for i in range(left,right+1) if samples[i][3]>=.5]
    transitions=[]
    for i,r in enumerate(rows):
        if r['kind']!='closure':continue
        if i==0 or i+1==len(rows) or rows[i-1]['kind']!='vowel' or rows[i+1]['kind']!='vowel':continue
        left,right=rows[i-1],rows[i+1]
        rising=span(i-1,i);falling=span(i,i+1)
        transitions.append(dict(frame=r['frame'],label=r['label'],before=left['seal'],after=right['seal'],
            beforeJaw=left['jaw'],afterJaw=right['jaw'],
            riseSeconds=(r['frame']-rising[0])/fps if rising else None,
            fallSeconds=(falling[-1]-r['frame'])/fps if falling else None,
            isolated=bool(r['strong'] and max(left['seal'],right['seal'])<=leak)))
    summary={}
    for kind in ('closure','vowel','pause','other'):
        group=[r for r in rows if r['kind']==kind]
        summary[kind]=dict(count=len(group),strong=sum(r['strong'] for r in group),
            overLeak=sum(r['seal']>leak for r in group),
            meanSeal=mean(r['seal'] for r in group) if group else None,
            meanJaw=mean(r['jaw'] for r in group) if group else None)
    movement={}
    for j,name in enumerate(CHANNELS):
        steps=[b[j]-a[j] for a,b in zip(samples,samples[1:])]
        at=max(range(len(steps)),key=lambda i:abs(steps[i]))
        second=[abs(b-a) for a,b in zip(steps,steps[1:])]
        movement[name]=dict(throughFrame=at+1,peakStep=abs(steps[at]),
            peakRatePerSecond=abs(steps[at])*fps,peakStepChange=max(second,default=0),
            totalTravel=sum(abs(v) for v in steps))
    return dict(clock='source seconds',source=source,fps=fps,samples=len(samples),windowRadiusFrames=width,
                thresholds=dict(strong=strong,leak=leak),categories=summary,landmarks=rows,
                transitions=transitions,isolated=sum(row['isolated'] for row in transitions),motion=movement)


def measure_track(track,landmarks,*,lane='estimated',**settings):
    """Audit one prepared speech asset without rebuilding it from audio."""
    if lane not in ('estimated','authored'):raise ValueError('Choose estimated or authored')
    fps=track['entities'][0]['components']['Utterance']['fps']
    index=1 if lane=='estimated' else 0
    result=articulation([row[index] for row in track['frames']],fps,landmarks,source=lane,**settings)
    result.update(processor=track['processor'],audioSha256=track['source'])
    return result
