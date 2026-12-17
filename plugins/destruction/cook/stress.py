"""Boundary fixtures for editable assembly tools. Generated entirely in memory."""
from pathlib import Path
import itertools
from comparison import run, TOOLS
import sys

sys.path.insert(0, str(TOOLS / "cookguest"))
from verify import release, cook, hashes, artifact, gb, assemble


def line(count=32, name="row", free=False):
    p = [dict(id=f"slab{i:02}", centre=[i * .25, 1, 0], size=[.25, .5, .5]) for i in range(count)]
    return dict(id=name, version=1, material="brick", free=free,
                pieces=p, anchors=[] if free else [p[0]["id"]])


def dense():
    doc = line()
    members = [p["id"] for p in doc["pieces"]]
    pairs = list(itertools.combinations(members, 2))
    doc.update(automatic=False, joins=[
        dict(id=f"j{i:02}", first=a, second=b, area=.025, centre=[1, 1, 0], normal=[1, 0, 0])
        for i, (a, b) in enumerate(pairs[:96])])
    return doc


def run_case(p, lock, label, doc):
    call = cook(p, "destruction", lock, "compile", dict(source=doc), "stress-" + label)
    expected = run("compile", source=doc)
    assert hashes(call) == expected["hashes"], label
    proof = artifact(p, call, "probe")
    out = p.call("plugin.run", id="destruction", case=proof)["report"]
    assert out["tick"] == 1
    assert out["methods"][0]["result"]["revision"] == call["report"]["revision"]
    return dict(label=label, parts=call["report"]["parts"], slots=call["report"]["slots"],
                joins=call["report"]["joins"], cost=call["cost"], matched=True)


if __name__ == "__main__":
    with gb.sandbox() as p:
        assemble.install(p, ["destruction"])
        lock = release(p, "destruction")
        results = []
        for label, doc in [("beam", line()), ("drift", line(free=True)),
                           ("dense", dense()), ("name", line(name="z" * 56))]:
            result = run_case(p, lock, label, doc)
            print(result, flush=True)
            results.append(result)
        if len(sys.argv) > 1:
            gb.write(Path(sys.argv[1]), dict(release=lock, cases=results))
