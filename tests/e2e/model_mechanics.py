"""Modeler mechanisms in the real simulator, including generated game scripts."""
import argparse
import json
import math
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace  # noqa: E402


JACK = """pub fn model() needs { Recipe } {
    part("base", box(0.4, 0.2, 0.4).shift([0.0, 0.1, 0.0]))
    part("turn", cylinder(0.06, 0.42).shift([0.0, 0.55, 0.0]), parent: "base",
         joint: screw(UP, point([0.0, 0.55, 0.0]), 0.1, limits: [-720.0, 720.0],
                      physics: [setting("maxTorque", 100.0f64)]))
    finish(FinishMore { atlas: 256u32 })
}"""

# The four independent spin joints precede their implicit carrier.
CART = """pub fn model() needs { Recipe } {
    let centers = [[-0.5f64, 0.2, -0.8], [0.5, 0.2, -0.8], [-0.5, 0.2, 0.8], [0.5, 0.2, 0.8]]
    for i in 0..4u64 {
        part("wheel_$i", cylinder(0.2, 0.1, axis: .X).shift(centers[i]), joint: spin(RIGHT))
    }
    part("body", box(0.8, 0.3, 2.0).shift([0.0, 0.45, 0.0]))
    finish(FinishMore { atlas: 256u32 })
}"""


PRESS = """pub fn model() needs { Recipe } {
    let block = part("holder", box(0.2, 0.2, 0.2).shift([0.0, 1.0, 0.0]))
    let head = part("left", box(0.1, 0.1, 0.1).shift([0.0, 1.5, 0.0]), parent: "holder",
                    joint: slider(RIGHT, limits: [-1.0, 1.0],
                                  physics: [setting("motorSpeed", 0.1f64), setting("maxForce", 200.0f64)]))
    part("right", box(0.1, 0.1, 0.1).shift([0.0, 0.5, 0.0]), parent: "holder",
         joint: slider(RIGHT, follows: "left", times: -0.5))
    part("rod", cylinder(0.01, 0.45), reach: reach(block.at("center"), head.at("center")))
    finish(FinishMore { atlas: 256u32 })
}"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--only", choices=("jack", "cart", "press"))
    args = parser.parse_args()
    with workplace(args.out, "model-mechanics-") as out:
        for name, source in (("jack", JACK), ("cart", CART), ("press", PRESS)):
            if args.only and name != args.only:
                continue
            folder = out / name
            client = Client(args.engine.resolve(), out / f"{name}-state")
            client("project.create", template="blank", id=name, path=str(folder), requestKey="create")
            client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]

            def head():
                return client("session.attach")["revision"]

            def build(key, **kwargs):
                result = client("model.build", id=name, base=head(), views=[], quality="draft", requestKey=key, **kwargs)
                (out / f"{key}.json").write_text(json.dumps(result, indent=2))
                return result["placed"]

            def patch(key, *ops):
                client("scene.patch", base=head(), ops=list(ops), requestKey=key)

            def rows():
                scene = json.loads((folder / "scenes/main.scene.json").read_text())
                return {e["id"]: e for e in scene["entities"]}

            def play(key, ticks, **keys):
                run = client("run.start", revision=head(), seat=0, requestKey=key)["run"]
                if keys:
                    client("run.input", run=run, expectedTick=0, requestKey=f"{key}-go",
                           command=dict(id="go", action="input", input=keys))
                result = client("run.step", run=run, expectedTick=0, ticks=ticks, requestKey=f"{key}-step")
                assert result["tick"] == ticks and not result.get("error"), result
                state = client("play.inspect", run=run)
                actors = client("play.actors", run=run, fields=["translation", "rotation"])["rows"]
                (out / f"{key}.json").write_text(json.dumps(dict(state=state, actors=actors), indent=2))
                return state, {e["id"]: e for e in actors}

            if name == "jack":
                made = build("screw", source=source, place={})
                assert made["joints"] == 2 and "turn_screws" in made["script"], made
                screw = made["script"].replace('// speeds.insert("jack.turn"', 'speeds.insert("jack.turn"')
                assert screw != made["script"]
                patch("link", dict(op="script.set", id="game", source=screw))
                state, actors = play("turn", 120)
                read, = state["state"]["screws"]
                assert abs(read["turned"] - 5.95) < 0.02 and read["rate"] == 3.0, read
                height = actors["jack.turn.slide"]["translation"][1]
                assert abs(height - 0.55 - 0.1 * 6.0 / math.tau) < 0.003, actors
                print("linked screw crossed half a turn and advanced", height - 0.55, flush=True)
            elif name == "press":
                made = build("links", source=source, place={})
                assert made["joints"] == 2
                scene = rows()
                rod = scene["press.rod"]
                assert rod["parent"] == "press" and "Body" not in rod["components"]
                bindings = scene["press"]["components"]["Driver"]["bindings"]
                assert set(bindings) == {"linkage", "reach"}
                assert bindings["linkage"]["params"]["rows"][0]["times"] == -0.5
                assert bindings["reach"]["controls"] == ["press.rod"]
                state, actors = play("extend", 120)
                left, right = [actors["press." + k]["translation"][0] for k in ("left", "right")]
                assert abs(left - 0.2) < 0.002 and abs(right + 0.5 * left) < 0.002, actors
                expected = -math.sin(math.atan2(left, 0.5) * 0.5)
                assert abs(actors["press.rod"]["rotation"][2] - expected) < 0.002
                print("motor, signed follower ratio and moving rod orientation passed", flush=True)
            else:
                made = build("wheels", source=source, place={"drive": True})
                assert made["joints"] == 0 and made["drives"]["camera"], made
                assert made["drives"]["keys"] == dict(drive="moveY", steer="moveX", brake="Space")
                scene = rows()
                cart = scene["cart"]["components"]
                assert 370 < cart["Body"]["mass"] < 372
                assert cart["PluginData"]["vehicles.Ground"]["axle"][:4] == [1, 1, 2, 2]
                vehicle = cart["PluginData"]["vehicles.Vehicle"]
                assert vehicle["count"] == 4
                assert all(abs(m[1] - 0.355306) < 1e-5 for m in vehicle["mounts"][:4])
                for i in range(4):
                    wheel = scene[f"cart.wheel_{i}"]
                    assert wheel["parent"] == "cart" and "Body" not in wheel["components"]
                state, actors = play("forward", 120, moveY=1)
                z = actors["cart"]["translation"][2]
                front = actors["cart.wheel_0"]
                assert z < -7 and abs(front["translation"][1] - 0.2) < 0.02
                assert abs(front["translation"][2] - z + 0.8) < 0.06
                assert abs(state["camera"]["target"][2] - z) < 0.25
                print("sprung vehicle drove", -z, "metres with following camera", flush=True)
                kept = build("keep-driving", place={})
                assert kept["joints"] == 0 and rows()["cart.wheel_0"]["parent"] == "cart"
                parked = build("stand", place=dict(drive=False))
                assert parked["joints"] == 4
                scene = rows()
                assert not scene["cart.wheel_0"].get("parent")
                assert "Driver" not in scene["cart"]["components"]
                assert "PluginData" not in scene["cart"]["components"]
                tuned = build("drive-again", place=dict(drive=dict(bounce=2.0, top=7)))
                assert tuned["joints"] == 0
                car = rows()["cart"]["components"]
                assert car["Driver"]["bindings"]["vehicle"]["params"]["tune"]["top"] == 7
                assert car["PluginData"]["vehicles.Vehicle"]["struts"][0][2] > vehicle["struts"][0][2]
                print("standing, re-placement, spring and speed tuning passed", flush=True)


if __name__ == "__main__":
    main()
