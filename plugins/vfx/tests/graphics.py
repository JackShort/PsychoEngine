"""Use a project mesh and PNG in an unmodified, locally installed release.
Pin GPU outputs to their invocation, test the preview, then actually bind them.
"""
from authoring import refusal
from project import *
from copy import deepcopy
sys.path.insert(0,str(PLUGIN))
from render.project_fixture import spindle
from render import project_mesh


def assets(p):
    c=p.client
    sources=[
        ("spindle","gltf",json.dumps(spindle()).encode(),dict(visual=True,triangles=512,coarseTriangles=256)),
        ("splash","png",(PLUGIN/"bake/evidence/falls-atlas.png").read_bytes(),dict(interface=True)),
        ("cutout","png",(PLUGIN/"bake/evidence/falls-mask.png").read_bytes(),dict(interface=True))]
    pins={}
    for name,ext,data,settings in sources:
        path=p.path/("assets/"+name+"."+ext)
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(data)
        installed=c("asset.import",id=name,path=str(path.relative_to(p.path)),settings=settings,
            author="PsychoEngine fixture",license="Original test asset",distribute=True,base=p.rev,requestKey=key())
        p.rev=installed["revision"]
        pins[name]=installed["details"].get("sha256")
        if pins[name]:
            observed=c("asset.inspect",id=name,revision=p.rev,verify=True)
            assert pins[name]==observed["sha256"]
            assert (pins[name]==hashlib.sha256(data).hexdigest())==(ext=="png")
    # The visual importer packs glTF to the model wire format. Pin those
    # exact bytes from the public input receipt, not the original text file.
    probe=p.cook("describe",{},[dict(id=n,asset=n) for n in pins])
    receipt=json.loads(artifact_bytes(c,probe["invocation"]["id"]))
    verified={item["file"]["id"]:item["file"]["sha256"] for item in receipt["files"]}
    for n,h in pins.items():assert h is None or verified[n]==h
    pins=verified
    mesh=project_mesh(c,"spindle",revision=p.rev,material=[0.7,0.14,0.09,0.22])
    assert len(mesh["fine"])==60
    mesh.update(file="spindle",sha256=pins["spindle"])
    sheet=dict(mask=dict(file="cutout",sha256=pins["cutout"],channel="alpha"),file="splash",sha256=pins["splash"],columns=3,rows=2,frames=6,
        tileWidth=262,tileHeight=150,padding=3,loop=True,interpolate=True,colorSpace="srgb",fps=12)
    files=[dict(id=n,asset=n,sha256=h) for n,h in pins.items()]
    return write(p.out/"art.json",dict(geometry=mesh,sheet=sheet,files=files))
def fixture(art):
    def row(label,x,layer,width,tint,stretch=1):
        return dict(id=label,capacity=4,shape=dict(type="point",at=[x,1.4,0]),
            spawn={"bursts":[dict(time=0,count=1)]},
            init=dict(life=10,width=width,tint=tint,stretch=stretch),render=[layer],
            update=[dict(id="pan",type="rotationOverLife",keys=[[0,0],[1,0]])])
    return dict(id="paired",schema=1,emitters=[
        row("model",-.9,dict(type="mesh",align="axis"),1.8,[1,1,1,1]),
        row("image",.9,dict(type="sprite",appearance="flipbook",blend="alpha",emissive=True),2.8,[.41,.61,.74,1],.58)],
        graphics={k:art[k] for k in ("sheet","geometry")})


def bind(p,result,source):
    c=p.client
    buffers={name:result["files"][entry["product"]]["id"] for name,entry in result["report"]["graphics"].items()}
    op=dict(id="vfx",base=p.rev,document="paired",invocation=result["invocation"]["id"],
        source=result["files"]["source"]["id"],config=result["files"]["config"]["id"])
    for supplied,why in [
        ({},"supply buffers."),({"bad":buffers["forms"]},"unknown GPU product binding"),
        ({**buffers,"atlas":buffers["forms"]},"product sheet"),
        ({**buffers,"forms":source["files"]["config"]["id"]},"product geometry")]:
        refusal(lambda:c("plugin.apply",**op,buffers=supplied,requestKey=key()),why)
        assert c("session.attach")["revision"]==p.rev
    return op,buffers
