"""One active eleven-package project. Use a fresh output outside the SDK."""
import argparse
import json
import os
import sys
import subprocess
from pathlib import Path
from compose import exercise, gb, HERE, ROOT, PLUGINS

sys.path.insert(0,str(ROOT/"tests"))
from audio import read_wave

def check_chime(p,run,out):
    # Compare the committed scene's track to the same exported player's
    # continuous graph, including offsets within each 800-sample tick.
    # Crop to two seconds. The default run mix includes the entire last tick.
    rendered=p.call("audio.render",run=run,mix={"samples":96000},requestKey="chime")
    report=rendered["report"]
    graph=report["continuous"]
    assert (graph["starts"],graph["stops"],graph["edits"],graph["dropped"])==(1,1,2,0)
    assert report["peak"]>0.05 and not report["clipped"] and not graph["active"]
    track=read_wave(p.call,rendered)
    (out/"chime.wav").write_bytes(track)
    source=out/"chime.json"
    gb.write(source,dict(config=json.loads((PLUGINS/"audio/examples/glass.json").read_bytes()),
            library=json.loads((PLUGINS/"audio/dsp.json").read_bytes()),
            samples=report["samples"],expected=gb.sha(track[44:]),events=[
                dict(sample=19*800+31,cue="chime",instance="opening"),
                dict(sample=42*800+74,parameter="brightness",value=.68),
                dict(sample=68*800+134,parameter="toneHz",value=330),
                dict(sample=94*800+140,stop="opening")]))
    player=(out/"web"/("app-"+p.build)) if (out/"web").is_dir() else Path(os.environ["ENGINE_HOME"])/"target/client"
    evidence=json.loads(subprocess.check_output(["node",PLUGINS/"audio/tests/stream.mjs",player,source]))
    assert evidence["samples"]==96000 and not evidence["dropped"]
    gb.write(out/"chime-evidence.json",evidence)


def add_effects(p,base):
    script=(HERE/"effects.psy").read_text()
    game=(HERE/"effects.game.psy").read_text()
    graph=json.loads((PLUGINS/"audio/examples/glass.json").read_bytes())
    assert base==p.call("session.attach")["revision"]
    result=p.call("script.run",source=script,input=dict(control=game,audio=graph),
                  requestKey="add-effects")["result"]
    return result["revision"]

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out",type=Path)
    parser.add_argument("--no-export",action="store_true")
    args=parser.parse_args()
    setup=json.loads((ROOT/"compositions.json").read_bytes())["complete"]
    exercise(args.out, names=setup["roots"], budgets=setup["budgets"], configure=add_effects,
             export=not args.no_export,inspect_run=check_chime)
    route=json.loads((args.out/"route.json").read_bytes())
    events={r["tick"]:r["state"].get("effect") for r in route["checkpoints"]}
    assert events[12]["drops"]>0 and events[12]["hz"]==220
    final=events[120]
    assert final["hits"]>0 and final["spray"]>0 and final["hz"]==330
    assert final["children"]>0 and not any(r["lost"] for r in events.values() if r)
    gb.write(args.out/"effects.json",events)
    print("Installed and exercised",len(route["lock"]),"packages",final)

if __name__=="__main__":
    main()
