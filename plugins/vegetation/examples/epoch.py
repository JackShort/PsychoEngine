"""Build a staged landmark and a field crossing using only public SDK calls."""
import json,os,re,sys
from hashlib import sha256
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parent
sys.path[:0]=[str(ROOT),str(ROOT.parents[1]/"tools"),str(Path(os.environ["ENGINE_HOME"])/"scripts")]
from guestbuild import Project,write
from author import with_libraries
from authoring.workshop import Workshop,LIB,visuals
from examples.care import interface as toolbar, pieces
FIELDS=(ROOT/"runtime/fields.psy").read_text()
STAGES=(ROOT/"runtime/stages.psy").read_text()
BIND=(ROOT/"authoring/stages.psy").read_text()
# The field trial compresses biological time to make age changes visible.
# All three cooks share a seed. Runtime age comes from phenotype or the
# explicit local demonstration clock in the project without the guest.
TREE=dict(template="broadleaf",id="lantern-oak",seed=45734,variations=1,ages=[.28,.60,.92],
    trunk=dict(heightM=9.6,radiusM=.55,leanDeg=2.5),branches=dict(spacingM=.56),
    leaves=dict(color="#74ad40",sizeM=[.046,.095],density=7.6),
    roots=dict(lengthM=2.31),canopy=dict(radiusM=4.83),
    flowers=dict(density=.59,open=[101,137],sizeM=.155,color="#ffddaf"),
    growth=dict(matureDays=350),budget=dict(vertices=31000,cards=1950))
def assets(p):
    ws=Workshop(p,p.temp)
    ws.materials()
    records=[]
    for age in TREE['ages']:
        r=ws.generate(TREE,age=age,premium=True,detail=.89)
        records.append({k:r[k] for k in ('age','specimen','colliders','refs','geometry')})
        print(age,r['specimen'],r['stats']['triangles'],r['stats']['blossoms'],
             r['bounds']['max'],r['colliders'][0]['radius'],flush=True)
    assert len({r['geometry']['wood'] for r in records})==3
    assert len({r['geometry']['crown'] for r in records})==3
    batch=ws.run("""
const recipe=vegetation.species(ctx.input.book,ctx.input.recipe)
const args={id:"oak",stable:3107,origin:[0,0,0],records:ctx.input.records}
const trial=standAssets.plan(args)
function refusal(test){
  try{standAssets.plan(test)}catch(e){return String(e)}
  throw Error("Invalid plan accepted")
}
const mixed=ctx.input.records.map((x,i)=>i===2?{...x,specimen:"other"}:x)
const checks=[refusal({...args,records:mixed}),refusal({...args,records:[...ctx.input.records].reverse()})]
return {...trial,checks,species:plantFields.traits(recipe,1,305,1)}
""",dict(book=ws.book,recipe=TREE,records=records),lib=LIB+"\n"+BIND+"\n"+FIELDS)
    assert "mixed" in batch['checks'][0] and "order" in batch['checks'][1]
    small={}
    for name in ['spruce','fescue','poppy','fern']:
        small[name]=visuals(ws.generate(name,age=.92,detail=.73 if name=="spruce" else .49))
    return dict(revision=ws.base,stage=batch,backdrop=small,stats=ws.stats())

MEADOW=[[x,round(4.3-.92*i,3)] for x in [-2.42,-6.365,-4.635] for i in range(10)]+[[7.3,1.5]]

def field_ui():
    ui=toolbar()
    ui["jsx"]=ui["jsx"].split('function view(u){')[0]+(HERE/'epoch.ui.psy').read_text()
    ui["css"]+="\n#tools{bottom:13px;} #task{color:#ffdfa5;}"
    return ui

def assemble(p,batch,vehicles=None):
    ws=Workshop(p,p.temp)
    live=vehicles is not None
    components={k:v for k,v in pieces().items() if k in ('tender','bootL','bootR','handL','handR')}
    env=dict(live=live,stage=batch['stage'],backdrop=batch['backdrop'],meadow=MEADOW,runner=components)
    trial=dict(plan=batch['stage']['plan'],species=batch['stage']['species'],meadow=MEADOW)
    env['gameplay']="\n".join([FIELDS,STAGES,(ROOT/'runtime/contacts.psy').read_text(),
             'const trial='+json.dumps(trial,separators=(',',':')),(HERE/'epoch.game.psy').read_text()])
    project=with_libraries(HERE/'epoch.psy')
    if live: project=coupe_source(p,vehicles)+"\n"+project
    ready=ws.run(project,env,prefix="hill",lib="")
    return p.call('scene.patch',base=ready['revision'],ops=[dict(op='ui.set',source=field_ui())],
            requestKey='toolbar/'+ready['revision'])['revision']

