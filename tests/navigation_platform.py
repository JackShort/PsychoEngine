"""Cross a void while the boarding deck departs and its far landing is obstructed."""
import json
from engine_fixture import fixture, sample


def crossing(project):
    c = project.call
    ops = json.loads(sample("navigation","json"))[:4]
    ops[2]["value"]["form"] = "void"
    for name,kind,at,half in [
        ("west","static",[-3.5,-.25,0],[2.5,.25,1]),
        ("east","static",[3.5,-.25,0],[2.5,.25,1]),
        ("deck","kinematic",[-.5,-.1,0],[.5,.1,.95]),
        ("crate","kinematic",[1.25,.6,2.5],[.2,.6,.4]),
    ]:
        body = dict(kind=kind,shape=dict(type="box",halfExtents=half))
        ops.append(dict(op="create",id=name,at=at,components=dict(Body=body)))
    link = {"id":"crossing","kind":"platform","body":"deck",
            "from":[-1.25,0,.25],"to":[1.25,0,.25],
            "ride":{"board":[-.5,0,.25],"exit":[.5,0,.25],"tolerance":.02}}
    ops.append(dict(op="navigation.configure",value=dict(bounds=[-6,-1,6,1],links=[link])))
    move = dict(translation=[1.25,.6,.25],rotation=[0,0,0,1])
    changes = [dict(tick=t,id=name,action=dict(type=kind,value=value))
               for t,name,kind,value in [(70,"deck","velocity",[1,0,0]),
                                          (90,"crate","teleport",move),
                                          (130,"deck","velocity",[0,0,0]),
                                          (155,"crate","enabled",False)]]
    step = """
const changes=CHANGES
function step(f) {
  const a=f.actors.courier
  const actors={courier:{navigate:{to:[4.25,0,.25]}}}
  for(const change of changes) {
    if(change.tick===f.tick) actors[change.id]={actions:[change.action]}
  }
  if(a.navigation?.status==="arrived" && !f.state.done) f.state.done=f.tick
  return {actors,state:f.state}
}
return {step}
""".replace("CHANGES",json.dumps(changes))
    ops.append(dict(op="script.set",id="game",source=step))
    rev = c("scene.patch",base=c("session.attach")["revision"],
            ops=ops,requestKey="deck")["revision"]
    goal = dict(to=[4.25,0,.25])
    plan = c("navigation.route",actor="courier",**goal)
    assert plan["reachable"] and plan["via"][0]["id"] == "crossing"
    proof = c("navigation.prove",actor="courier",goal=goal,changes=changes)
    assert proof["controllerVerified"] and proof["unsupportedTicks"] == 0
    assert proof["phases"]["waiting"] >= 24 and proof["blockedTicks"] == 0
    end = proof["duration"]+1
    run = c("run.start",revision=rev,seat=0,requestKey="start")["run"]

    def inspect(a,b,key):
        c("run.step",run=run,expectedTick=a,ticks=b-a,requestKey=key)
        return c("play.actors",run=run,id="courier",
                 fields=["navigation","support","translation","grounded"])["rows"][0]

    on = inspect(0,71,"leave")
    assert on["navigation"]["status"] == "boarding" and on["support"] == "deck",on
    snap = c("run.snapshot",run=run,expectedTick=71,requestKey="save")["snapshot"]
    during = inspect(71,110,"ride")
    assert during["navigation"]["status"] == "riding" and during["grounded"]
    held = inspect(110,145,"hold")
    assert held["navigation"]["status"] == "waiting" and held["support"] == "deck"
    assert held["navigation"]["blocked"]["body"] == "crate"
    landed = inspect(145,end,"exit")
    assert landed["navigation"]["status"] == "arrived" and landed["support"] == "east"
    assert c("play.inspect",run=run)["state"]["done"] == end
    c("run.restore",run=run,snapshot=snap,expectedTick=end,requestKey="restore")
    assert inspect(71,110,"ride2") == during
    assert inspect(110,145,"hold2") == held
    assert inspect(145,end,"exit2") == landed
    result = dict(arrival=end,phases=proof["phases"],supports=proof["supports"],restore=True)
    if project.client:
        project.export(rev)
        result["ledger"] = project.compare(run)
    return result


if __name__ == "__main__":
    with fixture("navigation-platform") as (game, _):
        print(json.dumps(crossing(game),indent=2))

