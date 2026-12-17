#!/usr/bin/env python3
"""Create a guest and ship a tiny game using only public SDK commands.

All writes are confined to a fresh temporary directory. No registry service,
source checkout, engine compiler, credentials or browser is required.
"""
import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from catalog import call, sha, verify_export


def write(path, obj):
    path.write_text(json.dumps(obj, indent=2) + "\n", encoding="utf-8")


def run(engine, folder):
    host = sha(engine)
    producer, consumer = folder / "producer", folder / "consumer"
    source, dist, game = folder / "add_three", folder / "releases", folder / "game"
    plugin = "add_three"
    allow = {plugin:["request.read"]}
    call(engine,producer,"plugin","create",id=plugin,template="integer-v1",
         path=str(source),requestKey="new-source")
    # A language-independent guest. The package manifest supplies the ABI.
    (source / "src/main.wat").write_text("""(module
  (import "psy_v1" "arg" (func $arg (param i32) (result i32)))
  (func (export "run") (param i32) (result i32)
    i32.const 0 call $arg i32.const 3 i32.add))
""",encoding="utf-8")
    metadata = json.loads((source / "plugin.json").read_text())
    metadata.update(title="Add three", description="Return the first signed input plus three.",
                    capabilities=["math.addThree"])
    write(source / "plugin.json",metadata)
    (source / "README.md").write_text("# Add three\n\nSigned 32-bit wrapping addition.\n",encoding="utf-8")
    write(source / "tests/cases.json",[
        {"name":"normal","case":{"args":[39]},"expect":{"value":42}},
        {"name":"wrap","case":{"args":[2147483647]},"expect":{"value":-2147483646}}
    ])
    example = """const reply = await call('plugin.run', {id:'add_three',args:[39]})
if (reply.report.result.value !== 42) throw new Error('unexpected sum')
return reply.report.result.value"""
    (source / "examples/use.psy").write_text(example + "\n",encoding="utf-8")
    verified = call(engine,producer,"plugin","test",path=str(source),allow=allow)
    staged = call(engine,producer,"plugin","publish",path=str(source),allow=allow,
                  output=str(dist),requestKey="publish")
    release = staged["release"]
    if staged["uploaded"] or release["sha256"] != sha(staged["archive"]):
        raise ValueError("local staging failed")

    # Install only from the staged artifacts in an independent service state.
    call(engine,consumer,"registry","add",id="tutorial",source=str(dist),
         sha256=staged["indexSha256"],requestKey="register")
    search = call(engine,consumer,"plugin","search",query="math.addThree")
    if search["total"] != 1:
        raise ValueError("expected one discoverable release")
    call(engine,consumer,"plugin","install",id=plugin,version=release["version"],
         allow=allow,sha256=release["sha256"],requestKey="make-available",**{"global":True})
    call(engine,consumer,"registry","remove",id="tutorial",expected=staged["indexSha256"],requestKey="detach")
    call(engine,consumer,"project.create",path=str(game),template="blank",requestKey="game")
    opened = call(engine,consumer,"session.open",project=str(game),branch="main",requestKey="author")
    session = opened["session"]
    applied = call(engine,consumer,"plugin","install",session=session,id=plugin,fromGlobal=True,
                   base=opened["revision"],allow=allow,requestKey="use")
    # Only run the known example we just wrote. Do not execute arbitrary downloaded text.
    preview = call(engine,consumer,"script.run",session=session,source=example,requestKey="preview")
    rules = """return {step(f) {
  if (f.tick === 1) return {plugins:{sum:{plugin:"add_three",args:[39]}}}
  if (f.tick === 2) return {state:{score:f.plugins.sum.value}}
  return {}
}}"""
    edit = call(engine,consumer,"scene.patch",session=session,base=applied["revision"],
                ops=[{"op":"script.set","id":"game","source":rules}],requestKey="mechanic")
    rev = edit["revision"]
    started = call(engine,consumer,"run.start",session=session,revision=rev,requestKey="start")
    step = call(engine,consumer,"run.step",session=session,run=started["run"],expectedTick=0,
                ticks=4,requestKey="advance")
    result = call(engine,consumer,"play.inspect",session=session,run=started["run"])["state"]
    if preview["result"] != 42 or result != {"score":42}:
        raise ValueError("incorrect guest result")
    web = verify_export(engine,consumer,game,session,rev,plugin,allow,step["digest"])
    if sha(engine) != host:
        raise ValueError("SDK executable changed")
    return {"launcherSha256":host,"archiveSha256":release["sha256"],"uploaded":False,
            "tests":verified["tests"],"pin":applied["details"]["lock"][plugin],
            "authoringResult":preview["result"],"gameplayState":result,"web":web}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,required=True)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="plugin-quickstart-") as directory:
        print(json.dumps(run(args.engine.resolve(),Path(directory)), indent=2))
