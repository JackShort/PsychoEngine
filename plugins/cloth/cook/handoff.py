"""Cook a pair of compatible cosmetic solver tiers sharing one render topology."""
from copy import deepcopy
from topology import require, digest, sub, mag, numbers
from fabric import pad, prepare, estimate


def map_to(source,target):
    old,new=source["ids"]["nodes"],target["ids"]["nodes"]
    s,r=source["records"]["Surface"],source["records"]["Render"]
    points=target["records"]["Surface"]["rest"]
    render=source["ids"]["renderSources"]
    mappings=r["mapA"]+r["mapB"]
    indices,weights=[],[]
    direct=0
    for name,idx in sorted(new.items(),key=lambda item:item[1]):
        if name in old:
            j=old[name]
            require(mag(sub(s["rest"][j],points[idx]))<1e-7,"level.rest",name,
                    "A retained simulation point moved")
            indices.append(j*0x010101)
            weights.append([0,0,0])
            direct+=1
        else:
            require(name in render,"level.name",name,"No common source point")
            f,b,c,h=mappings[render.index(name)]
            i,k,l=s["faces"][int(f)*3:int(f)*3+3]
            require(max(abs(1-b-c),abs(b),abs(c))<=2 and abs(h)<=.1,"level.projection",name,
                    "Source projection is too distant from the lower mesh")
            indices.append(i|(k<<8)|(l<<16));weights.append([b,c,h])
    return pad(indices,96),pad(weights,96,[0,0,0]),direct

def refine_pair(source,*,lower,upper=None,lower_steps=2,lower_iterations=1,
                near=6,far=11,marker=None,distant=None,capture=False,**recipe):
    near,far=numbers([near,far],2,"thresholds")
    require(type(capture) is bool, "level.capture","capture","Provide true or false")
    if distant is not None:
        release,enter=numbers(distant,2,"distant")
        require(far<=release<enter<=50000,"level.distant","distant",
                "Distant thresholds need far <= exit < entry <= 50000 metres")
        distant=[release,enter]
    require(type(lower_steps) is int and 1<=lower_steps<=4 and
            type(lower_iterations) is int and 1<=lower_iterations<=6,
            "level.steps","lower","Use 1..4 substeps and 1..6 iterations")
    require(0.1<=near<=1000 and near<far<=2000,"level.hysteresis","distance",
            "Choose strictly separated entry and exit distances")
    setup=recipe.pop("solver",{})
    require(not setup.get("authority",False) and "quality" not in setup,"level.authority","solver",
            "Only a cosmetic panel supports a distance-driven change")
    def variant(sim,quality):
        return prepare(source,simulation=sim,solver={**setup,"authority":False,"quality":quality,**(dict(substeps=lower_steps,iterations=lower_iterations) if quality else {})},**recipe)
    high=variant(upper,0)
    low=variant(lower,1)
    src=high["records"]
    dst=low["records"]
    require(src["Surface"]["vertices"]>dst["Surface"]["vertices"],"level.reduction","lower",
            "Lower quality needs fewer physical nodes")
    require(all(src["Render"][k]==dst["Render"][k] for k in ("vertices","triangles","faces","uv"))
            and high["ids"]["renderSources"]==low["ids"]["renderSources"],
            "level.render","lower","Render bindings must refer to one common topology")
    require(all(high["ids"][k]==low["ids"][k] for k in ("attachments","seams","groups","edgeGroups")),
            "level.ids","lower","An attachment, seam, or material region was lost")
    low_idx,low_w,direct=map_to(high,low)
    high_idx,high_w,kept=map_to(low,high)
    require(direct==kept==dst["Surface"]["vertices"],"level.subset","lower",
            "A reduced vertex has no stable identity in the high mesh")
    if marker is None:marker=next(iter(low["ids"]["nodes"]))
    require(marker in low["ids"]["nodes"],"level.marker","marker","Select a retained source point")
    ids=[panel["ids"]["nodes"][marker] for panel in (high,low)]
    identity=[panel["Surface"][k] for panel in (src,dst) for k in ("topology","binding")]
    combined=deepcopy(high)
    records=combined["records"]
    for name in ("Surface","Textile","Anchors","Stitches","Render"):
        if name in dst:
            records["Lower"+name]=dst[name]
    records["QualityRange"]=dict(near=near,far=far,identity=identity,marker=ids,
                                 outward=low_idx,inward=high_idx,toLower=low_w,toUpper=high_w)
    if distant is not None:records["QualityRange"]["distant"]=distant
    if capture:records["QualityRange"]["capture"]=True
    combined["assetSha256"]=digest(records)
    validate(combined)
    combined["report"]["cost"]=estimate(records)
    combined["tiers"]=dict(marker=marker,retained=direct,
       projected=src["Surface"]["vertices"]-kept,upper=high["report"]["counts"],
       lower=low["report"]["counts"],distant=distant,lowerRestErrorM=low["report"]["mapping"]["maxRestErrorM"])
    combined["tiers"]["cost"]=dict(upper=high["report"]["cost"],lower=low["report"]["cost"],
        traceBytes=112,captureBytes=1568 if capture else 0,**({"distantSteps":[1,1]} if distant else {}))
    return combined


def update_identities(records, high):
    """Include the current projection in both signatures after binding a model."""
    from topology import stable
    keys=records["QualityRange"]["identity"]
    s,t=records["Surface"],records["LowerSurface"]
    require(keys[0]==s["topology"] and keys[2]==t["topology"],
            "level.topology","QualityRange","A physical tier changed after cooking")
    s["binding"]=keys[1]=stable(high)
    t["binding"]=keys[3]=stable(digest([high,t["topology"],records["LowerRender"],
                                       records.get("LowerEdgeCurves")]))


