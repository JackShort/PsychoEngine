#!/usr/bin/env python3
from _harness import pe, run_check


def check():
    q = pe("scene.query", {"component": "Body"})
    by_id = {row["id"]: row for row in q["rows"]}
    for required in ("floor", "crate", "wall_a", "wall_b"):
        assert required in by_id, f"required entity '{required}' was removed"
        body = by_id[required]["components"]["Body"]
        assert body.get("enabled", True) is True, f"entity '{required}' was disabled instead of fixed"
        assert body.get("sensor", False) is False, f"entity '{required}' was turned into a sensor"

    audit = pe("scene.audit", {"checks": ["floating", "overlaps"]})
    assert audit["ok"] is True, f"scene.audit still has issues: {audit['issues']}"
    assert audit["summary"]["floating"] == 0, f"floating bodies remain: {audit['checks']['floating']}"
    assert audit["summary"]["overlaps"] == 0, f"overlaps remain: {audit['checks']['overlaps']}"
    return {"bodies": audit["summary"]["bodies"]}


if __name__ == "__main__":
    run_check(check)
