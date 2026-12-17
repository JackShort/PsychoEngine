"""Separate synthetic evaluation for lip closure. Run after freezing a processor.

This source uses a moving harmonic envelope rather than the damped resonator
bank in bridges.py. Each line has adjacent vowels, voiced or unvoiced
transitions, and rests. Neither the phoneme list nor the time annotations
go into speech preparation.
"""
from array import array
import math,random,sys,wave
from pathlib import Path
from math import pi,sin,cos,exp

PROFILES=(
    dict(rate=22050,pitch=129,tract=1.04,seed=76092,noise=.0022,channels=1),
    dict(rate=32000,pitch=192,tract=1.19,seed=41801,noise=.005,channels=2))
SPECTRA={
    'a':[(786,147,.78),(1150,175,.68),(2690,245,.24)],
    'e':[(533,125,.72),(1887,232,.51),(2445,219,.29)],
    'u':[(326,108,.93),(864,197,.51),(2290,286,.12)],
    'i':[(285,96,.92),(2161,224,.6),(2651,245,.28)],
    'o':[(491,158,.82),(1016,202,.61),(2495,260,.2)],
    'm':[(255,94,.94),(963,186,.13),(1789,235,.05)],
    'l':[(426,161,.7),(1307,230,.64),(2762,290,.24)],
    'z':[(271,152,.23),(2210,216,.31),(3220,298,.42)]}
# The two random permutations intentionally differ. Include repeated vowels,
# weak round vowels and consonants which should not produce complete closure.
def plan(profile):
    randomizer=random.Random(profile['seed'])
    stops=list('pmmlbzpbmblmpbpz')
    randomizer.shuffle(stops)
    vowels=list('aueio')
    for j,stop in enumerate(stops):
        if j%4==0:yield 'pause','rest',randomizer.uniform(.24,.46),0.
        first=randomizer.choice(vowels)
        last=randomizer.choice(vowels)
        gain=randomizer.uniform(.55,1.)
        yield 'vowel',first,randomizer.uniform(.12,.21),gain
        yield 'closure' if stop in 'pmb' else 'other',stop,randomizer.uniform(.066,.156),gain
        yield 'vowel',last,randomizer.uniform(.12,.24),gain*randomizer.uniform(.78,1.13)
    yield 'pause','rest',.38,0.

def generate(path,index):
    spec=PROFILES[index]
    rand=random.Random(spec['seed']+51)
    phase=0.;out=[];landmarks=[]
    rate=spec['rate'];tau=2*pi
    def bank(f0,sound):
        if sound not in SPECTRA:return []
        rows=[]
        for n in range(1,round(4270/f0)):
            v=n*f0
            value=sum(weight*exp(-.5*((v-f*spec['tract'])/width)**2) for f,width,weight in SPECTRA[sound])
            if value>.016:rows.append((n,value,rand.uniform(0,tau)))
        normal=sum(weight*weight for _,weight,_ in rows)**.5
        return [(n,weight/normal,angle) for n,weight,angle in rows]
    for kind,sound,length,gain in plan(spec):
        begin=len(out);count=round(rate*length)
        landmarks.append(dict(kind=kind,label=sound,time=(begin+.5*count)/rate))
        f0=spec['pitch']*rand.uniform(.85,1.18)
        cluster=bank(f0,sound)
        if sound=='m':gain*=rand.uniform(.14,.29)
        for i in range(count):
            now=(i+begin)/rate
            phase=(phase+tau*f0/rate*(1+.031*sin(now*17.)+.024*sin(now*8.9)))%tau
            envelope=min(1.,i/(rate*.011),(count-i)/(rate*.009))
            pressure=.78+.2*cos(now*1.275)
            voice=sum(g*sin(n*phase+angle) for n,g,angle in cluster)
            if sound=='z':voice+=rand.uniform(-.33,.33)
            if sound in ('b','p') and i>count-round(.010*rate):
                voice=rand.uniform(-.44,.44)
            out.append(voice*gain*envelope*pressure+rand.uniform(-1.,1.)*spec['noise'])
    scale=24200/max(abs(x) for x in out)
    data=array('h')
    for i,value in enumerate(out):
        data.append(round(value*scale))
        if spec['channels']==2:
            data.append(round(scale*(.85*out[max(0,i-2)]+.13*out[max(0,i-6)])))
    if sys.byteorder!='little':data.byteswap()
    path=Path(path);path.parent.mkdir(exist_ok=True,parents=True)
    with wave.open(str(path),'wb') as dest:
        dest.setparams((spec['channels'],2,rate,0,'NONE','none'))
        dest.writeframes(data.tobytes())
    return landmarks

if __name__=='__main__':
    from transitions import score
    from api import build
    out=Path(sys.argv[1])
    out.mkdir(exist_ok=False,parents=True)
    results={}
    for index in range(len(PROFILES)):
        signal=out/f'line-{index}.wav'
        landmarks=generate(signal,index)
        build.guestbuild.write(out/f'line-{index}.json',landmarks)
        results[index]=score(signal,landmarks)
    build.guestbuild.write(out/'heldout.json',results)
