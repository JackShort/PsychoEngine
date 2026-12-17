"""Exercise the installed authoring host through CLI, Psychoscript and MCP.

Use an isolated plugin workspace with its public shared test helper. This creates
a new blank project below the requested output folder and never publishes it.
"""
from pathlib import Path
import base64
import hashlib
import json
import os
import subprocess
import sys
PKG=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(PKG/'tests'))
from api import build,save
from author.database import database
from coverage import collection,POINTS
import proof
ID=build.NAME
assert ID=='character-animation'
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def rpc(p,method,params):
    init={'protocolVersion':'2025-11-25','capabilities':{},'clientInfo':{'name':'character-tools','version':'1'}}
    items=[dict(jsonrpc='2.0',id=1,method='initialize',params=init),
           dict(jsonrpc='2.0',method='notifications/initialized',params={}),
           dict(jsonrpc='2.0',id=2,method=method,params=params)]
    proc=subprocess.run([p.binary,'mcp','--session',p.session,'--tools','plugin'],env=p.env,cwd=p.temp,
        input='\n'.join(json.dumps(v) for v in items)+'\n',text=True,capture_output=True,timeout=120,check=True)
    result=next(v['result'] for v in map(json.loads,proc.stdout.splitlines()) if v.get('id')==2)
    if result.get('isError'):raise ValueError(str(result)[:600])
    if method=='tools/list':return result['tools']
    return result.get('structuredContent') or json.loads(result['content'][0]['text'])
def artifact(p,ref):
    first=p.call('artifact.read',id=ref['id'])
    if isinstance(first['data'],(dict,list)):return first['data']
    data=bytearray()
    while len(data)<ref['bytes']:
        part=p.call('artifact.read',id=ref['id'],offset=len(data),bytes=262144)
        chunk=base64.b64decode(part['data'])
        assert chunk
        data.extend(chunk)
    assert len(data)==ref['bytes']
    return json.loads(data)
class Check:
    def __init__(self,p):
        self.p=p
        self.results={}
        p.rev=proof.install(p,p.base)
        installed=json.loads((p.temp/'package.json').read_text())
        self.release=installed['release']['sha256']
        self.guest=installed['sha256']
        assert self.guest==sha(PKG/'lib/character-animation.wasm')
        inventory=p.call('plugin.tools',id=ID)
        self.dynamic={item['method']:item['mcp'] for item in inventory['rows']}
        assert set(self.dynamic)=={'create','describe','validate','edit','compile','probe'}
        listed={tool['name']:tool for tool in rpc(p,'tools/list',{})}
        assert all(listed[v]['inputSchema']['properties']['session']['const']==p.session for v in self.dynamic.values())
        assert all(row['sha256']==self.release for row in inventory['rows'])
        save(p,'discovery',inventory)
    def receipt(self,key,r):
        assert r['sha256']==self.release and r['revision']==self.p.rev
        assert 'config' not in r['files']
        assert 0<r['cost']['fuel']<=r['cost']['fuelLimit']
        assert r['cost']['memoryBytes']<=1024*65536
        assert self.p.call('session.attach')['revision']==self.p.rev
        self.results[key]=dict(method=r['method'],cost=r['cost'],products={k:m['digest'] for k,m in r['files'].items()})
        return r
    def call(self,key,method,args=None,docs=None,via='cli'):
        kw=dict(args=args or {},files=[dict(id=k,document=v) for k,v in (docs or {}).items()],requestKey=key)
        if via=='mcp':
            r=rpc(self.p,'tools/call',dict(name=self.dynamic[method],arguments=dict(session=self.p.session,**kw)))
        elif via=='psy':
            assert not kw['files']
            source='const methods=(await studio().plugin("character-animation")).methods;return await methods.'+method+'(ctx.input)'
            r=self.p.call('script.run',source=source,input=kw['args'],requestKey=key)['result']
        else:
            r=self.p.call('plugin.cook',id=ID,sha256=self.release,method=method,**kw)
        assert r['method']==method
        return self.receipt(key,r)
    def commit(self,doc,r,expected=None):
        p=self.p
        plan=dict(base=p.rev,id=ID,document=doc,invocation=r['invocation']['id'],source=r['files']['source']['id'])
        if expected:plan['expected']=expected
        dry=p.call('plugin.apply',dryRun=True,**plan)
        assert not dry['details']['active'] and dry['details']['compiled'] is None
        assert p.call('session.attach')['revision']==p.rev
        if expected:
            wrong=dict(plan,expected='0'*64)
            try:p.call('plugin.apply',dryRun=True,**wrong)
            except RuntimeError:pass
            else:raise AssertionError('stale document digest was accepted')
            assert p.call('session.attach')['revision']==p.rev
        done=p.call('plugin.apply',requestKey='save/'+doc+'/'+r['method'],**plan)
        p.rev=done['revision']
        current=p.call('plugin.documents',id=ID,document=doc)['rows'][0]
        assert current['digest']==done['details']['digest']==dry['details']['digest']
        assert current['release']==self.release and current['method']==r['method']
        return current
    def run(self,cooked):
        case=artifact(self.p,cooked['files']['case'])
        records=[self.p.call('plugin.run',id=ID,case=case)['report'] for _ in range(2)]
        a,b=records
        assert a['methods']==b['methods'] and a['entities']==b['entities']
        return a['methods'][-1]['result']
