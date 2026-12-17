"""Independent original voice fixtures for articulation, distinct from the cue score.

Excite parallel, decaying resonators with voiced pulses and aspiration at
different sample rates. No syllable labels, windows or clock events enter
the acoustic estimate. Its landmark annotations are kept in a separate file.
"""
from array import array
from math import cos,sin,pi,exp
from pathlib import Path
import random,sys,wave

VOICES=[dict(rate=12000,pitch=111.,length=1.11,breath=.018,seed=407,channels=1),
        dict(rate=16000,pitch=174.,length=.92,breath=.034,seed=233,channels=2),
        dict(rate=24000,pitch=224.,length=.81,breath=.055,seed=953,channels=1)]
# centre Hz, bandwidth Hz, relative pressure
VOWELS={
    'a':[(713,88,1.),(1209,135,.62),(2430,181,.36)],
    'i':[(309,65,1.),(2296,126,.58),(2912,185,.27)],
    'o':[(453,73,1.),(862,103,.76),(2362,195,.22)],
    'u':[(328,62,1.),(729,95,.56),(2064,165,.22)],
    'eh':[(583,86,1.),(1774,113,.69),(2542,174,.26)]}
NASAL=[(251,90,1.),(1017,140,.12),(2187,176,.09)]
FRICATIVE=[(1370,285,.38),(2420,485,.63),(3320,558,.75)]
LATERAL=[(369,108,1.),(1344,125,.67),(2758,192,.31)]
WORDS=[('a','m','i'),('o','p','a'),('u','b','eh'),('eh','s','u'),('i','l','a'),
       ('i','m','u'),('eh','b','i'),('u','p','o'),('o','m','eh'),('a','b','u'),
       ('i','p','a'),('u','l','o'),('a','s','i'),('a','m','o'),('u','m','i')]
def segments(spec):
    rng=random.Random(spec['seed'])
    for i,(a,c,b) in enumerate(WORDS):
        if i in (0,3,6,9,12):
            yield 'pause','rest',rng.uniform(.24,.38),0.
        gain=rng.uniform(.52,.96)
        yield 'vowel',a,rng.uniform(.139,.23),gain
        yield ('closure' if c in ('m','b','p') else 'other'),c,rng.uniform(.089,.138) if c not in ('b','p') else rng.uniform(.068,.111),gain
        yield 'vowel',b,rng.uniform(.153,.218),gain*rng.uniform(.85,1.1)
    yield 'pause','rest',.33,0.

def fixture(path,voice):
    spec=VOICES[voice];rate=spec['rate'];scale=1/spec['length']
    rng=random.Random(spec['seed']^0x1cf72)
    phase=0.;time=0.;pulse=0.;last=0.
    bank=[[0.,0.] for _ in range(3)]
    pcm=[];marks=[]
    for kind,label,seconds,gain in segments(spec):
        n=round(seconds*rate);start=len(pcm)
        marks.append(dict(kind=kind,label=label,time=(start+.5*n)/rate))
        formants=VOWELS.get(label,NASAL if label=='m' else FRICATIVE if label in ('s','p','b') else LATERAL)
        coeff=[]
        for freq,width,weight in formants:
            center=2*pi*scale*freq/rate
            r=exp(-pi*scale*width/rate)
            coeff.append((2*r*cos(center),-r*r,2*weight*(1-r)*sin(center)))
        for j in range(n):
            time+=1/rate
            phase+=spec['pitch']*(1+.075*sin(3.68*time)+.016*sin(34.*time))/rate
            pulse*=.58
            if phase>=1.:
                pulse+=1.;phase-=1.
            amplitude=gain*(.87+.12*sin(2.34*time+voice))
            excitation=pulse+spec['breath']*rng.uniform(-1.,1.)
            if label=='rest':excitation=0.
            elif label=='m':amplitude*=.215
            elif label=='s':excitation=rng.uniform(-.18,.18)
            elif label in ('p','b'):
                # Closed stop, then a short pressure release. No cue marker.
                excitation=0. if j<n-round(.012*rate) else rng.uniform(-.32,.32)
            mixed=0.
            for k,(a,b,c) in enumerate(coeff):
                u,v=bank[k];signal=a*u+b*v+c*excitation*amplitude
                bank[k]=[signal,u];mixed+=signal
            last=.11*last+.89*mixed
            pcm.append(last+rng.uniform(-.00004,.00004))
    peak=max(abs(x) for x in pcm)
    encoded=array('h')
    for i,x in enumerate(pcm):
        encoded.append(round(21500*x/peak))
        if spec['channels']==2:encoded.append(round(16400*pcm[max(i-2,0)]/peak))
    if sys.byteorder!='little':encoded.byteswap()
    path=Path(path);path.parent.mkdir(exist_ok=True,parents=True)
    with wave.open(str(path),'wb') as dest:
        dest.setparams((spec['channels'],2,rate,0,'NONE','none'))
        dest.writeframes(encoded.tobytes())
    return marks
