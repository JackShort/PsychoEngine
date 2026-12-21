#!/usr/bin/env python3
from _harness import input_run, pe, run_check, start_run, step_run, stop_run


def check():
    run = start_run(seed=1, seat=0, key="npc-start")
    step_run(run, 0, 6, key="npc-step1")
    why1 = pe("play.why", {"run": run, "id": "guard", "target": "player"})
    assert why1["targetProbes"][0]["visible"] is False, f"player should start occluded: {why1['targetProbes']}"
    assert why1["targetProbes"][0]["blocker"] == "wall", f"expected blocker 'wall': {why1['targetProbes']}"
    assert why1["npc"] is not None, "guard must be configured as an NPC agent"
    dec1 = why1["npc"].get("latestDecision")
    assert dec1 and dec1["selected"] == "hold", f"expected initial decision 'hold', got {dec1}"

    input_run(run, 6, {"id": "step-out", "action": "input", "input": {"moveX": 1}}, key="npc-in")
    step_run(run, 6, 65, key="npc-step2")
    why2 = pe("play.why", {"run": run, "id": "guard", "target": "player"})
    assert why2["targetProbes"][0]["visible"] is True, f"player should be visible after stepping out: {why2['targetProbes']}"
    vis_ids = [v["id"] for v in why2["npc"].get("visible", [])]
    assert "player" in vis_ids, f"guard should perceive 'player' in visible list: {vis_ids}"
    dec2 = why2["npc"].get("latestDecision")
    assert dec2 and dec2["selected"] == "chase", f"expected decision 'chase' after sighting, got {dec2}"
    stop_run(run, 71, key="npc-stop")
    return {"initial": dec1["selected"], "afterStepOut": dec2["selected"]}


if __name__ == "__main__":
    run_check(check)
