"""Run the same world with the hull wake on and off. Sample both at the
exact station coordinates and pose of the emitting run, including side flare."""
import argparse,hashlib,json,os,shutil
from pathlib import Path
import waterplane as wp
from waterplane import gb

def read(path):
    return json.loads(path.read_text())

def off(p,k,frames):
    tag='off/'+str(k)
    run=p.call('run.start',build=p.build,requestKey=tag+'/start')['run']
    p.call('script.run',source="""
for(const c of ctx.input.cmds){
    await call("run.input",{run:ctx.input.run,command:c,expectedTick:0,requestKey:ctx.task+"/"+c.id})
}
return true""",input=dict(run=run,cmds=wp.helm(k)),requestKey=tag+'/inputs')
    result=[]
    for j in range(0,len(frames),10):
        points=[dict(tick=f['tick'],points=f['points']) for f in frames[j:j+10]]
        batch=p.call('script.run',source="""
const {run,points}=ctx.input
const out=[]
for(const record of points){
 const tick=record.tick
 const r=await call('run.step',{run,expectedTick:tick-6,ticks:6,requestKey:ctx.task+'/step'+tick})
 const a=await call('play.actors',{run})
 let ship
 for(const q of a.rows)if(q.id==='packet')ship=q
 const w=await call('water.query',{run,points:record.points})
 if(w.tick!==tick||r.tick!==tick)throw Error('no emission tick mismatch')
 const water=w.samples.map(s=>[s.height,...s.velocity,...s.normal])
 out.push({tick,translation:ship.translation,rotation:ship.rotation,digest:r.digest,water})
}
return out""",input=dict(run=run,points=points),requestKey=tag+'/queries'+str(j))['result']
        result.extend(batch)
    p.call('run.stop',run=run,expectedTick=300,requestKey=tag+'/stop')
    for on,disabled in zip(frames,result):
        assert on['tick']==disabled['tick']
        for key in ['translation','rotation']:
            assert on[key]==disabled[key],(k,on['tick'],key,on[key],disabled[key])
    print('emission off',k,len(result),'positions identical',flush=True)
    return result
if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    args=parser.parse_args()
    job=args.output.resolve()
    sdk=hashlib.sha256((Path(os.environ['ENGINE_HOME'])/'sdk.json').read_bytes()).hexdigest()
    job.mkdir(parents=True,exist_ok=True)
    if not (job/'native.json').is_file():
        with gb.sandbox() as p:
            rev,sha=wp.compose(p)
            dist=p.export(rev)
            runs=[wp.native(p,k,full=True) for k in range(len(wp.WEATHER))]
            shutil.copytree(dist,job/'web')
            gb.write(job/'native.json',dict(build=p.build,release=sha,sdk=sdk,
                     stations=wp.STATIONS+wp.EDGES,runs=runs))
    with gb.sandbox() as p:
        rev,sha=wp.compose(p,emitting=False)
        native=read(job/'native.json')
        assert sha==native['release'] and sdk==native['sdk']
        p.export(rev)
        results=[off(p,k,trial['frames']) for k,trial in enumerate(native['runs'])]
        gb.write(job/'disabled.json',dict(build=p.build,release=sha,sdk=sdk,runs=results))
