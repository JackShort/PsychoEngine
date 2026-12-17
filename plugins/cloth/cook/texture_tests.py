"""PNG and UV seam tests for the deterministic map compiler."""
import struct
from tempfile import TemporaryDirectory
from pathlib import Path
import zlib

from example import sheet
from paint import png,texture,weights
from topology import Mesh,FabricError


def check(code,action):
    try:
        action()
    except FabricError as exc:
        assert exc.diagnostic["code"]==code,exc
        return exc.diagnostic
    raise AssertionError(code)


def chunk(tag,content=b""):
    return struct.pack(">I",len(content))+tag+content+struct.pack(">I",zlib.crc32(tag+content))


def raster():
    # An uncorrected RGBA weight ramp with transparent and opaque endpoints.
    # Use all five PNG row filters, including left/up and upper-left predictors.
    pixels=bytes(((0,32,128,240,255)[x] if channel==3 else (81*x+53*y+7*channel)%256)
                 for y in range(5) for x in range(5) for channel in range(4))
    raw=bytearray()
    for i in range(5):
        raw.append(i)
        for j in range(20):
            k=i*20+j
            a=pixels[k-4] if j>=4 else 0
            b=pixels[k-20] if i else 0
            c=pixels[k-24] if i and j>=4 else 0
            h=a+b-c
            p=min((a,b,c),key=lambda x:abs(h-x))
            raw.append((pixels[k]-(0,a,b,(a+b)//2,p)[i])%256)
    header=b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">2I5B",5,5,8,6,0,0,0))
    return pixels,header+chunk(b"IDAT",zlib.compress(raw))+chunk(b"IEND")


def main():
    pixels,data=raster()
    with TemporaryDirectory() as folder:
        root=Path(folder)
        file=root/"weights.png"
        file.write_bytes(data)
        for i,c in enumerate("rgba"):
            rows=png(file,c)
            assert b"".join(rows)==pixels[i::4]
        tex=texture(dict(texture=file.name,channel="a"),root)
        assert abs(tex(dict(u=.375,v=.6))-80/255)<1e-8
        mesh=sheet(1,1)
        mesh["cornerUV"]=[[[0.,.5]]*3,[[1.,.5]]*3]
        view=Mesh(mesh)
        spec=dict(texture=file.name,channel="a")
        check("map.uvSplit",lambda:weights(view,spec,root=root))
        assert weights(view,dict(spec,uvRule="mean"),root=root)==[(1,.5),(2,.5),(3,1.)]
        assert weights(view,dict(spec,uvRule="min"),root=root)==[(3,1.)]
        assert len(weights(view,dict(spec,uvRule="max"),root=root))==3
        assert weights(view,dict(spec,uvRule="mean"),"hinge",root)==[(0,.5)]
        check("texture.path",lambda:texture(dict(texture="../wrong.png"),root))
        file.write_bytes(data[:-12])
        check("texture.end",lambda:png(file,"r"))
        file.write_bytes(data[:-1]+bytes([data[-1]^1]))
        check("texture.crc",lambda:png(file,"r"))
    return dict(channels=4,filters=5,rejected=4,resolved=4)


if __name__=="__main__":
    print(main())
