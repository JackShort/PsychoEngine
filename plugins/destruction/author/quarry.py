"""Original deterministic masonry example textures and licensed import."""
from io import BytesIO
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED
import random, math, struct, zlib

def png(n,rgba):
    def section(key,body):
        return struct.pack(">I",len(body))+key+body+struct.pack(">I",zlib.crc32(key+body))
    rows=b"".join(b"\x00"+rgba[i*4*n:(i+1)*4*n] for i in range(n))
    return (b"\x89PNG\r\n\x1a\n"+section(b"IHDR",struct.pack(">2I5B",n,n,8,6,0,0,0))+
            section(b"IDAT",zlib.compress(rows))+section(b"IEND",b""))


def relief(name,size=256):
    """Original periodic stone, incised border, oxide glazes and end grain."""
    colors,orm,height=bytearray(),bytearray(),[]
    clamp=lambda x:min(255,max(0,round(x)))
    rng=random.Random(399)
    for j in range(size):
        for i in range(size):
            u,v=(i+.5)/size,(j+.5)/size
            x,y=math.tau*u,math.tau*v
            noise=rng.random()-.5
            grain=math.sin(17*y+.8*math.sin(2*x+y)+.53*math.sin(6*x-5*y))
            cloud=math.sin(x+2*y)+.42*math.cos(3*x-2*y)+.3*math.sin(3*x+4*y)+.2*math.sin(11*x+7*y)
            mineral=math.cos(7*x-3*y+3*cloud+.6*grain)
            shade=.91+.047*cloud+.037*grain+.02*mineral+.134*noise
            pit=.23 if noise<-.485 else 0
            cut=.35 if mineral>.992 and noise>.04 else 0
            h=.04*grain+.041*cloud+.085*noise-pit
            shade-=pit+cut
            col=(222,207,170)
            rough,metal=198,1
            if name=="agate":
                q=math.sin(3*x+2*y+cloud+grain*.34)
                h+=q*.14+math.sin(13*x+7*y)*.05
                col=(233,142+51*q,70+49*q)
                if q<-.74:
                    col=(108,57,37)
                rough=161
            if name in ("carved","azure"):
                trim=min(u,1-u,v,1-v)
                dx,dy=u-.5,(v-.5)*1.32
                dist=math.hypot(dx,dy)
                az=math.atan2(dy,dx)
                rays=.19+.09*math.cos(8*az)
                inset=abs(trim-.056)<.012 or abs(trim-.097)<.009
                marked=(dist<.057 or abs(dist-.087)<.012 or
                        .115<dist<rays or abs(dist-.322)<.011)
                if name=="azure":
                    col=(25,65,83)
                    rough=99
                if inset or marked:
                    h+=.42
                    if name=="azure":
                        col=(244,185,76)
                        metal,rough=178,77
                    else:
                        col=(187,140,81)
                        rough=161
                elif trim<.035 or .067<trim<.087:
                    col=(106,70,41) if name=="carved" else (17,34,46)
                    h-=.19
            colors.extend([*(clamp(c*shade) for c in col),255])
            orm.extend([clamp(244-225*pit),clamp(rough+noise*31),metal,255])
            height.append(h)
    normal=bytearray()
    for j in range(size):
        for i in range(size):
            a=height[j*size+(i-1)%size]-height[j*size+(i+1)%size]
            b=height[((j-1)%size)*size+i]-height[((j+1)%size)*size+i]
            k=127/math.sqrt(1+a*a+b*b)
            normal.extend([clamp(128+k*a),clamp(128+k*b),clamp(128+k),255])
    result=BytesIO()
    maps={"color":"color.png","normal":"normal.png","orm":"orm.png"}
    with ZipFile(result,"w") as archive:
        for path,pixels in zip(maps.values(),[colors,normal,orm]):
            archive.writestr(ZipInfo(path),png(size,pixels),compress_type=ZIP_DEFLATED)
    return result.getvalue(),maps


def maps_for(p):
    refs={}
    base=p.call("session.attach")["revision"]
    for name in ("stone","azure","carved","agate"):
        source,maps=relief(name)
        key="atelier-"+name
        path=p.root/"assets"/(key+".zip")
        path.parent.mkdir(parents=True,exist_ok=True)
        path.write_bytes(source)
        settings=dict(kind="surface",maps=maps,flags=0)
        r=p.call("asset.import",base=base,id=key,path=path.relative_to(p.root).as_posix(),
            settings=settings,license="Original example material",author="OuterEngine Destruction",
            distribute=True,requestKey="stone/"+name)
        base=r["revision"]
        refs[name]=dict(surface=key,color="#ffffff")
    refs.update(basalt=dict(surface=refs["stone"]["surface"],color="#577482",roughness=.7),
                trim=dict(surface=refs["stone"]["surface"],color="#daab62",roughness=.55,metallic=.21))
    return refs

