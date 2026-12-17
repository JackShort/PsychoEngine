"""Audit fully weighted foot contacts along an exported game's verified input route."""
from pathlib import Path
import argparse
import json
import subprocess
import sys

root=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(root/'scripts'))
from author import Client
from collection import verify
from release import routes,require

def plan(folder,name,engine):
    folder=folder.resolve(strict=True)
    receipt=json.loads((folder/"author.json").read_bytes())
    engine=engine.resolve(strict=True)
    require(receipt['complete'] and verify(engine,Path(receipt['export']))==receipt['verification'],
            "The player or exported files differ from the original seal")
    external=folder/"state"
    client=Client(engine,external if external.is_dir() else None)
    client.session=receipt["session"]
    active=client("session.attach")
    require(active['revision']==receipt['revision'] and Path(active['project']).resolve()==Path(receipt['project']).resolve(),
            "Use the original project session")
    selected=next((r for r in routes(client,receipt) if r["name"]==name),None)
    require(selected and selected["matches"],"A matching native and browser replay is required")
    ticks=selected["ticks"]
    horizon=selected["input"]["ticks"]
    if ticks!=horizon:
        require(ticks<horizon and (selected["outcome"] or {}).get("tick")==ticks,
                "The replay ended early without an outcome on the final tick")
    return dict(author=str(folder),name=name,build=receipt["build"],ticks=ticks,horizon=horizon,
            outcome=selected["outcome"],controls=selected["input"]["commands"],
            digest=selected["stateDigest"],nativeSha256=selected["nativeSha256"],
            browserSha256=selected["browserSha256"])

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path,help="Directory with author.json, after replay-routes.py")
    parser.add_argument("route")
    parser.add_argument("entity")
    parser.add_argument("profile",choices=("standard","compact"))
    parser.add_argument("output",type=Path)
    parser.add_argument("--engine",type=Path,required=True)
    parser.add_argument("--shots",default="",help="Optional comma-separated capture ticks")
    args=parser.parse_args()
    data=plan(args.folder,args.route,args.engine)
    subprocess.run(["node",root/"tests/motion-contacts.mjs",args.entity,args.profile,args.output.resolve(),args.shots],
            input=json.dumps(data),text=True,check=True,cwd=root)
