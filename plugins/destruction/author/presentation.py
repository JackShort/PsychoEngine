"""Resolve fragment materials in linear light and validate author controls."""
import re
import struct
from solid import check,vec


def reflectance(value,path):
    if isinstance(value,str):
        check(bool(re.fullmatch("#[0-9a-fA-F]{6}",value)),"debris.color",path,"Use #rrggbb")
        def component(byte):
            s=byte/255.
            v=s/12.92 if s<=.04045 else ((s+.055)/1.055)**2.4
            return struct.unpack("<f",struct.pack("<f",v))[0]
        return tuple(component(c) for c in bytes.fromhex(value[1:]))
    rgb=vec(value,3,path)
    check(min(rgb)>=0 and max(rgb)<=1,"debris.color",path,"Use linear RGB values in [0,1]")
    return rgb


def parameters(authored,override,materials):
    """Resolve per-material overrides first and then the global emit settings."""
    settings={}
    palette={}
    names={"palette","launch","physics","cleanup","floor","wind","cues","splash"}
    for fields,allowed in [(authored,names),(override,names|{"capacity"})]:
        check(isinstance(fields,dict) and set(fields)<=allowed,
              "debris.unknown","effects","Expected documented emitter options")
        rows=fields.get("palette",{})
        check(isinstance(rows,dict),"debris.palette","effects.palette","Expected a material map")
        for name,row in rows.items():
            check(name in materials,"debris.unused",name,"Use a piece or connection material")
            check(isinstance(row,dict) and set(row)<={"color","style","count","finish"},
                  "debris.options",name,"Use color, style, count and finish")
            palette.setdefault(name,{}).update(row)
        settings.update({k:v for k,v in fields.items() if k!="palette"})
    bounds={
        "launch":[(-1e4,1e4)]*3+[(0,1e4)],
        "physics":[(.0001,100),(-1e4,1e4),(.01,1e4),(0,1)],
        "cleanup":[(0,1e4),(0,60),(.01,60),(0,2)]}
    for k,ranges in bounds.items():
        if k not in settings:continue
        row=vec(settings[k],4,k)
        for i,(lo,hi) in enumerate(ranges):
            check(lo<=row[i]<=hi,"debris.range",f"{k}[{i}]",f"Expected [{lo},{hi}]")
        if k=="cleanup":
            check(row[3] in (0,1,2),"debris.cleanup",k,"Choose fade (0), shrink (1) or sink (2)")
    for k,lo,hi in [("wind",0,4),("floor",-1e5,1e5)]:
        v=settings.get(k,0)
        check(type(v) in (int,float) and lo<=v<=hi,"debris.number",k,f"Use a number in [{lo},{hi}]")
    for k,hi in [("capacity",65536),("cues",32)]:
        v=settings.get(k,0)
        check(type(v) is int and 0<=v<=hi,"debris.count",k,f"Use an integer in [0,{hi}]")
    check(type(settings.get("splash",False)) is bool,"debris.splash","splash","Expected a boolean")
    return palette,settings
