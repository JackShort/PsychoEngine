"""Compile and test the Cloth package against a reviewed public engine SDK."""
from pathlib import Path
import sys
ROOT = Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/"tools"))
import guestbuild
import records
import declarations

VERSION = "0.6.11"
PERMISSIONS = {
    "animation.read","body.actuate","body.read","channel.write","components.read","components.write",
    "method.read","method.write","terrain.sample","time.tick","transform.read","weather.sample",
    "gpu.compute","gpu.frame","gpu.storage","gpu.render","gpu.scene","gpu.channels","scene.query"
}
# Enable only for a reviewed SDK with the public mesh stream capability.
DEFORM=True
if DEFORM:
    PERMISSIONS.add("gpu.deform")
MAX_PANELS=2
WEARERS=240
BYTES_PER_PANEL=(4+56*2)*16
LIMITS=dict(fuel=4_000_000,memoryPages=10,hostCalls=4096,outputs=192)

def field(kind, lo=None, hi=None, default=None):
    value = {"type": kind}
    if lo is not None: value.update(min=lo,max=hi)
    if default is not None: value["default"]=default
    return value

def fields(**spec):
    return {k:field(v) if isinstance(v,str) else v for k,v in spec.items()}

def simulation():
    def num(lo,hi,val):
        return field("f32",lo,hi,val)
    def query(spec,**params):
        return dict(mode="query",params=fields(target="entity",**params),results=fields(**spec))
    def command(**params):
        return dict(mode="command",params=fields(target="entity",**params),results=fields(accepted="bool"))
    panel = fields(
        kind=field("u32",0,2,0),motif=field("u32",0,6,0),pins=field("u32",0,255,1),width=num(.08,10,1.4),
        hem=num(0,10,0),height=num(.08,10,1.8),offset=field("vec3",-20,20),orientation="quat",
        camber=num(-2,2,0),wrap=num(-1,1,0),pleat=num(-.25,.25,0),trail=num(-2,2,0),
        ease=num(-.16,.4,0),density=num(.04,8,.32),warp=num(0,.1,.00001),
        weft=num(0,.1,.000015),shear=num(0,.2,.0005),bend=num(.0001,20,2.5),
        stitch=num(0,.01,0),damping=num(0,20,1.6),wind=field("vec3",-40,40),
        climate=field("vec3",-15,15,[0,0,3]),advection=num(0,3,1),
        pressure=num(0,3,1.18),skin=num(0,.45,.03),terrain=field("bool",default=True),
        collideOwner="bool",supports={"type":"entity","count":2},friction=num(0,1,.35),
        clearance=num(.001,.25,.018),breakLoad=num(0,50000,0),transfer=num(0,1,0),
        tint=field("vec3",0,1,[.14,.31,.44]),trim=field("vec3",0,1,[.84,.55,.22]),
        air="vec3",reaction="vec3",strain="vec3",contacts="u32",torn="u32",opening="f32")
    observation=dict(ready="bool",tick="u32",wind="vec3",air="vec3",reaction="vec3",torque="vec3",
                     center="vec3",strain="vec3",tension="f32",opening="f32",area="f32",
                     pascals="f32",projection="f32",energy="f32",speed="f32",pins="u32",
                     contacts="u32",torn="u32",transferred="bool")
    idx=field("u32",0,6)
    methods=dict(
        inspect=query(observation),
        airflow=command(enabled="bool",mean=field("vec3",-256,256),gust=field("vec3",-256,256),
                        sourceTick="u32",responseTicks=field("u32",0,3600)),
        flow=query(dict(ready="bool",active="bool",tick="u32",sourceTick="u32",receivedTick="u32",
                        responseTicks="u32",mean="vec3",gust="vec3",requested="vec3",wind="vec3",clipped="bool")),
        vertex=query(dict(ready="bool",position="vec3",velocity="vec3",pinned="bool",split="bool"),
                     row=idx,column=idx,right="bool",index=field("u32",0,95,0)),
        mesh=query(dict(ready="bool",tick="u32",torn="u32",positions=dict(type="vec3",count=56),
                        velocities=dict(type="vec3",count=56),pinned=dict(type="bool",count=56))),
        cut=command(first=field("u32",0,63),last=field("u32",0,63),seam="u32"),
        reset=command(preserve="bool"),
        pluck=command(point=field("vec3",-10000,10000),radius=field("f32",.01,20),delta=field("vec3",-20,20)))
    components = {"Fabric":{"fields":panel}, "ReactionBody":{"fields":fields(accept="bool")}}
    components.update({name:dict(fields=items) for name,items in {**records.records(),**records.mini()}.items()})
    components["SupportStart"]=dict(fields=fields(tick="u32",translation="vec3",rotation="quat"))
    components["Wardrobe"]=dict(fields=records.fields(count=("u32",0,200,0), actors=("entity",200),
        offset=("vec3",200),dimensions=("vec4",200),tint=("vec3",200),trim=("vec3",200),
        motif=("u32",200),damage=("u32",200),wind=("vec3",-48,48),near=("f32",1,200,9),far=("f32",2,500,32)))
    components["EdgeCurves"]=dict(fields=records.fields(topology="u32",vertices=("u32",3,512),
        amount=("f32",0,1,1),map=("u32",512)))
    components["LowerEdgeCurves"]=components["EdgeCurves"]
    components["Emblem"]=dict(fields=records.fields(rows=("u32",32)))
    components["Garment"]=dict(fields=records.fields(
        offset=("vec3",-20,20),orientation="quat",dimensions=("vec4",-10,10),tint=("vec3",0,4),
        trim=("vec3",0,4),wind=("vec3",-48,48),distance=("vec2",.1,500),
        motif=("u32",0,3,0),damage=("u32",0,127,0),joint=("u32",3),mesh=("u32",8)))
    # Group shared fit and rig metadata while preserving a resolvable entity
    # reference, camera slot, dye and damage history for every garment.
    components["GarmentSet"]=dict(fields=records.fields(
        count=("u32",1,WEARERS),actors=("entity",WEARERS),slots=("u32",WEARERS),
        tint=("vec3",WEARERS),motif=("u32",WEARERS),damage=("u32",WEARERS),
        offset=("vec3",-20,20),orientation="quat",dimensions=("vec4",-10,10),
        trim=("vec3",0,4),wind=("vec3",-48,48),distance=("vec2",.1,500),
        joint=("u32",3),mesh=("u32",8)))
    for name,schema in records.records().items():
        if name in ("Surface","Textile","Render","Anchors","Stitches"):
            components["Lower"+name]=dict(fields=schema)
    components["QualityRange"]=dict(fields=records.fields(
        near=("f32",.1,1000), far=("f32",.1,2000), distance=("f32",0,50000,0),
        selected=(False,), reconstruct=("u32",0,96,0), identity=("u32",4), marker=("u32",2),
        outward=("u32",96), inward=("u32",96), toLower=("vec3",96), toUpper=("vec3",96)))
    components["QualityRange"]["fields"].update(records.fields(
        distant=("vec2",0,50000,[0,0]), atDistance=(False,), capture=(False,),
        representation=("u32",0,4,0), refusal=("u32",0,13,0)))
    components["ClipFrame"]=dict(fields=records.fields(enabled=(False,),words=("u32",896)))
    components["ClipMotion"]=dict(fields=records.fields(
        before="u32",after="u32",velocity=("vec3",96)))
    methods.update(records.gameplay())
    methods["representation"]=query(dict(ready="bool",authority="bool",tick="u32",
        instance="u32",active="bool",mode="u32",refusal="u32",distance="f32",
        near="f32",far="f32",distant="vec2",steps="u32",iterations="u32"))
    methods["setDistance"]=command(distance=field("f32",0,50000))
    # Reserve the solver allowance only for the fixed-tick hook. Component
    # edits may inspect a complete indexed asset on the first invocation.
    for name,entry in methods.items():
        entry["fuel"] = (240_000 if entry["mode"]=="command" else
                         68_000 if name in {"mesh","nodes"} else 32_000)
    return dict(systems=["postPhysics"],stateBytes=65536,components=components,methods=methods,
                channels={"drawRanges":{"maxBytes":records.LIVE*24*4},"qualityMotion":{"maxBytes":records.LIVE*98*16},"qualityError":{"maxBytes":records.LIVE*48},"qualityTrace":{"maxBytes":records.LIVE*64},"edgeCurves":{"maxBytes":records.LIVE*130*16},"emblems":{"maxBytes":records.LIVE*144},"poses":{"maxBytes":64*208},"cloth":{"maxBytes":MAX_PANELS*BYTES_PER_PANEL},"deformation":{"maxBytes":records.BYTES},"garments":{"maxBytes":WEARERS*9*16},"timeline":{"maxBytes":records.LIVE*70*16}, "scatterMap":{"maxBytes":records.LIVE*129*16}})

