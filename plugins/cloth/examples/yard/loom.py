"""Author original woven PBR surfaces and bind the cooked model's actual vertex order.

All outputs are generated inside the example project. Inputs are the cooked
panel records. A UV tile offset preserves matching positions on a prepared
split. Offsets repeat the same material and carry no simulation displacement.
"""
import math
from pathlib import Path
import struct
import zlib
from zipfile import ZIP_STORED, ZipFile, ZipInfo
from copy import deepcopy
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"cook"))
from topology import stable, digest


def png(edge, pixels):
    def part(label,data):
        return struct.pack(">I",len(data))+label+data+struct.pack(">I",zlib.crc32(label+data))
    stride=edge*3
    data=b"".join(b"\0"+pixels[j:j+stride] for j in range(0,len(pixels),stride))
    return (b"\x89PNG\r\n\x1a\n"+part(b"IHDR",struct.pack(">IIBBBBB",edge,edge,8,2,0,0,0))+
            part(b"IDAT",zlib.compress(data,level=6))+part(b"IEND",b""))


def thread(garment, edge=512):
    base=garment["tint"]
    trim=garment["trim"]
    motif=garment["motif"]
    width,height=garment["width"],garment["height"]
    scale=min(width,height)
    step=max(width,height)/edge
    hem=max(.008,min(.085,.035*scale))
    color,normal,orm=bytearray(),bytearray(),bytearray()
    def ink(d,w):
        return min(1.,max(0.,.5+(w-abs(d))/step))
    def byte(x):
        return min(255,max(0,int(255*x+.5)))
    def pigment(x):
        return byte(math.sqrt(max(0.,x)))
    for row in range(edge):
        v=(row+.5)/edge
        y=v*height
        dy=min(y,height-y)
        for col in range(edge):
            u=(col+.5)/edge
            x=u*width
            dx=min(x,width-x)
            e=min(dx,dy)
            bias=x if dy<dx else y
            thread_x=math.sin(2*math.pi*121*x)
            thread_y=math.sin(2*math.pi*96*y)
            fabric=1+.03*(thread_x+thread_y)
            dye=0.
            if motif==2:
                fabric*=1+.038*math.sin(math.tau*(u*3-.26))-.22*ink(((x*6/width+.5)%1-.5)*width/6,.004)
                dye=.91*ink(y-.804*height,.031*height)+.59*ink(y-.864*height,.009*height)
                if math.hypot(min(u,1-u),min(v,1-v))<.135:
                    dye+=.45
                a,b=x-width*.5,y-height*.414
                radius=math.hypot(a,b)
                def spike(a,b):
                    return max(abs(a),abs(b))+4.6*min(abs(a),abs(b))
                axis=spike(a,b)
                diagonal=spike(a+b,a-b)*1.5/math.sqrt(2.)
                split=.96 if (a*b>0)==(abs(a)>abs(b)) else .58
                needle=split*min(1.,max(0.,.5+(.256*scale-min(axis,diagonal))/step))
                dye=max(dye,ink(radius-.198*scale,.004*scale),.7*ink(radius-.215*scale,.0015*scale),needle)
            elif motif==1:
                diamond=abs((bias/(2.1*hem))%1-.5)*2+abs(e/hem-2.4)
                dye=max(dye,.81*ink((diamond-.6)*hem,.11*hem))
                fabric*=1+.056*math.sin(math.tau*(x*54+.46*abs((y*19)%1-.5)))
            dye=min(1.,max(dye,.82*ink(e,hem),ink(e-1.42*hem,.115*hem)))
            seam=ink(abs(e-.51*hem)-.17*hem,.0019)*(.57+.43*math.sin(math.tau*62*bias))
            phase=u*math.tau*6+1.15*math.sin(v*4.7+13*u)+.8*math.sin(v*6.1+u)
            degree=(.29 if motif==1 else .065)*(1-.34*v)
            fabric*=1-.24*degree*(1+math.cos(phase))
            rgb=[a*(1-dye)*fabric+b*dye for a,b in zip(base,trim)]
            color.extend(pigment(c*(1-.6*seam)+d*.6*seam) for c,d in zip(rgb,[.81,.7,.45]))
            nx=degree*(math.sin(phase)+.28*math.sin(82*u+8.6*v))+.037*thread_x
            ny=.048*thread_y
            nz=math.sqrt(max(0.,1.-nx*nx-ny*ny))
            normal.extend((byte(.5+.5*nx),byte(.5+.5*ny),byte(.5+.5*nz)))
            orm.extend((244,byte(.76-.14*dye-.16*seam+.032*thread_y),0))
    return {name+".png":png(edge,data) for name,data in zip(("color","normal","orm"),(color,normal,orm))}


