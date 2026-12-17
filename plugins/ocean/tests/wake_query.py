"""Measure fixed-rate sensor wake and full-history query costs on an installed guest."""
import json
import math
from hydro_proof import project, craft, CALM, conditions


def trial(p, hulls=1, depth=12., speed=8., gap=0., target=12., z=0., storm=False, wake=True):
    ships = [craft("ship"+str(i), z=(i-(hulls-1)*.5)*gap, y=depth-12,
                   kind="kinematic", velocity=[speed,0,0]) for i in range(hulls)]
    def request(tick, name, **args):
        return dict(tick=tick, method=name, args=args)
    probes = [2,12,48,60,120,180,192,193,194,196,204]
    calls = [request(1,"configure",**dict(CALM,sources=511 if wake else 507))]
    if storm:
        # Fill the pressure records before adding both swells and the wind
        # spectrum. The isolated plugin.run witness has its own fuel cap.
        calls.append(request(188,"configure",**conditions(current=[0,0])))
    else:
        calls.append(request(194,"sources",enabled=0))
        probes.extend([218,240,300,360,390,420])
    for tick in probes:
        x = speed * min(tick,192)/60. - target
        calls.append(request(tick,"sample",point=[x,0,z]))
    case = dict(ticks=max(probes),entities=ships,terrain=dict(form="flat",
                elevation=-depth,water="dry"),seed=11,calls=sorted(calls,key=lambda c:c["tick"]))
    report = p.call("plugin.run",id="ocean",case=case)["report"]
    samples = [dict(tick=q["tick"],fuel=q["cost"]["fuel"],height=q["result"]["height"],
                    speed=q["result"]["velocity"][1])
               for q in report["methods"] if q["method"]=="sample"]
    peak = max(q["fuel"] for q in samples)
    hooks = {k:max(h[k]["fuel"] for h in report["hooks"]) for k in ("prePhysics","postPhysics")}
    assert peak < 62500 and hooks["postPhysics"] < 20000
    assert all(math.isfinite(q["height"]+q["speed"]) for q in samples)
    return dict(hulls=hulls, gap=gap, depth=depth, speed=speed, storm=storm, target=target,
                z=z, enabled=wake, hooks=hooks, peak=peak, samples=samples)


def verify(p):
    off = trial(p, wake=False)
    active = trial(p)
    assert max(abs(q["height"])+abs(q["speed"]) for q in off["samples"]) < 1.e-5
    samples = {q["tick"]:q for q in active["samples"]}
    assert samples[192]["height"] < -.1
    assert abs(samples[218]["height"]) > .02
    assert abs(samples[420]["height"])+abs(samples[420]["speed"]) < 1.e-5
    assert active == trial(p)
    # The coincident kinematic case tests the declared resource envelope.
    # Separated craft exercise ordinary multi-vessel use.
    costs = [trial(p,4,12.,3.,6.,storm=True),trial(p,4,12.,1.,0.,storm=True),
             trial(p,4,4.75,1.,0.,storm=True),trial(p,4,4.75,1.,0.,0.,3.4,storm=True)]
    return dict(active=active,disabled=off,stress=costs)


if __name__ == "__main__":
    with project() as p:
        print(json.dumps(verify(p),sort_keys=True))
