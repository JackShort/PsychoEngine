"""Use public commands, run ledger and real sprites to check both planar axes."""
import json
import math
from engine_fixture import fixture, sample

# Three original swatches for the five visible shapes in the test.
ATLAS = """<svg xmlns="http://www.w3.org/2000/svg" width="96" height="32">
<circle cx="16" cy="16" r="16" fill="#edba61"/>
<circle cx="48" cy="16" r="16" fill="#75c3ed"/>
<rect x="64" width="32" height="32" fill="#438685"/>
</svg>"""


def source(axis, atlas):
    # The imported SVG can be rasterized above its logical resolution.
    cell = atlas[1]
    assert atlas[0] == cell*3
    def sprite(index,w,h):
        return dict(image="tiles",size=[w,h],region=[index*cell,0,cell,cell],layer=2-index)
    return {
        "jsx": """
function view(v) {
  if (v.game.phase === "menu") return <screen id="title">
    <button id="begin" autofocus onPress="start">Begin</button>
  </screen>
  return <screen id="hud"><text id="stopped">{v.game.play?.stop ? "Stopped" : "Moving"}</text></screen>
}
function handle(e,s,v) {
  if(e.action==="start")command("start")
}
""",
        "css": """
screen{padding:16px;gap:8px}
button{background:#23242b;color:white;height:42px;width:120px}
button:focus{background:#366852}
""",
        "images":{"tiles":"swatches"},
        "plane":dict(axis=axis,height=6,center=[0,0],clear="#0d182a",
                     sprites=dict(ball=sprite(1,.6,.6),runner=sprite(0,.7,.7),
                                  wall=sprite(2,.2,2.),floor=sprite(2,10.,.2),
                                  slope=sprite(2,1.3,.3)))
    }


