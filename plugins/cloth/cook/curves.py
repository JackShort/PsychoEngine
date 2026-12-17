"""Render-only refinement of a cooked indexed cloth.

This pass requires the original, unreduced simulation triangles and their UV
corners. Run it before binding an engine mesh. No new mass, tear endpoints,
particles, gameplay IDs or constraints are introduced.
"""
from collections import Counter, defaultdict
from copy import deepcopy
from math import isfinite
from topology import add, cross, digest, dot, edges, mag, mul, pair, require, stable, sub, unit
from fabric import pad, estimate


def cubic(prev, a, b, after, t, amount=1.0):
    """Double-precision reference for the bounded GPU interpolation."""
    e = sub(b, a)
    def tangent(d):
        direction = unit(d)
        u = min(1., max(0., (dot(direction, unit(e))-.15)/.65))
        return mul(sub(mul(direction, mag(e)), e), .5*u*u*(3-2*u))
    left, right = tangent(sub(a, prev)), tangent(sub(after, b))
    shift = mul(sub(mul(left, 1-t), mul(right, t)), t*(1-t))
    gain = min(1., .085*mag(e)/max(mag(shift), 1e-8))
    return add(add(a, mul(e, t)), mul(shift, gain*amount))


def project(triangle, x):
    a, b, c = triangle
    u, v, q = sub(b, a), sub(c, a), sub(x, a)
    s, t, r = dot(u, u), dot(v, v), dot(u, v)
    du, dv = dot(q, u), dot(q, v)
    area = mag(cross(u, v))
    denominator = area*area
    require(denominator > 1e-20, "curve.flat", "Surface.faces", "Zero area triangle")
    n = unit(cross(u, v))
    y = (du*t-dv*r)/denominator
    z = (dv*s-du*r)/denominator
    h = dot(n, q)
    error = mag(sub(add(add(mul(u, y), mul(v, z)), mul(n, h)), q))
    require(abs(y) <= 32 and abs(z) <= 32 and abs(h) <= 1000 and error < .0001,
            "curve.projection", "Render.map", "Ill-conditioned parent triangle")
    return [y, z, h], error


