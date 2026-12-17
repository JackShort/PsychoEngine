"""Resolve cross-package GPU requirements after isolated per-guest CPU probes."""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from plugin_packages import CLI, KIND, ROOT, digest


def run(base, engine):
    c = CLI(engine,base)
    registry = base/"private"
    sources = registry/"plugins"
    sources.mkdir(parents=True)
    grants = {}

    def package(name, target, optional=False, depends=False):
        folder = sources/name
        c(KIND+"create",True,id=name,path=str(folder),template="gpu",version="1.0.0")
        path = folder/"plugin.json"
        spec = json.loads(path.read_text())
        grants[name]=spec["permissions"]
        if depends:
            spec["dependencies"]={"zbase":"^1.0.0"}
        gpu=spec["wasm"]["manifest"]["gpu"]
        gpu["order"]={"version":1,"edges":[{"pass":"draw","after":target,"optional":optional}]}
        path.write_text(json.dumps(spec,indent=2)+"\n")

    package("zbase","cycle.draw",optional=True)
    package("afinish","zbase.draw",depends=True)
    package("missing","absent.draw")
    package("badref","zbase.nonexistent",depends=True)
    package("cycle","zbase.draw",depends=True)
    c("registry.add",True,id="test",source=str(registry))
    head = c.open(base/"game")
    for package,reason in [("missing","missing required GPU dependency"),
                           ("badref","does not expose GPU pass"),("cycle","GPU pass order cycle")]:
        allow = {package:grants[package]}
        if package!="missing":
            allow["zbase"]=grants["zbase"]
        c(KIND+"install",True,id=package,base=head,allow=allow,error=reason)
        assert c.current()==head and c(KIND+"list")["count"]==0

    allow = {key:grants[key] for key in ["zbase","afinish"]}
    tested = c(KIND+"test",id="afinish",allow=allow,examples=True)
    assert tested["plan"]["order"]==["zbase","afinish"]
    assert tested["examples"]["passed"]==2, tested["examples"]
    install=c(KIND+"install",True,id="afinish",allow=allow,base=head)
    rev=install["revision"]
    order=c("plugin.inspect")["gpuOrder"]
    assert order["passes"]==["afinish.prepare","zbase.prepare","afinish.animate","zbase.animate",
                             "zbase.draw","afinish.draw"],order
    assert [e["active"] for e in order["edges"]]==[True,False]
    isolated=c("plugin.run",id="afinish",case={"ticks":2})
    assert isolated["report"]["tick"]==2
    c(KIND+"remove",True,id="zbase",base=rev,error="required by")
    assert c.current()==rev
    c(KIND+"remove",True,id="afinish",base=rev)
    assert c("plugin.inspect")["gpuOrder"]["passes"]==[]
    return dict(engineSha256=digest(engine),order=order,examples=tested["examples"]["passed"],
                install=rev,refusals=c.refusals,removed=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    args=parser.parse_args()
    with TemporaryDirectory(prefix="gpu-order-",dir=ROOT/"target") as scratch:
        print(json.dumps(run(Path(scratch),args.engine.resolve()),indent=2))
