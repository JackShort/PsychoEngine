"""Pin arbitrary model inputs through CLI, MCP and Psychoscript, then remove the parents."""
import json
from engine_fixture import fixture


def trial(p):
    rev = p.call("session.attach")["revision"]
    # Byte-identical inputs may carry different credits and permissions.
    parents = []
    for name in ["blue", "green", "red"]:
        prepared = p.call("models.prepare", base=rev, requestKey=name, id=name,
                          geometry={"kind":"box"}, author=name.title(), license="test-" + name,
                          distribute=name != "red")
        rev = prepared["revision"]
        observed = p.mcp("models.mesh", revision=rev, id=name, limit=1)
        assert observed["digest"] == prepared["details"]["digest"]
        parents.append({"id":name,"digest":observed["digest"]})

    draft = dict(base=rev, id="piece", author="Baker", license="test-baker", distribute=True,
                 geometry={"kind":"sphere"})
    for number, (invalid, reason) in enumerate([
        ([dict(parents[0],digest="0"*64)], "digest mismatch"),
        ([parents[0]]*2, "duplicate derivedFrom"),
        ([dict(parents[2],distribute=True)], "exactly id and digest"),
        ([dict(parents[0],id="missing")], "unknown asset")
    ]):
        p.call("models.prepare", reject=reason, **draft, derivedFrom=invalid, requestKey=f"bad{number}")
        assert p.call("session.attach")["revision"] == rev
    prepared = p.mcp("models.prepare", **draft, derivedFrom=parents[:2], requestKey="piece")
    rev = prepared["revision"]
    result = prepared["details"]
    assert result["distribute"] and len(result["inputs"]) == 3
    script = """
        const a=await call("models.prepare",{...ctx.input,base:ctx.revision,requestKey:"form"})
        const trace=await call("dependencies.walk",{revision:a.revision,id:"asset:child",direction:"inputs",kind:"asset"})
        return {revision:a.revision,details:a.details,dependencies:trace.rows.map(o=>o.id).sort()}
    """
    request = dict(requestKey="derived",source=script,input=dict(
        id="child",geometry={"kind":"capsule"},author="Workshop",license="test-workshop",
        distribute=True,derivedFrom=[dict(id="piece",digest=result["digest"]), parents[2]]))
    report = p.call("script.run", **request)
    assert p.call("script.run", **request) == report
    authored = report["result"]
    rev = authored["revision"]
    assert not authored["details"]["distribute"]
    assert authored["dependencies"] == ["asset:blue","asset:green","asset:piece","asset:red"],authored["dependencies"]
    ops = [dict(op="asset.remove",id=key) for key in ("blue","green","red","piece")]
    ops.append(dict(op="create",id="fragment",at=[0,1,0],
                    components={"Visual":{"kind":"model","asset":"child"}}))
    rev = p.call("scene.patch",base=rev,ops=ops,requestKey="trim")["revision"]
    asset = p.mcp("asset.inspect",id="child",verify=True,revision=rev)["asset"]
    assert not asset["distribute"] and asset["digest"] == authored["details"]["digest"]
    archived = p.call("dependencies.walk",id="asset:child",direction="inputs",revision=rev,kind="source")["rows"]
    hashes = {v["digest"] for v in archived if v.get("archived")}
    assert {result["digest"],parents[2]["digest"]} <= hashes,archived
    if p.client:
        p.call("build.create",revision=rev,requestKey="ship",reject="lacks permission to distribute")
    names = sorted(v["author"] for v in asset["settings"]["localCredits"])
    assert names == ["Baker","Blue","Green","Red","Workshop"], names
    return dict(revision=rev,asset=asset["digest"],archived=sorted(hashes),
                authors=names,dependencies=authored["dependencies"],distribution=False)


if __name__=="__main__":
    with fixture("derived") as (p,_):
        print(json.dumps(trial(p),indent=2))
