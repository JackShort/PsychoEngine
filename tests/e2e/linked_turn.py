"""Compare a sealed linked native game and browser game at identical input ticks.

    scripts/with-env python3 -B tests/e2e/linked_turn.py --roster --profile
    scripts/with-env python3 -B tests/e2e/linked_turn.py --city --threaded
    scripts/with-env python3 -B tests/e2e/linked_turn.py --moving --threaded --samples 600

The normal test builds both players in isolation. Use --players to reuse a
paired build created with tests/fixtures/linked-turn/binding.json. The city
is a synthetic 24,265-entity load, not a production-game performance gate.
"""
import json
from pathlib import Path
import subprocess
import hashlib
import argparse
import os
from linked_menu import ROOT, make_players, make_client, link_game
from author import await_build, workplace

FIXTURE = ROOT / 'tests/fixtures/linked-turn/binding.json'


def add_city(project, roster, foreground=2):
    # Synthetic rendering stress case. It intentionally does not represent
    # the combat behavior, terrain, or art of a particular production game.
    scene_file = project / 'scenes/main.scene.json'
    scene = json.loads(scene_file.read_text())
    entities = scene['entities']
    count = 24265 - len(entities) - roster - foreground
    colors = ["#78654b", "#867558", "#6d7761", "#616473", "#85584b"]
    for n in range(count):
        x, z = n % 154 - 77, n // 154 - 75
        # A clear central square keeps every animated recruit in view.
        if -4 < x < 4 and -4 < z < 4:
            z = 80 + z
        h = .4 + .16 * ((x*43 + z*7) % 18)
        at = [x*2.8, h*.5, z*2.8]
        entities.append(dict(id="house%d" % n, name="House", tags=[],
            components=dict(Transform=dict(translation=at, rotation=[0,0,0,1], scale=[1,1,1]),
                            Visual=dict(kind="box", color=colors[n % len(colors)], size=[1.3,h,1.4]))))
    scene_file.write_text(json.dumps(scene, separators=(",", ":")))


def check_thread_resolution(client, work, revision):
    # A threaded-only installation must refuse invalid explicit selections
    # before writing a sealed build. Restore the default selection afterward.
    drivers = Path(client.env["ENGINE_HOME"])/"target/client-threaded"
    mixed = work/"mixed-player"
    mixed.mkdir()
    (mixed/"player_bg.wasm").write_bytes((drivers/"player_bg.wasm").read_bytes())
    (mixed/"player.js").write_bytes((ROOT/"web/player.mjs").read_bytes())
    cases = [
        ("target/client-threaded", "invalid_request"),
        (str(work/"missing-player"), "missing_player"),
        (str(mixed), "invalid_player"),
    ]
    try:
        for directory, code in cases:
            client.env["PE_WEB_CLIENT"] = directory
            job = await_build(client, client("build.create", revision=revision,
                                             requestKey="reject-" + code))
            assert job["state"] == "failed" and job["error"]["code"] == code, job
    finally:
        client.env.pop("PE_WEB_CLIENT", None)
    print("Verified relative, missing and mixed worker clients are rejected")


