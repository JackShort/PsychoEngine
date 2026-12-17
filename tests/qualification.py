"""Public gameplay proof. Each invocation starts with a fresh blank project."""
from hashlib import sha256
import json
import os
from pathlib import Path

from engine_fixture import ROOT, fixture


def run(project):
    source = (ROOT / "tests/qualification.psy").read_text()
    response = project.call("script.run", source=source, requestKey="work-limits")
    result = response["result"]
    assert result["pass"] and len(result["digests"]) == 17
    assert result["checkpoint"]["digest"] == result["digests"][8]
    assert result["recovered"]["digest"] == result["digests"][-1]
    assert len(result["failures"]) == 2
    for failure in result["failures"]:
        assert failure["prior"]["digest"] == result["checkpoint"]["digest"]
        assert failure["prior"]["inputs"][-1]["tick"] == 9
    result["calls"] = response["calls"]
    result["authoringSha256"] = sha256(source.encode()).hexdigest()
    result["hostSha256"] = sha256(project.binary.read_bytes()).hexdigest()
    if project.client:
        base = project.export(result["revision"])
        out = ROOT / Path(os.environ.get("QUALIFICATION_DIR", "target/qualification")) / "gameplay"
        out.mkdir(parents=True, exist_ok=True)
        result["build"] = project.build
        result["artifacts"] = {}
        for name in ["world.json", "orders.psbc", "player_bg.wasm"]:
            data = (base / name).read_bytes()
            result["artifacts"][name] = sha256(data).hexdigest()
            if name != "player_bg.wasm":
                (out / name).write_bytes(data)
        (out / "native.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(dict(passNative=result["pass"], checked=len(result["digests"]),
                          errors=[f["error"] for f in result["failures"]],
                          draws=result["draws"], recovered=result["recovered"]["digest"]), indent=2))


if __name__ == "__main__":
    with fixture("qualification-sdk") as (project, _):
        run(project)
