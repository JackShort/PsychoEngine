"""Subsystem 04: Destruction — Masonry fracture table cook and deterministic collapse simulation.

Reuses the 16x24x16 m masonry building OBJ and `destruction.breakable` recipe
(`size:[4,4,4], rubble:0.5, pattern:{type:"masonry"}, health:1000`) from
`tests/plugins/destruction_pause.py`, pairing identical semantic collapse scripts
for Rust (`origin/main` Psychoscript) and Venom (`origin/venom` Venom).
"""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
from typing import Any, Dict, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    SampleResult,
    SubsystemSpec,
    run_standalone_suite,
    safe_tempdir,
    sha256_json,
)

VENOM_COLLAPSE_SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub seen: u32 = 0u32
    pub moving: u32 = 0u32
    pub standing: u32 = 0u32
}
@derive(std.Json)
struct Target { target: str }
@derive(std.Json)
struct Blow { target: str, point: [f32; 3], radius: f32, damage: f32 }
@derive(std.Json)
struct Condition { moving: u32, standing: u32 }
@derive(std.Json)
struct Page { after: u32 }
@derive(std.Json)
struct Notices { through: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let stone = f.plugin("destruction")
    let building = Target { target: "office" }
    if f.tick == 1u32 {
        stone.call(mut f, "hit", "strike", Blow {
            target: "office", point: [0.0f32, 17.0f32, 7.0f32], radius: 7.0f32, damage: 275.0f32
        })
    }
    if f.tick == 9u32 { stone.call(mut f, "fall", "collapse", building) }
    if stone.query<Page, Notices>(mut f, "breaks", Page { after: s.seen }) is .Some(news) {
        s.seen = news.through
    }
    if stone.query<Target, Condition>(mut f, "condition", building) is .Some(status) {
        s.moving = status.moving
        s.standing = status.standing
    }
}
"""

RUST_COLLAPSE_SCRIPT = """return {step(f){
  const stone=f.plugin("destruction").methods
  if(f.tick===1) stone.strike("hit",{target:"office",point:[0,17,7],radius:7,damage:275})
  if(f.tick===9) stone.collapse("fall",{target:"office"})
  const news=stone.breaks({after:f.state.seen||0})
  const cond=stone.condition({target:"office"})
  return {state:{seen:news.through,moving:cond.moving,standing:cond.standing}}
}}
"""


def _office_obj() -> str:
    mesh = [f"v {16 * (i & 1) - 8} {24 * ((i >> 1) & 1)} {16 * ((i >> 2) & 1) - 8}\n" for i in range(8)]
    for a, b, c, d in [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]:
        mesh.extend((f"f {a + 1} {b + 1} {c + 1}\n", f"f {a + 1} {c + 1} {d + 1}\n"))
    return "".join(mesh)


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native CLI destruction.breakable + collapse simulation ready"


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    collapse_ticks = 90 if ctx.quick else 240
    with safe_tempdir(prefix=f"bench-dest-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_dest", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        solid = project / "assets/in/office.obj"
        solid.parent.mkdir(parents=True, exist_ok=True)
        obj_text = _office_obj()
        solid.write_text(obj_text, encoding="utf-8")

        imported = client(
            "asset.import",
            base=opened["revision"],
            id="office",
            path="assets/in/office.obj",
            license="CC0-1.0",
            author="PsychoEngine bench",
            distribute=True,
            requestKey="import",
        )
        scene = client(
            "scene.patch",
            base=imported["revision"],
            requestKey="scene",
            ops=[
                {
                    "op": "create",
                    "id": "office",
                    "at": [0, 0, 0],
                    "components": {
                        "Visual": {"kind": "model", "asset": "office", "size": [1, 1, 1]},
                        "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [8, 12, 8]}},
                    },
                },
                {"op": "terrain.configure", "value": {"form": "flat", "elevation": 0, "water": "dry"}},
                {"op": "game.set", "field": "rules", "value": "game"},
                {"op": "game.set", "field": "play.controls", "value": {"move": False}},
            ],
        )

        # 1. Fracture table cook
        cut, cut_meta = client.call_timed(
            "destruction.breakable",
            base=scene["revision"],
            requestKey="cut",
            asset="office",
            into="office.broken",
            recipe={"size": [4, 4, 4], "rubble": 0.5, "pattern": {"type": "masonry"}},
            health=1000,
        )
        pieces = int(cut["details"]["report"]["pieces"])
        if pieces <= 8:
            raise RuntimeError(f"Expected >8 fractured pieces, got {pieces}")

        # 2. Install matching collapse script & run collapse simulation
        source = RUST_COLLAPSE_SCRIPT if cfg.is_rust else VENOM_COLLAPSE_SCRIPT
        rev = client(
            "scene.patch",
            base=cut["revision"],
            requestKey="script",
            ops=[{"op": "script.set", "id": "game", "source": source}],
        )["revision"]

        run_id = client("run.start", revision=rev, seed=7, seat=0, requestKey="start")["run"]
        step_res, step_meta = client.call_timed(
            "run.step", run=run_id, expectedTick=0, ticks=collapse_ticks, requestKey="collapse"
        )
        if step_res.get("error"):
            raise RuntimeError(f"collapse error: {step_res}")
        inspect = client("play.inspect", run=run_id)
        st = inspect.get("state") or {}
        if int(st.get("seen", 0)) <= 0:
            raise RuntimeError(f"Expected break events during collapse, got state={st}")

        ms_per_tick = step_meta["wall_ms"] / collapse_ticks
        store_dir = project / ".engine"
        cooked_bytes = (
            sum(p.stat().st_size for p in store_dir.rglob("*") if p.is_file())
            if store_dir.is_dir()
            else len(obj_text.encode("utf-8"))
        )

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=ms_per_tick,
            primary_unit="ms/tick",
            metrics={
                "collapse_ms_per_tick": ms_per_tick,
                "collapse_total_ms": float(step_meta["wall_ms"]),
                "fracture_cook_ms": float(cut_meta["wall_ms"]),
                "pieces": float(pieces),
                "breaks_seen": float(st.get("seen", 0)),
                "moving_chunks": float(st.get("moving", 0)),
            },
            digests={
                "pieces": str(pieces),
                "collapse_state": sha256_json(
                    {
                        "seen": int(st.get("seen", 0)),
                        "moving": int(st.get("moving", 0)),
                        "standing": int(st.get("standing", 0)),
                    }
                ),
            },
            engine_specific_digests={"run_digest": str(step_res["digest"])},
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=cooked_bytes,
            notes={"ticks": collapse_ticks, "state": st},
        )


BENCHMARK = SubsystemSpec(
    index=4,
    key="destruction",
    name="Destruction",
    primary_metric="collapse_ms_per_tick",
    primary_unit="ms/tick",
    lower_is_better=True,
    surfaces=["Native CLI (destruction.breakable + collapse run.step)"],
    reuses=["tests/plugins/destruction_pause.py", "plugins/destruction/examples/breakable.game.psy"],
    description="Masonry building fracture cooking (`size:[4,4,4]`) and deterministic collapse + rubble simulation.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect structural support graph solver, Voronoi/masonry mesh fracturing, or debris rigid-body step cost",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
