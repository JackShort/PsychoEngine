"""Export a lit GPU ABI 1 draw on top of the animated native shadow fixture."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from gpu_fixture import root

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=parser.parse_args()
    dest=args.output.resolve()
    dest.mkdir(parents=True)
    fixtures=Path(__file__).resolve().parents[1]/"fixtures"
    source=(fixtures/"shadows.psy").read_text().replace("[.1,.9,.4],sunStrength:0","[.707,.15,.687],sunStrength:1.8")
    setup=(fixtures/"extension-grid.psy").read_text().split("const edit=await assemble()",1)[1]
    source=source.replace("return await assemble()","const edit=await assemble()"+setup)
    doc=json.loads((fixtures/"extension-grid.data.json").read_text())
    doc["capabilities"]=["gpu.frame","gpu.render","gpu.scene"]
    draw=dict(id="studs",stage="draw",vertices=3,instances=1,blend="replace",depth="none",
              lighting=dict(version=1,directional=True,local=True),
              bindings=[dict(resource="@scene",name="scene")],
              source=(fixtures/"illumination.wgsl").read_text())
    doc["gpu"]=dict(abi=1,resources={},budget=dict(bytes=1600,invocations=0,vertices=3),passes=[draw])
    (dest/"studs.psy").write_text(source)
    (dest/"studs.game.psy").write_bytes((fixtures/"shadows.game.psy").read_bytes())
    (dest/"studs.data.json").write_text(json.dumps(doc))
    subprocess.run([sys.executable,"-B",root/"scripts/author.py",dest/"studs.psy",
        "--engine",args.engine.resolve(),"--out",dest],cwd=root,check=True)

if __name__=="__main__":main()
