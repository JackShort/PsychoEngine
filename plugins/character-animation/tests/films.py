"""Render one ordinary baked take through the public in-engine film worker."""
from api import *
import hashlib

def film(p,tag='baked',fps=24):
    info=json.loads((p.temp/(tag+'.json')).read_text())
    recording=json.loads((p.temp/('recording-'+tag+'.json')).read_text())
    assert recording['digest']==info['checks']['96']['digest']
    count=fps*3//2
    shots=[dict(id='hold',range=[0,fps//2],tracks=dict(
                eye=[-.35,2.22,2.23],target=[0,2.13,.18],focalMm=46)),
           dict(id='grip',range=[fps//2,count],tracks=dict(
                eye=[-1.66,1.97,4.51],target=[.14,1.47,.08],focalMm=34))]
    seq=dict(version=1,title='Crossing',sensorMm=36,aspect=[16,9],fps=[fps,1],
             shutter=144,shots=shots)
    data=dict(build=info['build'],recording=recording,sequence=seq)
    token=tag+'-film-'+str(fps)+'-'+str(time.time_ns())
    select=[0,fps//4,fps//2,count-1]
    sample=p.call('sequence.sample',**data,frames=select)
    job=p.call('film.plan',**data,requestKey=token+'-plan',width=480,height=270,preset='review',
               temporal=1,spatial=1,warmup=2,outputs=['png','wav'],passes=[])
    plan=job['id']
    task=p.call('film.render',plan=plan,requestKey=token+'-render')
    result=p.call('job.wait',job=task['id'],timeoutMs=215000)
    save(p,'worker-'+str(fps),result)
    assert result['state']=='succeeded',str(result)[:1100]
    verify=p.call('film.verify',plan=plan)
    assert verify['valid'],verify
    sheet=p.call('film.inspect',plan=plan,frames=select,tileWidth=280)
    report=dict(plan=plan,sample=sample,verification=verify,sheet=sheet,
                takeDigest=recording['digest'],events=info['checks']['96']['state']['count'])
    save(p,'film-'+str(fps),report)
    print('verified',fps,plan,report['events'],flush=True)
    return report

def deliver(p,fps,format):
    """Encode only an already verified original test take, never a project supplied clip."""
    master=json.loads((p.temp/('film-'+str(fps)+'.json')).read_text())
    plan=master['plan']
    assert master['verification']['valid'] and master['sample']['fps']==[fps,1]
    assert (p.temp/'detached.json').is_file() and master['events']==4
    movie=p.call('film.encode',plan=plan,format=format,requestKey='delivery/'+format+'/'+str(time.time_ns()))
    source=(p.root/movie['path']).resolve()
    assert source.is_relative_to(p.root.resolve()) and source.name=='delivery.'+format
    assert hashlib.sha256(source.read_bytes()).hexdigest()==movie['media']['sha256']
    assert movie['verified'] and movie['decoded']==3*fps//2 and not movie['downsampled']
    assert abs(movie['samples']-72000)<=48000/fps
    assert movie['waveform']['sampleRate']==48000 and movie['waveform']['status']=='compared'
    assert abs(movie['waveform']['peakOffsetSamples'])<=movie['waveform']['toleranceSamples']
    assert len(movie['gridChecks'])>=4 and movie['maxGridError8']<12
    save(p,'delivery-'+str(fps)+'-'+format,dict(plan=plan,result=movie))
    print('delivered',fps,movie['adapter'],movie['decoded'],movie['samples'],movie['maxGridError8'],flush=True)

if __name__=='__main__':
    p=reopen()
    if len(sys.argv)>2 and sys.argv[2] in ('--webm','--mp4'):
        for fps in (24,60):deliver(p,fps,sys.argv[2][2:])
        sys.exit(0)
    tag=sys.argv[2] if len(sys.argv)>2 else "baked"
    a,b=film(p,tag),film(p,tag,fps=60)
    assert a['events']==b['events']==4 and a['takeDigest']==b['takeDigest']
    assert a['sample']['eventHash']==b['sample']['eventHash']
    assert a['sample']['stateHash']==b['sample']['stateHash']
    for row in [a,b]:
        audio=row['verification']['audio']['master']
        assert audio['samples']==72000 and audio['clipped']==0 and audio['peak']>.03