def exercise_attention(p,request):
    """Resolve a real ordinary Visual through its pinned mesh and inspect its result."""
    info=p.call('models.mesh',id='body',table='nodes',revision=p.rev,limit=1)
    p.rev=p.call('plugin.animation.bind',base=p.rev,asset='body',meshId=info['meshId'],requestKey='pin')['revision']
    step='''return {step(f){
      const e=f.extension("character-animation")
      const plan=e.read("lead","AttentionPlan")
      const gaze=e.read("lead","Attention")
      return {state:{tick:f.tick,active:plan.active.filter(v=>v).length,paired:plan.active.includes('peer'),actors:e.members("Attention").length,
                     solved:gaze.sampleTick,requested:gaze.requested}}
    }}'''
    ops=[dict(op='game.set',field='play.sdk',value=dict(version=1,actorView='none')),
         dict(op='script.set',id='game',source=step)]
    assert not request['apply'] and request['part']=='Visual'
    for i,name in enumerate(request['actors']):
        ops.append(dict(op='create',id=name,at=[i-1,0,0],
            components=dict(Driver={},Visual=dict(kind='model',asset='body',clip='pause'))))
    p.rev=p.call('scene.patch',base=p.rev,requestKey='preview-actors',ops=ops)['revision']
    script=(PKG/'cook/attention.psy').read_text()
    preview=p.call('script.run',source=script,input=request,requestKey='preview-plan')['result']
    assert preview['mode']=='preview' and preview['count']==3 and p.call('session.attach')['revision']==p.rev
    placed=p.call('script.run',source=script,input=dict(request,apply=True),requestKey='attach-plan')['result']
    assert placed['count']==3 and placed['mode']=='attached'
    p.rev=placed['revision']
    p.call('script.run',source=script,input=dict(request,apply=True),requestKey='reject-replacement',reject='Existing binding')
    assert p.call('session.attach')['revision']==p.rev
    run=p.call('run.start',revision=p.rev,requestKey='start')['run']
    tick=0
    try:
        r=p.call('run.step',run=run,expectedTick=tick,ticks=18,requestKey='advance')
        tick=r['tick']
        state=p.call('play.inspect',run=run)['state']
        assert state['active']==2 and state['paired'] and state['actors']==3 and state['tick']==18 and state['solved']>0
        print('Attention actors',state['actors'],'active',state['active'],'pose tick',state['solved'],flush=True)
        return state
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey='stop')

def check_profile(profile):
    """Read compiled component vectors directly in the offline helpers."""
    from author.animation import observation
    from author.bake import bake
    from author.profiles import joint_index
    rig=profile['rig']
    n=rig['joints']
    pos=[p[:3] for p in rig['bind'][:n]]
    rot=rig['frame'][:n]
    pose=dict(source='rest',status=1,capture=True,finalTick=1,finalPose=pos,finalOrientation=rot)
    actor=dict(id='rest',translation=[0,0,0],rotation=[0,0,0,1],
               extensions={ID:dict(PoseInput=pose,Posture={})})
    sample=observation(actor,profile,1)
    assert sample['points'].keys()==profile['effectors'].keys()
    frames=[dict(tick=t,positions=pos,rotations=rot) for t in [1,2]]
    _,audit=bake(profile,frames,name='rest')
    assert audit['keys']==4*n
    for bad in [True,-1,n,.5,None,'2',float('nan')]:
        try:joint_index(bad,n,'sample')
        except ValueError:continue
        raise AssertionError('bad joint index accepted')

