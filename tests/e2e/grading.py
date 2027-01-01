"""Test measured browser colors against the grade.inspect API on all transports.

Without a folder it makes the scene and measures it with grading.mjs first.
"""
from pathlib import Path
import json,subprocess,sys,uuid
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"scripts"))
from author import Client,root,record
from toolsets import Bridge

def routes(c,session,data):
    result=c("grade.inspect",**data)
    link=Bridge(c,session)
    try:
        assert link.use("grade.inspect",session,**data)==result
    finally:
        link.close()
    script='@deterministic\npub fn run(_s: str, _i: str) -> Result<str, str> {\n    .Ok(r#"{"calls":[{"op":"grade.inspect","args":"$input"}],"return":"$last"}"#)\n}\n'
    out=c("script.run",source=script,input=data,requestKey=str(uuid.uuid4()))["result"]
    assert len(out["rows"])==len(result["rows"])
    for a,b in zip(out["rows"],result["rows"]):
        assert a["rgb8"]==b["rgb8"] and a["blurRadiusPx"]==b["blurRadiusPx"]
    return result

def test(folder):
    receipt=json.loads((folder/"author.json").read_text())
    c=Client(root/"target/release/engine",folder/"state")
    c.session=receipt["session"]
    rev=receipt["revision"]
    cam=routes(c,c.session,dict(revision=rev,camera="portrait",samples=[
        dict(rgb=[.25,.12,.96],depthMeters=d)for d in (4,.25)]))
    assert cam["grade"]["curve"]=="film" and cam["rows"][0]["blurRadiusPx"]==0
    assert cam["rows"][1]["blurRadiusPx"]>3
    result=dict(build=receipt["build"],camera=cam,profiles={})
    for profile in ("standard","compact"):
        test=json.loads((folder/profile/"display.json").read_text())
        assert test["build"]==receipt["build"]
        rows=[]
        for i,g in enumerate(test["sets"]):
            query=dict(revision=rev,samples=g["samples"],height=test["height"],exposure=g["exposure"])
            if i:query["grade"]=g["grade"]
            ref=routes(c,c.session,query) if i==0 else c("grade.inspect",**query)
            assert len(ref["rows"])==len(g["displayed"])==16
            errors=[max(abs(a-b)for a,b in zip(p["rgb8"],hit))for p,hit in zip(ref["rows"],g["displayed"])]
            rows.append(dict(curve=ref["grade"]["curve"],frame=g["frame"],predictions=ref["rows"],
                             maxCodeError=max(errors),errors=errors))
        result["profiles"][profile]=rows
        print(profile,[(r["curve"],r["maxCodeError"]) for r in rows])
    for invalid in [{"camera":"bad"},{"grade":{"unrecognized":1}},{"grade":{"whiteBalance":[1,0,0]}},
           {"grade":{"gamma":0}},{"grade":{"curve":"none"}},{"samples":[{"rgb":[1,1,1],"uv":[2,0]}]},
           {"optics":{"focusMeters":.05,"aperture":2},"fov":5},{"samples":[{"rgb":[1,1,1]}]*257}]:
        try:
            c("grade.inspect",revision=rev,**invalid)
            raise AssertionError("Unexpectedly accepted "+str(invalid)[:150])
        except RuntimeError:pass
    record(folder/"grade.json",result)
    for rows in result["profiles"].values():
        assert all(r["maxCodeError"]<=2 for r in rows),"Display prediction exceeds 2 sRGB codes"
    print("Verified 128 points and 384 channels across two profiles",receipt["build"])
if __name__=="__main__":
    if len(sys.argv)>1:test(Path(sys.argv[1]).resolve())
    else:
        from authored_scene import authored
        with authored("grading") as made:
            subprocess.run(["node","tests/e2e/grading.mjs",str(made)],cwd=root,check=True,timeout=300)
            test(made)
