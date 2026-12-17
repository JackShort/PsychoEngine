"""A fixed mountain pass in mixed precipitation, with wind, speed and flow cuts plus a gust cycle."""
from browser import PRESETS,ROOT,read,stage,observe,write
from guestbuild import sandbox
from pathlib import Path
import argparse, json, os, shutil, subprocess
SOURCE="""
return {step(f){
 const m=f.extension("atmosphere").methods,s=f.state
 if(f.tick===1)s.storm.rejected=0
 for(const [key,r] of Object.entries(f.results))if(r.accepted===false){
     s.storm.rejected++;s.storm.lastError={key,r}
 }
 if(f.tick===1){
   m.configure("cfg",{seed:347,effects:18,center:[0,10,0],span:[400,100,400],resolution:[3,2,3]})
   m.setRegion("place",{id:1,mask:8192+16384+131072+256+32+16+4,
     center:[0,10,0],radii:[160,100,160],priority:3,wind:[7,0,0],rain:1,snow:1,hail:1})
   m.setRegion("dust",{id:3,mask:8192+16384+131072,
     center:[0,16,39],radii:[7,6,7],priority:6})
 }
 if([1,243,247].includes(f.tick))m.setFlow("spin",{id:3,radius:5,axis:[0,1,0],
   swirl:f.tick===1?5.4:f.tick===243?-5.4:-7.5,radial:0,falloff:.45})
 if(f.tick===1||f.tick===247)m.setPrecip("drops",{id:1,size:[.028,.065,.039],
   speed:f.tick===1?[10,2,13]:[7,3.8,9],response:[.7,1,.31]})
 if(f.tick===243)m.setRegion("turn",{id:1,mask:4,wind:[-7,0,0]})
 if(f.tick===251)m.setRegion("outside",{id:2,mask:8192+16384+4,
    center:[0,4000,0],radii:[25,25,25],wind:[0,0,14]})
 if(f.tick===253)m.removeRegion("away",{id:2})
 if(f.tick===255)m.enabled("off",{active:false})
 if(f.tick===257)m.enabled("on",{active:true})
 if(f.tick===259)m.setRegion("gust",{id:1,mask:512+4096,gust:[13,0,0],period:.125})
 if(f.tick===268)m.setRegion("calm",{id:1,clear:512+4096})
 if(f.tick===270)m.effects("noMotion",{effects:1})
 if(f.tick===272)m.effects("restartMotion",{effects:18})
 if(f.tick>1){
    s.reading=m.sample({point:[0,6,0]})
    s.profile=m.profile({id:1})
    s.budget=m.budget({})
 }
 return {state:s}
}}
"""
def trial(target,package,pin):
    here=target.resolve()
    with sandbox() as p:
        data=read(PRESETS/"mountain.json")
        detail=p.call("plugin.package.inspect",path=str(package),id="atmosphere",sha256=pin)["release"]
        assert detail["sha256"]==pin and detail["permissions"]==read(ROOT/"plugin.json")["permissions"]
        rev=stage(p,data)
        rev=p.call("plugin.package.install",base=rev,path=str(package),id="atmosphere",
            sha256=pin,allow={"atmosphere":detail["permissions"]},requestKey="install")["revision"]
        rev=p.call("scene.patch",base=rev,requestKey="trial",
            ops=[dict(op="script.set",id="game",source=SOURCE)])["revision"]
        _,rows=observe(p,rev,"trial",[241,244,248,252,254,256,258,265,269,271,273])
        states={r["tick"]:r["state"] for r in rows}
        assert states[241]["reading"]["wind"]==[7,0,0]
        assert states[244]["reading"]["wind"]==[-7,0,0]
        assert states[248]["profile"]["speed"][2]==9
        assert not states[256]["reading"]["active"] and states[258]["reading"]["active"]
        assert states[269]["reading"]["wind"]==[-7,0,0]
        assert states[271]["reading"]["active"] and states[273]["reading"]["active"]
        if "travelBytes" in states[241]["budget"]:
            for t,n in [(241,3),(252,4),(254,3),(256,0),(258,3),(271,0),(273,3)]:
                assert states[t]["budget"]["travelBytes"]==n*256
        web=p.export(rev,"storm")
        check=json.loads(subprocess.check_output([p.binary,"verify",web],env=p.env))
        assert check["build"]==p.build
        here.mkdir(parents=True)
        shutil.move(web,here/p.build)
        write(here/"travel.json",dict(revision=rev,release=pin,build=p.build,version=detail["version"],
             sdk=os.environ["PIN"],source=SOURCE,rows=rows))
        print(detail["version"],p.build,flush=True)
if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("target",type=Path)
    parser.add_argument("--package",type=Path,default=ROOT)
    parser.add_argument("--sha256",required=True)
    args=parser.parse_args()
    trial(args.target,args.package.resolve(),args.sha256)
