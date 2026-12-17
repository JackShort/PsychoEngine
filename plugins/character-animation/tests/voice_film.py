"""Render a 2.5-second live facial comparison through the public film worker."""
from api import *
from hashlib import sha256
COUNT=150

def capture(p):
    controls=json.loads((p.temp/'voice-motion.json').read_text())
    build_id=controls['build']
    end=max(map(int,controls['checks']))
    request='voice/'+str(time.time_ns())
    run=p.call('run.start',build=build_id,requestKey=request+'/start')['run']
    t=0
    try:
        data=p.call('run.step',run=run,expectedTick=0,ticks=end,requestKey=request+'/play')
        t=data['tick'];assert t==end and data['digest']==controls['checks'][str(end)]
        recording=p.call('run.recording',run=run)['recording']
        assert recording['digest']==data['digest']
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey=request+'/end')
    shot=dict(id='faces',range=[0,COUNT],tracks=dict(eye=[0,1.8,2.44],target=[0,1.72,.19],focalMm=39))
    sequence=dict(version=1,title='Thresholds',sensorMm=36,aspect=[16,9],fps=[60,1],shutter=144,shots=[shot])
    plan=p.call('film.plan',build=build_id,recording=recording,sequence=sequence,
        requestKey=request+'/plan',width=640,height=360,preset='review',temporal=1,spatial=1,
        warmup=2,passes=[],outputs=['png','wav'])['id']
    task=p.call('film.render',plan=plan,requestKey=request+'/render')
    result=p.call('job.wait',job=task['id'],timeoutMs=250000)
    assert result['state']=='succeeded',str(result)[:500]
    verified=p.call('film.verify',plan=plan)
    audio=verified['audio']['master']
    assert verified['valid'] and audio['samples']==COUNT*800
    assert audio['clipped']==0 and audio['peak']>.03
    save(p,'voice-master',dict(plan=plan,source=controls['source'],build=build_id,verification=verified,recording=recording))
    return plan

def deliver(p,plan):
    movie=p.call('film.encode',plan=plan,format='webm',requestKey='voice/movie/'+str(time.time_ns()))
    assert movie['verified'] and movie['decoded']==COUNT and not movie['downsampled']
    assert movie['waveform']['status']=='compared'
    assert abs(movie['waveform']['peakOffsetSamples'])<=movie['waveform']['toleranceSamples']
    assert movie['maxGridError8']<12
    assert abs(movie['samples']-COUNT*800)<=800
    path=(p.root/movie['path']).resolve()
    assert path.is_relative_to(p.root.resolve()) and path.name=='delivery.webm'
    assert sha256(path.read_bytes()).hexdigest()==movie['media']['sha256']
    save(p,'voice-delivery',movie)
    print('verified',movie['decoded'],'frames',movie['samples'],'samples',
          'offset',movie['waveform']['peakOffsetSamples'],flush=True)

if __name__=='__main__':
    project=reopen()
    if '--encode' in sys.argv:
        master=json.loads((project.temp/'voice-master.json').read_text())
        assert master['verification']['valid']
        plan=master['plan']
    else:plan=capture(project)
    deliver(project,plan)