def geometry(records):
    sim=records["Surface"]
    render=records["Render"]
    positions=[]
    labels=[]
    packed=render["faces"][:render["triangles"]]
    indices=[(value>>n)&1023 for value in packed for n in (0,10,20)]
    for i,(tri,v,w,d) in enumerate((render["mapA"]+render["mapB"])[:render["vertices"]]):
        idx=3*int(tri)
        a,b,c=[sim["rest"][j] for j in sim["faces"][idx:idx+3]]
        def cross(k):
            y,z=(k+1)%3,(k+2)%3
            return (b[y]-a[y])*(c[z]-a[z])-(b[z]-a[z])*(c[y]-a[y])
        n=[cross(k) for k in range(3)]
        inv=1./math.hypot(*n)
        pt=[x*(1-v-w)+y*v+z*w+t*inv*d for x,y,z,t in zip(a,b,c,n)]
        uv=list(render["uv"][i])
        # Encode coincident UV seam ownership with an exact whole-tile shift.
        # This is resolved per connected component below to keep UV derivatives.
        positions.append(pt)
        labels.append(uv)
    components=list(range(len(positions)))
    for k in range(0,len(indices),3):
        group={components[j] for j in indices[k:k+3]}
        components=[min(group) if j in group else j for j in components]
    charts=sorted(set(components))
    for i,v in enumerate(labels):
        v[0]+=2*charts.index(components[i])
    return dict(kind="mesh",indices=indices,positions=positions,uv=labels,roughness=.74)

def model(p,asset,key,slot,edge=512):
    """Bind an editable panel to an engine model without changing core."""
    records=asset["records"]
    assert 0<=slot<4 and "Scatter" not in records
    source=geometry(records)
    archive=Path("assets")/(key+".zip")
    root=p.root/archive
    root.parent.mkdir(parents=True,exist_ok=True)
    maps=thread(records["Fabric"],edge)
    with ZipFile(root,"w") as z:
        for name,data in maps.items():
            info=ZipInfo(name,(2000,1,1,0,0,0))
            info.compress_type=ZIP_STORED
            z.writestr(info,data)
    attribution=dict(distribute=True,author="OuterEngine cloth examples",
                     license="Original procedural textile and panel geometry")
    surface=key+"_yarn"
    base=p.call("session.attach")["revision"]
    revision=p.call("asset.import",id=surface,base=base,path=str(archive),
                    settings=dict(kind="surface",maps={name[:-4]:name for name in maps}),
                    requestKey=key+"-material",**attribution)["revision"]
    settings=dict(surface=surface,pivot="source",mergeStatic=False,clustered=False,
                  coarseTriangles=max(100,records["Render"]["triangles"]),threshold=16)
    product=p.call("models.prepare",base=revision,id=key,geometry=source,settings=settings,
                   requestKey=key+"-model",**attribution)
    rev=product["revision"]
    mesh=p.call("models.mesh",revision=rev,id=key,lod="coarse",table="vertices",piece=0,limit=512)
    assert not mesh["truncated"] and mesh["total"]==len(source["positions"]),mesh["summary"]
    lane=[0xffffffff]*512
    maximum=0.
    for row in mesh["rows"]:
        ranked=sorted((math.dist(x,row["restPosition"])+math.dist(uv,row["uv"]),i)
                      for i,(x,uv) in enumerate(zip(source["positions"],source["uv"])))
        error,target=ranked[0]
        assert error<.003 and ranked[1][0]-error>.001,(row,ranked[:2])
        assert lane[row["streamIndex"]]==0xffffffff
        lane[row["streamIndex"]]=target
        maximum=max(maximum,math.dist(source["positions"][target],row["restPosition"]))
    count=mesh["total"]
    assert sorted(lane[:count])==list(range(count))
    attach=dict(plugin="cloth",stream="panel",meshId=mesh["meshId"],
                coarse=dict(first=slot*512,count=count))
    result=deepcopy(asset)
    rec=result["records"]
    rec["Scatter"]=dict(count=count,map=lane,slot=slot)
    result["bindingSha256"]=digest([asset["bindingSha256"],attach,rec["Scatter"]])
    rec["Surface"]["binding"]=stable(result["bindingSha256"])
    if "QualityRange" in rec:
        from handoff import update_identities
        update_identities(rec, result["bindingSha256"])
    result["assetSha256"]=digest(rec)
    result["visual"]=dict(kind="model",asset=key,deformation=attach,
                          shading=dict(family="fabric",weight=.81,roughness=.54))
    for kind,source in (("translation","offset"),("rotation","orientation")):
        if source in records["Fabric"]:
            result["visual"][kind]=records["Fabric"][source]
    result["projection"]=dict(pin=mesh["pin"],digest=mesh["digest"],meshId=mesh["meshId"],
                               count=count,restErrorM=maximum,revision=rev)
    return result


def bound(project,revision,assets):
    result=project.call("plugin.deformation.inspect",revision=revision,plugin="cloth")
    assert result["bound"]==len(assets),result
    for name,asset in assets.items():
        row,=[row for row in result["rows"] if row["entity"]==name]
        assert row["status"]=="bound" and row["issue"] is None
        assert row["binding"]==asset["visual"]["deformation"]
        assert row["vertices"]["coarse"]==asset["records"]["Scatter"]["count"]
        assert row["source"]["stride"]==64 and row["source"]["bytes"]==4*512*64
    return result