def test(project, browser, axis):
    c = project.call
    file = project.root / "assets" / "marks.svg"
    file.parent.mkdir(exist_ok=True)
    file.write_text(ATLAS)
    asset = c("asset.import", base=c("session.attach")["revision"], id="swatches", path="assets/marks.svg",
      author="Engine physics test", license="Original test fixture", distribute=True, requestKey="atlas")
    ops = json.loads(sample("physics-planar","json"))
    ops[1]["value"]["physics"]["plane"] = axis
    # The eye looks at the wall across 6 m of sprite depth. Only the
    # visible axes should enter the sight and proximity tests.
    ops[1]["value"]["npc"] = dict(
        profiles=dict(reach=dict(forward=[1,0,0], proximity=1)),
        agents=dict(runner=dict(profile="reach", targets=["wall"])))
    if axis == "xz":
        # Preserve screen coordinates by mapping +Y to -Z. Give the
        # airborne ball an initial velocity in the gravity-free variant.
        for row in ops[2:]:
            x,y,d = row["at"]
            row["at"] = [x,d,-y]
            body = row["components"]["Body"]
            if body["shape"]["type"]=="box":
                w,h,t = body["shape"]["halfExtents"]
                body["shape"]["halfExtents"] = [w,t,h]
            if row["id"] == "ball":
                body.update(velocity=[0,0,1.25],restitution=0)
    # An angled rectangle tests the sign of rendered and physical rotation.
    # The positive rotation moves the right end upwards on both screens.
    def point(x,y,d):
        return [x,y,d] if axis=="xy" else [x,d,-y]
    rotation = [0,0,0,math.cos(math.pi / 8)]
    rotation[2 if axis=="xy" else 1] = math.sin(math.pi / 8)
    size = [.65,.15,.02] if axis=="xy" else [.65,.02,.15]
    ops.append(dict(op="create",id="slope",at=point(3,1.75,11),components={
        "Body":{"kind":"static","shape":{"type":"box","halfExtents":size}},
        "Transform":{"rotation":rotation}}))
    ops.extend([dict(op="script.set",id="game",source=sample("physics-planar","js")),
                dict(op="ui.set",source=source(axis,asset["details"]["report"]["size"]))])
    before = c("session.attach")["revision"]
    illegal = [0,0,1] if axis=="xy" else [0,1,0]
    body = ops[2]["components"]["Body"]
    for name,value,reason in (("velocity",illegal,"physics plane"),
                              ("angularVelocity",[1,0,0],"physics plane"),
                              ("buoyancy",1,"without buoyancy")):
        body[name] = value
        c("scene.patch", base=before, ops=ops, dryRun=True, reject=reason)
        del body[name]
    assert c("session.attach")["revision"] == before
    ray = dict(type="ray", origin=[-2,.35,100] if axis=="xy" else [-2,100,-.35],
               direction=[1,0,0],distance=6,filter={"ignore":"runner"})
    nearest = dict(type="nearest", origin=ray["origin"], maxDistance=.01,
                   filter=dict(bodiesOnly=True))
    searches = [ray,nearest,dict(nearest,plane=axis)]
    authored = c("script.run",input=dict(items=searches,ops=ops),requestKey="author",source="""
      const revision=(await call("scene.patch",{base:ctx.revision,ops:ctx.input.ops,requestKey:"make"})).revision
      const {rows}=await call("geometry.query",{revision,items:ctx.input.items})
      return {revision,hits:rows[0].hits,full:rows[1].hits,planar:rows[2].hits}
    """)["result"]
    rev = authored["revision"]
    assert not authored["full"] and len(authored["planar"]) == 1
    assert authored["planar"][0]["id"] == "runner"
    assert authored["planar"][0]["distance"] == 0
    assert len(authored["hits"])==1 and authored["hits"][0]["id"]=="wall"
    assert math.isclose(authored["hits"][0]["distance"],3.4,abs_tol=.001)
    run = c("run.start",revision=rev,seat=0,requestKey="play")["run"]
    live = project.mcp("physics.query",run=run,query=ray)
    assert live["hits"] == authored["hits"]
    for y,expected in [(2.05,["slope"]),(1.45,[])]:
        probe = dict(type="overlap", shape=dict(type="sphere",radius=.02),
                     translation=point(3.3,y,-10))
        assert [hit["id"] for hit in c("physics.query",run=run,query=probe)["hits"]] == expected
    invalid = dict(ray,direction=illegal)
    c("physics.query",run=run,query=invalid,reject="physics plane")

    def step(first,last,key):
        c("run.step",run=run,expectedTick=first,ticks=last-first,requestKey=key)
        return c("play.inspect",run=run)

    step(0,19,"cross")
    checkpoint = c("run.snapshot",run=run,expectedTick=19,requestKey="snapshot")["snapshot"]
    final = step(19,150,"finish")
    state = final["state"]
    assert state["entries"] == 1 and state["ahead"] == "wall", state
    assert state["grounded"] == (axis=="xy")
    assert math.isclose(state["x"],1.05,abs_tol=.0005) and 45 <= state["stop"] <= 50
    bodies = {v["id"]:v for v in c("play.actors",run=run)["rows"]}
    depth = 2 if axis=="xy" else 1
    assert bodies["runner"]["translation"][depth] == 4
    assert bodies["ball"]["translation"][depth] == 3
    assert math.isclose(bodies["ball"]["translation"][3-depth],
                        .3 if axis=="xy" else -.3,abs_tol=.001)
    assert bodies["runner"]["movement"]["blocked"]
    watcher = bodies["runner"]["npc"]
    assert watcher["senseTick"] == 150
    sight,near = watcher["visible"][0],watcher["proximity"][0]
    assert sight["id"] == near["id"] == "wall"
    assert sight["position"][depth] == near["position"][depth] == -2
    assert sight["sample"][depth] == 0
    assert .79 < sight["distance"] == near["distance"] < .80
    assert all(v["normal"][depth]==0 and v["point"][depth]==0 for v in final["contacts"])
    assert any({v["a"],v["b"]}=={"floor","ball"} for v in final["contacts"])
    frame = c("ui.test",run=run,model=dict(phase="playing"),viewport=dict(size=[800,480]))
    plane = frame["plane"]
    sprites = {v["id"]:v for v in plane["sprites"]}
    assert plane["visible"] == 5 and plane["draws"] == 1
    assert math.isclose(sprites["slope"]["angle"], -math.pi/4, abs_tol=.0001)
    assert math.isclose(sprites["runner"]["at"][0],484,abs_tol=.05)
    assert math.isclose(sprites["runner"]["at"][1],212,abs_tol=.05)
    assert math.isclose(sprites["ball"]["at"][1],216,abs_tol=.1)
    c("run.restore",run=run,snapshot=checkpoint,expectedTick=150,requestKey="restore")
    assert step(19,150,"repeat") == final
    details = dict(axis=axis,stop=state["stop"],runner=state["x"],entries=state["entries"],
                   grounded=state["grounded"],screen=sprites["runner"]["at"],restore=True,
                   sight=sight["distance"],refusals=4)
    if project.client:
        project.export(rev)
        details["ledger"] = project.compare(run)
    if browser:
        details["browser"] = json.loads(project.node("physics_plane_browser.mjs",project.dist,axis))
        assert details["browser"]["stop"] == state["stop"]
    return details


if __name__ == "__main__":
    for axis in ("xy","xz"):
        with fixture("physics-"+axis) as (game, graphical):
            print(json.dumps(test(game,graphical,axis),indent=2),flush=True)
