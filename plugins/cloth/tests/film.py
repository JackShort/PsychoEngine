"""Two frame rates, one sequence of source ticks and discrete release events."""
from pathlib import Path
import json
import os
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from build import guestbuild


def open_project(folder):
    p = guestbuild.Project.__new__(guestbuild.Project)
    p.temp,p.root,p.binary = folder,folder/"blank",guestbuild.cli()
    p.env = {**os.environ,"ENGINE_STATE":str(folder/"state")}
    p.env.pop("ENGINE_SOCKET",None)
    p.session = None
    p.session = p.call("session.open",project=str(p.root),branch="main",requestKey="cinema-session",
                        capabilities=["read","execute","stage","commit","acquire"])["session"]
    return p


def record(folder,execute=False):
    p = open_project(folder)
    receipt = json.loads((folder/"demo.json").read_text())
    route = json.loads((folder/"recording.json").read_text())
    output = {}
    for fps, temporal in [(24,3),(60,1)]:
        speed=fps/60
        shots = []
        for i,(start,name) in enumerate(((45,"stitches"),(79,"split"),(176,"clasp"))):
            shots.append(dict(id=name,range=[i*9,i*9+9],camera="game",startTick=start,speed=speed))
        source = dict(build=receipt["build"],recording=route,sequence=dict(
            version=1,title="Windward · seams and fastenings",sensorMm=36,aspect=[8,5],
            fps=[fps,1],shutter=180,shots=shots))
        frames=list(range(27))
        sample = p.call("sequence.sample",**source,frames=frames)
        details = p.call("film.plan",**source,samplingSeed=0,width=560,height=350,temporal=temporal,spatial=1,
                         warmup=1,preset="preview",outputs=["png"],
                         passes=["depth","motion","objectId","normal"],
                         requestKey="plan-"+str(fps))
        plan = details["id"]
        print("Plan",fps,plan,flush=True)
        assert details["samplingSeed"]==0
        row = dict(plan=plan,source=source,samples=sample,temporal=temporal,samplingSeed=0)
        output[str(fps)] = row
        guestbuild.write(folder/"film.json",output)
        if execute:
            job = p.call("film.render",plan=plan,requestKey="render-"+str(fps))["id"]
            while True:
                result = p.call("job.wait",job=job,timeoutMs=240000)
                if result["state"] not in ("queued","running"):
                    break
            assert result["state"]=="succeeded",str(result)[:1250]
            proof = p.call("film.verify",plan=plan)
            assert proof["valid"] and proof["samplingSeed"]==row["samplingSeed"]
            replay=p.call("film.replay",plan=plan,limit=0)
            assert replay["valid"] and replay["matchesPlan"]
            row.update(compared=replay["compared"])
            views = p.call("film.inspect",plan=plan,frames=frames,tileWidth=224)
            schedule = p.call("film.schedule",plan=plan,frame=3)
            assert schedule["matchesReceipt"] and schedule["total"]==temporal
            assert abs(schedule["weightSum"]-1.)<1e-5
            row.update(valid=True,channels=views["channels"],path=views["path"],schedule=schedule)
            guestbuild.write(folder/"film.json",output)
            print("Verified",fps,views["channels"],flush=True)
    a,b=output["24"]["samples"],output["60"]["samples"]
    assert a["stateHash"]==b["stateHash"] and a["eventHash"]==b["eventHash"]
    assert a["sampleCount"]==b["sampleCount"]==27
    for x,y in zip(a["rows"],b["rows"]):
        ta=x["views"][0]["camera"]["takeTick"]
        tb=y["views"][0]["camera"]["takeTick"]
        assert abs(ta-tb)<1e-6
    return output


if __name__=="__main__":
    record(Path(sys.argv[1]).resolve(),"--render" in sys.argv)
