"""A/B export from the same locked project, changing only two caster flags."""
from pathlib import Path
import json
import sys
from film import guestbuild, open_project


def control(project,live):
    edits=[dict(op="set",entity=name,component="Visual",field="castsShadow",value=False)
           for name in ("sail","mantle")]
    rev=project.call("scene.patch",base=live["revision"],ops=edits,requestKey="disable-casters")["revision"]
    stream=project.call("plugin.deformation.inspect",revision=rev,plugin="cloth")
    assert stream["bound"]==2 and stream["rows"]==live["stream"]["rows"]
    project.export(rev,"control")
    data=dict(build=project.build,revision=rev,dist=str(project.dist),edits=edits,source=live["build"])
    guestbuild.write(project.temp/"control.json",data)
    return data


if __name__=="__main__":
    path=Path(sys.argv[1]).resolve()
    print(control(open_project(path),json.loads((path/"demo.json").read_text())))