# The optional integration uses independently reviewed archive digests.
# Keep the grants bounded here, even for a newly reviewed release.
PERMISSIONS={
 "vegetation":"""components.read components.write method.read method.write terrain.sample
                 time.tick transform.read weather.sample world.seed""".split(),
 "cloth":"""animation.read body.actuate body.read channel.write components.read components.write
            gpu.channels gpu.compute gpu.deform gpu.frame gpu.render gpu.storage method.read
            method.write scene.query terrain.sample time.tick transform.read weather.sample""".split(),
 "vehicles":"""body.actuate body.mass body.read components.read components.write method.read
               method.write scene.query time.tick weather.sample""".split()}

def companion_pins(digests):
    """Require an explicit, complete SHA-256 pair from the reviewer."""
    if not isinstance(digests,dict) or set(digests)!={"cloth","vehicles"}:
        raise ValueError("Provide the reviewed Cloth and Vehicles archive SHA-256 digests")
    selected={}
    for name,digest in digests.items():
        if not isinstance(digest,str) or not re.fullmatch("[0-9a-fA-F]{64}",digest):
            raise ValueError("Expected a full archive SHA-256 for "+name)
        selected[name]=digest.lower()
    return selected

def coupe_source(p,vehicles):
    """Read declared UTF-8 pages through the same release pin as the game."""
    key="examples/lib/coupe.psy"
    current=p.call("project.inspect")
    lock=current["game"]["packageLock"]["vehicles"]
    args=dict(path=str(vehicles),id="vehicles",revision=current["revision"],
              version=lock["version"],sha256=lock["sha256"],file=key)
    text=[]
    offset=0
    while True:
        page=p.call("plugin.package.inspect",offset=offset,**args)
        if (page["file"]!=key or page["release"]["sha256"]!=lock["sha256"]
            or page["offset"]!=offset or page["installed"]["sha256"]!=lock["sha256"]):
            raise ValueError("Vehicle example and project lock differ")
        text.append(page["text"])
        next_offset=page.get("nextOffset")
        if next_offset is None:
            break
        if not offset<next_offset<=2097152:
            raise ValueError("Invalid vehicle example page")
        offset=next_offset
    source="".join(text)
    if sha256(source.encode("utf-8")).hexdigest()!=page["files"][key]:
        raise ValueError("Vehicle example file digest mismatch")
    return source

def review(p,cloth,vehicles,*,digests):
    """Read and verify every selection before the first package edit."""
    pins=companion_pins(digests)
    chosen={}
    for n,folder in [("cloth",cloth),("vehicles",vehicles),("vegetation",ROOT)]:
        args=dict(id=n,path=str(folder))
        if n in pins:
            args["sha256"]=pins[n]
        detail=p.call("plugin.package.inspect",**args)["release"]
        digest=detail["sha256"]
        if n!=detail["id"] or (n in pins and digest!=pins[n]):
            raise ValueError("Wrong release for "+n)
        if sorted(detail["permissions"])!=PERMISSIONS[n] or detail["dependencies"]:
            raise ValueError("Unexpected project permissions or dependency for "+n)
        chosen[n]=dict(args,version=detail["version"],sha256=digest)
    return chosen

def install(p,cloth,vehicles,*,digests):
    rev=p.call("session.attach")["revision"]
    chosen=review(p,cloth,vehicles,digests=digests)
    locks={}
    for n in ("vegetation","cloth","vehicles"):
        args=chosen[n]
        preview=p.call("plugin.package.install",base=rev,dryRun=True,**args)
        current={r["id"]:r["sha256"] for r in preview["details"]["plan"]["releases"]}
        if (current.get(n)!=args["sha256"] or set(current)-set(locks)-{n} or
            any(chosen[k]["sha256"]!=value for k,value in current.items())):
            raise ValueError("Resolution changed for "+n)
        approved=p.call("plugin.package.install",base=rev,allow={n:PERMISSIONS[n]},
                        requestKey="add/"+n+"/"+rev,**args)
        rev=approved["revision"]
        locks=approved["details"]["lock"]
        if any(row["sha256"]!=chosen[k]["sha256"] or sorted(row["permissions"])!=PERMISSIONS[k]
               for k,row in locks.items()) or n not in locks:
            raise ValueError("Installed lock differs for "+n)
    if set(locks)!=set(chosen):
        raise ValueError("Unexpected companion selection")
    return rev,locks
