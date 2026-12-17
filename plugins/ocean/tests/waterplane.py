"""Freely steered vessels with independent native water.query observations.

Author one unmodified packet through public Psychoscript. The helm and
weather use different seeds in each run. No command ever sets an actor pose.
"""
from pathlib import Path
import argparse,json,shutil,subprocess,sys
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from scenes import passage
from build import guestbuild as gb,ROOT,PERMISSIONS

# Distances in half-lengths and half-beams. The shoulder and trail stations
# are outside the hull and measure the waves that should remain visible.
STATIONS=[('bow',.93,0),('bow',.78,.23),('bow',.78,-.23),
          ('aft',-.88,0),('aft',-.88,-.48),('aft',-.88,.48)]
for side,name in [(-1,'port'),(1,'starboard')]:
    STATIONS.extend([(name,-.5,side*.74),(name,0,side*.88),(name,.45,side*.72),
                     ('shoulder',.7,side*1.12),('shoulder',-.74,side*1.18),('shoulder',0,side*1.4),
                     ('trail',-1.65,side*.82),('distant',0,side*5.7),('distant',.95,side*5.7)])
STATIONS.extend([('trail',u,0)for u in (-1.25,-1.65,-2.2,-2.75)])
# Additional stations on the actual rendered packet. Resolve the moving
# intersection against the independent CPU surface, including plank flare.
EDGES=[('waterline',u,v)for u in(-.9,-.5,0,.5,.9)for v in(-1,1)]
EDGES.extend([('transom',-1,v)for v in(-.75,0,.75)])
EDGES.append(('stem',1,0))
WEATHER=[
    dict(seed=11,current=[-.32,.23],wind=[-9,2]),
    dict(seed=307,current=[-3.5,1.1],wind=[8,5]),
    dict(seed=9321,current=[2.4,-2.3],wind=[-6,-10]),
    dict(seed=599,current=[-5.4,-.6],wind=[-13,2])]
# At T=6 the keys select a preset. Thrust, helm and camera inputs follow.
SELECT=[{},{'port':1},{'starboard':1},{'sail':1}]
CONTROLS=[
    [(18,1,0),(72,1,1),(192,1,-1),(273,0,0)],
    [(18,1,-1),(135,1,1),(219,1,0),(260,0,0)],
    [(18,0,0),(54,1,1),(180,1,-1),(255,1,1)],
    [(18,1,0),(88,1,1),(224,1,0),(272,0,0)]]

def helm(scenario):
    inputs=[(2,SELECT[scenario]),(9,{})]
    for tick,thrust,angle in CONTROLS[scenario]:
        keys={'sail':thrust}
        if angle:keys['port'if angle==1 else 'starboard']=1
        inputs.append((tick,keys))
    for t in [47,141,231]:
        prev=next(k for at,k in reversed(inputs) if at<t)
        inputs.extend([(t,{**prev,'view':1}),(t+2,prev)])
        inputs.sort()
    return [dict(id='helm'+str(tick),tick=tick,action='input',input=k)for tick,k in inputs]

def compose(p, *, emitting=True):
    library=(p.binary.parent/'examples/programs/lib/scene.psy').read_text()
    receipt=p.call('plugin.package.inspect',path=str(ROOT))['release']
    assert set(receipt['permissions'])==PERMISSIONS
    game=(ROOT/'examples/passage.game.psy').read_text()
    start=game.index(' if(f.tick===1')
    end=game.index(' const body=',start)
    game=game[:start]+'''
 if(f.tick===6){
   const forcing=('''+json.dumps(WEATHER)+''')[k.sail?3:(k.starboard?2:(k.port?1:0))]
   e.methods.configure("sea",{level:0,wind:forcing.wind,weather:0,fetch:120000,
     current:forcing.current,swellA:[-1,.34,1.11,36],swellB:[-.66,-.82,.37,21],
     seed:forcing.seed,sources:511,foamLife:1})
 }
'''+game[end:]
    # One crossing runs astern under negative thrust.
    assert '132000*(k.sail||0)' in game
    game=game.replace('132000*(k.sail||0)','(e.methods.status().seed===9321?-340000:132000)*(k.sail||0)')
    inputs=dict(gameplay=game,data=dict(id='ocean',version=receipt['version'],
             path=str(ROOT),sha256=receipt['sha256'],allow={'ocean':sorted(PERMISSIONS)}))
    scene=passage()
    if not emitting:
        # A solitary emitter rejects its own pressure when computing
        # forces. A zero source must therefore follow the same trajectory.
        assert scene.count('Hull:{}')==1
        scene=scene.replace('Hull:{}','Hull:{wake:0}')
    result=p.call('script.run',source=library+'\n'+scene,input=inputs,requestKey='waterplane/build')['result']
    return result['revision'],receipt['sha256']

