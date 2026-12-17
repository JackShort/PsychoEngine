"""Build, measure and bake an isolated stereo loop with project lineage."""
from agent import *

def check(p):
    raw = tone(rich=True)
    src = p.add("take",raw)
    args = read(PLUGIN / "examples/loop.json")
    result = p.cook("edit", args, [src])
    print(result["cost"], flush=True)
    report = result["report"]
    assert report["sources"]["take"]["sha256"] == src["sha256"]
    assert report["after"]["frames"] == 39360 and report["difference"]["frames"] == -3840
    assert report["after"]["loops"][0]["start"] == 0
    for name, ext in (("before","wav"),("result","wav"),("waveform","png"),("spectrogram","png")):
        data = artifact(p.call, result["files"][name])
        (p.out / (name + "." + ext)).write_bytes(data)
    save(p.out/"report.json", report)
    assert (p.root / "assets/take.wav").read_bytes() == raw
    doc = p.apply("circle", result)
    again = p.cook("edit", {}, [src, dict(id="recipe", document="circle", sha256=doc["digest"])])
    assert again["report"] == report
    p.bake("alternate", again)
    print("done", p.rev)

if __name__ == "__main__":
    check(Project(sys.argv[1], binary=sys.argv[2] if len(sys.argv)>2 else None))

