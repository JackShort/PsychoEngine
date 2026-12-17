"""Stage public demonstrations and validate seekable cached deformation."""
import json
import subprocess
from numerics import ROOT, guestbuild, actor, method, probe, prepare, sheet, sail

from records import compact

YARD = ROOT/"examples/yard"


def formation(home, independent=False, n=2, standards=True, garments=True):
    """Describe the same procession with optional cost isolation controls."""
    asset = prepare(sheet(n,n,1.8,1.97),material=dict(preset="linen"),
                    attachments=[dict(id="rail",group="rail")],
                    fabric=dict(width=1.8,height=1.97,motif=2,kind=2,
                        trim=[.91,.64,.21],climate=[0,0,0],terrain=False),
                    solver=dict(iterations=1,substeps=1))
    source = (home/"examples/programs/lib/scene.psy").read_text()+"\n"+(YARD/"procession.psy").read_text()
    data = dict(standard=compact(asset["records"]),independent=independent,
                standards=standards,garments=garments,gameplay=(YARD/"procession-game.psy").read_text())
    return source,data


def muster(folder,home,allow,expected,independent=False):
    directory = folder/("independent" if independent else "procession")
    directory.mkdir()
    p = guestbuild.Project(directory)
    p.call("plugin.package.install",base=p.base,path=str(ROOT),allow=allow,requestKey="install")
    assert p.call("plugin.package.list")["lock"]["cloth"]["sha256"] == expected
    source,data = formation(home,independent)
    rev = p.call("script.run",source=source,input=data,requestKey="stage")["result"]["revision"]
    run = p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    check = p.call("run.step",run=run,ticks=15,expectedTick=0,requestKey="step")
    assert check["tick"]==15 and not check.get("error")
    channels = p.call("play.inspect",run=run)["extensions"]["cloth"]["channels"]
    assert channels["garments"]["used"]==28800 and channels["deformation"]["used"]==88064
    p.export(rev)
    data = dict(build=p.build,revision=rev,dist=str(p.dist),channels=channels,independent=independent)
    guestbuild.write(folder/("independent.json" if independent else "muster.json"),data)
    print("Procession",p.build,flush=True)
    return data


def cache(p):
    subprocess.run(["node",str(ROOT/"examples/cache.mjs"),str(p.temp)],check=True)
    summary = json.loads((p.temp/"cache-proof.json").read_text())
    asset = json.loads((p.temp/"patterns.json").read_text())["sail"]
    records = asset["records"]
    records["Surface"]["authority"] = False
    for sample in json.loads((p.temp/"samples.json").read_text()):
        records["Playback"] = sample
        r = probe(p,[actor(asset)],2,[method(2,"budget"),method(2)])
        b, hidden = r["observed"]
        assert b["ready"] and b["quality"]==2 and b["substeps"]==0 and b["iterations"]==0
        assert not b["authority"] and not hidden["ready"]
        assert r["channels"]["deformation"]["used"]==22016
    records["Playback"]["binding"] ^= 1
    invalid = p.call("plugin.run",id="cloth",case=dict(ticks=1,entities=[actor(asset)]),reject="status 57")
    summary["rejectStale"] = invalid["message"]
    print("Cache",summary["frames"],flush=True)
    return summary
