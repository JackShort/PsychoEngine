"""Offline PCM feature extraction and editable, bounded speech pages.

Accepts ordinary mono or stereo PCM WAV. Timed labels and signal estimates are
kept in separate lanes so authored corrections and evaluation remain auditable.
"""
from array import array
from hashlib import sha256
from math import sin,cos,pi,ceil,sqrt,exp
from pathlib import Path
from statistics import mean
import sys,wave
from .profiles import padded

VERSION='outer-formants-1'
SHAPES={ 'rest':[0,0,0,0],'AA':[.94,.05,.12,0],'AE':[.69,.03,.63,0],
        'EE':[.40,.02,.89,0],'OH':[.64,.88,.02,0],'OO':[.26,.98,.04,0],
        'MBP':[0,0,0,1],'FV':[.17,.05,.19,.52],'TL':[.34,.06,.23,.08],
        'SZ':[.14,.22,.48,.18] }
def cap(x):return max(0,min(1,x))
def smooth(x):
    u=cap(x)
    return u*u*(3-2*u)
def timed(cues,t):
    matches=[];seal=0
    for index,row in enumerate(cues):
        center,label,duration=row[:3]
        if duration<=0 or label not in SHAPES:raise ValueError('invalid cue '+str(index))
        delta=t-center
        r=duration*(1.34 if delta<0 and label in ('OH','OO','MBP') else 1)
        w=smooth(1-abs(delta)/r)
        if not w:continue
        strength=row[3] if len(row)>3 else 1
        face=[x*strength for x in SHAPES[label]]
        if label=='MBP':seal=max(seal,w*face[3])
        matches.append((w,index+1,face))
    if not matches:return [0,0,0,0],0
    total=max(1,sum(w for w,_,_ in matches))
    shape=[sum(w*values[i] for w,_,values in matches)/total for i in range(4)]
    shape[3]=max(seal,shape[3])
    for i in range(3):shape[i]*=1-seal
    return shape,max(matches)[1]

def read_wav(path):
    with wave.open(str(path),'rb') as src:
        rate=src.getframerate();voices=src.getnchannels();width=src.getsampwidth()
        if not 8000<=rate<=96000 or voices not in (1,2) or width!=2 or not src.getnframes():
            raise ValueError('provide nonempty 8–96 kHz 16-bit PCM mono/stereo')
        raw=array('h');raw.frombytes(src.readframes(src.getnframes()))
        if sys.byteorder!='little':raw.byteswap()
        samples=[sum(raw[i:i+voices])/(32768*voices) for i in range(0,len(raw),voices)]
    return samples,rate

def spectral(samples,rate,fps):
    """37 ms Hann window. Estimate resonant energy, tilt and spectral spread."""
    half=round(.0185*rate)
    window=[.5-.5*cos(pi*i/half) for i in range(2*half)]
    frequencies=list(range(215,3380,110))
    bank=[2*cos(2*pi*f/rate) for f in frequencies]
    def goertzel(window,weight):
        a=b=0.
        for s in window:a,b=s+weight*a-b,a
        return max(0,a*a+b*b-weight*a*b)
    rows=[]
    for j in range(ceil(len(samples)*fps/rate)+1):
        mid=round(j*rate/fps)
        x=[samples[i]*window[k] if 0<=i<len(samples) else 0 for k,i in enumerate(range(mid-half,mid+half))]
        power=sqrt(sum(s*s for s in x)/len(x))
        e=[sqrt(goertzel(x,w)) for w in bank]
        total=sum(e)+1e-8
        sub,low,open,rounding,high,sibilant=[sum(e[a:b])/total for a,b in [(0,2),(0,4),(4,7),(0,9),(11,23),(23,29)]]
        estimate=cap(.50+1.4*(max(e)/total-.15))
        rows.append([power,sub,low,open,rounding,high,sibilant,estimate])
    return rows

def _original(rows):
    reference=max(1e-6,sorted(row[0] for row in rows)[int(.94*len(rows))])
    energy=[cap(row[0]/reference) for row in rows]
    frames=[]
    for i,(_,sub,low,open,rounded,high,sibilant,confidence) in enumerate(rows):
        e=energy[i]
        next=max(energy[i:min(len(rows),i+5)])
        before=max(energy[max(0,i-4):i+1])
        voiced=smooth((e-.03)/.28)
        # Lip compression is inferred from a low-frequency nasal peak or a
        # short interruption. A long acoustic pause remains neutral.
        nasal=voiced*smooth((sub-.46)/.3)
        closure=max(nasal,smooth((min(before,next)-e-.18)/.33)*(1-voiced))
        spread=voiced*smooth((high-.15)/.47)
        round=voiced*smooth((rounded-.47)/.42)*(1-.55*open)
        jaw=voiced*cap(.14+.32*e+1.28*open-.25*sibilant)
        mouth=[x*(1-closure) for x in (jaw,round,spread)]+[closure]
        onset=(next-before);stress=e-mean(energy[max(0,i-10):i+1])
        gesture=[.24*onset,.35*max(0,e-.28),.055*stress,.07*onset]
        frames.append((mouth,gesture,e,confidence if voiced else .2))
    return frames


TRIAL='outer-formants-2-trial'

