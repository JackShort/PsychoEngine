"""Subsystem 07: Terrain & Geometry — Partitioned 3D Mesh Terrain cook/sample3d + dense clustered GLB cook.

Exercises BOTH:
1. Partitioned 3D Mesh Terrain (`terrain.plan`, `terrain.build` with landforms,
   hydraulic erosion, pad, cave, and material weight rules, plus `terrain.sample3d`
   on a deterministic 256–1,024-point grid).
2. Dense mesh clustered simplification (`dense()` two-material 3D sheet from
   `tests/e2e/dense_geometry.py` imported with `clustered=True`).
"""
from __future__ import annotations

from pathlib import Path
import sys
import tempfile
from typing import Any, Dict, List, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from common import (  # noqa: E402
    BenchContext,
    EngineClient,
    EngineConfig,
    ROOT,
    SampleResult,
    SubsystemSpec,
    ground_code,
    run_standalone_suite,
    safe_tempdir,
    sha256_json,
)


def _terrain_spec(quick: bool) -> Dict[str, Any]:
    extent = 64 if quick else 128
    erosion_iters = 16 if quick else 48
    return {
        "id": "bench_alpine",
        "seed": 17,
        "bounds": {"min": [-extent, -extent], "max": [extent, extent], "minY": -20, "maxY": 80},
        "partitionSize": 64,
        "resolution": "draft" if quick else "author",
        "materials": [
            {"id": "meadow", "color": "#4f7a3d", "roughness": 0.90, "triplanarMeters": 4.0, "walkable": True},
            {"id": "cliff_rock", "color": "#6d6860", "roughness": 0.84, "triplanarMeters": 6.0, "walkable": False},
            {"id": "scree", "color": "#8b8375", "roughness": 0.92, "triplanarMeters": 3.5, "walkable": True},
            {"id": "snow", "color": "#dde4ec", "roughness": 0.65, "triplanarMeters": 5.0, "walkable": True},
        ],
        "regions": [
            {"id": "camp_pad", "shape": {"type": "circle", "center": [-20, 18], "radius": 12}, "falloff": 6}
        ],
        "modifiers": [
            {"kind": "landform", "primitive": "fbm", "amplitude": 16, "wavelength": 72, "octaves": 4, "offsetY": 6},
            {"kind": "landform", "primitive": "ridged", "blend": "add", "amplitude": 18, "wavelength": 56, "octaves": 4},
            {"kind": "erosion", "iterations": erosion_iters},
            {"kind": "pad", "id": "village_pad", "region": "camp_pad"},
            {
                "kind": "weights",
                "rules": [
                    {"material": "meadow", "strength": 1.0, "maxSlopeDeg": 28},
                    {"material": "scree", "strength": 0.9, "minSlopeDeg": 24, "maxSlopeDeg": 42},
                    {"material": "cliff_rock", "strength": 1.0, "minSlopeDeg": 36},
                    {"material": "snow", "strength": 0.95, "minElevation": 20, "maxSlopeDeg": 48},
                ],
            },
        ],
    }


def _sample_points(quick: bool) -> List[List[float]]:
    grid = 16 if quick else 32
    extent = 56.0 if quick else 112.0
    pts: List[List[float]] = []
    for iz in range(grid):
        z = -extent + (2.0 * extent) * iz / max(1, grid - 1)
        for ix in range(grid):
            x = -extent + (2.0 * extent) * ix / max(1, grid - 1)
            pts.append([round(x, 3), round(z, 3)])
    return pts


def _check_prereqs(ctx: BenchContext, cfg: EngineConfig) -> Tuple[bool, str]:
    avail = cfg.availability()
    if not avail["engine_ready"]:
        return False, f"engine binary missing: {avail['engine']}"
    return True, "native CLI terrain.build / terrain.sample3d + dense clustered GLB cook ready"


