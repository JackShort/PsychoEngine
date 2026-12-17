"""Pin a weighted skinned character, exercise real world poses and compare the sealed player."""
from probe import *

from plugin_poses import cook, pin

def bindings(p,mesh,nodes,words):
    def rows(table, **kw):
        return p.call("models.mesh",id="guide",table=table,limit=256,pin=mesh["pin"],**kw)["rows"]
    joints={(v["skin"],v["joint"]):v for v in rows("joints")}
    # Find a procedural forearm vertex affected by the animated wrist
    # and other joints. Never rely on exporter draw or palette order.
    for piece in rows("pieces"):
        if piece["skin"] is None: continue
        candidates=[]
        for v in rows("vertices",piece=piece["index"]):
            if nodes[0] in v["nodes"] and sum(w>0 for w in v["weights"])>=2:
                weight=v["weights"][v["nodes"].index(nodes[0])]
                if 32<weight<225: candidates.append((abs(128-weight),v))
        if candidates: break
    _,v=min(candidates,key=lambda pair:pair[0])
    palette=[joints[piece["skin"],joint] for joint in v["joints"]]
    assert [j["poseKey"] for j in palette]==v["nodes"]
    common=dict(owner="pilot",part=key("Visual"),asset=mesh["assetKey"],meshId=words)
    sock=dict(common,node=nodes[1],offset=[0,0,0])
    skin=dict(common,nodes=v["nodes"],position=v["morphedPosition"],
              weights=[n/255 for n in v["weights"]],inverseBind=sum([j["inverseBind"] for j in palette],[]))
    bad=dict(skin,meshId=[words[0]^1]+words[1:])
    source=(HERE/"tests/moving.psy").read_text()
    for mark,value in dict(SOCKET=sock,VERTEX=skin,STALE=bad,SOURCE=key("source")).items():
        source=source.replace("__"+mark+"__",json.dumps(value,separators=(",",":")))
    return source,dict(mesh=mesh["meshId"],piece=piece["index"],index=v["index"],nodes=v["nodes"],
                       weights=v["weights"],socket=nodes[1])

def moving(p,out):
    op=p.call
    rev,mesh,nodes=cook(p)
    rev,words=pin(p,rev,mesh)
    skin=op("models.mesh",id="guide",table="nodes",limit=256)
    assert skin["meshId"]==mesh["meshId"]
    source,record=bindings(p,skin,nodes,words)
    rev,module=install(p,out)
    rev=configure_input(p,rev,out,"moving",module,b3_tool(out))
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
        dict(op="game.set",field="play.sdk",value={"version":1}),
        dict(op="script.set",id="game",source=source),
        dict(op="create",id="pilot",at=[-.36,.12,.1],components={
             "Body":dict(kind="dynamic",shape=dict(type="sphere",radius=.06),canSleep=False,gravityScale=0,
                         velocity=[.19,.08,.05],angularVelocity=[0,.24,0]),
             "Visual":dict(kind="model",asset="guide",clip="wave",size=[1.,1.05,1.],translation=[.025,.04,0])})]
    rev=op("scene.patch",base=rev,ops=ops,requestKey="actors")["revision"]
    facts=op("plugin.animation.inspect",asset="guide",revision=rev)
    assert facts["active"] and facts["binding"]["meshId"]==mesh["meshId"]
    run=op("run.start",revision=rev,seat=0,requestKey="moving-run")["run"]
    def advance(tick,end,name):
        result=op("run.step",run=run,expectedTick=tick,ticks=end-tick,requestKey=name)
        assert result["tick"]==end,result
        return result["digest"]
    d30=advance(0,30,"start")
    snap=op("run.snapshot",run=run,expectedTick=30,requestKey="snapshot")["snapshot"]
    d60=advance(30,60,"wave")
    d90=advance(60,90,"finish")
    state=op("play.inspect",run=run)["state"]
    print(json.dumps(dict(case="moving",source=record,digest=d90,state=state)),flush=True)
    assert state["sample"]==state["observed"]==89,state
    assert state["rejected"]==5 and state["refusal"]!=0,state
    assert state["missing"]==state["drops"]==0,state
    assert state["wheelPath"]>.2 and state["jointPath"]>.8 and state["skinPath"]>.5,state
    assert state["maxGap"]-state["minGap"]>.02 and state["maxY"]-state["minY"]>.1,state
    assert state["born"]>50 and state["live"]>0,state
    op("run.restore",run=run,snapshot=snap,expectedTick=90,requestKey="rewind")
    assert advance(30,90,"replay")==d90
    if p.client:
        p.export(rev)
        subprocess.run(["node",HERE/"tests/moving.mjs",p.base,d30,d60,d90],check=True)

if __name__=="__main__":
    with fixture("vfx-motion") as (p,_):
        out=Path(os.environ.get("VFX_SIM_OUT",p.temp)).resolve()
        if "VFX_SIM_OUT" not in os.environ: build(out)
        moving(p,out)