def refine(asset, *, segments=3, amount=1.0, boundary_only=False):
    """Copy an unbound panel and subdivide each render triangle by N squared."""
    require(asset["assetSha256"] == digest(asset["records"]), "asset.digest", "asset",
            "Cooked record hash mismatch", "Rebuild from the source")
    out = deepcopy(asset)
    data = out["records"]
    s, r = data["Surface"], data["Render"]
    require("stream" not in asset and "deformation" not in asset,
            "curve.stream", "asset", "A bound stream has fixed triangle and vertex counts",
            "Refine the source first, then prepare the engine model from that geometry")
    require(not {"Scatter", "EdgeCurves", "Playback"}.intersection(data),
            "curve.bound", "records", "Refine once before mesh or cache binding")
    require(type(segments) is int and segments in (2, 3, 4),
            "curve.segments", "segments", "Choose 2, 3 or 4")
    require(type(amount) in (float, int) and isfinite(amount) and 0 <= amount <= 1,
            "curve.amount", "amount", "Expected a finite amount from zero to one")
    n = segments
    require(r["triangles"]*n*n <= 768, "curve.triangles", "Render",
            "Refined surface exceeds 768 triangles", "Use fewer segments")
    pos = s["rest"][:s["vertices"]]
    faces = [tuple(s["faces"][k:k+3]) for k in range(0,3*s["triangles"],3)]
    lookup = {frozenset(keys):i for i, keys in enumerate(faces)}
    rows = (r["mapA"]+r["mapB"])[:r["vertices"]]
    uv = r["uv"][:r["vertices"]]
    source = []
    for i, (f, b, c, h) in enumerate(rows):
        w = (1-b-c, b, c)
        choose = w.index(max(w))
        require(abs(h) < 1.e-7 and all(abs(x-(k==choose)) < 1.e-7 for k,x in enumerate(w)),
                "curve.reduced", f"Render.map[{i}]", "Source corner is not a simulation node",
                "Cook without reduction or retain the original render bindings")
        source.append(faces[int(f)][choose])
    original = len(source)
    points = [pos[i] for i in source]
    counts = Counter(pair(a,b) for tri in faces for a,b in edges(tri))
    adjacency = defaultdict(list)
    for a,b in sorted(counts):
        adjacency[a].append(b)
        adjacency[b].append(a)
    anchors, joins = data.get("Anchors",{}), data.get("Stitches",{})
    sewn = set(joins.get("pairs",[])[:2*joins.get("count",0)])
    pinned = {i for i,k in enumerate(anchors.get("slots",[]))
              if k and not anchors["modes"][k-1] and anchors["weight"][i]>=.999}
    # Canonical orientation and paired tangents are essential. If the side
    # labels disagree or chains branch, retain the unmodified linear edge.
    members, rails = defaultdict(list), {}
    for k in range(joins.get("count",0)):
        seam, segment = joins["seam"][k], joins["segment"][k]
        row = joins["pairs"][2*k:2*k+2]
        for side, node in enumerate(row):
            members[node].append((seam,segment,side))
        rails[seam,segment] = row
    def stitch_curve(a,b,weight):
        if len(members[a])!=1 or len(members[b])!=1:
            return None
        sa,ia,ka = members[a][0]
        sb,ib,kb = members[b][0]
        if sa!=sb or ka!=kb or abs(ia-ib)!=1:
            return None
        if ib<ia:
            a,b,ia,ib,weight = b,a,ib,ia,n-weight
        def extension(center,step,node):
            middle = rails[sa,center]
            adjacent = rails.get((sa,center+step))
            if not adjacent or any(len(members[k])!=1 for k in adjacent):
                return node
            if not all(pair(u,v) in counts for u,v in zip(middle,adjacent)):
                return node
            return adjacent[ka]
        return extension(ia,-1,a),a,b,extension(ib,1,b),weight
    def continuation(a, b):
        direction = unit(sub(pos[b], pos[a]))
        border = counts[pair(a,b)] == 1
        def quality(k):
            return dot(direction, unit(sub(pos[a], pos[k])))
        candidates = [k for k in adjacency[a] if k != b and
                      (not border or counts[pair(a,k)] == 1)]
        if not candidates:
            return a
        best = max(candidates,key=quality)
        return best if quality(best) > (.20 if border else .78) else a

    # Canonical render IDs retain UV islands. Physical IDs alone would weld
    # UV splits and sewn-but-breakable material edges.
    cache, paths = {}, {}
    words, packed = [0]*original, []
    errors = []
    def point(i, j):
        w = tuple(sorted((k,m) for k,m in zip(corners, (n-i-j,i,j)) if m))
        if len(w) == 1:
            return w[0][0]
        if w in cache:
            return cache[w]
        index = len(rows)
        require(index < 512,"curve.vertices","Render", "Refined surface exceeds 512 vertices",
                "Use fewer segments or fewer split UV islands")
        cache[w] = index
        uv.append([sum(m*uv[k][d] for k,m in w)/n for d in range(2)])
        target = tuple(sum(m*points[k][d] for k,m in w)/n for d in range(3))
        word = 0
        if len(w) == 2:
            (a,ra,_), (b,rb,weight) = sorted((source[k],k,m) for k,m in w)
            route = paths.setdefault((ra,rb), [ra]+[None]*(n-1)+[rb])
            route[weight] = index
            if counts[a,b]==1 or not boundary_only:
                stencil = (stitch_curve(a,b,weight) if {a,b} <= sewn else
                           (continuation(a,b),a,b,continuation(b,a),weight))
                if stencil:
                    x,a,b,y,weight = stencil
                    if x != a or y != b:
                        u = 12*weight//n
                        word = x|(a<<7)|(b<<14)|(y<<21)|(u<<28)
                        if not {a,b} <= pinned:
                            target = cubic(pos[x], pos[a], pos[b], pos[y], weight/n, amount)
        words.append(word)
        points.append(target)
        params, error = project(triangle, target)
        rows.append([parent]+params)
        errors.append(error)
        return index

    def emit(a, b, c):
        local = cross(sub(points[b],points[a]), sub(points[c],points[a]))
        require(dot(local, outward) > 0, "curve.fold", "Render.faces",
                "Refinement inverts a triangle at rest", "Reduce the amount or fix the aspect ratio")
        packed.append(a|(b<<10)|(c<<20))

    for abc in r["faces"][:r["triangles"]]:
        corners = tuple((abc>>k)&1023 for k in (0,10,20))
        parent = lookup.get(frozenset(source[k] for k in corners))
        require(parent is not None, "curve.reduced", "Render.faces", "Source has unrelated topology")
        triangle = [pos[k] for k in faces[parent]]
        a,b,c = [points[k] for k in corners]
        outward = cross(sub(b,a),sub(c,a))
        for i in range(n):
            for j in range(n-i):
                emit(point(i,j), point(i+1,j), point(i,j+1))
                if i+j < n-1:
                    emit(point(i+1,j), point(i+1,j+1), point(i,j+1))
    r.update(vertices=len(rows), triangles=len(packed), uv=pad(uv,512,[0,0]),
             mapA=pad(rows[:256],256,[0]*4), mapB=pad(rows[256:],256,[0]*4),faces=pad(packed,768))
    curves = dict(topology=s["topology"], vertices=len(words), amount=amount, map=pad(words,512))
    data["EdgeCurves"] = curves
    out["bindingSha256"] = digest([out["bindingSha256"], r, curves])
    s["binding"] = stable(out["bindingSha256"])
    if "QualityRange" in data:
        from handoff import display
        out["tiers"]["display"] = display(data, out["bindingSha256"])
    out["assetSha256"] = digest(data)
    out["ids"]["renderSources"].extend([None]*(len(rows)-original))
    route = [dict(a=source[a],b=source[b],border=counts[pair(source[a],source[b])]==1,path=keys)
             for (a,b),keys in sorted(paths.items())]
    out["detail"] = dict(edges=route, source=source)
    out["report"]["refinement"] = dict(segments=n, amount=amount, boundaryOnly=boundary_only,
        vertices=len(rows), triangles=len(packed), sourceVertices=original,
        curved=sum(bool(x) for x in words), restErrorM=max(errors))
    out["report"]["cost"] = estimate(data)
    if "QualityRange" in data:
        from handoff import validate
        validate(out)
        for key in ("upper","lower"):
            out["tiers"][key].update(renderVertices=len(rows), renderFaces=len(packed))
        out["tiers"]["cost"]["edgeBytes"]=2080
    return out
