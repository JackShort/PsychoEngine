"""Zero-plugin export of sparsely occupied light proxies on all three axes."""
import hashlib
import json

from engine_fixture import fixture, ROOT


def check(p):
    rev=p.call("session.attach")["revision"]
    ids=[]
    for axis in range(3):
        model=f"sheet{axis}"
        ids.append(model)
        vertices=[]
        for y in (-.325,.325):
            for xyz in [[-.68,y,-.2],[.68,y,-.2],[0.,y,.2]]:
                xyz[1],xyz[axis]=xyz[axis],xyz[1]
                vertices.append(xyz)
        revision=p.call("models.prepare",base=rev,requestKey=model,id=model,distribute=True,
                        geometry=dict(kind="mesh",positions=vertices,indices=list(range(6))),
                        settings=dict(triangles=2,coarseTriangles=2,clustered=False,mergeStatic=False),
                        license="Original geometry",author="Engine test")
        rev=revision["revision"]
        observed=p.mcp("models.mesh",revision=rev,id=model,limit=1)
        assert observed["digest"]==revision["details"]["digest"]
    source=(ROOT/"examples/programs/lib/scene.psy").read_text()+"""
begin("Flat faces","Two independent faces on each extreme of a model boundary.",
      {sun:[.5,.6,.2],vegetation:0},{state:{},sdk:{version:1}},
      [4,4,6],[0,0,0],42)
for(const [index,asset] of ctx.input.assets.entries()){
   shape("test"+index,[2*index-2,0,0],{kind:"model",asset})
}
return await assemble()
"""
    edit=p.call("script.run",source=source,requestKey="place",
                input=dict(assets=ids,gameplay="return {step(){return {}}}"))["result"]
    out=p.export(edit["revision"])
    scene=json.loads((out/"scenery.json").read_bytes())
    results=[]
    for model in scene["visuals"]["models"]:
        for part in model["pieces"]:
            boxes=part["boxes"]
            lo,hi=part["min"],part["max"]
            axis=next(i for i in range(3) if abs(hi[i]-.325)<1e-5)
            assert all(lo[i]<=a[i]<=b[i]<=hi[i] for a,b in boxes for i in range(3))
            assert all(any(a[axis]==b[axis]==height for a,b in boxes)
                       for height in (lo[axis],hi[axis]))
            results.append(dict(axis=axis,count=len(boxes),min=lo,max=hi))
    assert sorted(r["axis"] for r in results)==[0,1,2]
    return dict(host=hashlib.sha256(p.binary.read_bytes()).hexdigest(),revision=edit["revision"],
                build=p.build,models=results)


if __name__=="__main__":
    with fixture("lighting-bounds") as (project,_):
        print(json.dumps(check(project),indent=2))
