"""Real orthographic draw, camera follow, atlas and world picking on the shipped players."""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import subprocess

from ui_trial import Client, ROOT, preset, workplace
from author import await_build
from output_switch import png


def project(client, work):
    path = work / "game"
    client("project.create", path=str(path), template="blank", requestKey="plane")
    opened = client("session.open", project=str(path), requestKey="session")
    client.session = opened["session"]
    source = preset(client, path, "plane")
    # Make successful world picking observable to both accessibility bridges.
    source["jsx"] = source["jsx"].replace(
        'if(e.action==="aim"&&e.detail.world)send({kind:"mark",position:e.detail.world})',
        '''if(e.action==="aim"&&e.detail.world){
          const p=e.detail.world
          s.picked=p[0]>1.95&&p[0]<2.05&&p[1]>.95&&p[1]<1.05
          send({kind:"mark",position:p})
        }''').replace('<panel class="score">', '''{u.state.picked&&<text id="picked">Center marked</text>}<panel class="score">''')
    positions = {"marker": [2, 1, 0], "pole": [4, 1, 0], "swatch": [4, -1, 0],
                 "missing": [125, 0, 0], "disabled": [-100, 0, 0]}
    ops = [dict(op="create", id=name, components=dict(Transform=dict(translation=translation)))
           for name, translation in positions.items()]
    ops.append(dict(op="game.set", field="play", value=dict(state=dict(hits=0,offset=0),
                    controls=dict(move=False,look=False))))
    first = client("session.attach")["revision"]
    base = client("scene.patch", base=first, ops=ops, requestKey="place")["revision"]
    rev = client("ui.set", base=base, source=source, requestKey="ui")["revision"]
    trial = client("ui.test", viewport=dict(size=[640,360]), model=dict(phase="playing"),
                   inputs=[dict(type="pointerdown", x=320, y=180), dict(type="pointerup", x=320, y=180)])
    assert trial["snapshot"]["state"]["picked"], trial["snapshot"]["state"]
    (work / "reference.json").write_text(json.dumps(trial, indent=2))
    job = await_build(client, client("build.create", revision=rev, requestKey="build"))
    assert job["state"] == "succeeded", job
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    return path / "dist/web"


def native(player, content, folder):
    script = folder / "script.json"
    script.write_text(json.dumps([
        {"wait": {"phase":"menu", "node":"begin"}}, {"press":"begin"},
        {"wait": {"phase":"playing", "node":"field", "frames":12}},
        {"inspect":"game.json", "capture":"game.png"},
        {"click":[320,180]}, {"wait":{"node":"picked", "frames":8}},
        {"inspect":"picked.json", "capture":"picked.png"}, {"exit":True},
    ]))
    run = subprocess.run([player.resolve(), content, "--size", "640x360", "--audio", "null",
                          "--data", folder/"data", "--script", script], cwd=folder, text=True,
                         timeout=180, capture_output=True)
    assert not run.returncode, (run.returncode, run.stderr[-1200:], run.stdout[-400:])


def verify(folder):
    snapshots = ("game", "picked")
    if folder.name == "browser":
        snapshots += ("expanded", "restored")
    for name in snapshots:
        w, h = (800, 450) if name == "expanded" else (640, 360)
        report = json.loads((folder/f"{name}.json").read_text())
        assert report["phase"]=="playing" and not report.get("errors"), report.get("errors")
        if name!="game":
            assert any(n["id"]=="picked" for n in report["ui"]["semantics"])
        gfx = report["metrics"]["graphics"]
        assert gfx["renderer"]=="planar", gfx
        plane = gfx["plane"]
        assert plane["projection"]=="orthographic" and plane["logicalPixelsPerUnit"]==h/12, plane
        # At height 450 the camera origin is snapped to pixel 263.
        center_y = (263-225)/37.5 if h==450 else 1
        assert plane["center"][0]==2 and abs(plane["center"][1]-center_y)<1e-6
        assert plane["visible"]==3 and plane["tiles"]==22, plane
        assert [r["id"] for r in plane["sprites"]]==["swatch","pole","marker"], plane
        marker = [400.5,225.5] if w==800 else [320,180]
        assert plane["sprites"][-1]["at"]==marker and plane["culled"]==2
        if folder.name == "browser":
            canvas = report["captureCanvas"][0]
            assert (canvas["width"],canvas["height"]) == (w,h), canvas
            assert gfx["interface"]["pass"] == "sprites and interface" and gfx["interface"].get("draw", gfx["interface"])["dropCount"] == 0
        width, height, stride, rows = png(folder/f"{name}.png")
        # Independent raster evidence: the gold animated marker, teal pole
        # and orange swatch at their authored world-space addresses.
        def pixels(cx, cy, half, rgb):
            count = 0
            for y in range(round((cy-half)*height/360),round((cy+half)*height/360)):
                for x in range(round((cx-half)*width/640),round((cx+half)*width/640)):
                    sample = rows[y][stride*x:stride*x+3]
                    if max(abs(a-b) for a,b in zip(sample,rgb)) <= 6:
                        count += 1
            return count*640*360/(width*height)
        gold=pixels(320,180,30,(245,213,138))
        teal=pixels(380,180,15,(35,100,108))
        orange=pixels(393,245,10,(218,119,67))
        print(folder.name, name, (width,height), "gold/teal/orange", gold,teal,orange, flush=True)
        # The two animation cells contain a tall and a short diamond.
        # A compositor frame can advance between inspect and screenshot.
        tall = pixels(320,160,4,(245,213,138)) > 12
        assert (1110 < gold < 1460) if tall else (515 < gold < 750)
        assert pixels(320,180,4,(16,24,39)) > 40
        assert 410 < teal < 490 and 335 < orange < 401


def main():
    parser=ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=ROOT/"target/release"/("engine.exe" if os.name=="nt" else "engine"))
    parser.add_argument("--player",type=Path,default=Path(os.getenv("DESKTOP_PLAYER",ROOT/"target/native"/
                                                       ("psychoengine-player.exe" if os.name=="nt" else "psychoengine-player"))))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--backend", choices=("browser","native","both"),default="both")
    args=parser.parse_args()
    with workplace(args.out,"planar-") as work:
        client=Client(args.engine.resolve(),work/"state")
        client.env["ENGINE_RESIDENT"]="0"
        content=project(client,work)
        if args.backend!="native":
            folder=work/"browser"
            folder.mkdir()
            subprocess.run(["node",Path(__file__).with_name("planar-render.mjs"),content,folder],
                           check=True, timeout=180)
            verify(folder)
        if args.backend!="browser":
            folder=work/"native"
            folder.mkdir()
            native(args.player,content,folder)
            verify(folder)


if __name__=="__main__":
    main()
