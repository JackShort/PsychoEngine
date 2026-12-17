"""Bounded cloth authoring maps. Project data cannot execute Python code."""
import ast
import math
from pathlib import Path
import struct
import zlib
from topology import FabricError, require

LIMITS={"density":(.01,20),"thickness":(.0001,.25),"friction":(0,1),"damping":(0,50),
        "warp":(0,25),"weft":(0,25),"shear":(0,25),"bend":(0,25),"grain":(-360,360)}
VERTEX=("density","thickness","friction","damping")
LINK=("weft","warp","shear","grain")
BOUND={"x","y","z","r","u","v","pi"}


def bounded(name,v,limits=LIMITS):
    lo,hi=limits[name]
    require(type(v) in (int,float) and lo<=v<=hi,"material.range",name,
            f"Expected a value from {lo} to {hi}",value=v)
    return float(v)


def clamp(x,a=0.,b=1.): return max(a,min(x,b))


def smooth(a,b,x):
    t=clamp((x-a)/(b-a))
    return t*t*(3-2*t)


def power(x,p):
    require(abs(p)<=8,"map.power",p,"Exponent outside [-8,8]")
    return math.pow(x,p)


CALLS={"sin":math.sin,"cos":math.cos,"min":min,"max":max,"abs":abs,
       "smoothstep":smooth,"clamp":clamp,"sqrt":math.sqrt}
BINARY={ast.Add:lambda a,b:a+b,ast.Sub:lambda a,b:a-b,ast.Mult:lambda a,b:a*b,
        ast.Div:lambda a,b:a/b, ast.Pow:power,ast.Mod:lambda a,b:a%b}
COMPARE={ast.Lt:lambda a,b:a<b,ast.Gt:lambda a,b:a>b,ast.LtE:lambda a,b:a<=b,
         ast.GtE:lambda a,b:a>=b,ast.Eq:lambda a,b:a==b}


def expression(source):
    require(isinstance(source,str) and len(source)<=384,"map.size","expression","At most 384 characters")
    try: tree=ast.parse(source,mode="eval")
    except SyntaxError as exc: raise FabricError("map.syntax","expression",str(exc))
    require(sum(1 for _ in ast.walk(tree))<=80,"map.cost","expression","Expression exceeds 80 syntax nodes")
    def build(n):
        if isinstance(n,ast.Constant) and type(n.value) in (int,float) and abs(n.value)<=1e7:
            return lambda _: float(n.value)
        if isinstance(n,ast.Name) and n.id in BOUND:
            return lambda d: d[n.id]
        if isinstance(n,ast.UnaryOp) and isinstance(n.op,(ast.UAdd,ast.USub)):
            a=build(n.operand)
            return a if isinstance(n.op,ast.UAdd) else lambda d: -a(d)
        if isinstance(n,ast.BinOp) and type(n.op) in BINARY:
            left,right=build(n.left),build(n.right)
            return lambda d:BINARY[type(n.op)](left(d),right(d))
        if isinstance(n,ast.Compare) and len(n.ops)==1 and type(n.ops[0]) in COMPARE:
            left,right=build(n.left),build(n.comparators[0])
            return lambda d:float(COMPARE[type(n.ops[0])](left(d),right(d)))
        if isinstance(n,ast.IfExp):
            test,yes,no=build(n.test),build(n.body),build(n.orelse)
            return lambda d:yes(d) if test(d) else no(d)
        if isinstance(n,ast.Call) and isinstance(n.func,ast.Name) and n.func.id in CALLS and not n.keywords:
            fn=CALLS[n.func.id]
            args=[build(arg) for arg in n.args]
            return lambda d:fn(*[op(d) for op in args])
        raise FabricError("map.forbidden","expression",f"Unsupported node {type(n).__name__}")
    fn=build(tree.body)
    def calculate(d):
        try:v=fn(d)
        except (ArithmeticError,TypeError,ValueError) as exc:
            if isinstance(exc,FabricError):raise
            raise FabricError("map.domain","expression",str(exc))
        require(math.isfinite(v) and abs(v)<=1e8,"map.domain","expression","Out-of-bounds result")
        return v
    return calculate


