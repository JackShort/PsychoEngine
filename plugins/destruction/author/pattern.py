"""Seeded fracture operations in the original asset frame."""
from collections import defaultdict
import math
import random
from solid import (
    EPS, X, UP, Z, ZERO, Problem, area_vector, basis, bounds, check, cross,
    dot, edges, length, mean, moments, pkey, plus, scale, shells, split,
    sub, tag, unit, vec,
)


def inside(faces,p):
    """Absolute solid angle handles nonconvex and disconnected surfaces."""
    radians=0.
    for f in faces:
        a=sub(f.points[0],p)
        u=length(a)
        for j in range(2,len(f.corners)):
            b,c=sub(f.corners[j-1].p,p),sub(f.corners[j].p,p)
            v,w=length(b),length(c)
            if min(u,v,w)<EPS:
                return True
            numerator=dot(a,cross(b,c))
            denominator=u*v*w+dot(a,b)*w+dot(a,c)*v+dot(b,c)*u
            radians+=math.atan2(numerator,denominator)
    return abs(radians)>math.pi


def sites(faces,opt,rng):
    automatic="sites" not in opt
    if not automatic:
        points=[vec(p) for p in opt["sites"]]
        check(1<=len(points)<=96 and len(set(points))==len(points),
              "site.list","sites","Declare 1 to 96 distinct sites")
        return points

    count=opt.get("count",8)
    check(type(count) is int and 1<=count<=96,"site.count","count","Expected 1 to 96 sites")
    lo,hi=bounds(p for f in faces for p in f.points)
    cell=max(hi[i]-lo[i] for i in range(3))*count**(-1/3)
    clustered=opt["pattern"]=="clustered"
    centres=[vec(c) for c in opt.get("centres",[])]
    spread=opt.get("spread",.39*cell)
    separation=opt.get("minDistance",.03*cell)
    check(spread>0 and separation>=0,"site.scale","spread","Expected nonnegative site scale")
    masks=opt.get("regions",[])
    points=[]
    for _ in range(512*count):
        if clustered and centres and rng.random()<opt.get("concentration",.86):
            p=pkey([rng.gauss(x,spread) for x in rng.choice(centres)])
        else:
            p=pkey([rng.uniform(a,b) for a,b in zip(lo,hi)])
        if any(x<a or x>b for x,a,b in zip(p,lo,hi)):
            continue
        density=opt.get("density",1.)
        for mask in masks:
            if "radius" in mask:
                selected=math.dist(p,vec(mask["centre"]))<=mask["radius"]
            else:
                selected=all(a<=x<=b for a,x,b in zip(vec(mask["min"]),p,vec(mask["max"])))
            if selected:
                density=mask["density"]
        check(0<=density<=1,"site.density","regions","Probability must lie in [0,1]")
        if rng.random()>density or any(math.dist(p,q)<separation for q in points):
            continue
        if not inside(faces,p):
            continue
        if clustered and not opt.get("centres") and len(centres)<max(1,round(math.sqrt(count)/2)):
            centres.append(p)
        points.append(p)
        if len(points)==count:
            return points
    raise Problem("site.exhausted","regions","No space for the requested site layout",
                  "Check density, reduce separation, or supply explicit sites",found=len(points))


