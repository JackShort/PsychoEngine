"""Replay directed Unicode selections through public authoring tools and WebGPU."""
import hashlib
import json
import time

from engine_fixture import ROOT, fixture

SOURCE = (ROOT / "tests/fixtures/text-field.psy").read_text()


def key(value, **kwargs):
    return dict(type="key", key=value, **kwargs)


def live(p):
    opened = p.call("runtime.open", build=p.build, width=720, height=450, controls=True, requestKey="field-live")
    instance = opened["instance"]
    try:
        attachment = p.call("runtime.attach", instance=instance, access="control",
                            requestKey="field-attach")["attachment"]

        def send(name, *actions, reject=None):
            return p.call("runtime.input", attachment=attachment, actions=actions, reject=reject, requestKey=name)

        def wait(value, caret):
            end = time.monotonic() + 10
            while True:
                ui = p.call("runtime.ui", attachment=attachment, details=True)["ui"]
                row = next(n for n in ui["rows"] if n["id"] == "visitor")
                if (ui["mirror"]["editing"] and row["value"] == value
                        and ui["mirror"]["entry"]["utf16"] == row["selection"]["utf16"]
                        and row["selection"]["caret"] == caret):
                    return row["selection"]
                assert time.monotonic() < end, (ui["focus"], row["selection"], len(row["value"]))
                time.sleep(0.05)

        send("field-tab", dict(type="tab"))
        wait("Voyager", 7)
        # The previous 1,024-code-unit slice bisected the first surrogate.
        prefix = "x" * 1023
        text = prefix + "👩🏽‍🚀"
        send("field-long", dict(type="press", key="Control+a"), dict(type="text", text=text))
        inserted = wait(text, 1024)
        assert inserted["length"] == 1024 and inserted["utf16"]["caret"] == 1030
        for index, bad in enumerate((42, "é" * 2049)):
            send(f"field-reject-{index}", dict(type="press", key="Home"), dict(type="text", text=bad),
                 reject="at most 4 KiB")
        send("field-back", dict(type="press", key="Backspace"))
        deleted = wait(prefix, 1023)
        return dict(inserted=inserted["utf16"], deleted=deleted["utf16"], rejectedBatches=2)
    finally:
        p.call("runtime.close", instance=instance, requestKey="field-close")


def check(p, browser):
    result = p.call("script.run", source=SOURCE, requestKey="setup")["result"]
    viewport = dict(size=[720, 450])
    steps = [
        key("Tab"), key("Home"), key("ArrowRight", shift=True), key("ArrowRight", shift=True),
        dict(type="text", text="é"), key("Delete"), dict(type="text", text="👩🏽‍🚀"),
        key("Backspace"), key("End"), key("ArrowLeft", shift=True), key("ArrowLeft", shift=True),
        dict(type="composition", text="ni"), dict(type="compositionend", text="你"),
        key("KeyA", control=True), dict(type="text", text="cafe\u0301!"),
        key("ArrowLeft"), key("Backspace"), key("Enter"), key("Tab"), key("Tab", shift=True)
    ]
    sample = p.call("ui.test", viewport=viewport, inputs=steps)
    assert sample["ui"]["state"] == dict(name="caf!", changes=7, submitted="caf!"), sample["ui"]["state"]
    assert sample["draw"]["dropCount"] == 0
    assert all(e["consumed"] for e in sample["timeline"])
    restored = p.mcp("ui.test", snapshot=sample["snapshot"])
    assert sample["ui"]["digest"] == restored["ui"]["digest"]
    focused = next(r for r in restored["ui"]["rows"] if r["id"] == "visitor")
    assert focused["selection"]["caret"] == 3 and focused["selection"]["anchor"] == 3
    result.update(host=hashlib.sha256(p.binary.read_bytes()).hexdigest(), digest=sample["ui"]["digest"],
                  changes=sample["ui"]["state"]["changes"], events=len(steps), caret=focused["selection"])
    if p.client:
        base = p.export(result["revision"])
        result.update(build=p.build, wasm=hashlib.sha256((base / "player_bg.wasm").read_bytes()).hexdigest())
        if browser:
            result["browser"] = json.loads(p.node("text-field.mjs", p.dist, result["digest"]))
            assert result["browser"]["build"] == p.build
            result["live"] = live(p)
    return result


if __name__ == "__main__":
    with fixture("text-field") as (project, browser):
        print(json.dumps(check(project, browser), ensure_ascii=False, indent=2))
