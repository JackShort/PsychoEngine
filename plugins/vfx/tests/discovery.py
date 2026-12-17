"""Exercise the examples returned by the installed package in an isolated session."""
from authoring import mcp,refusal
from project import *

def qualify(p,*options):
    c=p.client
    about=mcp(p)
    index=p.cook("describe",{})["report"]
    assert index==about["reported"]
    docs={}
    for topic in index["topics"]:
        packet=p.cook("describe",dict(topic=topic))["report"]
        assert packet["topics"]==index["topics"]
        if topic!="overview":
            assert packet["topic"]==topic and packet["schema"]==1
            docs[topic]=packet["details"]
    assert docs["quickstart"]==about["example"]
    assert docs["runtime"]["methods"]["stats"]["mode"]=="query"
    assert docs["runtime"]["methods"]["play"]["mode"]=="command"
    assert docs["quality"]["limits"]["checkpoint"]==p.cook("validate",{"effect":docs["asset"]["example"]})["report"]["budget"]["stateBytes"]
    assert "scene.query" in docs["runtime"]["grants"]
    refusal(lambda:p.cook("describe",dict(topic="unknown")),"choose")
    programs={}
    def execute(label,program,settings=None):
        assert program["operation"]=="script.run"
        sample=c(program["operation"],source=program["source"],input=settings or {},requestKey=key())["result"]
        assert sample["revision"]==p.rev
        write(p.out/(label+".json"), sample)
        programs[label]=dict(source=hashlib.sha256(program["source"].encode()).hexdigest(),output=digest(p.out/(label+".json")))
        return sample
    sample=execute("quickstart",about["example"])
    assert (sample["peak"],sample["admitted"],sample["dropped"])==(45,60,0)
    assert sample["digest"]==p.cook("read",dict(effect=sample["effect"]))["report"]["digest"]
    flow=docs["workflow"]
    fixed=execute("repair",flow["isolated"],flow["input"])
    assert not fixed["before"]["pass"] and fixed["after"]["pass"]
    resources=execute("resources",docs["resources"])
    assert resources["full"]["digest"]!=resources["backup"]["digest"]
    if "gpu" in options:
        request=dict(left={"preset":"waterfall"},right={"preset":"waterfall"},
                     capture=dict(seconds=[1.0],distancesM=[3]))
        test=execute("self",docs["comparison"],request)
        assert test["pass"] and test["comparable"],test["pairs"]
        request["right"]["changes"]=[dict(path="emitters/drops/init/tint",value="#ff3101ff")]
        test=execute("variant",docs["comparison"],request)
        assert not test["pass"] and test["comparable"],test["pairs"]
        request["right"]["distancesM"]=[12]
        test=execute("mismatch",docs["comparison"],request)
        assert not test["pass"] and not test["comparable"],test["pairs"]
    assert c("session.attach")["revision"]==p.rev
    result=dict(sha256=p.release,revision=p.rev,programs=programs,mcp=about["available"],
        topics=index["topics"],refusals=about["refusals"]+1,**p.sdk)
    write(p.out/"evidence.json",result)
    print("Verified",len(index["topics"]),"topics",len(about["available"]),"MCP tools",list(programs),flush=True)
if __name__=="__main__":
    qualify(Project(*sys.argv[1:3]),*sys.argv[3:])