def png(path,channel):
    """Decode bounded non-interlaced 8-bit maps without color correction."""
    require(path.stat().st_size<=12_000_000,"texture.size",str(path),"12 MB encoded map limit")
    data=path.read_bytes()
    require(data[:8]==b"\x89PNG\r\n\x1a\n","texture.format",str(path),"Expected PNG")
    size=None
    stream=bytearray()
    complete=False
    cursor=8
    while cursor+12<=len(data):
        n,tag=struct.unpack_from(">I4s",data,cursor)
        end=cursor+8+n
        require(end+4<=len(data),"texture.chunk",cursor,"Truncated chunk")
        blob=data[cursor+8:end]
        crc=struct.unpack_from(">I",data,end)[0]
        require(zlib.crc32(data[cursor+4:end])==crc,"texture.crc",cursor,"Bad chunk checksum")
        if tag==b"IHDR":
            require(n==13 and size is None,"texture.header",cursor,"Invalid header")
            w,h,b,kind,c,m,i=struct.unpack(">2I5B",blob)
            require(b==8 and kind in (0,2,4,6) and not(c or m or i),
                    "texture.png",str(path),"Use non-interlaced 8-bit grey, RGB, grey-alpha or RGBA")
            require(0<w*h<=2**22,"texture.size",str(path),"Map exceeds 4,194,304 texels")
            lanes={0:"r",2:"rgb",4:"ra",6:"rgba"}[kind]
            require(len(channel)==1 and channel in lanes,"texture.channel",channel,"Unavailable channel")
            width=len(lanes)
            size=h*(1+w*width)
        elif tag==b"IDAT":
            require(size is not None,"texture.header",cursor,"Expected the header before image data")
            stream.extend(blob)
        elif tag==b"IEND":
            complete=n==0 and end+4==len(data)
            break
        cursor=end+4
    require(size is not None,"texture.header",str(path),"Missing header")
    require(complete,"texture.end",str(path),"Expected an intact final PNG chunk")
    dec=zlib.decompressobj()
    try:
        raw=dec.decompress(bytes(stream),size+1)
    except zlib.error as e:
        raise FabricError("texture.decompressed",str(path),"Invalid image data") from e
    require(len(raw)==size and dec.eof and not dec.unused_data,"texture.decompressed",str(path),"Incomplete or oversized map")
    pixels=[]
    prior=bytearray(w*width)
    channel_id=lanes.index(channel)
    for row in range(h):
        begin=row*(1+w*width)
        mode=raw[begin]
        require(mode<=4,"texture.filter",row,"Unknown PNG row filter")
        line=bytearray(raw[begin+1:begin+1+w*width])
        for j,b in enumerate(line):
            a=line[j-width] if j>=width else 0
            up=prior[j]
            c=prior[j-width] if j>=width else 0
            if mode==4:
                p=a+up-c
                da,db,dc=abs(p-a),abs(p-up),abs(p-c)
                pred=a if da<=db and da<=dc else (up if db<=dc else c)
            else: pred=(0,a,up,(a+up)//2)[mode]
            line[j]=(b+pred)&255
        pixels.append(line[channel_id::width])
        prior=line
    return pixels


def texture(item,root):
    ref=item["texture"]
    scale=1
    if isinstance(ref,str):
        path=(Path(root)/ref).resolve()
        require(Path(root).resolve() in path.parents,"texture.path",ref,"Map must be inside the project directory")
        rows=png(path,item.get("channel","r"))
        scale=1/255.
    else:
        rows=ref
        require(isinstance(rows,list) and 1<=len(rows)<=2048 and isinstance(rows[0],list)
            and 1<=len(rows[0])<=2048 and all(
                len(r)==len(rows[0]) and all(type(v) in (int,float) and 0<=v<=1 for v in r) for r in rows),
                "texture.format","texture","Use a rectangular scalar grid with entries in [0,1]")
    def sample(q):
        x=clamp(q["u"])*(len(rows[0])-1)
        y=clamp(1-q["v"] if item.get("flipY",True) else q["v"])*(len(rows)-1)
        i,j=int(x),int(y)
        u,v=x-i,y-j
        def section(r): return r[i]*(1-u)+r[min(i+1,len(r)-1)]*u
        return (section(rows[j])*(1-v)+section(rows[min(j+1,len(rows)-1)])*v)*scale
    return sample
def weights(mesh,spec,domain="vertex",root="."):
    """Evaluate one bounded declarative mask on vertices, links or hinges."""
    explicit=None
    allowed=None
    if "group" in spec:
        key=spec["group"]
        require(key in mesh.groups or key in mesh.edge_groups,"group.unknown",key,"Unknown selection")
        if key in mesh.groups:explicit=mesh.groups[key]
        if key in mesh.edge_groups:
            require(explicit is None,"group.ambiguous",key,"Both an edge and a vertex group use this name")
            allowed=set(mesh.edge_groups[key])
    if "vertices" in spec:
        require(explicit is None,"group.duplicate","vertices","Choose either a group or explicit vertices")
        explicit={mesh.vertex(v):1 for v in spec["vertices"]}
    if "edges" in spec:
        require(allowed is None,"group.duplicate","edges","Choose an edge group or explicit edges")
        allowed={mesh.edge(pair) for pair in spec["edges"]}
    if allowed is not None and domain=="vertex":
        require(explicit is None,"group.selection","edges","Ambiguous vertex and edge list")
        explicit={v:1. for e in allowed for v in e}
        allowed=None
    if "panel" in spec:
        require(spec["panel"] in mesh.panels,"panel.unknown",spec["panel"],"Unknown panel")
    mask=expression(spec["expression"]) if "expression" in spec else None
    pixels=texture(spec,root) if "texture" in spec else None
    uv_rule=spec.get("uvRule","agree")
    require(uv_rule in ("agree","min","max","mean"),"map.uvRule",uv_rule,
            "Use agree, min, max or mean for multiple UV samples on one physical element")
    targets={"vertex":[(i,) for i in range(len(mesh.points))],"link":mesh.links,
             "hinge":[h[:2] for h in mesh.hinges]}[domain]
    selected=[]
    if "sphere" in spec:
        sx,sy,sz,radius=spec["sphere"]
        require(radius>0,"sphere.radius","sphere","Expected a positive radius")
    if "box" in spec:
        lo,hi=spec["box"]
        require(len(lo)==len(hi)==3 and all(a<=b for a,b in zip(lo,hi)),
                "box.order","box","Expected [minXYZ,maxXYZ] in metres")
    for i,vs in enumerate(targets):
        if allowed is not None and tuple(sorted(vs)) not in allowed: continue
        if "panel" in spec and mesh.owner[vs[0]]!=spec["panel"]:continue
        factor=min(explicit.get(v,0) for v in vs) if explicit is not None else 1.
        if factor<=0: continue
        x,y,z=[sum(mesh.points[k][j] for k in vs)/len(vs) for j in range(3)]
        if "box" in spec and not all(a<=v<=b for a,v,b in zip(lo,(x,y,z),hi)):continue
        if "sphere" in spec and math.dist((x,y,z),(sx,sy,sz))>radius:continue
        if pixels or mask:
            if pixels:
                require(not any(k in mesh.missing_uv for k in vs),"map.uv",i,"A texture map needs valid UVs")
            faces=(mesh.incident[vs[0]] if len(vs)==1 else
                   [side[2] for side in mesh.sides[tuple(sorted(vs))]])
            samples=set()
            for f in faces:
                uv=[mesh.corner_uv[f][mesh.faces[f].index(k)] for k in vs]
                samples.add(tuple(sum(q[j] for q in uv)/len(uv) for j in (0,1)))
            strength=[]
            for u,v in sorted(samples):
                args=dict(x=x,y=y,z=z,r=math.hypot(x,y,z),u=u,v=v,pi=math.pi)
                strength.append((pixels(args) if pixels else 1.)*(clamp(mask(args)) if mask else 1.))
            if uv_rule=="agree":
                require(max(strength)-min(strength)<1e-7,"map.uvSplit",i,
                        "A physical element receives conflicting weights across UV islands",
                        "Use uvRule=min, max or mean, or give the two islands matching weights",
                        domain=domain,weights=strength)
            factor*=min(strength) if uv_rule=="min" else (max(strength) if uv_rule=="max"
                       else math.fsum(strength)/len(strength))
        if factor>0:selected.append((i,factor))
    return selected
def paint(mesh,material,maps,root):
    """Resolve material overrides, selection maps and tributary masses."""
    import json
    presets=json.loads(Path(__file__).with_name("presets.json").read_text())
    name=material.get("preset","cotton")
    require(name in presets,"material.preset",name,"No matching preset")
    require(not (set(material)-set(LIMITS)-{"preset"}),"material.unknown",name,"Unknown material override")
    values={k:bounded(k,material.get(k,v)) for k,v in presets[name].items()}
    count={"vertex":len(mesh.points),"link":len(mesh.links),"hinge":len(mesh.hinges)}
    def domain(k):return "vertex" if k in VERTEX else ("link" if k in LINK else "hinge")
    data={k:[v]*count[domain(k)] for k,v in values.items()}
    selections=[]
    touched=set()
    for index,item in enumerate(maps):
        k=item["property"]
        require(k in values,"material.property",index,f"Unsupported property {k}")
        op=item.get("mode","replace")
        require(op in ("replace","add","multiply"),"material.operation",index,f"Unsupported operation {op}")
        value=item.get("value")
        require(type(value) in (int,float) and math.isfinite(value),"material.value",index,
                "Set value explicitly. A texture or expression sets the blend weight.")
        selected=weights(mesh,item,domain(k),root)
        require(selected,"material.empty",index,f"No {domain(k)} selected for {k}",
                "Check the selected group and mask. Bending requires an interior edge.",
                property=k,domain=domain(k),selected=0)
        for i,w in selected:
            key=(k,i)
            require(key not in touched or item.get("overlap")=="ordered","material.ambiguous",index,
                    f"Second write to {k} {domain(k)} {i}","Declare overlap=ordered to compose in file order")
            touched.add(key)
            before=data[k][i]
            to={"replace":value,"add":before+value,"multiply":before*value}[op]
            data[k][i]=bounded(k,before+w*(to-before))
        selections.append(dict(map=index,property=k,domain=domain(k),selected=len(selected),weights=selected))
    mass=[0.]*len(mesh.points)
    for t,area in zip(mesh.faces,mesh.areas):
        for i in t:mass[i]+=area*data["density"][i]/3.
    return values,data,mass,selections
