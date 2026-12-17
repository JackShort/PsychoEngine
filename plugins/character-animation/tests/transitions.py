"""Score acoustic closure, neighboring vowels, pauses and temporal motion."""
from api import *
from bridges import fixture,VOICES
from author.speech import VERSION,TRIAL,analyze,read_wav,spectral
from author.articulation import articulation
from hashlib import sha256

def score(file,landmarks,fps=60):
    pcm,rate=read_wav(file)
    observations=spectral(pcm,rate,fps)
    result=dict(audioSha256=sha256(file.read_bytes()).hexdigest(),sourceRate=rate,fps=fps,processors={})
    for version in (VERSION,TRIAL):
        curves=analyze(observations,fps,processor=version)
        stats=articulation([v[0] for v in curves],fps,landmarks,source=version)
        result['processors'][version]=stats
        print(file.name,version,'strong/total',[(k,v['strong'],v['count']) for k,v in stats['categories'].items()],
              'isolated',stats['isolated'],'step',round(max(v['peakStep'] for v in stats['motion'].values()),3),flush=True)
    return result

def qualify(directory):
    directory=Path(directory)
    directory.mkdir(exist_ok=False,parents=True)
    data={}
    for voice in range(len(VOICES)):
        audio=directory/f'voice-{voice}.wav'
        landmarks=fixture(audio,voice)
        build.guestbuild.write(directory/f'voice-{voice}.json',landmarks)
        data[voice]=score(audio,landmarks)
    build.guestbuild.write(directory/'transitions.json',data)
    return data

if __name__=='__main__':qualify(sys.argv[1])