def gpu():
    packet=dict(kind="buffer",format="vec4f",bytes=MAX_PANELS*BYTES_PER_PANEL,channel="cloth")
    binding=dict(resource="fabric",name="fabric")
    draw=dict(id="fabricDraw",stage="draw",shader="wovenSurface",bindings=[binding],
              vertices=36*6*6*6,instances=MAX_PANELS,depth="write",
              instanceRows=dict(resource="fabric",stride=BYTES_PER_PANEL))
    light=(ROOT/"shaders/lighting.wgsl").read_text()
    src=light+(ROOT/"shaders/woven.wgsl").read_text()
    deformation=dict(kind="buffer",format="vec4f",bytes=records.BYTES,channel="deformation")
    curve_input=dict(resource="curves",name="curves")
    curves=dict(kind="buffer",format="vec4u",bytes=records.LIVE*130*16,channel="edgeCurves")
    chunks=dict(kind="buffer",format="u32",bytes=records.LIVE*24*4,channel="drawRanges")
    surface=dict(id="surfaceDraw",stage="draw",shader="mappedSurface",
                 bindings=[dict(resource="mapped",name="fabric"),dict(resource="remap",name="remap"),
                           dict(resource="prints",name="prints"),curve_input,
                           dict(resource="chunks",name="drawRanges")],
                 params=[int(DEFORM),0,0,0],vertices=32*3,instances=records.LIVE*24,depth="write",
                 instanceRows=dict(resource="chunks",stride=4))
    head=src[:src.index("struct Strand")].replace("@location(6) gap:f32,",
        "@location(6) gap:f32, @location(7) diagnostics:vec3f, @location(8) bary:vec3f,")
    # Both the convenience generator and the indexed path use the same cloth finish.
    finish=src[src.index("fn stripe"):].replace("oe_surface(rgb,", "oe_surface(clothDiagnostic(i,rgb),")
    finish=finish.replace("let seam=stripe(center,.012,aa);","let seam=0.;")
    finish=finish.replace("    let n=clothUnit(n0+i.tangent", """    let dx=dpdx(i.pos);
    let dy=dpdy(i.pos);
    let du=dpdx(uv);
    let dv=dpdy(uv);
    let signUV=select(-1.,1.,du.x*dv.y-du.y*dv.x>0.);
    let warpDirection=clothUnit((dx*dv.y-dy*du.y)*signUV);
    let n=clothUnit(n0+warpDirection""").replace("cross(n0,i.tangent)","cross(n0,warpDirection)")
    finish=finish.replace("if (motif>=3u) {", """let markBase=i.base/1376u*9u;
    if (prints[markBase].w==1u && prints[markBase].x==u32(cfg.x) &&
            prints[markBase].y==bitcast<vec4u>(fabric[i.base+4u]).x) {
        cloth=mix(cloth,facing,ink(markBase+1u,uv));
    } else if (motif>=3u) {""")
    relief=dict(kind="buffer",format="vec4u",bytes=records.LIVE*144,channel="emblems")
    indexed=head+(ROOT/"shaders/indexed.wgsl").read_text()+finish
    rack=dict(kind="buffer",format="vec4f",bytes=WEARERS*9*16,channel="garments")
    drape=dict(kind="buffer",format="vec4f",bytes=WEARERS*100*16)
    bindings=[dict(resource="rack",name="rack"),dict(resource="drape",name="drape")]
    cosmetics=dict(id="drapeStep",stage="compute",shader="cosmeticSolver",
                   bindings=[bindings[0],dict(bindings[1],access="readWrite")],groups=[WEARERS,1,1],workgroup=[7,7,1])
    cloaks=dict(id="garmentDraw",stage="draw",shader="wardrobe",bindings=bindings,
                vertices=216,instances=WEARERS,depth="write",
                instanceRows=dict(resource="rack",stride=9*16))
    for receiver in (draw,surface,cloaks):
        receiver["lighting"]=dict(version=1,directional=True,local=True)
    stream=dict(kind="buffer",format="vec4f",bytes=records.LIVE*512*64)
    remap=dict(kind="buffer",format="vec4u",bytes=records.LIVE*129*16,channel="scatterMap")
    shared=(ROOT/"shaders/indexed.wgsl").read_text().split("@vertex")[0]
    scatter=shared+(ROOT/"shaders/scatter.wgsl").read_text()
    projector=dict(id="projectMesh",stage="compute",shader="meshBinding",
            bindings=[dict(resource="mapped",name="fabric"),dict(resource="remap",name="remap"),
                      dict(resource="shape",name="shape",access="readWrite"),curve_input],
            groups=[records.LIVE*8,1,1],workgroup=[64,1,1])
    streams={"panel":dict(version=1,buffer="shape",space="world",sample="tick",maxDisplacementMm=6500)}
    return guestbuild.graph(dict(deformations=streams if DEFORM else {},resources={"chunks":chunks,"curves":curves,"prints":relief,"fabric":packet,"mapped":deformation,"rack":rack,"drape":drape,"shape":stream,"remap":remap},
        shaders={"meshBinding":scatter,"wovenSurface":src,"mappedSurface":indexed,
                 "cosmeticSolver":(ROOT/"shaders/wardrobe.wgsl").read_text(),
                 "wardrobe":light+(ROOT/"shaders/garments.wgsl").read_text()},passes=[projector,cosmetics,draw,surface,cloaks]))

