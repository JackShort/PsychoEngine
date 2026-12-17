"""Run the pure population planner through Psychoscript, including refusals."""
from showcase import *


def verify(p):
    rev=install(p)
    src=with_libraries(ROOT/"examples/crowd.psy")
    records={}
    def check(name,recipe,error=None):
        args=dict(recipe=recipe,preview=True)
        view=p.call("script.run",source=src,input=args,requestKey=name)["result"]
        assert p.call("session.attach")["revision"]==rev
        if error:
            path,code=error
            assert not view["accepted"] and any(x["code"]==code and x["path"].startswith(path)
                                                  for x in view["issues"]),view["issues"][:3]
        else:assert view["accepted"],view["issues"][:3]
        records[name]=dict(issues=view["issues"][:3],summary=view["budget"])
        return view
    existing=scene("walkers");group=existing["groups"][0]
    group.update(count=2,members=[dict(name="original",existing=True),dict(name="arrival")])
    a=check("merge",existing)
    assert a["names"]==dict(original=1,arrival=2) and a["budget"]["controllers"]==2
    group.update(offsets=[[0,0,0],[0,0,0]])
    check("offset",existing,("groups[0].offsets","overlap"))
    group.update(offsets=[[-.4,0,0],[.4,0,0]])
    group["members"][1]["name"]="original"
    check("duplicate",existing,("groups[0].members","duplicate"))
    crowded=scene("stream5000")
    crowded["prepare"][1]["args"]["count"]=4001
    check("tooMany",crowded,("logical","capacity"))
    batch=scene("walkers")
    batch["events"]=[request(60,"stop",group=1) for _ in range(65)]
    check("commands",batch,("commands.60","capacity"))
    huge=scene("walkers");huge["groups"][0]["count"]=257
    check("members",huge,("members","capacity"))
    assert p.call("session.attach")["revision"]==rev
    cross=scene("junction")
    windows=check("crossing",cross)["budget"]["junctions"][0]["strips"]
    assert len(windows)==2 and all(abs(s["entry"]-4.13)<1e-5 for s in windows)
    cross['prepare'][0]['args']['distance']=26
    check("short",cross,("streams[1]","clearance"))
    cross['prepare'][0]['args']['stride']=4
    check("stale",cross,("streams[1]","incompatible"))
    cross=scene("junction")
    cross["counter"]["dwell"]=0
    check("badService",cross,("counter.dwell","invalidDuration"))
    cross["counter"]["exit"].pop()
    check("missingExit",cross,("counter.exit","missingGoal"))
    return records


if __name__=="__main__":
    with gb.sandbox() as p:print(json.dumps(verify(p),indent=2))
