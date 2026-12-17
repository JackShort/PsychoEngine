"""Build and use a C11 simulation package against the immutable public host."""
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import json
import shutil
import sys
from plugin_packages import CLI, KIND, ROOT, REGISTRY, digest, bump, write, shell_json


def run(engine, folder, exact, web):
    c = CLI(engine,folder)
    host = digest(c.engine)
    compile_args = [sys.executable,"-B",REGISTRY / "tools/compile_guest.py","--engine",c.engine]
    built = shell_json(compile_args + (["--exact"] if exact else []))
    assert built["engineSha256"] == host
    source = folder / "capacitor"
    shutil.copytree(REGISTRY / "plugins/capacitor",source)
    allow = {"capacitor":["components.read","components.write","method.write","channel.write"]}
    repo = c("registry.add",True,id="meter",source=str(source))
    release = c(KIND+"inspect",id="capacitor")["release"]
    assert release["extension"]["methods"] == ["summary"]
    assert release["extension"]["components"] == ["Cell"]
    global_install = c(KIND+"install",True,id="capacitor",allow=allow,**{"global":True})["details"]
    c("registry.remove",True,id="meter",expected=repo["digest"])
    assert c(KIND+"search",query="capacitor")["total"] == 0
    assert c(KIND+"test",id="capacitor",**{"global":True})["ok"]
    base = c.open(folder / "game")
    c(KIND+"install",True,id="capacitor",base=base,fromGlobal=True,error="plugin_permissions")
    pin = c(KIND+"install",True,id="capacitor",base=base,allow=allow,fromGlobal=True)
    assert global_install["lock"] == pin["details"]["lock"]
    types = c("plugin.inspect",sdk="typescript")["host"]["simulation"]["files"]["extensions.d.ts"]
    assert 'extension(id:"capacitor")' in types and '"summary"' in types and '"Cell"' in types
    example = c("script.run",True,source=(source / "examples/use.psy").read_text())["result"]
    assert example == {"ticks":3,"total":6}
    rules = """return {step(f) {
  const bank=f.extension("capacitor")
  const summary=bank.methods.summary({})
  const left=bank.read("left","Cell")
  const right=bank.read("right","Cell")
  if(summary.total !== left.charge + right.charge && f.tick>1) throw new Error("inconsistent meter")
  return {state:{updates:summary.ticks,total:summary.total,charges:[left.charge,right.charge]}}
}}"""
    def cell(name, gain, cap, charge):
        return {"op":"create","id":name,"at":[0,1,0],"components":{"Extensions":{
            "capacitor":{"Cell":{"gain":gain,"capacity":cap,"charge":charge}}}}}
    authored = c("scene.patch",True,base=pin["revision"],ops=[
        {"op":"script.set","id":"game","source":rules},cell("left",7,40,1),cell("right",5,100,0)])
    revision = authored["revision"]
    rid = c("run.start",True,revision=revision)["run"]
    first = c("run.step",True,run=rid,expectedTick=0,ticks=9)
    observed = c("play.inspect",run=rid)["state"]
    assert observed == {"updates":8,"total":80,"charges":[40,40]}, observed
    result = {"build":built,"release":release,"global":global_install["digest"],"project":pin["details"]["digest"],
              "sdkTypes":len(types),"example":example,"nativeState":observed,"nativeDigest":first["digest"]}
    if web:
        c("workspace.sync",True,base=revision)
        dist = folder / "game/dist/web"
        c.invoke(["export",str(folder / "game"),"--output","dist/web"])
        c.invoke(["verify",str(dist)])
        module = next(dist.rglob("world.json")).parent
        result["web"] = shell_json(["node",ROOT / "tests/plugin_packages.mjs",module,first["digest"],"capacitor","9"])
    # The alternate guest remains valid in isolation. Its reduced component
    # bounds are incompatible with the existing authored game data.
    bump(source,"1.1.0")
    path = source / "plugin.json"
    incoming = json.loads(path.read_text())
    incoming["wasm"]["manifest"]["simulation"]["components"]["Cell"]["fields"]["gain"]["max"] = 3
    write(path,incoming)
    candidate = c("registry.add",True,id="meter",source=str(source))
    assert c(KIND+"test",id="capacitor@1.1.0",allow=allow)["ok"]
    rejected = c(KIND+"update",True,base=revision,id="capacitor",allow=allow,error="bounds")
    assert c.current() == revision
    assert c(KIND+"list")["digest"] == global_install["digest"]
    assert c("run.step",True,run=rid,expectedTick=9,ticks=1)["tick"] == 10
    incoming["wasm"]["manifest"]["simulation"]["components"]["Cell"]["fields"]["gain"]["max"] = 20
    write(path,incoming)
    bump(source,"1.2.0")
    current = c("registry.add",True,id="meter",source=str(source),expected=candidate["digest"])
    upgraded = c(KIND+"update",True,base=revision,id="capacitor",allow=allow)
    assert upgraded["details"]["lock"]["capacitor"]["version"] == "1.2.0"
    c("registry.remove",True,id="meter",expected=current["digest"])
    rolled = c(KIND+"rollback",True,base=upgraded["revision"],to=revision,allow=allow)
    assert rolled["details"]["lock"] == global_install["lock"]
    replay = c("run.start",True,revision=rolled["revision"])["run"]
    again = c("run.step",True,run=replay,expectedTick=0,ticks=9)
    assert again["digest"] == first["digest"]
    result.update(offlineInstall=True,failedMigration=rejected["code"],failedCandidate="1.1.0",
                  survivedTick=10,applied="1.2.0",restored="1.0.0",postRollbackDigest=again["digest"])
    assert host == digest(c.engine)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    parser.add_argument("--exact",action="store_true",help="require byte-identical C compiler output")
    parser.add_argument("--web",action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="guest-c-",dir=ROOT / "target") as tmp:
        print(json.dumps(run(args.engine.resolve(),Path(tmp),args.exact,args.web),indent=2))
