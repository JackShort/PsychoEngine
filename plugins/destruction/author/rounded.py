"""Rebase an SDK-verified convex leaf into another physics frame.

Rounding a rigidly transformed support polygon to body-local f32 can change
which diagonal keeps every other vertex behind the two incident triangles.
Use integer determinant signs on those actual coordinates. Never move a
point to repair a plane or merge points across a seam.
"""
import struct
from solid import check,dot,cross,sub


def reframe(name,shape,positions):
    local=[struct.unpack("<3f",struct.pack("<3f",*xyz)) for xyz in positions]
    check(len(set(local))==len(local),"runtime.compoundPrecision",name,
          "Two distinct support vertices coincide in the owner frame",
          "Use smaller groups or remove the thin feature")
    # Every binary float has an exact integer representation in this unit.
    denom=max(v.as_integer_ratio()[1] for p in local for v in p)
    xyz=[tuple(int(v*denom) for v in p) for p in local]
    keys=range(len(xyz))
    def plane(tri):
        a,b,c=(xyz[i] for i in tri)
        return cross(sub(b,a),sub(c,a))
    def test(tri):
        n=plane(tri)
        return any(n) and all(dot(n,sub(p,xyz[tri[0]]))<=0 for p in xyz)
    if all(test(t) for t in shape["triangles"]):
        return dict(shape,vertices=local)
    def norm2(v):
        return dot(v,v)
    # Establish a nondegenerate seed tetrahedron from distant points.
    a=min(keys,key=xyz.__getitem__)
    b=max(keys,key=lambda j:norm2(sub(xyz[j],xyz[a])))
    c=max(keys,key=lambda j:norm2(plane((a,b,j))))
    n=plane((a,b,c))
    d=max(keys,key=lambda j:abs(dot(n,sub(xyz[j],xyz[a]))))
    check(dot(n,sub(xyz[d],xyz[a]))!=0,"runtime.compoundPrecision",name,
          "Shape collapsed to a surface at physics precision")
    def side(t,j):
        return dot(plane(t),sub(xyz[j],xyz[t[0]]))
    seed=[a,b,c,d]
    triangles=[]
    for r in seed:
        t=tuple(i for i in seed if i!=r)
        triangles.append(t if side(t,r)<0 else t[::-1])
    for j in keys:
        if j in seed:continue
        # Shared edges of two visible triangles cancel. Retain the oriented
        # horizon at the boundary of the newly exposed patch.
        edge=set()
        kept=[]
        for t in triangles:
            if side(t,j)<=0:
                kept.append(t)
                continue
            for x,y in zip(t,t[1:]+t[:1]):
                if (y,x) in edge:edge.remove((y,x))
                else:edge.add((x,y))
        triangles=kept+[(x,y,j) for x,y in sorted(edge)]
    used=sorted({j for tri in triangles for j in tri})
    check(len(triangles)==2*len(used)-4 and all(test(t) for t in triangles),
          "runtime.compoundPrecision",name,"Could not recover the rounded convex surface")
    remap={old:i for i,old in enumerate(used)}
    return dict(shape,vertices=[local[j] for j in used],
                triangles=[tuple(remap[j] for j in t) for t in triangles])
