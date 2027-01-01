"""Exercise ui.test against the cooked project and active simulation.

    scripts/with-env python3 -B tests/e2e/ui_trial.py --engine target/release/engine

--out keeps the UI snapshots, measured layout, semantic tree, command tapes and
draw reports.
"""
import argparse
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from author import Client, workplace, with_libraries


def preset(client, project, name):
    directory = ROOT / "tests/fixtures" / f"{name}.ui"
    for asset in json.loads((directory / "assets.json").read_text()):
        source = directory / asset.pop("file")
        path = project / "assets/ui" / source.name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(source.read_bytes())
        client("asset.import", path=str(path), base=client("session.attach")["revision"],
               settings={"interface": True}, requestKey=f"asset-{asset['id']}", **asset)
    return dict(json.loads((directory / "config.json").read_text()),
                jsx=with_libraries(directory / "game.jsx"), css=with_libraries(directory / "game.css"))


def rejected(op, *, reason, **args):
    try:
        op("ui.test", **args)
    except RuntimeError as exc:
        assert reason.lower() in str(exc).lower(), str(exc)
    else:
        raise AssertionError(f"ui.test succeeded, expected {reason!r}")


def save(folder, name, result):
    (folder / f"{name}.json").write_text(json.dumps(result, indent=2, ensure_ascii=False))


def check(client, project, folder):
    before = client("ui.read")
    source = dict(version=1, initial=dict(n=0),
                  css="screen { width:100%; height:100%; } button { width:128px; height:40px; background:#4b84bd; }",
                  jsx="""
function view(u) {
  return <screen id="menu"><button id="counter" onPress="step">Count {u.state.n}</button></screen>
}
function handle(e,s,u) {
  if(e.action==="step"){s.n++;command("test",{n:s.n})}
}""")
    ask = dict(source=source, viewport=dict(size=[600, 360]),
               inputs=[dict(type="focus", node="counter"), dict(type="activate", node="counter"),
                       dict(type="wait", atMs=75)])
    first = client("ui.test", **ask)
    save(folder, "counter", first)
    assert first == client("ui.test", **ask)
    cmd = lambda n: dict(kind="platform", name="test", data=dict(n=n))
    assert first["commands"] == [cmd(1)], first["commands"]
    assert first["timeline"][1]["commands"] == [cmd(1)]
    assert [r["index"] for r in first["timeline"]] == [0, 1, 2]
    assert [r["source"] for r in first["timeline"]] == ["direct experiment"]*2 + ["recorded device"]
    assert first["timeline"][2]["timeMs"] == 75
    assert first["snapshot"]["state"]["n"] == 1
    # Captured with the independent Rust player. Check focus, interaction
    # and handler state together, including the original tuple spelling.
    assert first["ui"]["digest"] == "20d3995b0e2ea683cb4749f27e4413a10c6d53db4ffe2adfda02e5281b615c2d"
    assert first["timeline"][0]["digest"] == "f0048fc5ad1e7afe2efd340c09709a9d3c6b194bffabbf4318b6b09f426572fd"
    row = next(r for r in first["ui"]["rows"] if r["id"] == "counter")
    assert row["hitPoint"] == [64, 20] and row["accessibleName"] == "Count 1"
    assert row["physical"] == row["bounds"] and row["readingIndex"] == 1
    assert first["ui"]["heapBytes"] > 0 and first["ui"]["changedBoxes"] == 1
    assert first["gpu"]["unavailable"] == "Headless UI run"
    restored = client("ui.test", source=source, snapshot=first["snapshot"], inputs=[
        dict(type="key", key="Enter"), dict(type="viewport", viewport=dict(size=[360, 600], scale=1.25)),
        dict(type="model", model=dict(title="Runtime preview")),
    ])
    save(folder, "restored", restored)
    assert restored["commands"] == [cmd(2)], restored["commands"]
    assert restored["snapshot"]["state"]["n"] == 2
    assert restored["snapshot"]["view"]["size"] == [360, 600]
    assert restored["snapshot"]["model"]["title"] == "Runtime preview"
    assert restored["snapshot"]["timeMs"] > 120
    assert restored["ui"]["focus"] == "counter"
    assert restored["draw"]["glyphs"] > 0 and restored["draw"]["dropCount"] == 0
    assert any(node["role"] == "button" and node["name"] == "Count 2" for node in restored["semantics"])
    rejected(client, source=source, alpha=1.5, reason="alpha")
    rejected(client, source=source, snapshot=first["snapshot"], inputs=[dict(type="wait", atMs=23)], reason="ordered")
    rejected(client, source=source, inputs=[{"type":"wait"}]*4097, reason="4096")
    assert client("ui.read") == before, "ui.test modified the project"
    print("Source override, real handlers, view, model, snapshot, ordering and limits passed", flush=True)


