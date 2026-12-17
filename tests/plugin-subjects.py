"""Verify plugin participation alongside autonomous controller and walking inputs."""
import base64
import json
import subprocess
from engine_fixture import ROOT,fixture


def guest(p):
    contract=p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    (p.temp/"sdk").mkdir()
    for path in ("mod.rs","types.rs"):
        (p.temp/"sdk"/path).write_text(contract["files"][path])
    (p.temp/"probe.rs").write_bytes((ROOT/"tests/fixtures/subjects.rs").read_bytes())
    subprocess.run(["rustc","--edition","2024","--target","wasm32-unknown-unknown","--crate-type=cdylib",
                    "-C","opt-level=s","-C","link-arg=-zstack-size=65536","-C","panic=abort",
                    "-C","strip=symbols","probe.rs","-o","probe.wasm"],cwd=p.temp,check=True)
    grants=["components.read","components.write","transform.read","time.tick","channel.write"]
    fields=dict(prior=dict(type="vec3"),now=dict(type="vec3"),tick=dict(type="u32"),stop=dict(type="u32"))
    sim=dict(systems=["prePhysics","postPhysics"],components=dict(Track=dict(fields=fields)),
             channels=dict(count=dict(maxBytes=8)))
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
          limits=dict(memoryPages=4,fuel=1500000,hostCalls=4096,outputs=1024),
          capabilities=grants,imports=["psy_v2."+x for x in ["members","set","get","pose","frame","publish"]],
          simulation=sim)
    return dict(id="observe",manifest=manifest,wasm=base64.b64encode((p.temp/"probe.wasm").read_bytes()).decode(),grants=grants)


def make_walking(p):
    ops=[dict(op="game.set",field="play",value=None),
         dict(op="script.set",id="game",source='return {orders: batch => batch.map(c => ({id:c.id, result:"accept"}))}'),
         dict(op="create",id="floor",components=dict(Walkable=dict(size=[24,24]))),
         dict(op="create",id="finish",at=[8,0,0],components=dict(Goal={})),
         dict(op="create",id="traveler",components=dict(Player=dict(goal="finish")))]
    p.call("scene.patch",base=p.call("session.attach")["revision"],ops=ops,requestKey="walk")
def trial(p,walk):
    if walk:
        make_walking(p)
    before=p.call("project.inspect")
    head=p.call("session.attach")["revision"]
    subjects=p.mcp("plugin.subjects",type="controller",limit=100)["rows"]
    ids=[r["entity"] for r in subjects]
    assert len(set(ids))==len(ids)==(1 if walk else 24),ids
    assert p.call("plugin.inspect")["mode"]=="available"
    package=guest(p)
    installed=p.call("plugin.install",base=head,requestKey="install",**package)["revision"]
    def commit(records, key, base=installed, fail=None):
        args=dict(base=base,id="observe",bindings=records,requestKey=key)
        if fail:
            p.call("plugin.bind",reject=fail,**args)
            assert p.call("session.attach")["revision"]==base
            return
        return p.mcp("plugin.bind",**args)["revision"]
    commit({ids[0]:{"Track":{}},"missing":{"Track":{}}},"bad",installed,"unknown subject")
    commit({ids[0]:{"Unregistered":{}}},"bad-components",fail="unknown component")
    rev=commit({k:{"Track":{}} for k in ids},"bind")
    source='return (await call("plugin.subjects",{plugin:"observe",limit:100})).rows.map(row=>row.entity)'
    assert p.call("script.run",source=source,requestKey="verify")["result"]==ids
    assert p.call("plugin.inspect")["mode"]=="passive"
    def start(base,key):
        run=p.call("run.start",revision=base,seat=0,requestKey="start-"+key)["run"]
        cmd=dict(id="go",tick=1,action="move",seat=0,groups=[] if walk else [0],
                 point=[600,0] if walk else [0,0])
        p.call("run.input",run=run,expectedTick=0,command=cmd,requestKey="input-"+key)
        return run
    def advance(run,a,b,key):
        return p.call("run.step",run=run,expectedTick=a,ticks=b-a,requestKey=key)
    def actors(run):
        result=p.call("play.actors",run=run,limit=100)
        rows={r["id"]:r for r in result["rows"] if r.get("subject")}
        assert set(rows)==set(ids),list(rows)
        return rows
    run=start(rev,"primary")
    initial=actors(run)
    saved=p.call("run.snapshot",run=run,expectedTick=0,requestKey="save")["snapshot"]
    advance(run,0,1,"first")
    one=actors(run)
    for k,r in one.items():
        track=r["extensions"]["observe"]["Track"]
        assert track["tick"]==1 and track["prior"]==initial[k]["translation"],(initial[k],r)
        assert track["now"]==r["translation"],r
    finish=advance(run,1,61,"last")
    last=actors(run)
    moved=sum(r["translation"]!=initial[k]["translation"] for k,r in last.items())
    assert moved>0,(initial[ids[0]],last[ids[0]])
    status=p.call("play.inspect",run=run)
    count=status["extensions"]["observe"]["channels"]["count"]
    assert count["used"]==8 and count["tick"]==61 and status["host"]=="passive",status
    p.call("run.restore",run=run,snapshot=saved,expectedTick=61,requestKey="restore")
    assert advance(run,0,61,"again")["digest"]==finish["digest"]
    assert actors(run)==last
    proof=dict(subjects=len(ids),moved=moved,digest=finish["digest"],channel=count,
               restored=True,previousPose=True,installation=rev)
    if p.client:
        p.export(rev)
        proof.update(build=p.build,ledger=p.compare(run))
    failing=commit({ids[-1]:{"Track":{"stop":3}}},"trap",rev)
    fail=start(failing,"error")
    digest=advance(fail,0,2,"before-error")["digest"]
    stable=actors(fail)
    aborted=advance(fail,2,3,"error")
    assert aborted["tick"]==2 and "status 27" in aborted["failure"]["message"],aborted
    assert p.call("run.inspect",run=fail)["digest"]==digest and actors(fail)==stable
    proof.update(rolledBack=True)
    cleared=commit({ids[-1]:None},"clear",failing)
    assert len(p.mcp("plugin.subjects",plugin="observe",limit=100)["rows"])==len(ids)-1
    p.call("plugin.remove",base=cleared,id="observe",requestKey="remove")
    assert p.call("plugin.inspect")["mode"]=="available"
    after=p.call("project.inspect")
    assert before["tree"]==after["tree"],(before["tree"],after["tree"])
    proof.update(originalTree=True)
    return proof


if __name__=="__main__":
    with fixture("controller","duel") as (project,_):
        duel=trial(project,False)
    with fixture("journey","blank") as (project,_):
        journey=trial(project,True)
    print(json.dumps(dict(duel=duel,journey=journey),indent=2))
