"""Typed resource binding, fallback, manual repair and matched pixel evidence."""
from authoring import refusal
from project import *
from copy import deepcopy


def transfer(p):
    c=p.client
    start=c("session.attach")["revision"]
    result=c("script.run",source=(PLUGIN/"examples/field.psy").read_text(),requestKey=key())["result"]
    assert result["revision"]==start
    source=result["effect"]
    files=result["files"]
    full=result["full"]
    alt=result["backup"]
    assert full["warnings"]==[] and alt["warnings"][0]["path"]=="dependencies.air"
    assert len(full["resources"])==4 and {r["id"] for r in alt["resources"] if r["fallback"]}=={"air"}
    assert full["digest"]!=alt["digest"]
    assert full["parameters"][0]["changes"]["affects"]=="new"
    def stats(r):return r["measurement"]["emitters"]["specks"]
    assert stats(full)["admitted"]==stats(alt)["admitted"]==120
    assert stats(full)["boundsMax"][1]>2*stats(alt)["boundsMax"][1]
    raw=artifact_bytes(c,result["asset"]["id"],"application/json")
    (p.out/"cinders.vfx").write_bytes(raw)
    packed=json.loads(raw)
    assert packed["resources"]==full["resources"]
    assert "air" in packed["effect"]["resources"] and "pull" in packed["effect"]["resources"]
    assert not ("/Users/" in str(packed) or "file://" in str(packed))
    q=Project(p.package,p.out/"recipient")
    imported=q.cook("report",dict(effect=packed,seconds=2))["report"]
    assert imported==full
    write(p.out/"import.json",dict(fromProject=p.rev,toProject=q.rev,verified=imported["digest"]))
    refusal(lambda:p.cook("validate",dict(effect=source)),"missing required curve")
    wrong=deepcopy(source)
    wrong["dependencies"][0]["digest"]="0"*64
    refusal(lambda:p.cook("validate",dict(effect=wrong),files),"dependencies.air.digest")
    wrong=deepcopy(source)
    wrong["emitters"][0]["update"][0]["asset"]="soot"
    refusal(lambda:p.cook("validate",dict(effect=wrong),files),"expected vectorField")
    wrong=deepcopy(source)
    wrong["emitters"][0]["update"][2]["keys"][1][0]=2
    refusal(lambda:p.cook("validate",dict(effect=wrong),files),"update.glow.age")
    wrong=deepcopy(source)
    wrong["params"]["intensity"]["affects"]="live"
    refusal(lambda:p.cook("validate",dict(effect=wrong),files),"actual new")
    assert c("session.attach")["revision"]==start
    print("Sealed",full["digest"],len(raw),"bytes. Pinned import and 5 atomic refusals.",flush=True)
    return write(p.out/"field.json",result)


def compare(p,profile,data):
    c=p.client
    original=data["effect"]
    definitions=data["definitions"]
    compiled=json.loads((p.out/"cinders.vfx").read_bytes())
    program=(PLUGIN/"examples/compare.psy").read_text()
    start=c("session.attach")["revision"]
    capture=dict(profile=profile,seconds=[.5,2],distancesM=[4.5,9],resolution=[512,288],target=[0,1.4,0])
    # Compare authored inputs to the independent package import. The two
    # original declarations belong to this project and originate in PS.
    sources={**original["resources"],**definitions}
    full=dict(effect=dict(original,resources=sources))
    backup=dict(effect=dict(original,resources=dict(original["resources"],pull=definitions["pull"])))
    cases={"backup":backup,
           "transfer":{"effect":compiled},
           "exposure":{**full,"exposure":1.25}}
    for case,right in cases.items():
        req=dict(capture=capture,left=full,right=right)
        if case=="exposure":req["limits"]=dict(maxMean=255,maxFraction=1,threshold=255)
        result=c("script.run",source=program,input=req,requestKey=key())["result"]
        tag=profile+"-"+case
        write(p.out/(tag+".json"),result)
        assert result["left"]["digest"]==data["full"]["digest"]
        assert result["right"]["digest"]==data["backup" if case=="backup" else "full"]["digest"]
        assert result["revision"]==start==c("session.attach")["revision"]
        assert len(result["pairs"])==4
        for pair in result["pairs"]:
            if case=="exposure":
                assert not pair["comparable"] and "exposure" in pair["mismatches"] and not pair["pass"],pair
            else:
                assert pair["comparable"] and pair["pass"]==(case=="transfer"),pair
        for side in ("left","right"):
            shot=result[side]
            assert all(row["live"]==row["tick"] for row in shot["tiles"])
            if case=="backup":
                (p.out/(tag+"-"+side+".png")).write_bytes(artifact_bytes(c,shot["sheet"]))
        print(tag,result["comparable"],result["pass"],[x["difference"]["changed"] for x in result["pairs"]],flush=True)


if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    data=transfer(p)
    if len(sys.argv)>3:
        try:
            for profile in sys.argv[3:]:compare(p,profile,data)
        finally:p.client("render.close")
