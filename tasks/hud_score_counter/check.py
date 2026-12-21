#!/usr/bin/env python3
from _harness import input_run, pe, run_check, start_run, step_run, stop_run


def collect_text(ui_result: dict) -> str:
    parts = []
    for node in ui_result.get("ui", {}).get("rows", []) + ui_result.get("semantics", []):
        for key in ("text", "label", "name", "value"):
            val = node.get(key)
            if isinstance(val, str):
                parts.append(val)
    return " ".join(parts)


def check():
    run = start_run(seed=1, seat=0, key="hud-start")
    ui0 = pe("ui.test", {"run": run})
    txt0 = collect_text(ui0)
    assert "0" in txt0, f"initial HUD should show score 0: {txt0!r}"
    assert "victory" not in txt0.lower(), f"initial HUD must not show Victory: {txt0!r}"

    input_run(run, 0, {"id": "run-right", "action": "input", "input": {"moveX": 1}}, key="hud-in")
    step_run(run, 0, 60, key="hud-step")
    insp = pe("play.inspect", {"run": run})
    assert insp["state"].get("score") == 3, f"expected score == 3, got {insp['state']}"
    assert insp["state"].get("won") is True, f"expected won == true, got {insp['state']}"

    ui1 = pe("ui.test", {"run": run})
    txt1 = collect_text(ui1)
    assert "3" in txt1, f"final HUD should show score 3: {txt1!r}"
    assert "victory" in txt1.lower(), f"final HUD should show Victory: {txt1!r}"
    stop_run(run, 60, key="hud-stop")
    return {"score": insp["state"]["score"], "hudAfter": txt1}


if __name__ == "__main__":
    run_check(check)