def run_suite(out):
    out.mkdir(exist_ok=False)
    p=build.guestbuild.Project(out)
    c=Check(p)
    d=c.call('describe','describe',via='mcp')
    assert d['report']['version']==1
    source=c.call('guide','create',dict(preset='guide',id='porterRig'),via='psy')
    doc=c.commit('porter',source)
    assert doc['value']['id']=='porterRig'
    key=dict(source='porter')
    edit=c.call('swing','edit',dict(expectedSha256=source['report']['sourceSha256'],
        replace=[dict(path=['chains',0,'swing'],value=1.21)]),key,via='mcp')
    updated=c.commit('porter',edit,doc['digest'])
    assert updated['value']['chains'][0]['swing']==1.21
    valid=c.call('rig-check','validate',docs=key)
    assert valid['report']['jointCount']==16 and valid['files']=={}
    rig=c.call('rig','compile',docs=key)
    profile=artifact(p,rig['files']['profile'])
    assert profile['rig']==artifact(p,rig['files']['entities'])[0]['components']['Rig']
    check_profile(profile)
    foot=c.run(c.call('grip','probe',dict(effector='palmL',target=[.405,1.235,.46]),key,via='mcp'))
    assert foot['converged'] and foot['error']<.01
    print('Edited and validated rig',foot['error'],flush=True)
    voice=c.call('dialogue','create',dict(preset='dialogue'),via='psy')
    c.commit('dialogue',voice)
    cue=c.run(c.call('closure','probe',dict(time=.85),dict(source='dialogue')))
    assert cue['delivered']==2 and cue['cue']==5 and cue['mouth'][3]>.99
    over=c.call('long','compile',dict(source=dict(version=1,kind='speech',id='line',fps=100,duration=81.91,cues=[[1,'OH',.11]])))
    assert over['report']['frames']==8192 and over['report']['pages']==128
    print('Authored cue',cue['cue'],'max speech fuel',over['cost']['fuel'],flush=True)
    watch=c.call('attention','create',dict(preset='attention'))
    c.commit('watch',watch)
    preview=c.call('watch-plan','compile',docs=dict(source='watch'))
    request=artifact(p,preview['files']['request'])
    assert not request['apply'] and preview['report']['steadyUpperBound']==2
    print('Ready for attention preview',preview['report']['fadeUpperBound'],flush=True)
    # Exercise both model-table capture and large multi-document assembly.
    asset,clips=collection()
    p.rev=p.call('models.prepare',base=p.rev,requestKey='prepare',**asset)['revision']
    expected,_=database(p,asset['id'],p.rev,clips,POINTS,POINTS[:2],fallback='pause',required=list(range(1,8)),contact_bounds=True)
    descriptors=dict(version=1,kind='motion',id='phases',asset=asset['id'],digest=expected['digest'],
                     clips=clips,contactBounds=True,features=POINTS,contacts=POINTS[:2],fallback='pause',required=list(range(1,8)))
    assembly=dict(source='locomotion')
    master=c.call('motion','create',dict(source=descriptors))
    assert master['report']['requiresSamples']
    c.commit('locomotion',master)
    capture=(PKG/'cook/capture.psy').read_text()
    for i in range(3):
        selected=clips[i*5:i*5+5]
        field='samples'+(str(i+1) if i else '')
        part=dict(descriptors,id='clipset'+str(i),clips=selected,fallback=selected[0]['name'])
        rows=p.call('script.run',source=capture,input=part,requestKey='models/'+field)['result']
        assert rows['source']['contactBounds']
        assert rows['revision']==p.rev and rows['bytes']<524288
        result=c.call('capture/'+field,'create',dict(source=rows['source']))
        c.commit(field,result)
        assembly[field]=field
        print('Captured',field,rows['bytes'],flush=True)
    compiled=c.call('index','compile',docs=assembly)
    assert compiled['report']['samples']==expected['samples'] and expected['samples']>=1024
    assert compiled['report']['missingActions']==[7]
    assert compiled['report']['analysis']['recover']['segments']==3
    assert compiled['report']['pages']==expected['entities'][0]['components']['Library']['count']
    assert compiled['report']['contactIndexBytes']==512
    assert compiled['report']['componentBytes']==expected['bytes']
    installed_index=artifact(p,compiled['files']['entities'])[0]['components']['ContactIndex']
    assert installed_index==expected['entities'][0]['components']['ContactIndex']
    print('Index',compiled['report']['samples'],'fuel',compiled['cost']['fuel'],flush=True)
    queries={'rightFoot':dict(velocity=[0,1.25],action=2,style=1,mandatory=2),
       'missing':dict(velocity=[0,0],style=24),
       'first':dict(velocity=[0,0],action=6,distance=.19,segment=1,pages=4),
       'third':dict(velocity=[0,0],action=6,distance=.19,segment=3,pages=4),
       'steep':dict(velocity=[0,6.1],facing=[1,0],action=2,slope=[.95,0])}
    observed={}
    for name,args in queries.items():
        r=c.run(c.call(name,'probe',args,assembly,via='mcp' if name=='first' else 'cli'))
        r['clip']=expected['clips'][int(r['state'][0][0])]
        observed[name]=r
        print('Selector',name,r['clip'],r['state'][0][2],flush=True)
    assert int(observed['rightFoot']['state'][1][0])&2
    assert observed['missing']['clip']=='pause' and observed['missing']['state'][1][2]>0
    assert observed['first']['state'][0][2]<.52 and observed['third']['state'][0][2]>.74
    assert abs(observed['steep']['correction'][1][2]-.48)<1e-5
    # The owner can be far away. Reserving one member carries its partner.
    paired_request=dict(request,plan=dict(request['plan'],pairs=[['lead','peer']],changes=2,radius=.5,headingHistory=True))
    authored=dict(paired_request,kind='attention',version=1,id='paired')
    authored.pop('apply')
    baked=c.call('partners','compile',dict(source=authored),via='mcp')
    assert baked['report']['pairs']==1 and baked['report']['reserved']==2
    assert baked['report']['fadeUpperBound']==2
    resolved=artifact(p,baked['files']['request'])
    assert resolved==paired_request
    attention=exercise_attention(p,resolved)
    final=p.call('plugin.documents',id=ID)
    assert final['total']==7 and all(not row['active'] for row in final['rows'])
    save(p,'checked',dict(release=c.release,runtime=c.guest,cook=sha(PKG/'bin/cook.wasm'),sdk=os.environ.get('PIN'),
         checks=c.results,contactIndex=installed_index,solved=foot,voice=cue,attention=attention,selectors=observed,documents=final['total']))
    print('Passed',len(c.results),'installed authoring calls across CLI, MCP and Psychoscript')

