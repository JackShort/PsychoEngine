"""Compare authoring GPU graph validation, installation, warnings and memory accounting."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def screen(body="return p.color;", stage="post"):
    return dict(id="grade", stage=stage, inputs=["scene"], output="graded", source=body)


def material(body="return SurfaceOutput(p.base,p.roughness,p.metallic,vec3f(0.));"):
    return dict(id="stone", terrain=True, source=body)


def graph(*passes, materials=(), cost=4096, dedicated=False):
    return dict(version=1, budget=dict(width=97, height=41, bytes=2**22, operationsPerPixel=cost),
                passes=list(passes), materials=list(materials), dedicated=dedicated)


STORE = ("var c = p.color;\nlet k = u32(p.uv.x * 2.0);\nc[k] = 0.8;\nreturn c;")
CHAIN = [dict(id=f"pass{i}", stage="compute" if i % 2 == 0 else "post",
              inputs=["scene" if i == 0 else f"color{i-1}"], output=f"color{i}",
              source="return mix(p.color, p.left, p.params.y);") for i in range(6)]
CHAIN[3]["inputs"].append("color0")


def cases():
    yield "post", True, graph(screen())
    yield "compute", True, graph(screen("return p.layer;", "compute"))
    yield "material", True, graph(materials=[material()])
    yield "combined", True, graph(*CHAIN, materials=[material()])
    yield "dedicated", True, graph(*CHAIN, materials=[material()], dedicated=True)
    yield "conditional", True, graph(screen("if (p.depth > 3.) {return vec3f(sqrt(p.depth));} return p.color;"))
    yield "weighted", True, graph(screen("return select(p.color, mix(p.up,p.down,0.3), any(p.params < vec4f(.5)));"))
    yield "mutable", True, graph(screen("var a = p.color; a.x -= p.uv.y; return a;"))
    yield "store", True, graph(screen(STORE))
    yield "mat-store", True, graph(materials=[material("var c=p.base; c[u32(p.uv.x)]=1.; return SurfaceOutput(c,1.,1.,vec3f(0.));")])
    yield "constant-lane", True, graph(screen("var c = p.color; c[1u] = 0.8; return c;"))
    yield "budget", False, graph(screen(), cost=41)
    yield "exact-budget", True, graph(screen(), cost=42)
    yield "empty", False, graph()
    yield "loop", False, graph(screen("loop {break;} return p.color;"))
    yield "discard", False, graph(screen("discard;"))
    yield "invalid-name", False, graph(screen("return missing_color;"))
    yield "bad-surface", False, graph(materials=[material("return missing_surface;")])
    yield "derivative", False, graph(screen("return dpdx(p.color);"))
    yield "array", False, graph(screen("var c: array<f32, 3>; c[0] = 1.; return vec3f(c[0]);"))
    yield "binding", False, graph(screen("return p.color; } var<private> x: f32; fn more(){"))
    yield "local-constant", False, graph(screen("return p.color; } const k=7; fn more(){"))
    yield "unknown-input", False, graph(dict(screen(), inputs=["missing"]))
    yield "overwrites-input", False, graph(dict(screen(), output="scene"))
    yield "duplicate", False, graph(screen(), dict(screen(), output="next"))
    yield "too-little-storage", False, dict(graph(screen()), budget=dict(width=97,height=41,bytes=31815,operationsPerPixel=42))
    for count in (8, 9):
        src = "if p.depth > 1. {" * count + "return p.color;" + "}" * count + " return p.layer;"
        yield f"depth-{count}", count == 8, graph(screen(src))
    for count in (32, 33):
        src = "".join(f"var v{i} = p.color;\n" for i in range(count)) + "return v0;"
        yield f"locals-{count}", count == 32, graph(screen(src))


def run(engine, folder):
    state = folder / "state"
    env = dict(os.environ, ENGINE_STATE=str(state), ENGINE_RESIDENT="0")
    env.pop("ENGINE_SOCKET", None)

    def invoke(op, ok=True, **args):
        raw = subprocess.run([engine, op, json.dumps(args)], env=env, timeout=120,
                             capture_output=True, text=True)
        assert (raw.returncode == 0) == ok, (op, args, raw.stdout[:750], raw.stderr[-350:])
        row = json.loads(raw.stdout)
        if not ok:
            assert row["code"] in ("invalid_request", "shader_invalid", "validation_failed"), row
            return {"code": row["code"], "message": row["message"]}
        return row

    output = {}
    for label, ok, data in cases():
        try:
            report = invoke("gpu.validate", ok, graph=data)
        except AssertionError as error:
            raise AssertionError(label) from error
        output[label] = report
        if ok:
            assert report["valid"] and report["operationsAtBudget"] == 3977 * report["operationsPerPixel"]
            assert sum(s["operationsPerPixel"] for s in report["stages"]) == report["operationsPerPixel"]
            assert report["scratchBytes"] == report["allocationPlan"]["physicalBytes"]
    assert output["compute"]["stages"][0]["dispatch"] == [13,6,1]
    assert output["exact-budget"]["operationsPerPixel"] == 42
    assert output["dedicated"]["scratchBytes"] > output["combined"]["scratchBytes"]
    assert output["store"]["warnings"][0]["rule"] == "shader.lost_store"
    assert "warnings" not in output["constant-lane"]

    game = str(folder / "game")
    invoke("project.create", path=game, requestKey="project")
    session = invoke("session.open", project=game, requestKey="screen")
    sid = session["session"]
    base = session["revision"]

    def build(lines, key, ok=True):
        source = "pub fn scene() needs { Scene } {\n" + lines + "\n}\n"
        return invoke("scene.build", ok, session=sid, base=base, requestKey=key, source=source)

    def passes(body):
        return 'screen_passes([screen_pass("grade", r#"' + body + '"#)], size: [97.0, 41.0], bytes: 4194304.0, work: 2048.0)'

    told = build(passes("return unknown;"), "wrong", ok=False)
    assert "Line 2" in told["message"] and "unknown" in told["message"], told
    assert invoke("session.attach", session=sid)["revision"] == base
    saved = build(passes(STORE), "install")
    assert saved == build(passes(STORE), "install")
    base = saved["revision"]
    inspected = invoke("gpu.inspect", session=sid)
    assert inspected.pop("revision") == saved["revision"] and inspected["enabled"]
    assert inspected["graph"]["passes"][0]["source"] == STORE
    output["inspected"] = inspected
    project = invoke("project.validate", session=sid)
    assert project["verdict"] == "pass" and not project["issues"], project
    assert project["warnings"] == inspected["analysis"]["warnings"]
    cleared = build("", "remove")
    assert invoke("gpu.inspect", session=sid) == dict(revision=cleared["revision"], enabled=False,
                                                       graph=None, analysis=None)
    assert "warnings" not in invoke("project.validate", session=sid)
    print(engine.name, len(output)-1, "graph cases and checked edit, rollback, replay, project warnings and clear")
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=Path("target/release/engine"))
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    baseline = None
    for path in (args.reference, args.engine):
        if path:
            with tempfile.TemporaryDirectory(prefix="pe-gpu-graph-") as tmp:
                result = run(path.resolve(), Path(tmp).resolve())
            if baseline is not None:
                for key, expected in baseline.items():
                    assert result[key] == expected, (key, expected, result[key])
                print("Every report field and diagnostic matched.")
            baseline = result
