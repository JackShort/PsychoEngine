#!/usr/bin/env python3
import math
from _harness import pe, run_check, start_run, step_run, stop_run


def quat_inv_rot(q, v):
    # q = [x, y, z, w], conjugate = [-x, -y, -z, w]
    qx, qy, qz, qw = -q[0], -q[1], -q[2], q[3]
    vx, vy, vz = v
    tx = 2.0 * (qy * vz - qz * vy)
    ty = 2.0 * (qz * vx - qx * vz)
    tz = 2.0 * (qx * vy - qy * vx)
    return [
        vx + qw * tx + (qy * tz - qz * ty),
        vy + qw * ty + (qz * tx - qx * tz),
        vz + qw * tz + (qx * ty - qy * tx),
    ]


def to_local(ship, pos):
    rel = [pos[i] - ship["translation"][i] for i in range(3)]
    return quat_inv_rot(ship["rotation"], rel)


def check():
    run = start_run(seed=1, seat=0, key="ship-start")
    step_run(run, 0, 60, key="ship-step")
    ship = pe("play.actors", {"run": run, "id": "ship"})["rows"][0]
    walker = pe("play.actors", {"run": run, "id": "walker"})["rows"][0]
    crate = pe("play.actors", {"run": run, "id": "crate"})["rows"][0]

    assert ship["translation"][0] >= 5.0, f"ship did not translate in +X: {ship['translation']}"
    assert abs(ship["rotation"][1]) > 0.1, f"ship did not rotate around Y: {ship['rotation']}"
    assert walker.get("frame") == "ship", f"walker must ride frame 'ship': {walker}"
    assert crate.get("frame") == "ship", f"crate must ride frame 'ship': {crate}"

    w_loc = to_local(ship, walker["translation"])
    c_loc = to_local(ship, crate["translation"])
    assert abs(w_loc[0]) < 0.25, f"walker drifted laterally on spinning deck: {w_loc}"
    assert w_loc[2] < -1.5, f"walker did not advance along ship -Z: {w_loc}"
    assert abs(w_loc[1] - 1.15) < 0.25, f"walker height off deck unexpected: {w_loc}"

    c_err = math.dist(c_loc, [2.0, 0.75, 0.0])
    assert c_err < 0.2, f"dynamic crate drifted on moving deck: {c_loc} (err={c_err:.3f})"

    stop_run(run, 60, key="ship-stop")
    return {"walkerLocal": w_loc, "crateLocal": c_loc, "shipX": ship["translation"][0]}


if __name__ == "__main__":
    run_check(check)
