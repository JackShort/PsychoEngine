"""Check a real, obstructed path against a build already present in an open session."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine",type=Path)
    parser.add_argument("session")
    parser.add_argument("take",type=Path,help="Directory created by tests/gameplay-record.mjs")
    parser.add_argument("--radius",type=float,default=.45)
    parser.add_argument("--padding",type=float,default=.2)
    parser.add_argument("--ignore")
    parser.add_argument("--level")
    args = parser.parse_args()

    def call(op, *, reject=False, **data):
        command = [str(args.engine.resolve()),op,json.dumps(dict(session=args.session,**data),separators=(',',':'))]
        result = subprocess.run(command,capture_output=True,text=True,timeout=120)
        if reject:
            assert result.returncode and json.loads(result.stdout)["ok"] is False
            return
        assert result.returncode==0,result.stdout+result.stderr
        return json.loads(result.stdout)

    receipt=json.loads((args.take/"receipt.json").read_bytes())
    raw=(args.take/"timeline.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest()==receipt["hashes"]["timeline"]
    series=json.loads(raw)["samples"]
    options=dict(build=receipt["build"],radius=args.radius,padding=args.padding)
    if args.ignore:options["ignore"]=args.ignore
    if args.level:options["level"]=args.level
    samples=[]
    for row in series:
        assert row["build"]==receipt["build"] and row["phase"]=="playing" and not row["fault"]
        samples.append(dict(seconds=(row["ms"]-series[0]["ms"])/1000,eye=row["eye"],target=row["focus"]))

    call("view.arm",reject=True,**options,samples=[samples[0],samples[0]])
    call("view.arm",reject=True,**options,samples=[dict(samples[0],target=samples[0]["eye"])])
    plan=call("view.arm",**options,samples=samples)
    assert plan["manifestSha256"]==receipt["manifestSha256"]
    assert len(plan["rows"])==len(samples)
    summary=plan["summary"]
    assert summary["blocked"]>0 and summary["adjusted"]>=summary["blocked"],"Use an obstructed take"
    assert not any(summary[k] for k in ("unresolved","travelConflicts","minimumLimited")),summary
    previous=None
    strongest=None
    for sample,row in zip(samples,plan["rows"]):
        eye,target=sample["eye"],sample["target"]
        assert row["requestedEye"]==eye and row["target"]==target
        assert not (row["unresolved"] or row["remainingHit"] or row["travelHit"])
        length=math.dist(eye,target)
        assert abs(length-row["retraction"]-row["length"]) < 1e-8
        projected=[a+(b-a)*row["length"]/length for a,b in zip(target,eye)]
        assert math.dist(projected,row["eye"])<1e-8
        if previous:
            assert abs(previous["retraction"]-row["retraction"])<=plan["rate"]*(row["seconds"]-previous["seconds"])+1e-8
        if row["requestedHit"]:
            assert row["length"]+plan["padding"]<=row["requestedHit"]["distance"]+1e-7
            if strongest is None or row["retraction"]>strongest[0]:
                strongest=(row["retraction"],sample,length)
        previous=row

    # Recheck an impossible minimum and an explicit cut. The planner must
    # report the conflict rather than silently violating the user's minimum.
    _,sample,minimum=strongest
    assert minimum<100
    tight=call("view.arm",**options,minimum=minimum-1e-8,
               samples=[dict(sample,seconds=0),dict(sample,seconds=1,cut=True)])
    assert tight["summary"]["unresolved"]==2 and tight["rows"][1]["travelHit"] is None
    print(json.dumps({"build":plan["build"],"summary":summary,"minimumConflict":tight["summary"]}))


if __name__=="__main__":
    main()
