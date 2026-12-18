"""Author the Camp example screen, drive every toolkit control through
ui.test, then check the exported game in a browser with real devices."""
import hashlib
import json
import shutil
import sys
from pathlib import Path

from engine_fixture import ROOT, fixture

FOLDER = ROOT / "tests/fixtures/toolkit.ui"
VIEW = dict(size=[960, 600])


def source():
    doc = json.loads((FOLDER / "config.json").read_text())
    doc["jsx"] = (FOLDER / "game.jsx").read_text()
    doc["css"] = (FOLDER / "game.css").read_text()
    return doc


def row(ui, node):
    return next(r for r in ui["rows"] if r["id"] == node)


def at(ui, node):
    box = row(ui, node)["clip"]
    scale = ui["viewport"]["scale"]
    return dict(x=(box["x"] + box["width"] / 2) * scale, y=(box["y"] + box["height"] / 2) * scale)


def key(value, **more):
    return dict(type="key", key=value, **more)


def pad(value):
    return dict(type="gamepad", key=value)


def pull(ui, source, dest, touch=False):
    names = ("touchstart", "touchmove", "touchend") if touch else ("pointerdown", "pointermove", "pointerup")
    a, b = at(ui, source), at(ui, dest)
    middle = dict(x=(a["x"] + b["x"]) / 2, y=(a["y"] + b["y"]) / 2)
    return [dict(type=names[0], id=3, **a), dict(type=names[1], id=3, **middle),
            dict(type=names[1], id=3, **b), dict(type=names[2], id=3, **b)]


def tap(ui, node):
    p = at(ui, node)
    return [dict(type="pointerdown", **p), dict(type="pointerup", **p)]


def headless(p):
    """Each step replays from the previous snapshot, as an agent would."""
    frames = []

    def run(inputs, snapshot=None):
        args = dict(viewport=VIEW, inputs=inputs)
        if snapshot:
            args["snapshot"] = snapshot
        frame = p.call("ui.test", **args)
        assert frame["draw"]["dropCount"] == 0
        frames.append(len(inputs))
        return frame

    first = run([])
    ui = first["ui"]
    assert ui["focus"] == "tab-pack"
    roles = {r["id"]: r["role"] for r in ui["rows"]}
    for node, role in dict(pages="tablist", pack="tabpanel", title="heading").items():
        assert roles[node] == role, (node, roles[node])
    assert roles["tab-pack"] == "tab" and roles["bag-0"] == "button"
    purse = row(ui, "purse")
    assert purse["accessibleName"].startswith("You carry coins: 30 gold and 5 things.")
    assert [r["icon"] for r in purse["runs"] if r["icon"]] == ["coin"]
    assert not purse["fontMissing"] and not purse["overflow"]

    # Pointer and touch drags, then a controller carry and a keyboard carry.
    moved = run(pull(ui, "bag-0", "belt-1") + pull(ui, "bag-1", "bag-3", touch=True) + [
        dict(type="focus", node="tab-pack"), pad("DPadDown"), pad("DPadRight"), pad("Grab"),
        pad("DPadDown"), pad("Accept"),
        key("Enter"), key("ArrowRight"), key("ArrowRight"), key("ArrowRight"), key("ArrowUp"), key("Enter")])
    state = moved["ui"]["state"]
    assert state["bag"] == [None, "map", None, "lamp", None, "knife", None, None], state["bag"]
    assert state["belt"] == ["bread", "rope"], state["belt"]
    assert state["log"] == "bread moved to the belt"
    kinds = [e["kind"] for e in moved["ui"]["trace"]]
    assert "dragstart" in kinds and "drop" in kinds and "dragend" in kinds

    # The dialog traps focus and closes on Escape, Back and a press outside.
    asked = run(tap(moved["ui"], "reset"), moved["snapshot"])
    assert asked["ui"]["focus"] == "keep" and asked["ui"]["tabOrder"] == ["keep", "empty"]
    assert row(asked["ui"], "confirm")["role"] == "dialog"
    closed = run([key("Escape"), key("Enter"), pad("Back"), key("Enter"),
                  dict(type="touchstart", id=1, x=20, y=20), dict(type="touchend", id=1, x=20, y=20)],
                 asked["snapshot"])
    assert closed["ui"]["state"]["ask"] is False and closed["ui"]["focus"] == "reset"
    reasons = [e["detail"]["reason"] for e in closed["ui"]["trace"] if e["kind"] == "dismiss"]
    assert reasons == ["escape", "back", "backdrop"], reasons

    # Shoulder key to the journal, then edit across lines with an IME and a paste.
    journal = run([pad("TabNext"), key("Tab"), key("End", control=True), key("Enter"),
                   dict(type="composition", text="ming"), dict(type="compositionend", text="明"),
                   dict(type="paste", text=" שלום"), key("ArrowUp"), dict(type="text", text="!")],
                  closed["snapshot"])
    note = journal["ui"]["state"]["note"]
    assert journal["ui"]["state"]["page"] == "journal" and journal["ui"]["focus"] == "note"
    assert note.endswith("\n明 שלום") and "!" in note and note.count("\n") == 2, note
    field = row(journal["ui"], "note")
    assert field["role"] == "textbox" and field["selection"]["lines"] >= 3 and field["selection"]["line"] == 1

    # Selects by keyboard and by pointer. Both raise platform settings.
    opened = run(tap(journal["ui"], "tab-options") + [key("Tab"), key("Enter"), key("ArrowDown"), key("Enter")],
                 journal["snapshot"])
    assert opened["ui"]["state"]["size"] == "1.25" and row(opened["ui"], "size")["role"] == "combobox"
    listed = run(tap(opened["ui"], "theme"), opened["snapshot"])
    assert row(listed["ui"], "theme/list")["role"] == "listbox"
    chosen = run(tap(listed["ui"], "theme/option1"), listed["snapshot"])
    assert chosen["ui"]["state"]["theme"] == "noon"

    # The same screen under the player's settings: nothing overflows.
    for name, view in dict(plain={}, contrast=dict(contrast=True), large=dict(textScale=1.5),
                           phone=dict(size=[640, 900], scale=1.6)).items():
        trial = p.call("ui.test", viewport={**VIEW, **view})
        assert trial["draw"]["dropCount"] == 0, name
        wide = [r["id"] for r in trial["ui"]["rows"] if r["visible"] and r.get("overflow") and r["id"] != "log"]
        assert not wide, (name, [(r["id"], r["textSize"], r["bounds"]) for r in trial["ui"]["rows"] if r["id"] in wide])
    restored = p.mcp("ui.test", snapshot=chosen["snapshot"])
    assert restored["ui"]["digest"] == chosen["ui"]["digest"]
    return dict(digest=chosen["ui"]["digest"], steps=sum(frames), state=chosen["ui"]["state"])


