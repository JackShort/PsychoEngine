"""Discover a runnable recipe, exercise it, then fix a schema error by rule ID."""
import argparse, json, sys, tempfile, subprocess
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client, root

def test(binary,folder):
    c=Client(binary,folder/"state")
    results=c("search",query="trigger a door")
    match=results["matches"][0]
    assert match["kind"]=="recipe",results
    recipe=c("describe",name=match["name"])
    assert recipe["schemaDigest"]==results["schema"]
    hints={}
    for kind,term in [("component","Body"),("hook","onTrigger"),("gameplay","schedule"),
                      ("operation","run.measure"),("rule","physics.invalid"),("error","validation_failed")]:
        item=c("search",kind=kind,query=term)["matches"][0]
        assert item["name"].endswith(term) and item["kind"]==kind,item
        hints[kind]=c("describe",name=item["name"])
    assert "delayTicks" in hints["gameplay"]["declaration"]
    schema=c("sdk.types")
    assert hints["gameplay"]["declaration"] in schema["declarations"]
    assert hints["hook"]["declaration"].replace("onTrigger","onTrigger?") in schema["declarations"]
    assert 'call(name: "run.measure"' in schema["declarations"]
    project=folder/"passage"
    c("project.create",path=str(project),template="blank",requestKey="create")
    c.session=c("session.open",project=str(project),requestKey="open")["session"]
    instruction=recipe["run"]
    setup=c(instruction["operation"],**instruction["arguments"])
    head=setup["result"]["revision"]
    result=c("script.run",source=recipe["checkSource"],requestKey="verify")["result"]
    for key,item in recipe["expected"].items():
        assert result[key]==item,(item,result)
    patch={"op":"component.set","entity":"threshold","component":"Body",
           "value":{"kind":"static","sensor":True,"shape":{"type":"sphere","radius":-1}}}
    bad={"ops":[patch],"base":head,"session":c.session,"requestKey":"bad"}
    proc=subprocess.run([binary,"scene.patch",json.dumps(bad)],cwd=root,env=c.env,text=True,capture_output=True,check=False)
    assert proc.returncode!=0,proc
    issue=json.loads(proc.stdout)
    assert issue["code"]=="validation_failed",issue
    assert c("session.attach")["revision"]==head
    rule=issue["issues"][0]["rule"]
    public=Client(binary,folder/"state")
    topic=public("describe",name="rule."+rule)
    assert public("rule.explain",rule=rule)["explanation"]==topic["summary"]
    patch["value"]=topic["validFragment"]
    fixed=c("scene.patch",ops=[patch],base=head,dryRun=True)
    assert c("session.attach")["revision"]==head and fixed
    return dict(schema=results["schema"],recipe=match["name"],sourceDigest=recipe["sourceDigest"],
                declarations=len(schema["declarations"]),rule=rule,corrected=True,**result)

if __name__=="__main__":
    flags=argparse.ArgumentParser()
    flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="topics-") as folder:
        print(json.dumps(test(flags.parse_args().engine.resolve(),Path(folder)),indent=2))
