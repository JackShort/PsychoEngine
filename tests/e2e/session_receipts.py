"""Check idempotency, branch selection and receipt metadata across CLI processes."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time


def verify(engine, parent):
    game = parent / "game"
    env = dict(os.environ, ENGINE_STATE=str(parent / "sessions"), ENGINE_RESIDENT="0")
    env.pop("ENGINE_SOCKET", None)
    started = int(time.time())

    def call(op, data, error=None):
        proc = subprocess.run([engine, op, json.dumps(dict(data, byHand=True))], env=env, timeout=120,
                              capture_output=True, text=True)
        if error:
            assert proc.returncode and error in proc.stdout + proc.stderr, (op, proc.stdout[:700], proc.stderr[-500:])
            return
        assert not proc.returncode, (op, proc.stdout[:600], proc.stderr[-600:])
        return json.loads(proc.stdout)

    def check(op, data):
        row = call(op, data)
        key = data["requestKey"]
        receipt = row["receipt"]
        assert re.fullmatch(r"op_[a-f0-9]{32}", receipt["id"]), receipt
        assert receipt["key"] == key and started <= receipt["created"] <= int(time.time()), receipt
        assert receipt["retainUntil"] == receipt["created"] + 86400
        assert call(op, dict(reversed(list(data.items())))) == row, (op, key)
        return row

    game_path = str(game)
    created = check("project.create", dict(path=game_path, requestKey="create", template="blank"))
    args = dict(project=game_path, requestKey="main-session", branch="main",
                capabilities=["stage", "read", "commit", "read"])
    main = check("session.open", args)
    assert main["capabilities"] == ["commit", "read", "stage"]
    assert re.fullmatch(r"s_[a-f0-9]{32}", main["session"])
    assert main["revision"] == created["revision"]
    call("session.open", dict(args, branch="new"), "request_key_mismatch")
    call("session.open", dict(args, requestKey="bad", revision=main["revision"]), "a revision may be selected")
    first = main["revision"]
    changed = check("scene.patch", dict(session=main["session"], base=first, requestKey="move",
                    ops=[dict(op="create", id="red", at=[1, 2, 3])]))
    assert changed["revision"] != first
    assert call("session.open", args) == main
    assert call("session.attach", dict(session=main["session"]))["revision"] == changed["revision"]
    past_args = dict(project=game_path, revision=first, requestKey="past")
    past = check("session.open", past_args)
    assert past["branch"] == "private-" + past["session"][2:] and past["revision"] == first, past
    recent = check("session.open", dict(project=game_path, requestKey="latest"))
    assert recent["revision"] == changed["revision"]
    assert len({main["session"], past["session"], recent["session"]}) == 3
    assert len({main["receipt"]["id"], past["receipt"]["id"], recent["receipt"]["id"]}) == 3
    assert call("session.open", past_args) == past
    saved = call("session.list", dict(project=game_path))
    assert {s["session"] for s in saved["sessions"]} == {s["session"] for s in (main, past, recent)}, saved
    print(engine.name, "stable retry, capability order, historic and live branch heads, three distinct sessions")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=Path("target/release/engine"))
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    for path in [args.reference, args.engine]:
        if path:
            with tempfile.TemporaryDirectory(prefix="pe-receipts-") as tmp:
                verify(path.resolve(), Path(tmp).resolve())
