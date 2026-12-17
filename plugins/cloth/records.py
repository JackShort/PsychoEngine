"""Single source for the indexed cloth wire layout and typed Rust readers."""
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
N = 96
LIVE = 4
STRIDE = 8 + N * 3 + 120 + 256 + 512 + 192
BYTES = LIVE * STRIDE * 16


def fields(**spec):
    result = {}
    for name, arg in spec.items():
        if isinstance(arg, str):
            arg = (arg,)
        t, *opts = arg
        shape = dict(type=t)
        if len(opts) == 1:
            shape["count"] = opts[0]
        if len(opts) == 3:
            shape.update(min=opts[0], max=opts[1], default=opts[2])
        if len(opts) == 2:
            shape.update(min=opts[0], max=opts[1])
        if isinstance(t, bool):
            shape = dict(type="bool", default=t)
        result[name] = shape
    return result


def records():
    return {
        "Surface": fields(
            version=("u32", 1, 1, 1), topology="u32", binding="u32",
            vertices=("u32", 3, N), triangles=("u32", 1, 160),
            edges=("u32", 0, 256, 0), bends=("u32", 0, 224, 0),
            rest=("vec3", N), uv=("vec2", N), faces=("u32", 480), links=("u32", 512),
            hinges=("u32", 896), directions=("vec2", 256), active=(True,), authority=(True,),
            substeps=("u32", 1, 4, 2), iterations=("u32", 1, 6, 2),
            selfContact=(False,), continuous=(False,), sceneContact=(False,),
            contactBudget=("u32", 1, 256, 64), collisionGroup=("u32", 1, 4294967295, 1),
            collisionMask=("u32", 0, 4294967295, 4294967295), quality=("u32", 0, 2, 0),
            teleport=("f32", .01, 1e4, 3), lift=("f32", -3, 3, 0),
            overlay=("u32", 0, 5, 0), rebase="vec3", returnImpulse=("f32", 0, 1, 0)),
        "Textile": fields(fabric=("vec4", N), mass=("f32", N), compliance=("vec4", 256),
                          bend=("f32", 224), grain=("vec2", 256), region=("u32", N),
                          edgeGroup=("u32", 256)),
        "Anchors": fields(
            count=("u32", 0, 16, 0), ids=("u32", 16), targets=("entity", 16),
            spaces=("u32", 16), nodes=("u32", 16), parts=("u32", 16), assets=("u32",16),
            meshWords=("u32",128), modes=("u32", 16), auto=("bool", 16),
            params=("vec4", 16), slots=("u32", N), local=("vec3", N),
            normal=("vec3", N), weight=("f32", N)),
        "Stitches": fields(
            count=("u32", 0, 64, 0), seam=("u32", 64), segment=("u32", 64),
            pairs=("u32", 128), compliance=("f32", 64), load=("f32", 64), duration=("u32", 64)),
        "Scatter": fields(slot=("u32",0,3,0),count=("u32",1,512),map=("u32",512)),
        "Playback": fields(enabled=(False,), solver="u32", topology="u32", binding="u32",
                           sampleTick="u32", origin="vec3", previousOrigin="vec3",
                           current=("vec3", N), previous=("vec3", N), wind="vec3",
                           pressure="f32", pinned=("bool", N), events=("u32", 0, 64, 0),
                           discontinuity=(False,), opened=("u32", 2)),
        "Render": fields(vertices=("u32", 3, 512), triangles=("u32", 1, 768),
                         uv=("vec2", 512), mapA=("vec4", 256), mapB=("vec4", 256),
                         faces=("u32", 768)),
    }