def analyze(rows,fps=60,*,processor=VERSION):
    """Produce mouth, gesture, level and confidence. No labels enter this stage."""
    if processor==VERSION:return _original(rows)
    if processor!=TRIAL:raise ValueError('unknown articulation processor '+str(processor))
    if not 10<=fps<=120 or not rows:raise ValueError('positive audio frames and 10..120 Hz required')
    base=_original(rows)
    # All temporal spans are defined in seconds. This is an offline pass.
    length=len(rows)
    def window(i,seconds):
        n=max(1,round(seconds*fps))
        return slice(max(0,i-n),min(length,i+n+1))
    energy=[r[2] for r in base]
    relative=[e/max(.025,max(energy[window(i,.43)])) for i,e in enumerate(energy)]
    acoustic=[];seals=[]
    for i,(_,sub,low,opened,rounded,high,hiss,certainty) in enumerate(rows):
        level=relative[i]
        voice=smooth((level-.035)/.22)
        # Quiet, low-frequency nasal resonance is evidence of closed lips.
        # A strong rounded vowel or a long pause alone is not.
        resonance=smooth((low-.28)/.33)*(1-smooth((high+hiss-.15)/.25))
        nasal=resonance*smooth((level-.025)/.10)*(1-smooth((level-.26)/.15))
        seals.append(nasal*smooth((certainty-.39)/.32))
        spread=voice*smooth((high-.15)/.47)
        rounding=voice*smooth((rounded-.47)/.42)*(1-.55*opened)
        jaw=voice*cap(.14+.32*energy[i]+1.28*opened-.25*hiss)
        acoustic.append((jaw,rounding,spread))
    # A brief near-silent interval between voiced material can indicate a
    # stop. Keep long pauses and unbounded silence neutral. Even a short gap
    # may be ambiguous. Confidence below is evidence strength, not certainty.
    i=0
    while i<length:
        if relative[i]>=.115:
            i+=1
            continue
        start=i
        while i<length and relative[i]<.115:i+=1
        duration=(i-start)/fps
        if not .030<=duration<=.14 or start==0 or i==length:continue
        n=max(1,round(.072*fps))
        left=max(relative[max(0,start-n):start])
        right=max(relative[i:i+n])
        depth=1-min(relative[start:i])
        score=smooth((min(left,right)-.14)/.22)*smooth((depth-.88)/.09)
        # The analysis window overlaps both edges of a rapid release.
        # Account for 18 ms on either side before smoothing the outgoing lip.
        edge=round(.018*fps)
        for j in range(max(0,start-edge),min(length,i+edge)):
            seals[j]=max(seals[j],score)
    # Smooth adjacent observations before final closure. Preserve long holds
    # but suppress isolated spikes and bound motion at utterance boundaries.
    n=max(1,round(fps*.035))
    weights=[n+1-abs(j) for j in range(-n,n+1)]
    total=sum(weights)
    frames=[]
    for i,(_,gesture,level,certainty) in enumerate(base):
        interval=[max(0,min(length-1,i+j)) for j in range(-n,n+1)]
        seal=sum(w*seals[k] for w,k in zip(weights,interval))/total
        values=[sum(w*acoustic[k][j] for w,k in zip(weights,interval))/total for j in range(3)]
        mouth=[v*(1-seal) for v in values]+[seal]
        if seal>.40:certainty=min(certainty,.55)
        frames.append((mouth,gesture,level,certainty))
    return frames

def speech(path,cues=(),*,edits=(),fps=60,id='line',processor=VERSION):
    path=Path(path)
    source=sha256(path.read_bytes()).hexdigest()
    samples,rate=read_wav(path)
    if not 10<=fps<=120 or ceil(len(samples)*fps/rate)>=8192:
        raise ValueError('10..120 Hz and 8192 samples per section, split at a pause')
    frames=analyze(spectral(samples,rate,fps),fps,processor=processor)
    rows=[]
    for j,(mouth,gesture,energy,confidence) in enumerate(frames):
        time=j/fps
        manual,cue=timed(cues,time)
        for edit in edits:
            start=edit['time'];blend=smooth(1-abs(time-start)/max(.001,edit['radius']))
            for channel,value in edit['mouth'].items():
                i=['jaw','round','spread','seal'].index(channel)
                mouth[i]+=blend*(cap(value)-mouth[i])
        rows.append([manual,mouth,[energy,confidence,cue,time],gesture])
    pages=[]
    for k in range(0,len(rows),64):
        block=[q for sample in rows[k:k+64] for q in sample]
        pages.append(dict(id=f'{id}Page{k//64:03}',components=dict(SpeechPage=dict(frames=padded(block,256)))))
    track=dict(size=len(rows),fps=fps,pages=[p['id'] for p in pages]+[None]*(128-len(pages)),
               quality=(1|4|(2 if cues else 0)),track=int(source[:8],16))
    return dict(processor=processor,source=source,id=id,sourceRate=rate,duration=len(samples)/rate,
        supported=['jaw','round','spread','seal','brow','cheek','sway','nod'],
        limitations=['Spectral cues estimate visible articulation without transcribing words',
                     'Closure and voiceless consonants require review'],
        confidence=mean(f[3] for f in frames),cues=list(cues),edits=list(edits),
        entities=[dict(id=id,components=dict(Utterance=track))]+pages,frames=rows)

