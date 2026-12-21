#!/usr/bin/env python3
from _harness import input_run, pe, run_check, start_run, step_run, stop_run


def check():
    # 1. Idle run: door must stay closed.
    idle = start_run(seed=1, seat=0, key="door-idle-start")
    step_run(idle, 0, 20, key="door-idle-step")
    idle_insp = pe("play.inspect", {"run": idle})
    assert idle_insp["state"].get("open") is not True, "door opened without player input"
    idle_door = pe("play.actors", {"run": idle, "id": "door"})["rows"]
    assert idle_door and idle_door[0]["translation"][1] < 0.5, f"door moved while idle: {idle_door}"
    stop_run(idle, 20, key="door-idle-stop")

    # 2. Active run: moveX=1 should trigger sensor and open door.
    run = start_run(seed=1, seat=0, key="door-act-start")
    input_run(run, 0, {"id": "walk", "action": "input", "input": {"moveX": 1}}, key="door-act-in")
    res = pe(
        "run.until",
        {
            "run": run,
            "expectedTick": 0,
            "maxTicks": 40,
            "filter": {"kind": "game.opened", "entity": "door"},
            "requestKey": "door-act-until",
        },
    )
    assert res["status"] == "matched", f"expected game.opened event, got {res}"
    insp = pe("play.inspect", {"run": run})
    assert insp["state"].get("open") is True, f"state.open should be true, got {insp['state']}"
    door = pe("play.actors", {"run": run, "id": "door"})["rows"][0]
    assert door["translation"][1] >= 2.5, f"expected door y >= 2.5 after opening, got {door['translation']}"
    stop_run(run, res["tick"], key="door-act-stop")
    return {"openedAtTick": res["tick"], "doorY": door["translation"][1]}


if __name__ == "__main__":
    run_check(check)
