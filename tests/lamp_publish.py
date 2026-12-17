"""Compile the documented light publisher twice and export from a blank project."""
import argparse
import base64
import json
from pathlib import Path
import subprocess
import sys
from engine_fixture import ROOT, sample


def module(folder, name, secondary=False):
    args=["rustc","--edition","2024","--target","wasm32-unknown-unknown",
          "--crate-type=cdylib","-C","opt-level=s","-C","link-arg=-zstack-size=65536",
          "-C","panic=abort","-C","strip=symbols","lamp.rs","-o",name+".wasm"]
    subprocess.run(args+(["--cfg","secondary"] if secondary else []), cwd=folder,check=True)
    manifest=json.loads(sample("plugin-lights","json"))
    guest=base64.b64encode((folder/(name+".wasm")).read_bytes()).decode()
    return dict(id=name,wasm=guest,manifest=manifest,grants=manifest["capabilities"])


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    args=parser.parse_args()
    dest=args.output.resolve()
    dest.mkdir(parents=True,exist_ok=True)
    (dest/"sdk").mkdir(exist_ok=True)
    for name in ("mod.rs","types.rs"):
        (dest/"sdk"/name).write_bytes((ROOT/"sdk/simulation"/name).read_bytes())
    (dest/"lamp.rs").write_text(sample("plugin-lights","rust"))
    source=dest/"lamps.psy"
    source.write_text("""// @use scene
begin("Lanterns","Observe the lit panel and compare held, cleared and overflowing lights.",
 {sun:[.1,.9,.4],sunStrength:0,sky:{brightness:.008,ambient:.1},clouds:0,fog:0,vegetation:0,wind:0},
 {state:{},controls:{move:false},sdk:{version:1},ui:{title:"Point lights"}},
 [0,1.5,4],[0,1.5,-1],48)
shape("panel",[0,1.5,-1.06],{kind:"box",size:[7.2,4.35,.12],color:"#b3b3b3",roughness:.86})
shape("plinth",[-1.6,.65,.2],{kind:"box",size:[.72,1.36,.7],color:"#b1ada4",bevel:.08})
entity("constant",[2.5,1.5,-4],{Light:{color:"#fff4da",lumens:15,radius:.8}})
route("emit",64,[],{"state/ticks":64})
let {revision}=await assemble()
for(const guest of ctx.input.data){
 const result=await call("plugin.install",{base:revision,requestKey:ctx.task+"/"+guest.id,...guest})
 revision=result.revision
}
return {revision}
""")
    source.with_suffix(".game.psy").write_text("return {step(f){return {state:{ticks:f.tick}}}}\n")
    source.with_suffix(".data.json").write_text(json.dumps([module(dest,"violet",True),module(dest,"amber")]))
    subprocess.run([sys.executable,"-B",ROOT/"scripts/author.py",source,"--engine",args.engine.resolve(),
                    "--out",dest],cwd=ROOT,check=True)


if __name__=="__main__":
    main()
