"""Exercise material.validate through the shipping CLI, with optional differential execution."""
import argparse
import json
import os
import sys
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def shader_cases():
    def surface(body):
        return {"material": {"surface": "var o = oe_surface(p);\nvar a = 0.0;\n" + body + "\no.base = vec3f(a);\nreturn o;"}}

    def function(body):
        return {"function": {"params": [{"name": "n", "type": "u32"}], "returns": "f32", "body": body}}

    yield "plain", True, {"material": {}}
    # Validate with the native compiler. Folderless unit tests use only the
    # syntax estimate and cannot account for implicit WGSL helper returns.
    for count in (0, 1, 2, 17):
        body = "oe_bend_scene(vec2f(1.0)); " * count + "return oe_surface(p);"
        yield f"bend-{count}", True, {"material": {"blend": "translucent",
                                                   "unlit": True, "surface": body}}
    yield "base", True, {"material": {"surface": "var o = oe_surface(p); return o;"}}
    for binding in ("let", "const", "var"):
        # The legacy non-Apple wgpu binding still rejects this let expression.
        # Differential mode always compares to the supplied reference, even there.
        yield binding, binding != "let" or sys.platform == "darwin", {"material": {"surface": binding + """ foot = vec2f(0.5, 1.0 - 0.267);
let q = foot + (p.uv - foot) * 0.4;
let alpha = foot.y - q.y;
var o = oe_surface(p);
o.opacity = alpha;
return o;""" }}
    yield "unknown", False, surface("a += no_such_function(p.uv);")
    yield "types", False, surface("a = vec2f(1.0);")
    yield "discard", False, surface("discard;")
    yield "while", False, surface("while (a < 2.) { a += 1.0; }")
    yield "dynamic", False, surface("for (var i = 0u; i < u32(p.uv.x); i++) { a += 1.0; }")
    yield "extra-write", False, surface("for (var i = 0u; i < 10u; i++) { a += 1.0; i = 0u; }")
    yield "repeat", True, surface("// oe:repeat 4 k\na += oe_noise2(p.uv * f32(k + 1u));\n// oe:end")
    yield "if", True, surface("if p.uv.x < 0.5 { a = p.uv.x; } else { a = p.uv.y; }")
    yield "switch", True, surface("switch u32(p.uv.x) { case 0u: { a += 1.; } default: { a -= 1.; } }")
    yield "mask", True, {"material": {"mask": "return oe_checker(p.uv, 8.0);", "blend": "masked", "cutoff": 0.5, "twoSided": True}}
    coating = {"onSurface": True, "blend": "translucent",
               "surface": "var o = oe_surface(p); o.opacity = 0.5; return o;"}
    yield "coating", True, {"material": coating}
    for label, change in (
        ("opaque", {"blend": "opaque"}), ("cutout", {"blend": "masked"}),
        ("unlit", {"unlit": True}), ("separate-light", {"shading": {"family": "clearcoat"}}),
        ("typed", {"onSurface": "true"}),
    ):
        yield "coating-" + label, False, {"material": {**coating, **change}}
    yield "coating-no-hook", False, {"material": {"onSurface": True, "blend": "translucent"}}
    yield "vertex", True, {"material": {"vertex": "return VertexOutput(vec3f(0.1), vec3f(0., 1., 0.));", "maxDisplacementMeters": 0.4}}
    yield "vertex-bad", False, {"material": {"vertex": "return VertexOutput(vec3f(dpdx(1.)), vec3f(0.));", "maxDisplacementMeters": 0.2}}
    yield "calls", True, {
        "material": {"functions": ["stripes"], "surface": "var o = oe_surface(p); o.base = vec3f(stripes(p.uv)); return o;"},
        "functions": {"stripes": {"params": [{"name": "at", "type": "vec2f"}], "returns": "f32", "body": "return fract(at.x);"}},
    }
    yield "function", True, function("return f32(n);")
    yield "fn-var", True, function("var v = vec3f(0.0);\n  v[n % 3u] = 1.0;\nreturn v.x;")
    yield "fn-loop", True, function("var v = vec3f(0.0);\nfor (var i = 0u; i < 3u; i++) { v[i] = 1.; }\nreturn v.x;")
    yield "readonly", False, function("let v = vec3f(0.0);\nv[n % 3u] = 1.0;\nreturn v.x;")
    yield "no-return", False, function("let v = f32(n);")
    line = "a += oe_voronoi2(p.uv * (f32(i) + 1.7)).x;"
    for turns in (8, 80, 1024, 1025):
        yield "turns-" + str(turns), turns <= 1024, surface(f"for (var i = 0u; i < {turns}u; i++) {{ {line} }}")
    for outer, inner in ((4, 4), (32, 32), (1024, 64), (257, 257)):
        yield f"nested-{outer}", outer * inner <= 65536, surface(
            f"for (var i = 0u; i < {outer}u; i++) {{ for (var j = 0u; j < {inner}u; j++) {{ {line} }} }}"
        )


def ask(binary, args, tmp):
    env = dict(os.environ, ENGINE_STATE=tmp, ENGINE_RESIDENT="0")
    done = subprocess.run([str(binary), "material.validate", json.dumps(dict(id="mine", **args))],
                          cwd=ROOT, capture_output=True, text=True, env=env, timeout=60)
    try:
        result = json.loads(done.stdout or done.stderr)
    except ValueError as error:
        raise AssertionError((done.args, done.returncode, done.stdout[-600:], done.stderr[-600:])) from error
    assert (done.returncode == 0) == bool(result.get("valid")), (done.returncode, result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--reference", type=Path)
    args = parser.parse_args()
    failures = []
    reports = {}
    with tempfile.TemporaryDirectory() as state:
        for name, valid, query in shader_cases():
            result = ask(args.engine.resolve(), query, state)
            reports[name] = result
            if bool(result.get("valid")) != valid:
                failures.append((name, valid, result))
                continue
            if name == "let" and not valid:
                for term in ("mine", "specialization", "vec2f(0.5, 1.0 - 0.267)", "const", "var"):
                    if term not in result["message"]:
                        failures.append((name, term, result))
            if args.reference:
                expected = ask(args.reference.resolve(), query, state)
                if expected.get("valid"):
                    for field, value in expected.items():
                        if result.get(field) != value:
                            failures.append((name, field, value, result.get(field)))
                elif result.get("valid") or result.get("code") != expected.get("code"):
                    failures.append((name, expected.get("code"), result.get("code")))
    for failure in failures:
        print(str(failure)[:500])
    assert not failures, f"{len(failures)} discrepancies across {len(reports)} material validation requests"
    few, more, most = (reports[k]["operationsPerPixel"] for k in ("turns-8", "turns-80", "nested-1024"))
    assert 9 * few <= more < 11 * few and most > 100_000_000, (few, more, most)
    assert reports["base"]["operationsPerPixel"] == 15
    for count in (0, 1, 2, 17):
        assert reports[f"bend-{count}"]["operationsPerPixel"] == 13 + count * 4
    assert reports["base"]["shaderFingerprint"] == "9874aad825538a0e1ad7e70ae58d10dc72e4808fc3a502d9df541cb9f6b515ec"
    assert reports["fn-var"]["warnings"][0]["rule"] == "shader.lost_store"
    assert "warnings" not in reports["fn-loop"]
    print(f"PASS {len(reports)} linked shader checks, costs {few}/{more}/{most}")


if __name__ == "__main__":
    main()
