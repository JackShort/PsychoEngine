"""One blank project, one real source cursor, two different processors.

All synthetic dialogue, geometry, mobile comparison actors and project data
are generated in the caller's private test directory. No recording or labels
are needed by the runtime face solver.
"""
from api import *
from author.articulation import articulation,measure_track
from author.bind import key
from author.speech import VERSION,TRIAL,speech
from heldout import generate
from voyage import create,extension,audio_cues,panel
from math import dist,floor
import fixture

ACTORS=('earlier','trial')
PROCESSORS=(VERSION,TRIAL)
SCRIPT="""
return {step(f) {
  const roles=["earlier","trial"]
  const characters={}
  const n=f.tick
  const voice=f.soundCursor("narrator")
  // The current script reads tick n's interval clock and tick n−1's controls.
  // Compare the latter to the saved cursor for that interval. At tick 1 the
  // event starts after the script snapshot, with a zero source offset.
  const previous=f.state.voice
  if (n===1) f.sound("welcome",{instance:"narrator",bus:"dialogue"})
  const rows=n<=2||(n-2)%32===0 ? [] : [...f.state.rows]
  const values=[]
  for(const id of roles) {
    const face=f.extension("character-animation").read(id,"Dialogue")
    const update=animate(f,id,profile,{})
    characters[id]=update
    if (n>1) {
      if (!voice||face.delivered!==3||face.sourceTick!==n-1||face.cue!==0||
          face.sample!==(previous?previous.sourceSample:0)||face.generation!==voice.generation||
          face.sourceRate!==voice.sourceRate||face.sampleRemainder!==(previous?previous.sampleRemainder:0))
        throw Error("Playback mismatch on "+id+" at "+n+" face "+face.sample+
          " expected "+(previous?previous.sourceSample:0)+" now "+(voice?voice.sourceSample:"none"))
      for (const slot of update.animation.morphs.slice(0,4)) values.push(slot.weight)
    }
  }
  if(n>1) rows.push([n,previous?previous.sourceSample:0,...values])
  return {actors:characters,state:{rows,voice:voice||null}}
}}
"""

def prepare(p,voice):
    audio=p.root/'assets'/'welcome.wav'
    annotations=generate(audio,voice)
    save(p,'annotation',annotations)
    p.rev=fixture.prepare(p,p.rev)
    p.rev=p.call('asset.import',base=p.rev,id='welcome',path='assets/welcome.wav',
          settings={'cue':'welcome'},author='Original harmonic voice fixture',
          license='Original synthetic test recording',distribute=True,requestKey='welcome')['revision']
    # Keep the eyes identical while testing lip shape on a shared camera.
    profile=dict(face=fixture.profile([])['morphs'][:4])
    source=(ROOT/'gameplay/animation.psy').read_text()+'\nconst profile='+json.dumps(profile)+'\n'+SCRIPT
    ops=[audio_cues(),dict(op='script.set',id='game',source=source),
         dict(op='terrain.configure',value=dict(form='flat',water='dry')),
         dict(op='game.set',field='play.sdk',value=dict(version=1)),
         dict(op='component.set',entity='camera',component='Transform',value=dict(translation=[0,1.80,2.44])),
         dict(op='component.set',entity='camera',component='Camera',value=dict(target=[0,1.72,.19],fov=29)),
         create('screen',[0,1.43,-1.4],Visual=panel([6.,3.2,.12],'#223039'))]
    tracks=[]
    for i,actor in enumerate(ACTORS):
        track=speech(audio,id=actor+'Line',processor=PROCESSORS[i])
        assert track['cues']==[] and track['edits']==[]
        tracks.append(track)
        for row in track['entities']:ops.append(create(row['id'],[0,0,0],**extension(**row['components'])))
        ops.append(create(actor,[1.02*i-.51,0,0],Driver={},Visual=dict(kind='model',asset='courier',clip='pause'),
                **extension(Dialogue=dict(line=track['id'],instance=key('narrator'),requested=3,allowed=4))))
    assert tracks[0]['source']==tracks[1]['source']
    p.rev=p.call('scene.patch',base=p.rev,ops=ops,requestKey='pair')['revision']
    return tracks,annotations

def observe(p,tracks,landmarks,*,export=False):
    config={}
    if export:
        location=p.export(p.rev,'voice-pair')
        config=dict(build=p.build)
    else:config=dict(revision=p.rev)
    end=floor(tracks[0]['duration']*60)
    records=[];checks={};peak=0.
    run=p.call('run.start',**config,requestKey='pair/start')['run']
    tick=0
    try:
        for first in range(0,end,32):
            last=min(end,first+32)+1
            step=p.call('run.step',run=run,expectedTick=tick,ticks=last-tick,requestKey='pair/'+str(last))
            tick=step['tick'];assert tick==last,step.get('error')
            block=p.call('play.inspect',run=run)['state']['rows']
            assert len(block)==last-first-1
            records.extend(block)
            checkpoints=p.call('play.actors',run=run,fields=['animation'],limit=48)['rows']
            for i,actor in enumerate(ACTORS):
                row=next(v for v in checkpoints if v['id']==actor)
                keys=row['animation']['morphs'][:4]
                assert [v['target'] for v in keys]==['open','round','spread','seal']
                point=[v['weight'] for v in keys]
                assert dist(point,block[-1][2+4*i:6+4*i])<.00001
            checks[tick]=step['digest']
        assert len(records)==end
        for n,row in enumerate(records):
            assert row[0]==n+2 and abs(row[1]-tracks[0]['sourceRate']*n/60)<=1
            for i,track in enumerate(tracks):
                expected=track['frames'][n][1]
                v=row[2+4*i:6+4*i]
                peak=max(peak,dist(expected,v))
        comparison={}
        for i,actor in enumerate(ACTORS):
            vectors=[r[2+4*i:6+4*i] for r in records]
            observed=articulation(vectors,60,landmarks,source='animation.morphs')
            measured=measure_track(tracks[i],landmarks)
            assert observed['isolated']==measured['isolated']
            comparison[actor]=dict(processor=PROCESSORS[i],metrics=observed)
        result=dict(checks=checks,rows=records,source=tracks[0]['source'],clock='PCM',
            sourceRate=tracks[0]['sourceRate'],morphDelayTicks=1,peakDifference=peak,comparison=comparison,**config)
        if export:result.update(export=str(location))
        save(p,'voice-motion',result)
        print('live',len(records),'ticks','peak',peak,'isolated',
              [comparison[k]['metrics']['isolated'] for k in ACTORS],flush=True)
        assert peak<.002
        return result
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey='end')

if __name__=='__main__':
    p=session()
    observe(p,*prepare(p,int(sys.argv[2])),export='--export' in sys.argv)
