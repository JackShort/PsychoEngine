import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from authoring.workshop import Workshop, digest, save
from authoring.population import Population, required, explain
from build import guestbuild

SDK = Path(os.environ["ENGINE_HOME"])
SCENE = (SDK / "examples/programs/lib/scene.psy").read_text()
GAME = (ROOT / "examples/landscapes.game.psy").read_text()
LAND = (ROOT / "examples/landscapes.psy").read_text()


def init(folder, habitat, road=None):
    folder.mkdir(parents=True)
    ws = Workshop(guestbuild.Project(folder, habitat), folder)
    params = dict(habitat=habitat, road=road, gameplay=GAME)
    ws.base = ws.run(LAND, params, "terrain", lib=SCENE)["revision"]
    return ws


def assets(ws, cfg, *, moving=True):
    ws.materials()
    models = {}
    for name in required(cfg):
        motion = moving and name not in ("log", "stump", "litter", "stag")
        model = ws.generate(name, age=.89, variant=0, detail=.41, motion=motion)
        models[name] = model
        print(name, model["stats"]["triangles"], "tris", flush=True)
    save(ws.folder/"cook.json", ws.stats())
    return Population(ws, models)


def render(ws, label):
    p = ws.client
    root = p.export(ws.base, label)
    result = p.call("route.play",build=p.build,route="view",runner="native",requestKey="native/"+label)
    if result["verdict"]!="pass":
        raise AssertionError(str(result)[:900])
    return dict(tag=label,revision=ws.base,build=p.build,export=str(root))