def install(client, work, roster=False, city=False, threaded=False, moving=False):
    binding = link_game.Link(FIXTURE)
    link = binding.script()
    project = work / "compass"
    client("project.create", path=str(project), id=binding.game, template="blank", requestKey="compass")
    path = project/"game.json"
    game = json.loads(path.read_text())
    game["id"] = "compass"
    game["name"] = "Compass"
    game["play"]["controls"] = dict(move=False, look=True, lookDelta=True,
        actions=[dict(id="turn", key="KeyD")], lookPreview=dict(yawRad=.6, pitchRad=.9, maxPitchDeg=70))
    path.write_text(json.dumps(game))
    (project/"scripts/game.venom").write_text(link)
    if city:
        add_city(project, 1000 if roster else 0)
    opened = client("session.open", project=str(project), requestKey="open-compass")
    client.session = opened["session"]
    revision = client("scene.patch", base=opened["revision"], requestKey="props", ops=[
        dict(op="create", id="post", at=[-1,.8,0], components={
            "Visual": dict(kind="box", color="#ff7030", size=[.6,1.6,.6])}),
        dict(op="create", id="lamp", at=[1,.8,1], components={
            "Visual": dict(kind="box", color="#305cff", size=[.8,.8,.8])})
    ])["revision"]
    if threaded and not roster:
        check_thread_resolution(client, work, revision)
    if roster:
        from skinned_bend import bend
        (project/'assets').mkdir(exist_ok=True)
        bend(project/"assets/recruit.glb", height=.28, radius=.043, lift=.14,
             around=8, along=8, turn=.7)
        revision = client("asset.import", base=revision, id="recruit", path="assets/recruit.glb",
            author="Engine test", license="Original generated fixture", distribute=True,
            requestKey="recruit", settings=dict(visual=True, triangles=2000))["revision"]
        # Forty columns of animated, individually posed models. Their regular
        # spacing keeps every instance in front of the moving test camera.
        ops = [dict(op="create", id="unit%d" % i, at=[(i%40-19.5)*.144, .4, (i//40-12)*.145],
                    components={"Visual":dict(kind="model", asset="recruit", clip="bend")})
               for i in range(1000)]
        if moving:
            # Disjoint paths with every transform changing. Isolate the
            # cost of interpolation and publication from contact solving.
            for i, op in enumerate(ops):
                direction = 1 if i % 2 else -1
                op["components"].update(Driver={}, Body=dict(
                    kind="dynamic", shape=dict(type="sphere", radius=.04),
                    mask=0, terrain=False, gravityScale=0,
                    velocity=[direction*.03, 0, direction*.08]))
        revision = client("scene.patch", base=revision, ops=ops, requestKey="roster")["revision"]
    job = await_build(client,client("build.create",revision=revision,requestKey="build"))
    assert job["state"] == "succeeded", job
    build = job.get("result",job)["build"]
    client("build.verify",build=build)
    client("export.web",build=build,path="dist/web",requestKey="web")
    app = project/"dist/web"/("app-"+build)
    if roster:
        scene = json.loads((app/"world.json").read_text())["scene"]
        entities = scene["entities"]
        units = {row["id"]: row["components"].get("Visual", {}) for row in entities}
        for i in range(1000):
            recruit = units["unit%d" % i]
            assert recruit["asset"] == "recruit" and recruit["clip"] == "bend"
        if moving:
            assert sum("Body" in row["components"] for row in entities) == 1000
        if city:
            assert len(entities) == 24265, len(entities)
    native = client("export.native",build=build,path="dist/desktop",requestKey="desktop")
    assert not native.get("gameLibrary"), native
    assert not (app/"scripts/game.wasm").exists()
    assert not (app/"game.wasm").exists()
    assert (app/"orders.venom").read_text().strip().endswith(link.strip())
    binding.verify_player(app/"player_bg.wasm")
    files = json.loads((app/"manifest.json").read_text())["files"]
    for name in ("player.js", "player_bg.wasm", "runtime.mjs"):
        assert files[name]["sha256"] == hashlib.sha256((app/name).read_bytes()).hexdigest(), name
    return app, Path(native['executable'])


def native_route(game, work, name, request):
    folder = work/name
    folder.mkdir()
    route, report = folder/"route.json", folder/"report.json"
    route.write_text(json.dumps(request))
    missing = work/"no-tools"
    env = dict(HOME=str(work), USERPROFILE=str(work), ENGINE_HOME=str(missing),
               PATH=str(missing), VENOM_BIN=str(missing/"venom"), BLOOD_STD_STORE=str(missing))
    for key in ("SystemRoot","WINDIR","TEMP","TMPDIR","TMP"):
        if key in os.environ:
            env[key]=os.environ[key]
    subprocess.run([game,"--route",route,"--report",report,"--data",folder/"userdata"],
                   cwd=folder,env=env,check=True,timeout=120)
    result = json.loads(report.read_text())
    assert result["verdict"]=="pass" and result["restored"], result
    return result


def verify(app,game,work,roster=False,profile=False,samples=96):
    subprocess.run(["node",ROOT/"tests/e2e/linked-ticks.mjs",app],check=True,timeout=180)
    snapshot=work/"browser.json"
    subprocess.run(["node",ROOT/"tests/e2e/linked-turn.mjs",app,snapshot,
                    "1000" if roster else "0","profile" if profile else "",str(samples)],check=True,timeout=600)
    data=json.loads(snapshot.read_text())
    recording=json.loads(data["end"]["record"])
    compared={}
    for row in data["rows"]:
        tick=row["tick"]
        if tick not in compared:
            commands=[cmd for cmd in recording["inputs"] if cmd["tick"]<=tick]
            route=dict(seed=recording["seed"],seat=recording["seat"],commands=commands,ticks=tick)
            result=native_route(game,work,"step-"+str(tick),route)
            assert result["status"]["tick"]==tick
            assert result["recording"]["inputs"]==commands
            compared[tick]=result["status"]["digest"]
        assert compared[tick]==row["hud"]["digest"], (tick,compared[tick],row["hud"])
    replay=native_route(game,work,"replay",dict(seed=recording["seed"],seat=recording["seat"],recording=recording))
    assert replay["status"]["digest"]==recording["digest"]
    print(json.dumps(dict(verified=len(compared),ticks=sorted(compared),digest=recording["digest"])))


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine",type=Path,default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    p.add_argument("--players",type=Path)
    p.add_argument("--out",type=Path)
    p.add_argument("--roster",action="store_true",help="Draw 1,000 individually animated two-joint models.")
    p.add_argument("--city",action="store_true",help="Stress a synthetic town of 24,265 actors, including the animated roster.")
    p.add_argument("--threaded",action="store_true",help="Build and check the isolated WebAssembly tick worker.")
    p.add_argument("--profile",action="store_true",help="Record simulation, draw, GPU and worker timings at 960 × 540.")
    p.add_argument("--moving",action="store_true",help="Simulate 1,000 moving bodies in the animated city.")
    p.add_argument("--samples",type=int,default=96,help="Measured pictures per camera mode when profiling.")
    args=p.parse_args()
    if args.samples < 1:
        p.error("--samples must be positive")
    if args.moving:
        args.city=True
    if args.threaded:
        os.environ["PE_WEB_THREADS"] = "1"
    if args.city:
        args.roster=True
        args.profile=True
    with workplace(args.out,"linked-turn-") as work:
        players=args.players.resolve() if args.players else make_players(work/"players",FIXTURE)
        client=make_client(args.engine,players,work)
        if args.threaded:
            client.env.pop("PE_WEB_CLIENT", None)
            if args.roster:
                client.env["PE_WEB_CLIENT"] = str(players/"target/client-threaded")
        app,game=install(client,work,args.roster,args.city,args.threaded,args.moving)
        if args.threaded:
            assert (app/"player_bg.wasm").read_bytes() == (players/"target/client-threaded/player_bg.wasm").read_bytes()
        if args.city:
            subprocess.run(["node", ROOT/"tests/e2e/camera-query.mjs", app], check=True, timeout=180)
        verify(app,game,work,args.roster,args.profile,args.samples)


if __name__=="__main__":
    main()