def mini():
    """Same wire fields, bounded capacity for small meshes and shared scenes."""
    from copy import deepcopy
    fields=deepcopy(records())
    limits = dict(
        Surface=dict(rest=16,uv=16,faces=72,links=80,hinges=144,directions=40),
        Textile=dict(fabric=16,mass=16,compliance=40,bend=36,grain=40,region=16,edgeGroup=40),
        Anchors=dict(ids=4,targets=4,spaces=4,nodes=4,parts=4,assets=4,meshWords=32,modes=4,
                     auto=4,params=4,slots=16,local=16,normal=16,weight=16),
        Stitches=dict(count=8,seam=8,segment=8,pairs=16,compliance=8,load=8,duration=8),
        Render=dict(uv=64,mapA=64,faces=64))
    maxima=dict(Surface=dict(vertices=16,triangles=24,edges=40,bends=36),Anchors=dict(count=4),
                Stitches=dict(count=8),Render=dict(vertices=64,triangles=64))
    del fields["Render"]["mapB"]
    for name,arrays in limits.items():
        for key,size in arrays.items():
            if key!="count":
                fields[name][key]["count"]=size
    for name,keys in maxima.items():
        for key,size in keys.items():
            fields[name][key]["max"]=size
    return {"Mini"+k:fields[k] for k in limits}


def compact(records):
    """Lossless trim of the unused tails. Does not reduce a physical mesh."""
    if "QualityRange" in records:
        raise ValueError("A tiered asset uses full indexed records. Mini records cannot represent its mapping")
    small=mini()
    out={}
    for group,item in records.items():
        short="Mini"+group
        if short not in small:
            out[group]=item
            continue
        out[short]={}
        for name,value in item.items():
            if group=="Render" and name=="mapB":
                continue
            field=small[short][name]
            if "count" in field:
                value=value[:field["count"]]
            elif "max" in field and isinstance(value,(int,float)) and value>field["max"]:
                raise ValueError(f"{group}.{name} needs {value}, capacity {field['max']}")
            out[short][name]=value
    return out

def snake(name):
    return re.sub(r"(?<!^)([A-Z])", r"_\1", name).lower()


def rust(f):
    t = f["type"]
    value = ("[f32;" + t[-1] + "]" if t.startswith("vec")
             else "u32" if t in ("bool", "entity") else t)
    return f"[{value};{f['count']}]" if "count" in f else value


# Read only private solver inputs which cannot reach a published packet
# outside the active count. The entire Surface.faces, Render and Scatter
# arrays are copied into the render streams, including any authored tails.
_SPANS={
    "Surface":dict(rest="self.vertices",uv="self.vertices",links="self.edges*2",
                   hinges="self.bends*4",directions="self.edges"),
    "Textile":dict(fabric="surface.vertices",mass="surface.vertices",compliance="surface.edges",
                   bend="surface.bends",grain="surface.edges",region="surface.vertices",
                   edgeGroup="surface.edges"),
    "Anchors":dict(ids="self.count",targets="self.count",spaces="self.count",nodes="self.count",
                   parts="self.count",assets="self.count",meshWords="self.count*8",modes="self.count",
                   auto="self.count",params="self.count",slots="surface.vertices",local="surface.vertices",
                   normal="surface.vertices",weight="surface.vertices"),
    "Stitches":dict(seam="self.count",segment="self.count",pairs="self.count*2",
                    compliance="self.count",load="self.count",duration="self.count"),
}
def emit_reads(name,schema,miniature=False):
    result=[]
    tag="RECORD" if miniature else "record"
    for i,(field,spec) in enumerate(schema.items()):
        dst=f"&mut self.{snake(field)}"
        limit=_SPANS.get(name,{}).get(field)
        if limit:
            suffix=spec["type"].upper()
            window=f"{dst}[..({limit}) as usize]"
            expr=f'psy::get_range(id,{tag},key("{field}"),psy::RANGE_{suffix},0,{window})'
        else:
            if miniature and spec.get("count")!=records()[name][field].get("count"):
                result.append(f'let head:&mut {rust(spec)}=({dst}[..{spec["count"]}]).try_into().unwrap();')
                dst="head"
            expr=f'psy::get(id,{tag},key("{field}"),{dst})'
        result.append(f"if !{expr} {{return false}}" if i==0 else expr+";")
    return result

