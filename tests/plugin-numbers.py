"""A package lock survives a lossless JS Number round trip through an agent edit."""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from plugin_packages import CLI, KIND, ROOT

ROUND_TRIP="""
const play=(await call("project.inspect")).game.play
return (await call("scene.patch",{base:ctx.revision,ops:[{op:"game.set",field:"play",value:play}],
  requestKey:ctx.task+"/copy"})).revision
"""

def trial(c,base):
    project=c.open(base/"project")
    path=base/"source"
    c(KIND+"create",True,id="sample",path=str(path),template="simulation-v2",version="1.0.0")
    manifest=path/"plugin.json"
    package=json.loads(manifest.read_text())
    field=dict(type="f32",min=-25.,max=1e13)
    package["wasm"]["manifest"]["simulation"]["components"]=dict(Payload=dict(fields=dict(extent=field)))
    manifest.write_text(json.dumps(package,indent=2)+"\n")
    revision=c(KIND+"install",True,path=str(path),base=project,allow=dict(sample=package["permissions"]))["revision"]
    before=c("project.inspect")
    copied=c("script.run",True,source=ROUND_TRIP)["result"]
    after=c("project.inspect")
    assert before["tree"]==after["tree"] and before["game"]["packageLock"]==after["game"]["packageLock"]
    play=after["game"]["play"]
    record=play["plugins"]["sample"]["manifest"]["simulation"]["components"]["Payload"]["fields"]["extent"]
    assert type(record["max"]) is float
    def edit(**kwargs):
        return c("scene.patch",True,base=c.current(),ops=[dict(op="game.set",field="play",value=play)],**kwargs)
    record.update(max=10**13,min=-25)
    edit()
    assert c("project.inspect")["tree"]==before["tree"]
    head=c.current()
    record.update(max=10**13+1)
    edit(error="package.lock")
    record.update(max=10**13,min=-24.999999999)
    edit(error="package.lock")
    assert c.current()==head and c("project.inspect")["tree"]==before["tree"]
    return dict(install=revision,copied=copied,tree=before["tree"],retained=True,refusals=c.refusals)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    args=parser.parse_args()
    with TemporaryDirectory(prefix="package-numbers-",dir=ROOT/"target") as scratch:
        print(json.dumps(trial(CLI(args.engine,Path(scratch)),Path(scratch)),indent=2))
