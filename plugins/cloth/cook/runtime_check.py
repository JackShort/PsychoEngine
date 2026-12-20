"""Exercise the installed guest against artifacts of a separately built pure authoring module."""
from pathlib import Path
import os, sys, json, math, subprocess, hashlib, argparse

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("runtime",type=Path,help="Reviewed Cloth package folder containing plugin.json and tests")
parser.add_argument("report",type=Path,help="New result path outside both packages")
parser.add_argument("--lock",required=True,help="Expected package SHA-256")
parser.add_argument("--expect",default=os.environ.get("PIN"),help="Expected public SDK SHA-256")
args=parser.parse_args()
runtime=args.runtime.resolve()
lab=Path(__file__).resolve().parents[1]
harness=lab.parents[1]/"tools/cookcheck.mjs"
report=args.report.resolve()
if not args.expect:parser.error("Supply the pin for the SDK or set PIN")
if lab in report.parents or runtime in report.parents or report.exists():
    parser.error("Choose a fresh report path outside both packages")
report.parent.mkdir(parents=True,exist_ok=True)
sys.path.insert(0,str(runtime/"tests/plugins"))
from verify import add, guestbuild, verify_sdk, ROOT
from numerics import actor, probe, method, banner, sail, mantle, curtain, mesh_net, prepare, sheet
from examples.yard.assets import curved
from records import compact

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


assert ROOT==runtime
kit=verify_sdk(Path(os.environ["ENGINE_HOME"]),args.expect)
assert sha(lab/'cook/presets.json')==sha(ROOT/'cook/presets.json')
control=json.loads((lab/'cook/controls.json').read_bytes())
contract=json.loads((ROOT/'plugin.json').read_bytes())['wasm']['manifest']['simulation']['components']
for name,fields in control.items():
    for field,rule in fields.items():
        expect=contract[name]['fields'][field]
        assert rule==(expect['count'] if name.startswith('Mini') else expect),(name,field)

def resolve(method,**args):
    payload=json.dumps(args,separators=(',',':'),allow_nan=False)
    return json.loads(subprocess.check_output(['node',str(harness),str(lab),method,payload]))

def close(a,b,tol=2e-8):
    if isinstance(a,(list,tuple)):return isinstance(b,(list,tuple)) and len(a)==len(b) and all(close(x,y,tol) for x,y in zip(a,b))
    if isinstance(a,dict):return isinstance(b,dict) and set(a)==set(b) and all(close(a[k],b[k],tol) for k in a)
    if isinstance(a,bool):return a is b
    if isinstance(a,(int,float)):return isinstance(b,(int,float)) and abs(a-b)<=tol
    return a==b

def compare(name,out,python):
    r=out['report']
    a=out['files']['records']; b=python['records']
    assert r['counts']==python['report']['counts'],name
    assert close(r['massKg'],python['report']['massKg']),name
    assert close(r['areaM2'],python['report']['simulation']['areaM2']),name
    if r['layout']=='mini':b=compact(b)
    prefix='Mini' if r['layout']=='mini' else ''
    eq=[]
    for key in ('Surface','Textile','Anchors','Stitches','Render'):
        record=prefix+key
        if record not in a:
            assert record not in b,(name,key)
            continue
        for field,val in a[record].items():
            if field in ('binding','topology','mapA','mapB'):continue
            expected=b[record].get(field)
            assert close(val,expected),(name,record,field,str(val)[:145],str(expected)[:145])
            eq.append(record+'.'+field)
    for field in ['nodes','faces','panels','edgeGroups','groups','attachments','seams','renderSources']:
        left,right=out['files']['ids'][field],python['ids'][field]
        assert close(left,right),(name,field,str(left)[:150],str(right)[:150])
        eq.append('ids.'+field)
    # Different identity mappings can choose equivalent faces around one vertex.
    # Evaluate each mapping against the original vertex, independent of its face ID.
    errors=[]
    for fixture in (a,b):
        render,surface=fixture[prefix+'Render'],fixture[prefix+'Surface']
        for vertex,(tri,b1,b2,h) in zip(out['files']['ids']['renderSources'],render['mapA']+render.get('mapB',[])):
            tri=int(tri)
            p,q,t=[surface['rest'][i] for i in surface['faces'][tri*3:tri*3+3]]
            ref=surface['rest'][out['files']['ids']['nodes'][vertex]]
            errors.append(abs(h)+math.dist(ref,[x*(1-b1-b2)+y*b1+z*b2 for x,y,z in zip(p,q,t)]))
    assert max(errors)<1.e-8
    return dict(matchingFields=eq,maximumMapErrorM=max(errors),massKg=r['massKg'],counts=r['counts'])

def install_compare(p,name,result,reference=None):
    r=result['report']; files=result['files']
    assert r['probeAvailable']
    assert files['probe']['case']['entities'][0]['components']==files['records']
    raw=p.call('plugin.run',**files['probe'])['report']
    assert raw['tick']==3
    budget=raw['methods'][0]['result']
    assert budget['work']==r['cost']['work'],(name,budget,r['cost'])
    assert budget['topology']==r['topology'] and budget['binding']==r['binding']
    assert abs(budget['mass']-r['massKg'])<max(1e-5,2e-6*r['massKg']),(name,budget['mass'],r['massKg'])
    for key,prop in [('vertices','nodes'),('triangles','triangles'),('renderVertices','renderVertices'),('renderFaces','renderFaces')]:
        assert budget[key]==r['counts'][prop]
    row=dict(sourceSha256=r['sourceSha256'],assetSha256=r['assetSha256'],layout=r['layout'],
          massKg=r['massKg'],liveMassKg=budget['mass'],work=budget['work'],state=raw['stateDigest'],
          peak=max(h['postPhysics']['fuel'] for h in raw['hooks']))
    if reference:row['offline']=compare(name,result,reference)
    print(name,row['layout'],'mass',round(row['liveMassKg'],6),'work',row['work'],'fuel',row['peak'],flush=True)
    return row