def generate():
    lines = ["// Generated by records.py. Includes the fixed tails of public arrays.",
             "use crate::{key,psy};", "pub struct Data {", "pub small: u32,", "pub level:u32,", "pub display:u32,", "pub distant:u32,", "pub capture:u32,"]
    for record in records():
        lines.append(f"pub {snake(record)}:{record},")
    lines.append("}")
    for record, spec in records().items():
        lines.append(f"pub struct {record} {{")
        for name, t in spec.items():
            lines.append(f"pub {snake(name)}: {rust(t)},")
        use_shape=record in ("Textile","Anchors")
        decl=",surface:&Surface" if use_shape else ""
        param=",surface" if use_shape else ""
        lines+=["}",f"impl {record} {{",f"pub fn load(&mut self,id:u32{decl})->bool{{",
                 f'self.read(id,key("{record}"){param})}}',
                 f'#[inline(never)] pub fn read(&mut self,id:u32,record:u32{decl})->bool{{']
        lines+=emit_reads(record,spec)+["true","}"]
        if "Mini"+record in mini():
            lines.append(f'pub fn trim(&mut self,id:u32{decl})->bool{{const RECORD:u32=key("Mini{record}");')
            lines+=emit_reads(record,mini()["Mini"+record],True)+["true","}"]
        lines.append("}")
    path = HERE / "src/records.rs"
    path.write_text("\n".join(lines))
    subprocess.run(["rustfmt", "--edition", "2024", str(path)], check=True)


if __name__ == "__main__":
    generate()


def gameplay():
    def method(mode, args, result):
        return dict(mode=mode, params=fields(target="entity", **args), results=fields(**result))

    def query(results, **args):
        return method("query", args, dict(ready="bool", tick="u32", authority="bool", instance="u32",
                                          **results))

    def change(**args):
        return method("command", args, dict(accepted="bool", changed="u32", recook="bool"))

    group = ("u32", 1, 4294967295)
    selector = dict(attachment=group)
    return dict(
        attach=change(**selector, point=("vec3", -10000, 10000), mode=("u32", 0, 4, 0),
                      space=("u32", 0, 3, 0), entity="entity"),
        release=change(**selector),
        activate=change(active="bool"),
        setConstraint=change(**selector, strength=("f32", 0, 1, 1), distance=("f32", 0, 100, 0),
                             compliance=("f32", 0, 10, 0)),
        setMaterial=change(region="u32", property=("u32", 1, 9), value=("f32", 0, 360)),
        submit=change(**selector, tick="u32", scale=("f32", 0, 1, 1)),
        attachment=query(dict(available="bool", attached="bool", automatic="bool", submitted="bool",
                              id="u32", entity="entity", pinned="u32", point="vec3",
                              reaction="vec3", torque="vec3", error="f32", strength="f32",
                              distance="f32", compliance="f32"), **selector),
        nodes=query(dict(count="u32", positions=("vec3", N), velocities=("vec3", N),
                         pinned=("bool", N), strain=("f32", N), mass=("f32", N))),
        contacts=query(dict(hits="u32", checks="u32", residual="f32", projection="f32",
                            exhausted="bool", selfHits="u32", swept="u32", depth=("f32", N),
                            contactLimit="u32", remaining="u32", requested="u32",
                            rejections="u32", firstRejected="u32",
                            initialTests="u32", initialOverlaps="u32", initialDepth="f32", coupledHits="u32")),
        events=query(dict(count="u32", returned="u32", timestamps=("u32", 16), causes=("u32", 16),
                          seams=("u32", 16), segments=("u32", 16)), offset=("u32", 0, 64, 0)),
        stitch=query(dict(available="bool", opened="bool", tension="f32", damage="f32", gap="f32",
                          openedTick="u32", cause="u32"), seam=group, segment=("u32", 0, 63, 0)),
        budget=query(dict(version="u32", topology="u32", binding="u32", quality="u32", vertices="u32",
                          triangles="u32", constraints="u32", renderVertices="u32", renderFaces="u32",
                          substeps="u32", iterations="u32", active="bool", bytes="u32",
                          mass="f32", contactLimit="u32", limitation="u32", requested="u32",
                          capacity="u32", work="u32", panels="u32", samples="u32", origin="vec3",
                          limited="bool", teleported="bool", tearCount="u32", anchorError="f32")))