def _run_sample(ctx: BenchContext, cfg: EngineConfig, sample_idx: int) -> SampleResult:
    sys.path.insert(0, str(ROOT / "tests/e2e"))
    from dense_geometry import dense  # noqa: E402

    spec = _terrain_spec(ctx.quick)
    points = _sample_points(ctx.quick)
    density = 64 if ctx.quick else 160

    with safe_tempdir(prefix=f"bench-terrain-{cfg.label}-") as tmp:
        work = Path(tmp)
        client = EngineClient(cfg, work / "state")
        project = work / "project"
        client("project.create", path=str(project), id="bench_terrain", template="blank", requestKey="new")
        opened = client("session.open", project=str(project), requestKey="open")
        client.session = opened["session"]

        # 1. terrain.plan
        plan, plan_meta = client.call_timed("terrain.plan", spec=spec)

        # 2. terrain.build (landforms + erosion + pad + partitioned VMD1 meshes + colliders)
        if cfg.is_rust:
            # Disable the simple ground so Partitioned 3D Mesh Terrain owns geometry
            rev = client(
                "scene.patch",
                base=opened["revision"],
                ops=[{"op": "terrain.configure", "value": {"form": "void", "water": "dry"}}],
                requestKey="void",
            )["revision"]
            wanted = {"spec": spec}
        else:
            # The code of the scene has the ground. This cooks it a first time, and also compiles the code
            rev = client("scene.build", base=opened["revision"], source=ground_code(spec), requestKey="code")["revision"]
            wanted = {"id": spec["id"]}
        built, build_meta = client.call_timed("terrain.build", base=rev, requestKey="terrain-build", **wanted)
        rev2 = built["revision"]
        details = built.get("details") or {}

        # 3. terrain.sample3d batch
        sampled, sample_meta = client.call_timed(
            "terrain.sample3d", revision=rev2, id=spec["id"], points=points
        )
        rows = sampled.get("samples") or []
        if len(rows) != len(points):
            raise RuntimeError(f"Expected {len(points)} terrain samples, got {len(rows)}")
        # Quantize heights/normals to 1 mm so cross-platform FMA rounding stays deterministic
        quantized = [
            (
                round(float(r["position"][1]), 3) if r.get("position") else None,
                [round(float(v), 2) for v in (r.get("normal") or [])],
            )
            for r in rows[:: max(1, len(rows) // 64)]
        ]

        # 4. Dense two-material GLB clustered geometry cook (reusing dense_geometry.py)
        glb_path = project / "assets/dense.glb"
        glb_path.parent.mkdir(parents=True, exist_ok=True)
        src_tris = dense(glb_path, density, density * 4 // 5)
        glb_bytes = glb_path.stat().st_size
        _, import_meta = client.call_timed(
            "asset.import",
            base=rev2,
            id="dense",
            path="assets/dense.glb",
            author="Bench",
            license="CC0-1.0",
            distribute=True,
            requestKey="import-dense",
            settings={"visual": True, "triangles": 500000, "clustered": True},
        )

        cooked_dir = project / "assets/data"
        cooked_bytes = sum(p.stat().st_size for p in cooked_dir.rglob("*") if p.is_file()) if cooked_dir.is_dir() else 0

        return SampleResult(
            engine=cfg.label,
            sample_index=sample_idx,
            primary_value=float(build_meta["wall_ms"]),
            primary_unit="ms",
            metrics={
                "terrain_build_ms": float(build_meta["wall_ms"]),
                "terrain_plan_ms": float(plan_meta["wall_ms"]),
                "terrain_sample3d_ms": float(sample_meta["wall_ms"]),
                "terrain_sample3d_us_per_pt": float(sample_meta["wall_ms"]) * 1000.0 / len(points),
                "dense_glb_clustered_import_ms": float(import_meta["wall_ms"]),
                "terrain_partitions": float(details.get("partitionCount") or 0),
                "terrain_triangles": float(details.get("totalTriangles") or 0),
                "dense_source_triangles": float(src_tris),
            },
            digests={
                "terrain_partitions": str(details.get("partitionCount")),
                "terrain_sample3d_sha256": sha256_json(quantized),
                "plan_partitions": str(len(plan.get("partitions") or []) if isinstance(plan.get("partitions"), list) else plan.get("partitionCount")),
            },
            memory_bytes={"native_rss_max": client.max_rss_bytes},
            bytes_copied=glb_bytes + cooked_bytes,
            notes={"sample_points": len(points), "dense_density": density},
        )


BENCHMARK = SubsystemSpec(
    index=7,
    key="terrain",
    name="Terrain & geometry",
    primary_metric="terrain_build_ms",
    primary_unit="ms",
    lower_is_better=True,
    surfaces=["Native CLI (terrain.plan, terrain.build, terrain.sample3d, clustered GLB cook)"],
    reuses=["tests/e2e/dense_geometry.py", "tests/e2e/cluster-measure.mjs"],
    description="Partitioned 3D Mesh Terrain cook (landform + erosion + pad), 3D surface sampling, and clustered mesh import.",
    check_prereqs=_check_prereqs,
    run_sample=_run_sample,
    root_cause_hint="Inspect erosion iteration pass, VMD1 chunk meshing, QEF/Surface Nets, or meshlet/cluster simplification",
)

if __name__ == "__main__":
    run_standalone_suite(BENCHMARK)
