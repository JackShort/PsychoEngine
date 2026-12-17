"""Prepare exact physical volumes from ordinary Destruction library assets.

Use the host's public point-cloud fitter, then validate the selected owner
against its measured volume. Never fill an opening to make a shape fit.
"""
import math
from recipe import compound
from rounded import reframe
from solid import Problem,check,mean,plus,sub,scale,digest


def fitted(asset,names,dynamic,call):
    # Import locally so the ordinary box path remains a host-free operation.
    from bind import rotate,quaternion,compose
    collection=[asset["parts"][key] for key in names]
    total=compound([part["physics"] for part in collection])
    mass=total["mass"]
    check(.001<=mass<=1e6,"runtime.mass",names,"Mass is outside the dynamic range",mass=mass)
    # Reconstruct positions from each part's actual render origin. A supplied
    # author pivot can differ from the centre of either volume or mass.
    base=mean(total["bounds"])
    pts=sorted({tuple(sub(plus(part["physics"]["pivot"],v["position"]),base))
                for part in collection for v in part["mesh"]["vertices"]})
    try:
        row=call("geometry.collision",buffers=True,items=[
            dict(mesh=dict(positions=pts),settings=dict(kind="convex"))])["rows"][0]
    except RuntimeError as e:
        raise Problem("runtime.fit",names,"The host could not fit the selected convex owner",
                      "Simplify the boundary or divide the assembly",reason=str(e)[:360]) from e
    check(row["shapeCount"]==1 and row["paddedHulls"]==0,"runtime.fit",names,
          "Expected one solid with no padding")
    placed=row["shapes"][0]
    shape=placed["shape"]
    check(shape["type"]=="convex","runtime.fit",names,"Unexpected host collision shape")
    origin=plus(base,placed["translation"])
    q=tuple(placed["rotation"])
    inverse=(*scale(q,-1),q[3])
    centre=total["centre"]
    local=rotate(inverse,sub(centre,origin))
    inertia=total["principal"] if dynamic else None
    principal=compose(inverse,quaternion(total["axes"]))
    moment=call("geometry.convex",items=[dict(shape=shape,mass=mass,centerOfMass=local)])["rows"][0]
    error=moment["volume"]/total["volume"]-1
    gap=row["residuals"]["maxOutside"]
    span=math.dist(*total["bounds"])
    check(abs(error)<=2e-6 and gap<=span*2e-6,"runtime.opening",names,
          "A single solid convex collider cannot represent this owner",
          "Split concave groups into separate owners or use a different pool",
          relativeExcess=error,maxOutside=gap,expectedVolume=total["volume"],volume=moment["volume"])
    return dict(parts=names,pivot=origin,rotation=q,centre=centre,
                centerOfMass=local if dynamic else (0.,0.,0.),
                half=tuple(max(abs(x)for x in axis)for axis in zip(*shape["vertices"])),
                mass=mass,inertia=inertia,inertiaOrientation=principal,excessRatio=error,
                shape=shape,fit=dict(digest=row["digest"],volume=moment["volume"],
                              faces=moment["faces"],edges=moment["edges"],
                              vertices=row["collisionVertices"],maxOutside=gap))
def assembly(asset,names,dynamic,call,cache):
    """Keep each convex leaf in a common frame and ask the host to test seams.

    Mesh transforms are expressed relative to the mass centre. A child has
    no independent physics body until the collection actually separates.
    """
    from bind import IDENTITY,rotate,quaternion
    check(1<=len(names)<=16,"runtime.compoundParts",names,"A compound holds at most 16 leaves",
          "Split the requested pool into smaller rigid groups",required=len(names))
    if len(names)==1:
        key=(names[0],dynamic)
        if key not in cache:
            cache[key]=fitted(asset,names,dynamic,call)
        return cache[key]
    total=compound([asset["parts"][name]["physics"] for name in names])
    mass=total["mass"]
    check(.001<=mass<=1e6,"runtime.mass",names,"Mass is outside the dynamic range",mass=mass)
    origin=total["centre"]
    children=[]
    gap=0.
    for name in names:
        subfit=assembly(asset,[name],True,call,cache)
        raw=subfit["shape"]
        vertices=[sub(plus(subfit["pivot"],rotate(subfit["rotation"],v)),origin)
                  for v in raw["vertices"]]
        children.append(reframe(name,raw,vertices))
        gap=max(gap,subfit["fit"]["maxOutside"])
    vertices=[v for h in children for v in h["vertices"]]
    count=sum(len(h["triangles"])for h in children)
    check(len(vertices)<=256 and count<=496,"runtime.compoundSize",names,
          "Compound geometry exceeds the shared buffer limits",
          "Reduce the vertices or separate some leaves",vertices=len(vertices),triangles=count)
    shape=dict(type="compound",parts=children)
    try:
        moment=call("geometry.compound",items=[dict(shape=shape,mass=mass,centerOfMass=[0,0,0])])["rows"][0]
    except RuntimeError as error:
        raise Problem("runtime.compoundShape",names,"The host rejected this rigid assembly",
                      "Check for overlapping interiors or invalid child hulls",reason=str(error)[:400]) from error
    error=moment["volume"]/total["volume"]-1
    check(abs(error)<=2e-6 and len(moment["parts"])==len(names),
          "runtime.compoundVolume",names,"Fitted parts changed the occupied volume",
          relativeExcess=error,expectedVolume=total["volume"],volume=moment["volume"])
    return dict(parts=names,pivot=origin,rotation=IDENTITY,centre=origin,
                centerOfMass=(0.,0.,0.),mass=mass,half=tuple(max(abs(x) for x in axis)
                    for axis in zip(*vertices)),
                inertia=total["principal"] if dynamic else None,
                inertiaOrientation=quaternion(total["axes"]),excessRatio=error,shape=shape,
                fit=dict(digest=digest(shape),volume=moment["volume"],centroid=moment["centroid"],
                         maxOutside=gap,vertices=len(vertices),triangles=count,components=[
                             dict(name=names[row["index"]],firstVertex=row["firstVertex"],
                                  firstTriangle=row["firstTriangle"],vertices=row["vertices"],
                                  triangles=row["triangles"],volume=row["volume"],
                                  mass=asset["parts"][names[row["index"]]]["physics"]["mass"])
                             for row in moment["parts"]]))
