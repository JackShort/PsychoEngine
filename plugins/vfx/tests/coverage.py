"""Measure fragment overlap on a private waterfall without touching the game."""
import argparse
import hashlib
from pathlib import Path
from project import Project, key, write, artifact_bytes

def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("package",type=Path)
    ap.add_argument("output",type=Path)
    ap.add_argument("--engine",type=Path)
    ap.add_argument("--preset",default="waterfall")
    ap.add_argument("--draw",default="sprite")
    ap.add_argument("--profile",nargs="+",default=["standard","compact"])
    args=ap.parse_args()
    p=Project(args.package,args.output,engine=args.engine)
    c=p.client
    original=c("plugin.documents")["rows"]
    src=Path(__file__).with_suffix(".psy").read_text()
    try:
        for profile in args.profile:
            request={"profile":profile,"pass":args.draw,"preset":args.preset}
            data=c("script.run",source=src,input=request,requestKey=key())["result"]
            tag="-".join(request.values())
            write(p.out/(tag+".json"),data)
            assert data["revision"]==p.rev and data["candidate"]["committed"] is False
            assert len(data["tiles"])==len(data["controls"])>=4
            measurements=[]
            for i,(row,control) in enumerate(zip(data["tiles"],data["controls"])):
                assert all(row[k]==v for k,v in control.items()),"coverage changed the scene"
                meter=row["coverage"]
                assert meter["frame"]==row["frame"] and meter["tick"]==row["tick"]
                assert meter["pass"]==args.draw and meter["plugin"]=="vfx"
                m=meter["positiveWeight"]
                assert m["fragments"]<=meter["depthPassed"]["fragments"] and not m["lowerBound"]
                label=tag+"-"+str(i)
                for suffix,info in [("-hits",meter),("-color",row)]:
                    raw=artifact_bytes(c,info["image"],"image/png")
                    assert hashlib.sha256(raw).hexdigest()==info["sha256"]
                    (p.out/(label+suffix+".png")).write_bytes(raw)
                measurements.append([m["pixels"],m["fragments"],m["peak"]])
            print(tag,data["build"],measurements,flush=True)
            assert max(r[2] for r in measurements)>1
            if args.draw=="sprite" and args.preset=="waterfall":
                assert len(measurements)==8
                assert sum(x[1] for x in measurements[4:])>sum(x[1] for x in measurements[:4])
            assert c("session.attach")["revision"]==p.rev and c("plugin.documents")["rows"]==original
    finally:
        c("render.close")

if __name__=="__main__":main()