references=dict(
    banner=banner(),
    sheet=prepare(sheet(),material=dict(preset='cotton'),attachments=[dict(id='rail',group='rail')]),
    cape=mantle(),sail=sail(),curtain=curtain(),net=mesh_net())
fixtures={}
for name,ref in references.items():fixtures[name]=(resolve('create',preset=name),ref)
mini={'schema':1,'preset':'sheet','shape':{'columns':2,'rows':2}}
m=prepare(sheet(2,2),material=dict(preset='cotton'),attachments=[dict(id='rail',group='rail')])
fixtures['mini']=(resolve('compile',source=mini),m)
fixtures['maxNodes']=(resolve('create',preset='sheet',shape=dict(columns=11,rows=7)),None)
fixtures['weighted']=(resolve('edit',source=mini,patch=dict(
        maps=[dict(property="warp",value=.45,edgeGroup="hem"),dict(property="density",value=.5,group="rail")],
        solver=dict(continuous=True,sceneContact=True,contactBudget=18))),None)
raw=dict(positions=[[0,0,0],[0,-1,0],[1,0,0],[1,-1,0]],triangles=[[0,1,2],[2,1,3]],
         ids=["a","b","c","d"],groups=dict(top={"a":.7,"c":1}),
         cornerUV=[[[0,0],[0,1],[.4,0]],[[.6,0],[.6,1],[1,1]]])
fixtures['islands']=(resolve('create',mesh=raw,attachments=[dict(id='tie',group='top')]),
            prepare(raw,material=dict(preset='cotton'),attachments=[dict(id='tie',group='top')]))
external=curved(2,5,force=40)
fixtures['importedSeams']=(resolve('create',mesh=external),prepare(external,material=dict(preset='cotton')))
fixtures['autoLow']=(resolve('create',preset='sheet',shape=dict(columns=3,rows=3),solver=dict(authority=False,quality=1,iterations=6,substeps=4)),None)
fixtures['hardPins']=(resolve('create',preset='sheet',shape=dict(columns=4,rows=2),attachments=[
    dict(id="west",vertices=["0_0"],world=[-.5,3,0]),dict(id="east",vertices=["4_0"],world=[.5,3,0])]),None)
fixtures['shortSail']=(resolve('create',preset='sail',shape=dict(columns=1,rows=2)), None)
out={'sdk':kit,'toolSources':{x.name:sha(x) for x in sorted((lab/'cook').glob('*')) if x.suffix in ('.rs','.mjs','.json','.py')},'authorWasm':sha(lab/'bin/cook.wasm'),'premise':'Pure ABI-v1 Wasm in a fresh harness. Component probes installed under the reported SDK. No authoring host grants or project apply claimed.','fixtures':{},'loads':{}}
with guestbuild.sandbox() as p:
    revision=add(p,p.base,"install")
    lock=p.call('plugin.package.list')['lock']['cloth']['sha256']
    assert lock==args.lock
    out['runtimePackage']=lock
    for candidate,(result,ref) in fixtures.items():
        out['fixtures'][candidate]=install_compare(p,candidate,result,ref)
        guestbuild.write(report,out)
    for name,wind,rot,lift in [('front',[0,0,8],None,0),('reverse',[0,0,-8],None,0),('edge',[0,0,8],[0,2**-.5,0,2**-.5],0),('lift',[3,.5,6],None,.75)]:
        recipe={**mini,"fabric":dict(wind=wind,advection=0,climate=[0,0,0]),"solver":dict(lift=lift)}
        if rot:recipe['fabric']['orientation']=rot
        expected=resolve('load',source=recipe,wind=wind)['report']['load']
        data=resolve('compile',source=recipe)
        sample=probe(p,[actor(data['files'])],ticks=2,calls=[method(2)],gravity=[0,0,0])['observed'][0]
        error=math.dist(sample['air'],expected['firstTick60HzN'])
        print(name,'load',expected['firstTick60HzN'],'actual',sample['air'],'err',error,flush=True)
        assert error<0.00005,(name,expected,sample)
        out['loads'][name]=dict(expectedN=expected['firstTick60HzN'],measuredN=sample['air'],errorN=error)
    sailing=fixtures['sail'][0]['files']
    seam=sailing['ids']['seams']['curved']
    viewed=probe(p,[actor(sailing)],ticks=12,calls=[method(3,'cut',first=3,last=5,seam=seam),method(12)])['observed']
    assert viewed[0]['accepted'] and viewed[1]['opening']>0
    out['cut']=dict(segments=[3,4,5],id=seam,openingM=viewed[1]['opening'],torn=viewed[1]['torn'])
    assert p.call('session.attach')['revision']==revision
    out['revisionUnchanged']=True
    guestbuild.write(report,out)
print('OK',len(fixtures),lock)
