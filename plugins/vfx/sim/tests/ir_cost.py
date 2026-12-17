"""Qualify the original unmodified portal program with the public authoring and simulation hosts."""
from argparse import ArgumentParser
import hashlib
import json
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "plugins/vfx/tests"))
from project import Project, key

# Frozen pre-optimization outputs. The old host reached tick 90. For the
# later checkpoints a stand-alone, unmetered Wasm instance advanced the
# same original guest, plan, seed and command under the same import ABI.
REFERENCE = {
    90: ("c137aa029cbbd1a780677d127948e33285002dd124fb9f9129a372fcaa8be490",
         "b138883e7d75e5278cf565b67bf44f5d7edf8103ac58a4552e8414b0f186b24c"),
    120: ("5e4fe6d427f979d46c0384ef82f507fab04df7b728a4a03d9e9869c7e93bc0eb",
          "ba8d997c6292c39a6dfb9230f360de3daefe3e9f6c429bb0a1c311f8fc72c18f"),
    240: ("17bd5fb08e648e1ac037c5ae7ac356cb99650b049ad5c4a4cba19e9e973dfb50",
          "1600b919acfc15dd98c41b33781fca685b365cb6ee7917ba142fcbfa0f13af63"),
}
# v2 adds one zero-valued u32 effect key per instance for a single system.
# portal_layout_compatibility independently replays and projects each layout.
V2_STATE = {
    90: "620a183b708294581ca402e67bae984e981b3da45de2d01ae69f715e8cf7cac0",
    120: "ff7017756670e1a8d5a9c90e58ebb4226fdc5ecd7f1154d334b39602c7cd59f1",
    240: "b2743e3afd47bea97c64bed55abb4dbad2d86305a656072a814534365394ee1b",
}
# The existing 0.1.2 scene-query guest appends two u32 counters per emitter.
# These full hashes come from the original guest's portal layout trace.
V2_CASTS = {
    90: "c955a3b1a3c00c3979b6bba330f73670bd0842668b332d5f7c8d0b65bc7a58a0",
    120: "f69cef55d43e9ead2fa2c89946f67f72b2e088fa4713387642115266e096c69e",
    240: "1baf6ee521301b4e4af538b03fe8f5a9873d807ca2d46476a06715ae21721c89",
}


def verify_layout(path):
    from probe import b3_tool
    b3 = b3_tool(path)
    for tick, (old, _) in REFERENCE.items():
        assert b3(path/f"{tick}.v1") == old
        current=path/f"{tick}.v2"
        assert b3(current)==V2_CASTS[tick]
        raw=current.read_bytes()
        assert raw[403624:]==bytes(128)
        with tempfile.TemporaryDirectory(dir=path) as temp:
            prefix=Path(temp)/"pre-casts"
            prefix.write_bytes(raw[:403624])
            assert b3(prefix)==V2_STATE[tick]


STEP = """
function step(f){
  if (f.tick===1) f.extension("vfx").methods.play("start",{request:91,seed:3,position:[0,0,0],owner:null})
  if (f.tick===2 && f.results.start.status!==1) throw new Error("start rejected")
  return {state:{}}
}
return {step}
"""


def qualify(p):
    effect=json.loads((ROOT/"plugins/vfx/tests/portal-cost.json").read_bytes())
    source=hashlib.sha256(json.dumps(effect,sort_keys=True,separators=(",",":")).encode()).hexdigest()
    assert source=="48e64ba861df694af26aa37aa8eae539bc0807d565ad0d86bda425efb3c7e995"
    c=p.client
    plan=p.cook("create",dict(effect=effect))
    version=plan['report'].get("planVersion",1)
    assert version in (1,2),version
    layout={403624:V2_STATE,403752:V2_CASTS}[plan['report']['budget']['stateBytes']] if version==2 else None
    expected_rows={t:(layout[t] if layout else state,ch) for t,(state,ch) in REFERENCE.items()}
    p.bind(plan)
    case=dict(ticks=120,calls=[dict(tick=1,method="play",args=dict(request=91,seed=3))])
    trial=c("plugin.run",id="vfx",case=case)["report"]
    # The public probe samples the first four hooks and its last hook.
    at91=c("plugin.run",id="vfx",case=dict(case,ticks=91))["report"]
    hooks={x["tick"]:x["postPhysics"] for x in trial["hooks"]+at91["hooks"]}
    for t in (91,120):
        assert hooks[t]["fuelLimit"]==4000000 and hooks[t]["fuel"]<2000000,hooks[t]
    assert (trial["stateDigest"],trial["channels"]["particles"]["digest"])==expected_rows[120]

    cfg=[dict(op="game.set",field="play.sdk",value={"version":1}),
         dict(op="script.set",id="game",source=STEP)]
    rev=c("scene.patch",ops=cfg,base=p.rev,requestKey=key())["revision"]
    run=c("run.start",revision=rev,seat=0,requestKey=key())["run"]
    rows=[]
    tick=0
    for end,expected in expected_rows.items():
        result=c("run.step",run=run,expectedTick=tick,ticks=end-tick,requestKey=key())
        tick=result["tick"]
        assert tick==end,result
        state=c("play.inspect",run=run)["extensions"]["vfx"]
        channel=state["channels"]["particles"]
        actual=(state["stateDigest"],channel["revision"])
        assert actual==expected,(tick,actual,expected)
        rows.append(dict(tick=end,live=channel["used"]//64,state=actual[0],particles=actual[1]))
    c("run.stop",run=run,expectedTick=tick,requestKey=key())
    return dict(source=source,release=p.release,samples=rows,postPhysics91=hooks[91],postPhysics120=hooks[120],
                fuelConsumed120=trial["fuel"],totalTicks=tick)


if __name__=="__main__":
    parser=ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("--engine",type=Path)
    parser.add_argument("--layout",type=Path,help="Trace directory from portal_layout_compatibility")
    args=parser.parse_args()
    if args.layout:
        verify_layout(args.layout.resolve())
    with tempfile.TemporaryDirectory(prefix="vfx-ir-",dir=ROOT/"target") as temp:
        report=qualify(Project(args.package,temp,args.engine))
        print(json.dumps(report))