def display(data, binding):
    """Reconstruct a dropped upper point once for all render consumers.

    The first M entries remain the lower physical nodes. A point retained
    by the reducer keeps its lower index. Other upper points, in canonical
    order, occupy the unused slots up to the upper node count.
    """
    high,low=data["Surface"],data["LowerSurface"]
    high_n,low_n=high["vertices"],low["vertices"]
    tier=data["QualityRange"]
    require(3<=low_n<high_n<=96 and not tier.get("reconstruct"),
            "level.count","QualityRange","Expected two distinct unrefined tiers")
    ordered=[]
    tail=low_n
    for k,word in enumerate(tier["inward"][:high_n]):
        i,j,l=(word>>q&255 for q in (0,8,16))
        require(max(i,j,l)<low_n and word>>24==0,"level.bounds",k,"Invalid lower point")
        if i==j==l:
            require(tier["outward"][i]==k*0x010101 and not any(tier["toUpper"][k]),
                    "level.inverse",k,"Missing inverse for a retained point")
            ordered.append(i)
        else:
            require(len({i,j,l})==3,"level.triangle",k,"Degenerate projection")
            ordered.append(tail)
            tail+=1
    require(sorted(ordered)==list(range(high_n)),"level.order","inward","Invalid display permutation")
    tier["reconstruct"]=high_n
    dense=deepcopy(data["Render"])
    for k in range(dense["vertices"]):
        values=dense["mapA" if k<256 else "mapB"]
        at=k%256
        f,b,c,h=values[at]
        start=3*int(f)
        x,y,z=[ordered[v] for v in high["faces"][start:start+3]]
        values[at]=[256+x+96*y+9216*z,b,c,h]
    mapped=deepcopy(data["EdgeCurves"])
    mapped["topology"]=low["topology"]
    for k,word in enumerate(mapped["map"][:mapped["vertices"]]):
        if word:
            mapped["map"][k]=(word&0xf0000000)|sum(ordered[word>>shift&127]<<shift for shift in (0,7,14,21))
    data["LowerRender"]=dense
    data["LowerEdgeCurves"]=mapped
    update_identities(data,binding)
    return dict(version=2,order=ordered,physical=low_n,display=high_n,
                virtual=high_n-low_n,render=dense["vertices"],triangles=dense["triangles"])


def validate(asset):
    """Verify shared IDs and transfer bindings before any project mutation."""
    r=asset["records"]
    require(digest(r)==asset["assetSha256"],"level.digest","asset","Cooked records changed")
    high,low,tier=r["Surface"],r["LowerSurface"],r["QualityRange"]
    n,m=high["vertices"],low["vertices"]
    require(3<=m<n<=96 and not high["authority"] and not low["authority"],
            "level.authority","Surface","Expected two compatible cosmetic tiers")
    require(tier["identity"]==[s[k] for s in (high,low) for k in ("topology","binding")],
            "level.identity","QualityRange","One tier no longer matches the binding")
    a,b=r.get("Anchors",{}),r.get("LowerAnchors",{})
    for k in (a.keys()|b.keys())-{"slots","local","weight","normal"}:
        require(a.get(k)==b.get(k),"level.anchor",k,"The two mount sets must agree")
    down=tier["outward"][:m]
    up=tier["inward"][:n]
    kept=[code&255 for code in down]
    require(len(set(kept))==m and max(kept)<n,"level.inverse","outward","Repeated or missing retained vertex")
    for j,k in enumerate(kept):
        require(down[j]==k*0x010101 and up[k]==j*0x010101 and
                not any(tier["toLower"][j]+tier["toUpper"][k]),"level.inverse",k,
                "A retained point lacks an exact inverse")
        require(mag(sub(high["rest"][k],low["rest"][j]))<1e-7,"level.rest",k,
                "An endpoint moved after reduction")
        for field in ("slots","local","weight","normal"):
            if field in a or field in b:
                require(field in a and field in b and a[field][k]==b[field][j],
                        "level.anchor",k,"A retained point changed its anchor")
        require(r["Textile"]["region"][k]==r["LowerTextile"]["region"][j],
                "level.material",k,"A retained point changed its material region")
    for idx,slot in enumerate(a.get("slots",[])[:n]):
        require(not slot or idx in kept,"level.anchor",idx,"A mount was lost during reduction")
    high_st,low_st=r.get("Stitches",{}),r.get("LowerStitches",{})
    for k in (high_st.keys()|low_st.keys())-{"pairs"}:
        require(high_st.get(k)==low_st.get(k),"level.stitch",k,"Stitch descriptions differ")
    for i in range(2*high_st.get("count",0)):
        k=low_st["pairs"][i]
        require(0<=k<m and high_st["pairs"][i]==kept[k],"level.stitch",i,
                "A seam endpoint disappeared or changed sides")
    for k in ("vertices","triangles","uv","faces"):
        require(r["Render"][k]==r["LowerRender"][k],"level.render",k,
                "Use one common render model at both distances")
    if "EdgeCurves" in r:
        require("LowerEdgeCurves" in r and tier.get("reconstruct")==n,
                "level.curves","EdgeCurves","Incomplete curved edge mapping")
        first,last=r["EdgeCurves"],r["LowerEdgeCurves"]
        require(first["amount"]==last["amount"] and first["vertices"]==last["vertices"],
                "level.curves","amount","Incompatible edge interpolation")
        reference=deepcopy(r)
        reference["QualityRange"]["reconstruct"]=0
        display(reference,asset["bindingSha256"])
        for field in ("LowerRender","LowerEdgeCurves","QualityRange"):
            require(reference[field]==r[field],"level.curves",field,"Reconstruct the dropped points and rerun binding")
    return True
