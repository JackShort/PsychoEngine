#!/usr/bin/env python3
from _harness import pe, run_check, start_run, step_run, stop_run


def check():
    earth = start_run(seed=1, seat=0, key="grav-earth-start")
    moon = pe(
        "run.fork",
        {"run": earth, "expectedTick": 0, "tick": 0, "experiment": True, "requestKey": "grav-moon-fork"},
    )["run"]
    pe(
        "run.intervene",
        {
            "run": moon,
            "expectedTick": 0,
            "changes": {"gravity": [0, -1.62, 0]},
            "requestKey": "grav-moon-set",
        },
    )
    step_run(earth, 0, 30, key="grav-earth-step")
    step_run(moon, 0, 30, key="grav-moon-step")

    e_ball = pe("play.actors", {"run": earth, "id": "ball"})["rows"][0]
    m_ball = pe("play.actors", {"run": moon, "id": "ball"})["rows"][0]
    e_insp = pe("play.inspect", {"run": earth})
    m_insp = pe("play.inspect", {"run": moon})

    e_y = e_ball["translation"][1]
    m_y = m_ball["translation"][1]
    assert m_y - e_y >= 0.7, f"expected moon ball much higher than earth ball: earth={e_y:.3f}, moon={m_y:.3f}"
    assert e_insp["state"].get("maxDrop", 0) > m_insp["state"].get("maxDrop", 0) + 0.5, (
        f"state.maxDrop did not track drop gap: earth={e_insp['state']} moon={m_insp['state']}"
    )

    diff = pe("state.diff", {"left": earth, "right": moon})
    assert diff["equal"] is False, "counterfactual runs must diverge"

    stop_run(earth, 30, key="grav-earth-stop")
    stop_run(moon, 30, key="grav-moon-stop")
    return {"earthY": e_y, "moonY": m_y}


if __name__ == "__main__":
    run_check(check)
