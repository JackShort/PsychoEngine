"""Public CLI authoring and replay helpers for VFX. No engine internals."""
import argparse
import hashlib
import json
import os
from pathlib import Path
from pinned import cli as native_cli
import sys

SDK=Path(os.environ['VFX_SDK']).resolve() if os.environ.get('VFX_SDK') else None
PLUGIN=Path(__file__).resolve().parents[1]
ROOT=PLUGIN.parents[1]
sys.path.insert(0,str((SDK or ROOT)/'tests/plugins'))
from gpu_fixture import Client,key,record,build,digest
from author import with_libraries
# Keep package-local fixtures ahead of similarly named SDK test drivers.
sys.path.insert(0,str(Path(__file__).resolve().parent))

def write(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(value,indent=2)+"\n")
    return value

class ScopedClient(Client):
    """Share an SDK's content cache between independently named projects."""
    def __init__(self,binary,path):
        studio=os.environ.get("VFX_STUDIO")
        super().__init__(binary,Path(studio).resolve() if studio else path)
        self.prefix=("vfx-"+hashlib.sha256(str(path).encode()).hexdigest()[:18]+"/") if studio else ""
    def __call__(self,operation,**arguments):
        if self.prefix and "requestKey" in arguments:
            arguments["requestKey"]=self.prefix+arguments["requestKey"]
        return super().__call__(operation,**arguments)

class Project:
    def __init__(self,package,out,engine=None,*,prepare=None,before_install=None):
        self.out=Path(out).resolve()
        self.path=self.out/"project"
        self.package=Path(package).resolve()
        exe=Path(engine).resolve() if engine else (native_cli(SDK) if SDK else ROOT/"target/release/engine")
        c=self.client=ScopedClient(exe,self.out/"state")
        self.sdk={}
        if SDK:
            assert exe==native_cli(SDK), "VFX_SDK conflicts with explicit engine"
            c.env["ENGINE_HOME"]=str(SDK)
            manifest=SDK/"sdk.json"
            pin=digest(manifest)
            assert pin==os.environ["VFX_SDK_SHA256"], "SDK pin mismatch"
            data=json.loads(manifest.read_bytes())
            assert digest(exe)==data["files"][exe.relative_to(SDK).as_posix()]["sha256"]
            assert digest(SDK/"target/client/player_bg.wasm")==data["files"]["target/client/player_bg.wasm"]["sha256"]
            self.sdk=dict(sdk=pin,player=data["files"]["target/client/player_bg.wasm"]["sha256"])
        c.env.pop("ENGINE_SOCKET",None)
        self.out.mkdir(parents=True,exist_ok=True)
        self.pins=self.out/"pins.json"
        if self.pins.exists():
            data=json.loads(self.pins.read_bytes())
            assert data.get("scope","")==c.prefix,"Changing the controller requires a fresh output directory"
            assert data["engine"]==digest(c.binary) and all(data[k]==v for k,v in self.sdk.items()),"Use a fresh directory for a new pin"
            c.session=data["session"]
            assert data["release"]==c("plugin.package.inspect",path=str(self.package))["release"]["sha256"],"Use a fresh directory for a new package"
            self.release=data["release"]
            self.rev=c("session.attach")["revision"]
        else:
            if prepare:prepare(self)
            else:c("project.create",template="blank",id="rapids",path=str(self.path),requestKey="project")
            c.session=c("session.open",project=str(self.path),branch="main",capabilities=["read","stage","commit","execute","acquire"],requestKey="author")["session"]
            if before_install:before_install(self)
            inspection=c("plugin.package.inspect",path=str(self.package))
            self.release=inspection["release"]["sha256"]
            write(self.out/"package.json",inspection)
            # This test takes an exact, pre-reviewed local permission file.
            permissions=json.loads((PLUGIN/"tests"/"permissions.json").read_bytes())
            assert sorted(permissions)==sorted(inspection["release"]["permissions"])
            installed=c("plugin.package.install",id="vfx",path=str(self.package),sha256=self.release,
                         base=c("session.attach")["revision"],allow={"vfx":permissions},requestKey="install")
            self.rev=installed["revision"]
            write(self.pins,dict(release=self.release,engine=digest(c.binary),scope=c.prefix,**self.sdk,session=c.session,installed=installed))
        print("VFX",self.release[:16],self.rev,flush=True)
    def cook(self,method,args,files=None,save=None):
        result=self.client("plugin.cook",id="vfx",sha256=self.release,method=method,
            revision=self.rev,args=args,files=files or [],requestKey=key())
        if save: write(self.out/(save+".json"),result)
        return result

    def bind(self,result,expected=None,dry=False):
        args=dict(id="vfx",base=self.rev,document=result["report"]["id"],invocation=result["invocation"]["id"],
                  config=result["files"]["config"]["id"],source=result["files"]["source"]["id"],
                  dryRun=dry,requestKey=key())
        if expected:args["expected"]=expected
        if result["report"].get("graphics"):
            args["buffers"]={k:result["files"][v["product"]]["id"] for k,v in result["report"]["graphics"].items()}
        applied=self.client("plugin.apply",**args)
        if not dry:self.rev=applied["revision"]
        return applied

if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    about=p.cook("describe",{},save="about")
    print(about["cost"])
    first=p.cook("report",dict(preset="waterfall",seconds=4,params={"flow":2}),save="report")
    print(first["cost"], first["report"]["measurement"]["emitters"]["spray"]["live"], flush=True)
    print(p.bind(first))
def artifact_bytes(c,key,kind=None):
    import base64
    parts=[]
    offset=0
    while offset is not None:
        row=c("artifact.read",id=key,offset=offset,bytes=262144)
        if kind:assert row["kind"]==kind
        assert row["offset"]==offset and row["encoding"]=="base64"
        parts.append(base64.b64decode(row["data"],validate=True))
        offset=row["next"]
    raw=b"".join(parts)
    assert len(raw)==row["bytes"]
    return raw