class Pattern:
    def __init__(self,label,options,material,uv_scale):
        self.label=label
        self.opt=options
        self.rng=random.Random(tag([label,options.get("seed",0)]))
        self.material=material
        self.uv_scale=uv_scale
        self.planes={}
        self.notes=[]
        self.points=[]

    def cut(self,solid,n,h,name,gap=0.):
        key=f"{self.label}/{name}"
        if not solid:
            return [],[]
        n=unit(n)
        if key not in self.planes:
            self.planes[key]=dict(normal=n,level=h,gap=gap)
        args=dict(material=self.material,uvscale=self.uv_scale)
        negative,positive=split(solid,n,h-gap*.5,key,**args)
        if gap>0. and positive:
            _,positive=split(positive,n,h+gap*.5,key,**args)
        return negative,positive

    def voronoi(self,solid):
        options=self.opt
        axis=unit(vec(options.get("grain",X)))
        stretch=options.get("elongation",4. if options["pattern"]=="directional" else 1.)
        check(.05<=stretch<=100,"site.elongation","elongation","Choose a ratio between .05 and 100")
        metric=1/(stretch*stretch)-1
        points=sites(solid,options,self.rng)
        self.points=points
        for i,p in enumerate(points):
            current=solid
            # Cut closer neighbours first to discard redundant cells early.
            ordered=sorted(range(len(points)),key=lambda j:(math.dist(p,points[j]),j))
            for j in ordered:
                if j==i:
                    continue
                q=points[j]
                diff=sub(q,p)
                n=unit(plus(diff,scale(axis,dot(diff,axis)*metric)))
                h=dot(mean([p,q]),n)
                if all(dot(v,n)<=h+EPS for f in current for v in f.points):
                    continue
                current,_=self.cut(current,n,h,f"bisector.{min(i,j)}.{max(i,j)}")
                if not current:
                    break
            if current:
                yield f"cell{i}",current
            else:
                self.notes.append(dict(code="site.empty",site=i))

    def grid(self,solid,origin,n,step,label,jitter=0.,gap=0.):
        check(step>.0005 and 0<=gap<.85*step,"grid.step",label,"Invalid spacing or joint gap")
        values=[dot(p,n)-origin for f in solid for p in f.points]
        first=math.floor(min(values)/step)
        last=math.ceil(max(values)/step)
        check(last-first<257,"grid.budget",label,"Too many cuts in a row")
        current=solid
        for i in range(first+1,last):
            h=origin+step*(i+self.rng.uniform(-jitter,jitter))
            if not current:
                break
            slab,current=self.cut(current,n,h,f"{label}.{i}",gap)
            if slab:
                yield i-1,slab
        if current:
            yield last-1,current

    def masonry(self,solid):
        opt=self.opt
        lo,hi=bounds(p for f in solid for p in f.points)
        size=sub(hi,lo)
        w=opt.get("width",.45)
        h=opt.get("courseHeight",.21)
        d=opt.get("depth",size[2])
        gap=opt.get("joint",0.)
        stagger=opt.get("stagger",.5)
        variation=opt.get("variation",0.)
        check(0<=stagger<=1 and 0<=variation<=1,"grid.variation","stagger","Outside [0,1]")
        for layer,slab in self.grid(solid,lo[2],Z,d,"wythe",gap=gap):
            for row,slice_ in self.grid(slab,lo[1],UP,h,f"row.{layer}",gap=gap):
                start=lo[0]-stagger*(row%2)*w
                for i,part in self.grid(slice_,start,X,w,f"brick.{layer}.{row}",.25*variation,gap):
                    yield f"brick{layer}.{row}.{i}",part

    def radial(self,solid):
        opt=self.opt
        n=unit(vec(opt.get("normal",Z)))
        centre=vec(opt.get("centre",ZERO))
        u,v=basis(n)
        count=opt.get("divisions",8)
        jitter=opt.get("variation",0.)
        rings=opt.get("rings",[])
        check(type(count) is int and 3<=count<=64 and 0<=jitter<=1,
              "radial.count","divisions","Expected 3 to 64 divisions")
        check(all(r>0 and math.isfinite(r) for r in rings) and rings==sorted(set(rings)),
              "radial.rings","rings","Provide increasing positive radii")
        step=math.tau/count
        angles=[step*(i+self.rng.uniform(-.19,.19)*jitter) for i in range(count)]
        rays=[plus(scale(u,math.cos(a)),scale(v,math.sin(a))) for a in angles]
        slices=[(0,solid)]
        if opt.get("thickness"):
            depth=min(dot(p,n) for f in solid for p in f.points)
            slices=list(self.grid(solid,depth,n,opt["thickness"],"slices"))
        for layer,slab in slices:
            for i,(a,b) in enumerate(edges(rays)):
                left,right=cross(n,a),cross(n,b)
                _,current=self.cut(slab,left,dot(left,centre),f"spoke.{i}")
                current,_=self.cut(current,right,dot(right,centre),f"spoke.{(i+1)%count}")
                normal=unit(plus(a,b))
                for j,radius in enumerate(rings):
                    h=dot(centre,normal)+radius*dot(normal,a)
                    inner,current=self.cut(current,normal,h,f"ring.{j}.{i}")
                    if inner:
                        yield f"sector{layer}.{i}.{j}",inner
                if current:
                    yield f"sector{layer}.{i}.{len(rings)}",current

    def planes_cut(self,solid):
        opt=self.opt
        cuts=opt.get("planes",[])
        spacing=opt.get("spacing")
        if spacing is not None:
            check(not cuts and 0<=opt.get("variation",0.)<=1,"cut.choice",self.label,
                  "Use spacing with variation in [0,1] or use explicit planes")
            n=unit(vec(opt.get("grain",X)))
            base=min(dot(p,n) for f in solid for p in f.points)
            for i,part in self.grid(solid,base,n,spacing,"split",opt.get("variation",0.)*.25):
                yield f"slab{i}",part
            return
        check(1<=len(cuts)<=32,"cut.count","planes","Provide 1–32 planes or positive spacing")
        current={"root":solid}
        for i,plane in enumerate(cuts):
            out={}
            if "points" in plane:
                check(len(plane["points"])==3 and not {"normal","point","offset"}.intersection(plane),
                      "cut.geometry",i,"Declare a triangle cutter or an explicit plane")
                a,b,c=map(vec,plane["points"])
                n=unit(cross(sub(b,a),sub(c,a)),path=f"planes[{i}]")
                level=dot(n,c)
            else:
                n=unit(vec(plane["normal"]))
                c=vec(plane.get("point",ZERO))
                level=plane.get("offset",dot(n,c))
            for name,part in current.items():
                if plane.get("region") and plane["region"]!=name:
                    out[name]=part
                    continue
                a,b=self.cut(part,n,level,f"plane.{i}")
                if a and b:
                    out[name+"a"]=a
                    out[name+"b"]=b
                else:
                    out[name]=part
            current=out
            check(len(current)<=512,"cut.budget",self.label,"Exceeded 512 physical regions")
        yield from current.items()

    def partition(self,solid):
        """Keep every cell outside a bounded fracture volume uncut."""
        if "extent" in self.opt:
            extent=self.opt["extent"]
            check(len(extent)==2,"cut.extent",self.label,"Supply [minXYZ, maxXYZ] in asset metres")
            lo,hi=map(vec,extent)
            check(all(x<y for x,y in zip(lo,hi)),"cut.extent",self.label,"Empty fracture extent")
            for axis,n in enumerate((X,UP,Z)):
                outer,solid=self.cut(solid,n,lo[axis],f"extent.{axis}.min")
                if outer:
                    yield f"rim{axis}a",outer
                solid,outer=self.cut(solid,n,hi[axis],f"extent.{axis}.max")
                if outer:
                    yield f"rim{axis}b",outer
            check(solid,"cut.extent",self.label,"Fracture extent misses the solid")
        pattern=self.opt["pattern"]
        if pattern in {"uniform","clustered","directional","voronoi"}:
            iterator=self.voronoi(solid)
        elif pattern=="radial":
            iterator=self.radial(solid)
        elif pattern=="masonry":
            iterator=self.masonry(solid)
        elif pattern=="planar":
            iterator=self.planes_cut(solid)
        elif pattern=="custom":
            iterator=self.voronoi(solid) if self.opt.get("sites") else self.planes_cut(solid)
        elif pattern=="existing":
            iterator=[("part",solid)]
        else:
            raise Problem("cut.pattern",self.label,"Unknown fracture pattern")
        yield from iterator

    def pieces(self,solid):
        count=0
        for name,fragment in self.partition(solid):
            pieces=shells(fragment)
            for index,part in enumerate(pieces):
                count+=1
                check(count<=512,"cut.budget",self.label,"Exceeded 512 prepared pieces")
                volume=moments(part,1.)["volume"]
                key=f"{self.label}.{name}"+(f".{index}" if len(pieces)>1 else "")
                if volume<self.opt.get("minVolume",0.):
                    self.notes.append(dict(code="undersized",piece=key,volumeM3=volume,
                                proposal="Merge into the neighbour with the largest shared face"))
                yield key,part
