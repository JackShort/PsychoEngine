"""Run the complete ordinary 30-second speech clip after package removal."""
from api import *

SOURCE="""
return {step(f) {
  const n=f.tick
  const actor=f.actors.pilot
  if(n===1)f.sound("welcome",{instance:"narrator",bus:"dialogue"})
  const cursor=f.soundCursor("narrator")
  let last=f.state.last||null
  let count=f.state.count||0
  let error=f.state.error||0
  for(const event of actor.markers||[]) {
    const marker=typeof event==="string"?event:event.name
    if(marker!=="mouth"+count)throw Error("Marker order failed at "+n+" / "+JSON.stringify(event))
    if(!cursor)throw Error("No active cursor")
    const delta=Math.abs(cursor.sourceSample-centers[count]*200)
    error=Math.max(error,delta)
    last={sample:cursor.sourceSample,tick:n,marker}
    count++
  }
  return {state:{last,count,error,tick:n,source:cursor?cursor.sourceSample:0,at:actor.seconds}}
}}
"""

def measure(p):
    assert p.call('plugin.inspect')['plugins']==[]
    data=json.loads((p.temp/'welcome-face.json').read_text())
    stamps=[round(v[0]*60) for v in data['cues']]
    code='const centers='+json.dumps(stamps)+'\n'+SOURCE
    token='baked-voice-'+str(time.time_ns())
    change=[dict(op='component.set',entity='pilot',component='Visual',
            value=dict(kind='model',asset='baked',clip='voiceOnly')),
            dict(op='script.set',id='game',source=code)]
    rev=p.call('scene.patch',base=p.rev,ops=change,requestKey=token+'/change')['revision']
    run=p.call('run.start',revision=rev,requestKey=token)['run']
    t=0;frames={}
    try:
        for n in (16,600,1200,1801):
            probe=p.call('run.step',run=run,expectedTick=t,ticks=n-t,requestKey=token+'/'+str(n))
            t=probe['tick'];assert t==n,(t,n,probe.get('error'))
            data=p.call('play.inspect',run=run)
            state=data['state']
            frames[t]=dict(state=state,cursor=data['soundCursors']['narrator'],digest=probe['digest'])
            print('spoken',state,flush=True)
        assert state['count']==len(stamps) and state['error']<=200
        assert frames[1801]['cursor']['ended']
        save(p,'voice-after-removal',dict(revision=rev,active=False,frames=frames))
    finally:p.call('run.stop',run=run,expectedTick=t,requestKey=token+'/stop')

if __name__=='__main__':measure(reopen())