def check(p, browser, out):
    base = p.call("session.attach")["revision"]
    # An import reads from the project's own assets folder.
    icon = p.root / "assets" / "coin.svg"
    icon.parent.mkdir(exist_ok=True)
    shutil.copyfile(FOLDER / "coin.svg", icon)
    with_icon = p.call("asset.import", base=base, id="toolkit-coin", path=str(icon),
                       license="Original engine test data", author="Engine fixtures", distribute=True,
                       requestKey="coin")["revision"]
    revision = p.call("ui.set", base=with_icon, source=source(), requestKey="screen")["revision"]
    schema = p.call("ui.schema")
    for name in ("textarea", "select", "tabs", "dialog", "dragAndDrop", "richText", "spatial"):
        assert name in schema["controls"], name
    assert "onDismiss" in schema["routing"] and ":dragover" in schema["selectors"]
    result = dict(revision=revision, host=hashlib.sha256(p.binary.read_bytes()).hexdigest(), headless=headless(p))
    if p.client:
        base = p.export(revision)
        result.update(build=p.build, wasm=hashlib.sha256((base / "player_bg.wasm").read_bytes()).hexdigest())
        if browser:
            out.mkdir(parents=True, exist_ok=True)
            result["browser"] = json.loads(p.node("ui-toolkit.mjs", p.dist, out))
            assert result["browser"]["build"] == p.build
    return result


if __name__ == "__main__":
    # --out names the folder for browser screenshots. The fixture parser owns
    # the remaining options.
    out = ROOT / "target/ui-toolkit"
    if "--out" in sys.argv:
        i = sys.argv.index("--out")
        out = Path(sys.argv[i + 1]).resolve()
        del sys.argv[i:i + 2]
    with fixture("ui-toolkit") as (project, browser):
        print(json.dumps(check(project, browser, out), ensure_ascii=False, indent=2))