def toolkit(client, project, folder):
    # Keep the actual example in sync with the interaction sequence from
    # crates/interface/src/tests/example.rs. Every batch resumes the previous
    # project's portable snapshot, never a caller-side reconstructed state.
    source = preset(client, project, "toolkit")
    rev = client("ui.set", base=client("session.attach")["revision"], source=source,
                 requestKey="pack")["revision"]
    report = client("ui.test", viewport=dict(size=[960, 600]), limit=128)
    save(folder, "pack", report)
    commands = []
    events = 0

    def play(name, *inputs):
        nonlocal report, events
        report = client("ui.test", snapshot=report["snapshot"], inputs=inputs, limit=128)
        save(folder, name, report)
        assert report["revision"] == rev and len(report["timeline"]) == len(inputs)
        commands.extend(report["commands"])
        events += len(inputs)
        return report["snapshot"]["state"]

    def node(identifier):
        return next(n for n in report["semantics"] if n["id"] == identifier)

    def center(identifier):
        box = node(identifier)["bounds"]
        return box["x"] + box["width"]/2, box["y"] + box["height"]/2

    def tap(identifier, dy=0):
        x, y = center(identifier)
        return [dict(type="pointer"+action, x=x, y=y+dy) for action in ("down", "up")]

    def pull(a, b, touch=False):
        x, y = center(a)
        u, v = center(b)
        kinds = ("touchstart", "touchmove", "touchend") if touch else ("pointerdown", "pointermove", "pointerup")
        return [dict(type=kinds[0], x=x, y=y, id=3),
                dict(type=kinds[1], x=(x+u)/2, y=(y+v)/2, id=3),
                dict(type=kinds[1], x=u, y=v, id=3), dict(type=kinds[2], x=u, y=v, id=3)]

    def keys(*names):
        return [dict(type="key", key=key) for key in names]

    def pad(*names):
        return [dict(type="gamepad", key=key) for key in names]

    assert report["ui"]["focus"] == "tab-pack"
    for key, role in dict(pages="tablist", pack="tabpanel", title="heading").items():
        assert node(key)["role"] == role, node(key)
    assert node("title")["name"] == "Camp day 4", node("title")
    state = play("pointer", *pull("bag-0", "belt-1"))
    assert state["belt"][1] == "rope" and state["bag"][0] is None, state
    assert state["log"] == "rope moved to the belt"
    state = play("touch", *pull("bag-1", "bag-3", True))
    assert state["bag"][1] == "bread" and state["bag"][3] == "lamp", state
    state = play("gamepad", dict(type="focus", node="tab-pack"),
                 *pad("DPadDown", "DPadRight", "Grab", "DPadDown", "Accept"))
    assert state["bag"][5] == "bread" and state["bag"][1] == "map", state
    state = play("keyboard", *keys("Enter", "ArrowRight", "ArrowRight", "ArrowRight", "ArrowUp", "Enter"))
    assert state["belt"][0] == "bread" and state["bag"][5] == "knife", state
    state = play("dialog", *tap("reset"))
    assert state["ask"] and report["ui"]["focus"] == "keep"
    assert report["ui"]["tabOrder"] == ["keep", "empty"]
    assert play("escape", *keys("Escape"))["ask"] is False
    assert play("back", *keys("Enter"), *pad("Back"))["ask"] is False
    assert play("backdrop", *keys("Enter"), dict(type="touchstart", id=1, x=20, y=20),
                dict(type="touchend", id=1, x=20, y=20))["ask"] is False
    assert play("confirm", *keys("Enter"))["ask"]
    assert play("inside", *tap("warning", 30))["ask"]
    state = play("empty", *keys("Tab", "Enter"))
    assert state["bag"] == [None]*8 and report["ui"]["focus"] == "reset", state
    assert play("journal", *pad("TabNext"))["page"] == "journal"
    assert node("note")["role"] == "textbox"
    state = play("ime", *keys("Tab"), dict(type="key", key="End", control=True), *keys("Enter"),
                 dict(type="composition", text="ming"), dict(type="compositionend", text="明"),
                 dict(type="paste", text=" שלום"), *keys("ArrowUp"), dict(type="text", text="!"))
    assert state["note"].endswith("\n明 שלום") and "!" in state["note"], state
    assert len(state["note"]) == 59
    note = next(r for r in report["ui"]["rows"] if r["id"] == "note")
    assert note["fontMissing"] == ["ו", "ל", "ם", "ש", "明"]
    # The vertical caret goal is a fractional f32. Widening during the
    # digest would conceal a replay mismatch at this intermediate sample.
    assert report["timeline"][6]["digest"] == "6a6617c7bf38e69c279ce15d98c9eabf8a0cf254a037beaf42ae2177db2a577a"
    state = play("options", *tap("tab-options"), *keys("Tab", "Enter", "ArrowDown", "Enter"))
    assert state["size"] == "1.25" and node("size")["role"] == "combobox", state
    play("select", *tap("theme"))
    assert node("theme/option1")["role"] == "option"
    rows = {r["id"]: r for r in report["ui"]["rows"]}
    assert rows["theme/list"]["bounds"] == dict(x=30, y=305, width=236, height=80)
    assert (rows["theme"]["scrollMax"], rows["options"]["scrollMax"]) == (80, 78)
    assert play("noon", *tap("theme/option1"))["theme"] == "noon"
    assert any(c["name"] == "settings" and c["data"].get("textScale") == 1.25 for c in commands)
    assert any(c["name"] == "settings" and c["data"].get("theme") == "noon" for c in commands)
    assert report["draw"]["dropCount"] == 0
    print("Toolkit", events, "device events, commands, roles and snapshots passed", flush=True)


