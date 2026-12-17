"""End-to-end project-local engine revision, comparison and rollback.

Use the Resonance project to demonstrate a change to the bloom kernel.
The script touches only the named fork, never source or original game files.
"""
from pathlib import Path
import argparse, json, hashlib, subprocess
root=Path(__file__).resolve().parents[1]
p=argparse.ArgumentParser()
p.add_argument("workspace",type=Path)
p.add_argument("--project",type=Path,required=True)
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--resume",action="store_true")
p.add_argument("--upstream-only",action="store_true")
p.add_argument("--edit-only",action="store_true")
p.add_argument("--candidate-only",action="store_true")
p.add_argument("--frames",type=int,default=96)
p.add_argument("--route",default="clock")
a=p.parse_args()
ws=a.workspace.resolve()
project=a.project.resolve()
binary=a.engine.resolve()
shader=Path("crates/player/src/shaders/screen.wgsl")
proof=ws/"test"
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def json_file(p):return json.loads(p.read_text())
def save(name,obj):(proof/(name+".json")).write_text(json.dumps(obj,indent=2))
def invoke(action,reject=None,**flags):
    cmd=[binary,"fork",action,ws]
    for k,v in flags.items():cmd.extend(["--"+k,str(v)])
    run=subprocess.run(cmd,cwd=root,capture_output=True,text=True,timeout=2400)
    try:r=json.loads(run.stdout)
    except ValueError:raise AssertionError((run.stdout[-600:],run.stderr[-600:]))
    if reject:
        assert run.returncode and reject in str(r),(action,reject,r)
        return r
    assert not run.returncode,(action,r)
    return r
def edit():
    old=(ws/"upstream"/shader).read_text()
    begin=old.index("fn soft_bloom(")
    end=old.index("@fragment fn present",begin)
    new=old[:begin]+"""fn soft_bloom(uv:vec2f)->vec3f{
    // Project-specific horizontal streak, seven samples, unit DC gain.
    let axis=vec2f(1./f32(textureDimensions(bloom).x),0.);
    var c=textureSampleLevel(bloom,interpolate_color,uv,0.).rgb*.34;
    for(var i=1;i<=3;i++){
        let d=axis*f32(i*i)*1.5;
        let gain=.23-f32(i)*.06;
        c+=(textureSampleLevel(bloom,interpolate_color,uv-d,0.).rgb+
            textureSampleLevel(bloom,interpolate_color,uv+d,0.).rgb)*gain;
    }
    return c;
}
"""+old[end:]
    candidate=ws/"edit"/shader
    assert candidate.read_text() in [new,old]
    candidate.write_text(new)
    status=invoke("status")
    assert len(status["patch"])==1 and str(shader) in str(status["patch"])
    assert status["candidate"]!=status["baseline"]["source"]
    return status

if not a.resume:
    assert not ws.exists()
    invoke("init",project=project)
proof.mkdir(exist_ok=True)
if a.edit_only:
    print(json.dumps(edit()))
    raise SystemExit
initial=invoke("status")
base=initial["baseline"]
assert base["projectName"]==json_file(project/"game.json")["id"]
assert a.route in base["routes"]
def revision(owner,key):
    for r in invoke("status")["revisions"]:
        if json_file(ws/"revisions"/r/"revision.json")["source"]==key:
            return r
    build=invoke("build",source=owner,expect=key)
    save("build-"+owner,build)
    return build["id"]

def qualify(reference,candidate):
    for manifest in (ws/"comparisons").glob("*/report.json"):
        report=json_file(manifest)
        if (report["eligible"] and report["candidate"]==candidate and
            report["reference"]==reference and report["route"]==a.route and
            report["trials"]["frames"]==a.frames):
            return manifest.parent.name
    result=invoke("compare",id=candidate,reference=reference,route=a.route,frames=a.frames)
    assert result["eligible"],result
    return result["proof"]

def check_active(id):
    run=invoke("run",expect=id,route=a.route)
    assert run["result"]["verdict"]=="pass"
    manifest=invoke("verify",id=id)
    assert run["build"]==manifest["build"]
    assert run["result"]["recording"]==manifest["routes"][a.route]["recording"]
    return run

pristine=sha(root/shader)
original=sha(project/"game.json")
up=revision("upstream",base["source"])
pin=initial["pin"]
if not pin["active"]:
    q=qualify(up,up)
    pin=invoke("pin",id=up,proof=q,generation=0)["pin"]
assert pin["active"]==up
prior=check_active(up)
save("initial",prior)
if a.upstream_only:raise SystemExit
edited=edit()
bad=invoke("build",reject="source changed",source="edit",expect=base["source"])
down=revision("edit",edited["candidate"])
assert up!=down
new=invoke("verify",id=down)
assert len(new["patch"])==1 and new["routes"][a.route]["recording"]==prior["result"]["recording"]
assert new["runtime"]["client/player_bg.wasm"]!=invoke("verify",id=up)["runtime"]["client/player_bg.wasm"]
q=qualify(up,down)
receipt=json_file(ws/"comparisons"/q/"report.json")
assert receipt["trials"]["matched"] and receipt["nativeRegression"]
def unchanged():
    assert json_file(ws/"engine.lock")==pin
unchanged()
rejected=[bad]
rejected.append(invoke("pin",reject="stale pin",id=down,proof=q,generation=pin["generation"]-1))
rejected.append(invoke("pin",reject="has not qualified",id=up,proof=q,generation=pin["generation"]))
rejected.append(invoke("run",reject="active engine changed",expect=down,route=a.route))
unchanged()
# Only corrupt an inactive staged copy in this test's dedicated workspace.
stub=ws/"revisions"/down/"home"/"target/client/player.js"
saved=stub.read_bytes()
try:
    stub.write_bytes(saved+b"\n// unexpected file content")
    rejected.append(invoke("verify",reject="changed since build",id=down))
    rejected.append(invoke("pin",reject="changed since build",id=down,proof=q,generation=pin["generation"]))
    unchanged()
finally:
    stub.write_bytes(saved)
assert invoke("verify",id=down)==new
selected=invoke("pin",id=down,proof=q,generation=pin["generation"])
assert selected["pin"]["active"]==down and selected["pin"]["history"][-1]==up
assert selected["active"]["state"]!=str(ws/"sessions"/up)
save("selected",selected)
changed=check_active(down)
save("candidate",changed)
if a.candidate_only:raise SystemExit
restored=invoke("rollback",generation=selected["pin"]["generation"])
assert restored["pin"]["active"]==up
assert restored["pin"]["generation"]==pin["generation"]+2
assert restored["pin"]["history"]==pin["history"]
assert check_active(up)==prior
assert pristine==sha(root/shader) and original==sha(project/"game.json")
assert (ws/"upstream"/shader).read_bytes()==(root/shader).read_bytes()
assert sha(stub)==new["runtime"]["client/player.js"]
result=dict(schema=1,baseline=base,upstream=up,candidate=down,proof=q,
            rejections=[x["message"] for x in rejected],before=prior["build"],after=changed["build"],
            restored=restored["pin"]["build"],digest=prior["result"]["recording"]["digest"],
            generation=restored["pin"]["generation"],patch=new["patch"],comparison=receipt)
save("proof",result)
print("Qualified",up,down,q,"rolled back to",result["restored"])