# Probe world points projected from the actual 3D body, including heel and
# trim. Native queries are run-bound so their tick equals the GPU readback.
PROBE='''
const {run,first,n,stations,edges}=ctx.input,checks=[]
for(let j=0;j<n;j++){
 const t=first+j*6
 const {digest,tick}=await call("run.step",{run,expectedTick:t,ticks:6,requestKey:ctx.task+"/step"+t})
 const bodies=await call("play.actors",{run})
 let ship
 for(const a of bodies.rows)if(a.id==="packet")ship=a
 const {translation,rotation,velocity,angularVelocity}=ship
 const [x,y,z]=translation
 const [a,b,c,d]=rotation
 const fx=1-2*(b*b+c*c),fz=2*(a*c-d*b),rx=2*(a*c+d*b),rz=1-2*(a*a+b*b)
 const points=stations.map(([name,u,v])=>[x+8*u*fx+2.5*v*rx,0,z+8*u*fz+2.5*v*rz])
 const fy=2*(a*b+d*c),ry=2*(b*c-d*a)
 const ux=2*(a*b-d*c),uy=1-2*(a*a+c*c),uz=2*(b*c+d*a)
 function edge(index,v){
   const [name,u,side]=edges[index],s=.5+.5*u
   const width=.1+2.52*(1-s*s*s*s)*(.72+.28*Math.sin(Math.PI*s))
   const h=v+1.25*u*u*u*u
   const beam=side*width*Math.min(1,.68+.18*(v+2))
   return [x+8*u*fx+beam*rx+h*ux,y+8*u*fy+beam*ry+h*uy,z+8*u*fz+beam*rz+h*uz]
 }
 let level=edges.map(()=>0)
 for(let iter=0;iter<2;iter++){
   const stations=level.map((v,i)=>edge(i,v))
   const q=await call("water.query",{run,points:stations})
   level=level.map((v,i)=>Math.max(-3,Math.min(2.87,v+(q.samples[i].height-stations[i][1])/Math.max(.25,uy))))
 }
 for(let k=0;k<level.length;k++)points.push(edge(k,level[k]))
 const query=await call("water.query",{run,points})
 if(query.tick!==tick||tick!==t+6)throw Error("unaligned observation")
 const water=query.samples.map(s=>ctx.input.full?
   [s.height,...s.velocity,...s.normal]:[s.height,s.velocity[1],...s.normal])
 checks.push({tick,digest,translation,rotation,velocity,angularVelocity,points,water,level})
}
return checks
'''

def native(p,k, *, full=False):
    tag='channel/'+str(k)
    cmds=helm(k)
    run=p.call('run.start',build=p.build,requestKey=tag+'/start')['run']
    p.call('script.run',source="""
for(const c of ctx.input.cmds){
    await call("run.input",{run:ctx.input.run,command:c,expectedTick:0,requestKey:ctx.task+"/"+c.id})
}
return true""",input=dict(run=run,cmds=cmds),requestKey=tag+'/inputs')
    frames=[]
    for first in range(0,300,60):
        rows=p.call('script.run',source=PROBE,input=dict(run=run,stations=STATIONS,edges=EDGES,full=full,first=first,n=10),
                    requestKey=tag+'/probe'+str(first))['result']
        frames.extend(rows)
    p.call('run.stop',run=run,expectedTick=300,requestKey=tag+'/stop')
    print(k,'seed',WEATHER[k]['seed'],'final position',frames[-1]['translation'],flush=True)
    return dict(commands=cmds,weather=WEATHER[k],frames=frames)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--browser',action='store_true')
    args=parser.parse_args()
    out=args.output.resolve()
    out.mkdir(parents=True)
    with gb.sandbox()as p:
        rev,sha=compose(p)
        dist=p.export(rev)
        runs=[native(p,k)for k in range(len(WEATHER))]
        gb.write(out/'native.json',dict(build=p.build,release=sha,stations=STATIONS+EDGES,runs=runs))
        shutil.copytree(dist,out/'web')
    if args.browser:subprocess.run(['node',HERE/'waterplane.mjs',out],check=True)
