#!/usr/bin/env python3
from _harness import pe, run_check


def check():
    val = pe("project.validate")
    assert val["verdict"] == "pass", f"project.validate failed: {val['issues']}"

    insp = pe("project.inspect")
    rain = insp["game"].get("environment", {}).get("rain", 0.0)
    assert rain >= 0.7, f"expected environment.rain >= 0.7, got {rain}"

    q = pe("scene.query", {"component": "Visual"})
    by_id = {r["id"]: r["components"]["Visual"] for r in q["rows"]}
    assert "dry_bark" in by_id, "missing entity 'dry_bark'"
    assert "wet_stone" in by_id, "missing entity 'wet_stone'"
    dry_w = by_id["dry_bark"].get("wetness")
    wet_w = by_id["wet_stone"].get("wetness")
    assert dry_w is not None and abs(float(dry_w)) <= 0.01, f"dry_bark.Visual.wetness must be 0, got {dry_w}"
    assert wet_w is not None and abs(float(wet_w) - 1.0) <= 0.01, f"wet_stone.Visual.wetness must be 1, got {wet_w}"

    audit = pe("scene.audit", {"checks": ["floating", "overlaps"]})
    assert audit["ok"] is True, f"scene.audit failed: {audit['issues']}"
    return {"rain": rain, "dryWetness": dry_w, "wetWetness": wet_w}


if __name__ == "__main__":
    run_check(check)
