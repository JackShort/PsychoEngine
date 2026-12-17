"""Split an asymmetric twin hull into freely floating, independently owned parts."""
from cargo import *
sys.path.insert(0,str(TOOLS/"cookguest"))
import verify


def recipe():
    def beam(key,centre,size,density):
        return dict(id=key,centre=centre,size=size,properties=dict(density=density))
    return dict(id="barge",version=1,material="wood",free=True,anchors=[],rest=[0,0,0],
        collision="compound",motion="query",
        body=dict(buoyancy=0,gravityScale=1,terrain=False,canSleep=False),
        pieces=[beam("left",[-1.12,0.,0],[.66,.76,3.8],475),
                beam("right",[1.12,0.,0],[.66,.76,3.8],565),
                beam("top",[0,.50,0],[2.9,.24,2.32],425)])


def barge(p,mode):
    with gb.sandbox() as author:
        assemble.install(author,["destruction"])
        lock=verify.release(author,"destruction")
        output=verify.cook(author,"destruction",lock,"compile",dict(source=recipe()),"frames")
        b=verify.artifact(author,output,"binding")
        proof=author.call("plugin.run",id="destruction",case=verify.artifact(author,output,"probe"))
        assert proof["report"]["methods"][0]["result"]["available"]
    assert b["controller"]["groups"]==dict(left=1,right=2,top=4)
    parts=[]
    for name,actor in b["actors"].items():
        body=actor["body"]
        assert body["buoyancy"]==0 and not body["terrain"]
        parts.append(dict(id=name,model=int(mode=="column"),
            **{k:body[k] for k in ("mass","centerOfMass","shape","enabled")}))
        actor["at"][1]+=4
    # Ocean's public example prepares the extra namespace for each body.
    # Keep Destruction's full, nonuniform mass frame on every actor.
    source=(ROOT.parent/"ocean/examples/pieces.psy").read_text()
    generated=p.call("script.run",source=source,input=dict(pieces=parts),requestKey="columns")["result"]
    mounts={}
    for piece in generated["pieces"]:
        name=piece["id"]
        if mode!="none":
            mounts[name]=piece["Extensions"]
        b["publication"][name]["fit"]=dict(volume=piece["volume"])
    assert len(generated["pieces"])==b["slots"]==6
    main=b["actors"]["barge.piece7"]["body"]
    full=.66*.76*3.8*2+2.9*.24*2.32
    record=dict(intact=dict(volume=full,mass=main["mass"]))
    options=dict(eye=[3.8,1.46,5.8],focus=[0,.12,.34],fov=37,
        environment=dict(sun=[-.68,.27,-.43],sunStrength=3.5,clouds=.18,vegetation=0),
        play=dict(sdk=dict(version=1,actorView="none",preserveF32=True)))
    terrain=dict(form="flat",water="sea",elevation=-4,hydrology=dict(bodies=[
         dict(id="bay",kind="ocean",height=0,flow=[0,0],drag=0)]))
    rev=world(p,b,scene_script(mode,[1,2],still=True),options=options,
        terrain=terrain,names=["ocean"],companions=mounts,visuals={},state=dict(receipts={}))
    return record,b,rev
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--mode",nargs="+",choices=["exact","column","none"],default=["exact","column","none"])
    args=parser.parse_args()
    for scenario in args.mode:
        folder=args.out/scenario if args.out else None
        with gb.sandbox() as p:
            records=trial(p,folder,scenario,builder=barge)
            first=records[0]
            if scenario!="none":
                wet=first["loads"]["barge.piece7"]
                expected=.66*.76*3.8
                section=2*.66*3.8
                mass=expected*(475+565)+2.9*.24*2.32*425
                com=expected*1.12*(565-475)/mass
                force=expected*1025*9.81
                assert abs(first["moment"]["kg"]-mass)<.001
                assert abs(wet["displacement"]-expected)<1e-5,wet
                assert abs(wet["capacity"]-first["maximum"])<.00001
                assert abs(wet["sectionArea"]-section)<1e-5
                assert math.dist(wet["center"],[0,-.19,0])<.00001
                # The default implicit angular drag acts on end-of-step spin.
                # At rest the hydrostatic torque is scaled by 1/(1+k*dt).
                k=.45*min(1.,1025*expected/mass)
                damped=-force*com/(1+k/60)
                assert math.dist(wet["moment"],[0,0,damped])<.02,wet
                assert math.dist(wet["buoyancy"],[0,force,0])<.03
                assert records[1]["state"]["receipts"]["calm"]["accepted"]
                assert all(v==0 for v in wet["dragForce"])
                print("Static",scenario,wet["displacement"],"m³ occupied,",
                      2.9*.38*3.8,"m³ in enclosing box",flush=True)
            if folder:
                gb.write(folder/"source.json",recipe())