def sdk_types(project):
    info=project.call("plugin.inspect",id="cloth",sdk="typescript")
    data=info["host"]["simulation"]["files"]["extensions.d.ts"]
    assert 'extension(id:"cloth")' in data
    return data.encode("utf-8")


def build(p, *, write_files=True, headless=False):
    if write_files:
        (ROOT/"lib").mkdir(exist_ok=True)
        (ROOT/"lib/cloth.d.ts").write_text(declarations.render(simulation()))
        # A clean session captures only this package's exact public overloads.
        # Build the final payload with these bytes already present.
        with guestbuild.sandbox() as isolated:
            module=build(isolated,write_files=False,headless=headless)
            isolated.call("plugin.install",base=isolated.base,requestKey="stock-types",**module)
            (ROOT/"lib/extensions.d.ts").write_bytes(sdk_types(isolated))
    grants = {v for v in PERMISSIONS if not headless or not v.startswith("gpu.")}
    return guestbuild.package(p, ROOT, license_id="MIT",  name="cloth",title="Cloth",version=VERSION,
        description="Live directional fabric, tearable seams, fitted garments and pressure-driven sails.",
        features=["cloth.xpbd","cloth.tear","cloth.garment","cloth.sail"],
        simulation=simulation(),grants=grants,limits=LIMITS,gpu=None if headless else gpu(),
        files=sorted(p.relative_to(ROOT).as_posix() for group in ("cook", "shaders", "tests", "examples")
                     for p in (ROOT/group).rglob("*") if p.is_file() and
                     p.suffix in {".psy",".wgsl",".jsx",".css",".py",".mjs",".json",".md"})
                     + ["build.py","records.py","declarations.py","lib/cloth.d.ts","lib/extensions.d.ts","QUALIFICATION.md"],write_files=write_files)

if __name__=="__main__":
    with guestbuild.sandbox() as p:
        build(p)