def capacity(out):
    """Stress a synthetic index independently of prepared model assets."""
    out.mkdir(exist_ok=False)
    p=build.guestbuild.Project(out)
    c=Check(p)
    features=[f'joint{n}' for n in range(8)]
    clips=[dict(name=f'walk{n}',action=2) for n in range(4)]
    tracks={}
    for j,clip in enumerate(clips):
        frames=[]
        for f in range(513):
            points={key:[.1*k+.0005*f,.21*k+.01875*(f%24),.09*k-.0001*f] for k,key in enumerate(features)}
            frames.append(dict(seconds=f/64,looping=True,path=[0,(j+1)*f/64,0],points=points,contacts=features[::2]))
        tracks[clip['name']]=frames
    digest=hashlib.sha256(json.dumps(tracks,sort_keys=True,separators=(',',':')).encode()).hexdigest()
    master=dict(id='set',kind='motion',version=1,asset='generated',digest=digest,
                features=features,contacts=features,clips=clips,fallback='walk0')
    parts=dict(source='library')
    c.commit('library',c.call('master','create',dict(source=master)))
    for j,clip in enumerate(clips):
        key='samples'+(str(j+1) if j else '')
        name=clip['name']
        item=dict(master,id='part'+str(j),clips=[clip],fallback=name,rows={name:tracks[name]})
        c.commit(key,c.call('create'+str(j),'create',dict(source=item)))
        parts[key]=key
    for method in ('validate','compile','probe'):
        result=c.call(method,method,docs=parts)
        assert result['report']['pages']==128 and result['report']['samples']==2048
        print(method,'fuel',result['cost']['fuel'],'bytes',result['cost']['memoryBytes'],flush=True)
        if method=='probe':assert c.run(result)['found']
    save(p,'capacity',dict(synthetic=True,release=c.release,runtime=c.guest,tools=sha(PKG/'bin/cook.wasm'),
                           sdk=os.environ.get('PIN'),checks=c.results))

if __name__=='__main__':
    import argparse
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--limits',action='store_true',help='Test the 128-page capacity in another blank project')
    args=parser.parse_args()
    args.output.mkdir(exist_ok=False,parents=True)
    run_suite(args.output.resolve()/'main')
    if args.limits:capacity(args.output.resolve()/'capacity')
