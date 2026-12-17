"""Bake deck pose and full dialogue to ordinary assets. Reopen, detach, export, replay."""
from api import *
import posture
from author.bake import bake,recheck

def prepare(p):
    frames=json.loads((p.temp/'trace.json').read_text())
    line=json.loads((p.temp/'welcome-face.json').read_text())
    profile=posture.human()
    # Core playback advances before drawing tick 1. Hold frame 1 through
    # the initial interval and retain the end pose beyond the last sample.
    frames=[dict(frames[0],tick=0),*frames,dict(frames[-1],tick=frames[-1]['tick']+1)]
    take,a=bake(profile,frames,name='holdRail',face='part.face.0',
       markers=[dict(time=n/60,name=tag) for n,tag in
         [(4,'bothDown'),(11,'grip'),(72,'letGo'),(82,'free')]],root='hip',sources=['courier',line['source']])
    dialogue=[dict(tick=j,morphs=entry[0]+[.52,0,entry[3][0],0,0,0,0,0]) for j,entry in enumerate(line['frames'])]
    spoken,b=bake(None,dialogue,name='voiceOnly',face='part.face.0',sources=[line['source']],
      markers=[dict(time=cue[0],name='mouth'+str(i)) for i,cue in enumerate(line['cues'])])
    take['animations']+=spoken['animations'];take['markers'].update(spoken['markers'])
    solution=p.call('models.prepare',base=p.rev,id='baked',source='courier',requestKey='bake-'+str(time.time_ns()),settings=take)
    p.rev=solution['revision']
    save(p,'baked-model',solution)
    errors=recheck(p,'baked','holdRail',profile,frames,[0,5,10,13,26,40,51,76,89],face='part.face.0')
    spoken_errors=recheck(p,'baked','voiceOnly',None,dialogue,[0,15,30,66,202,793,899,1006,1731],face='part.face.0')
    clips=p.call('models.inspect',id='baked',revision=p.rev,table='clips',limit=64)['rows']
    test=dict(take=a,dialogue=b,errors=errors,voice=spoken_errors,clips=clips)
    save(p,'bake',test)
    print('reconstructed',max(e['maxJointM'] for e in errors),max(e['maxMorph'] for e in errors+spoken_errors))
    assert max(e['maxJointM'] for e in errors)<.002
    assert max(e['maxMorph'] for e in errors+spoken_errors)<.002
    return test




def clearance(p,clip='holdRail'):
    from math import sin,cos
    report=[]
    for tick in [12,27,35,45,61,71]:
        t=tick/60
        top=.4+.012*sin(t*2.72)
        for piece in (31,47):
            pose=p.call('models.pose',id='baked',revision=p.rev,table='vertices',clip=clip,
                        seconds=tick/60,piece=piece,limit=250)
            assert pose['total']==len(pose['rows'])
            min_y=min(row['position'][1]+.4-top for row in pose['rows'])
            floor=[row['position'][1]+.4-top for row in pose['rows'] if abs(row['bind'][1])<1e-5]
            report.append(dict(piece=piece,tick=tick,vertices=pose['total'],planeY=top,
                               penetration=max(0,-min_y),lowest=min_y,soleSpread=max(floor)-min(floor)))
    save(p,'clearance',report)
    print('skinned sole peak',max(r['penetration'] for r in report),max(r['soleSpread'] for r in report))
    assert max(abs(r['lowest']) for r in report)<.002 and max(r['soleSpread'] for r in report)<.002

def detach(p):
    ops=json.loads((p.temp/'ops.json').read_text())
    controls=[dict(op='component.remove',entity=o['id'],component='Extensions')
              for o in ops if 'Extensions' in o.get('components',{})]
    controls += [dict(op='component.set',entity='pilot',component='Visual',value=dict(
                       kind='model',asset='baked',clip='holdRail')),
                 dict(op='script.set',id='game',source=(ROOT/'tests/replay.psy').read_text())]
    rev=p.call('scene.patch',base=p.rev,ops=controls,requestKey='remove-bindings')['revision']
    p.rev=p.call('plugin.remove',base=rev,id=build.NAME,requestKey='remove-package')['revision']
    assert not p.call('plugin.inspect')['plugins']
    save(p,'detached',dict(revision=p.rev))


def replay(p,tag='baked',duration=96):
    path=p.export(p.rev,tag)
    token=tag+'-'+str(time.time_ns())
    run=p.call('run.start',build=p.build,requestKey='start-'+token)['run']
    stamps={};clock=0
    try:
        for tick in [12,15,21,24,27,35,45,53,65,86,duration]:
            record=p.call('run.step',run=run,expectedTick=clock,ticks=tick-clock,requestKey=token+'-advance-'+str(tick))
            clock=record['tick'];assert tick==clock,record
            actor=p.call('play.actors',run=run,id='pilot')['rows'][0]
            state=p.call('play.inspect',run=run)['state']
            assert not actor.get('extensions') and actor['clip']=='holdRail'
            stamps[tick]=dict(digest=record['digest'],state=state,time=actor['seconds'])
            if tick==27:snapshot=p.call('run.snapshot',run=run,expectedTick=tick,requestKey=token+'-save-baked')['snapshot']
        take=p.call('run.recording',run=run)['recording']
        save(p,'recording-'+tag,take)
        for restore,method,extra in [(27,'restore',dict(snapshot=snapshot)),(15,'seek',dict(tick=15))]:
            resumed=p.call('run.'+method,run=run,expectedTick=clock,requestKey=token+'-baked-'+method,**extra)
            clock=resumed['tick']
            assert resumed['digest']==stamps[restore]['digest']
            record=p.call('run.step',run=run,expectedTick=restore,ticks=duration-restore,requestKey=token+'-resume-'+method)
            clock=record['tick'];assert record['digest']==stamps[duration]['digest']
        save(p,tag,dict(build=p.build,export=str(path),checks=stamps))
        print('baked playback',p.build,stamps[duration])
        assert stamps[duration]['state']['count']==4
    finally:p.call('run.stop',run=run,expectedTick=clock,requestKey='stop-'+tag)


if __name__=='__main__':
    p=reopen();prepare(p);clearance(p);detach(p);replay(p)
