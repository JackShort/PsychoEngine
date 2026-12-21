#!/usr/bin/env python3
from _harness import input_run, pe, run_check, start_run, step_run, stop_run


def check():
    run = start_run(seed=1, seat=0, key="gate-start")
    step_run(run, 0, 2, key="gate-step1")
    before = pe(
        "scene.audit",
        {
            "run": run,
            "checks": ["reachability"],
            "reachability": {"from": "walker", "targets": [[3.5, 0, 0]]},
        },
    )
    t0 = before["checks"]["reachability"]["targets"][0]
    assert t0["reachable"] is False, f"target should start blocked by gate: {t0}"

    input_run(run, 2, {"id": "open", "action": "input", "input": {"open": 1}}, key="gate-in")
    step_run(run, 2, 6, key="gate-step2")
    after = pe(
        "scene.audit",
        {
            "run": run,
            "checks": ["reachability"],
            "reachability": {"from": "walker", "targets": [[3.5, 0, 0]]},
        },
    )
    t1 = after["checks"]["reachability"]["targets"][0]
    assert t1["reachable"] is True, f"target should be reachable once gate opens: {t1}"
    stop_run(run, 8, key="gate-stop")
    return {"before": t0["status"], "after": t1["status"], "cost": t1.get("cost")}


if __name__ == "__main__":
    run_check(check)