def prepare(p):
    old=p.out/"art.json"
    art=json.loads(old.read_bytes()) if old.exists() else assets(p)
    effect=fixture(art)
    plan=p.cook("validate",dict(effect=effect),art["files"],save="cook")
    entries=plan["report"]["graphics"]
    assert entries["forms"]["vertices"]==60 and entries["forms"]["bytes"]==1952
    assert entries["atlas"]["bytes"]==943232
    refusal(lambda:p.cook("validate",dict(effect=effect),art["files"][:1]),"missing input splash")
    refusal(lambda:p.cook("validate",dict(effect=effect),art["files"][:2]),"missing input cutout")
    wrong=deepcopy(effect)
    wrong["graphics"]["sheet"]["sha256"]="0"*64
    refusal(lambda:p.cook("validate",dict(effect=wrong),art["files"]),"input splash has sha256")
    other=p.cook("validate",dict(preset="portal"))
    op,buffers=bind(p,plan,other)
    p.client("plugin.apply",**op,buffers=buffers,dryRun=True,requestKey=key())
    assert p.client("session.attach")["revision"]==p.rev
    print("Matched mesh and atlas, seven refusals, unchanged revision",p.rev,flush=True)
    return op,buffers,art


def compare(p,profile,art):
    c=p.client
    program=(PLUGIN/"examples/sweep.psy").read_text()
    shots={}
    for label in ["default","project"]:
        recipe=fixture(art)
        default=label=="default"
        if default:del recipe["graphics"]
        settings=dict(effect=recipe,profile=profile,seconds=[.5,1.25],distancesM=[4,11],
            resolution=[640,360],target=[0,1.35,0])
        req=dict(settings=settings,files=[] if default else art["files"])
        shot=c("script.run",source=program,input=req,requestKey=key())["result"]
        shots[label]=shot
        write(p.out/(profile+".json"),shots)
        (p.out/(profile+"-"+label+".png")).write_bytes(artifact_bytes(c,shot["image"]))
        assert len(shot["tiles"])==4
        for tile in shot["tiles"]:
            words=tile["checks"][0]["words"]
            assert [words[i] for i in [2,80,95]]==[2,1,int(default)],words
            mesh=next(x for x in tile["passes"][0]["passes"] if x["name"].split(".")[-1]=="mesh")
            count=48 if default else 60
            assert mesh["verticesPerInstance"]==count and mesh["submittedVertices"]==2*count,mesh
        assert p.rev==c("session.attach")["revision"]
    assert digest(p.out/(profile+"-default.png"))!=digest(p.out/(profile+"-project.png"))
    measurements=[]
    for a,b in zip(shots["default"]["tiles"],shots["project"]["tiles"]):
        regions=[[128,63,182,212],[334,66,129,212]]
        for rect in regions:
            delta=c("view.compare",left=a["image"],right=b["image"],region=rect,threshold=6)
            values=c("material.measure",artifact=b["image"],region=rect)
            measurements.append(dict(label=a["label"],difference=delta["difference"],range=values))
            assert delta["conditionsMatch"] and delta["difference"]["changed"]>80,delta
            assert values["clippedFraction"]<.01,values
    # Deliberately compare time-varying samples with times held equal between
    # cases. This is a motion diagnostic, separate from the matched image test.
    variations={}
    for label,shots_for_case in shots.items():
        a,b=shots_for_case["tiles"][::2]
        variations[label]=c("view.compare",left=a["image"],right=b["image"],
            region=[350,111,96,130],threshold=8)["difference"]["changed"]
    write(p.out/(profile+"-measurement.json"),dict(geometry=measurements,frameChanges=variations))
    assert variations["project"]>variations["default"]+60,variations
    print("Measured project art",profile,"4 frames with 120 mesh vertices vs 96 default",flush=True)


if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    op,buffers,art=prepare(p)
    if len(sys.argv)>3:
        try:
            for profile in sys.argv[3:]:
                if profile!="commit":compare(p,profile,art)
        finally:p.client("render.close")
    if "commit" in sys.argv:
        from portable import export
        c=p.client
        result=c("script.run",source=with_libraries(PLUGIN/"examples/graphics.psy"),input=dict(
            effect=fixture(art),files=art["files"],gameplay=(PLUGIN/"examples/graphics.game.psy").read_text()),
            requestKey=key())["result"]
        p.rev=result["revision"]
        write(p.out/"committed.json",result)
        doc=c("plugin.documents",document="paired")["rows"][0]
        assert doc["active"] and doc["digest"]==result["digest"]
        export(p,"effect")
