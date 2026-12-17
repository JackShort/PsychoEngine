"""Build CPU isolation controls and measure them in sealed players on one device."""
from pathlib import Path
import json
import os
import subprocess
import sys
from verify import ROOT, guestbuild, add, verify_sdk
from routes import formation

home = Path(os.environ["ENGINE_HOME"])
out = Path(sys.argv[1]).resolve()
folder = out/"cost-controls"
folder.mkdir(exist_ok=True)
expected = json.loads((out/"measurements.json").read_text())
assert verify_sdk(home, expected["sdk"]["sha256"]) == expected["sdk"]
lock = expected["package"]["package"]
for tag,n,clothes in (("bare",0,False),("idle",0,False),("garments",0,True),
                      ("flags",2,False),("sparse",1,True)):
    receipt = folder/(tag+".json")
    if receipt.exists():
        assert json.loads(receipt.read_text())["lock"] == (None if tag=="bare" else lock)
        continue
    project = folder/tag
    project.mkdir()
    p = guestbuild.Project(project)
    if tag!="bare":
        add(p,p.base,"install")
        assert p.call("plugin.package.list")["lock"]["cloth"]["sha256"] == lock
    source,data = formation(home,n=n or 2,standards=bool(n),garments=clothes)
    (project/"build.psy").write_text(source)
    guestbuild.write(project/"input.json",data)
    revision = p.call("script.run",source=source,input=data,requestKey="stage")["result"]["revision"]
    p.export(revision)
    record = dict(lock=None if tag=="bare" else lock,scheme=tag,wearers=200 if clothes else 0,
                  flagNodes=(n+1)**2 if n else 0,flags=4 if n else 0,profile="200 grouped actors",
                  build=p.build,revision=revision,dist=str(p.dist))
    guestbuild.write(receipt,record)
    print(tag,p.build,flush=True)
subprocess.run(["node",str(ROOT/"tests/ablation.mjs"),str(out)],check=True)