def plane(client, project, folder):
    source = preset(client, project, "plane")
    positions = {"marker": [2, 1, 0], "pole": [4, 1, 0], "swatch": [4, -1, 0],
                 "missing": [125, 0, 0], "disabled": [-100, 0, 0]}
    ops = [dict(op="create", id=name, components=dict(Transform=dict(translation=translation)))
           for name, translation in positions.items()]
    first = client("session.attach")["revision"]
    second = client("scene.patch", base=first, ops=ops, requestKey="place")["revision"]
    rev = client("ui.set", base=second, source=source, requestKey="plane")["revision"]
    run = client("run.start", revision=rev, requestKey="start")["run"]
    client("run.step", run=run, ticks=8, expectedTick=0, requestKey="step")
    before = client("run.inspect", run=run)
    options = dict(viewport=dict(size=[640, 360]), model=dict(phase="playing"),
                   inputs=[dict(type="pointerdown", x=320, y=180), dict(type="pointerup", x=320, y=180)])
    initial = client("ui.test", **options)
    save(folder, "plane-opening", initial)
    assert initial["sample"]["tick"] == 0
    current = client("ui.test", run=run, alpha=.25, **options)
    save(folder, "plane-playing", current)
    assert current["sample"] == dict(tick=8, digest=before["digest"], alpha=.25, run=run), current["sample"]
    assert len(current["snapshot"]["projection"]) == 16
    assert current["snapshot"]["model"]["tick"] == 8 and "camera" in current["snapshot"]["model"]
    scene = current["plane"]
    assert scene["projection"] == "orthographic" and scene["logicalPixelsPerUnit"] == 30, scene
    assert scene["center"] == [2, 1] and scene["visible"] == 3 and scene["tiles"] == 22
    assert [row["id"] for row in scene["sprites"]] == ["swatch", "pole", "marker"]
    assert scene["sprites"][2]["at"] == [320, 180]
    assert current["plane"]["culled"] == 2
    assert current["draw"]["instances"] > scene["tiles"] + scene["visible"]
    assert current["commands"] == [{"kind":"event", "event":{"kind":"mark", "position":[2, 1, 0]}}], current["commands"]
    assert client("run.inspect", run=run)["digest"] == before["digest"]
    rejected(client, run=run, projection=[0]*16, reason="projection")
    rejected(client, run=run, revision=first, reason="revision")
    client("ui.set", base=rev, source=dict(source, jsx="function view(){return <screen id='changed'/>}"),
           requestKey="changed")
    pinned = client("ui.test", run=run, alpha=.25, **options)
    assert pinned == current, "trial lost its run's pinned revision"
    print("Planar opening, committed run, picking, atlas, revision pin and read-only replay passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--out", type=Path)
    parts = {p.__name__: p for p in (check, toolkit, plane)}
    parser.add_argument("parts", nargs="*", metavar="part", help=", ".join(parts))
    args = parser.parse_args()
    if set(args.parts) - set(parts):
        parser.error("available tests are " + ", ".join(parts))
    with workplace(args.out, "ui-trial-") as work:
        for name in args.parts or parts:
            folder = work / name
            folder.mkdir()
            project = folder / "project"
            client = Client(args.engine.resolve(), folder / "state")
            client.env["ENGINE_RESIDENT"] = "0"
            # The engine finds its fonts beside itself. With others the text gets another width, and the digests differ.
            client.env.pop("ENGINE_HOME", None)
            client("project.create", path=str(project), template="blank", requestKey="create")
            client.session = client("session.open", project=str(project), requestKey="open")["session"]
            try:
                parts[name](client, project, folder)
            finally:
                client("session.close", requestKey="close")


if __name__ == "__main__":
    main()
