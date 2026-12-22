#!/usr/bin/env python3
"""Mutation-testing guard for planted faults (`#[cfg(fault = "...")]`).

Every planted fault in `crates/` injects a deliberate regression behind
`--cfg fault="<name>"` (never a Cargo feature) so release binaries stay
untouched while CI proves our test suite genuinely catches real regressions.

This script:
  1. Scans `crates/` for every `cfg(fault = "...")` / `cfg(not(fault = "..."))`
     declaration and checks 1:1 parity with the `FAULTS` manifest below.
  2. Verifies each mapped test PASSES cleanly in baseline mode (no fault).
  3. Re-runs each mapped test with `RUSTFLAGS='--cfg fault="<name>"'` and
     asserts the test binary compiles cleanly and reports `test result: FAILED.`.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
FAULT_RE = re.compile(r'cfg\(\s*(?:not\(\s*)?fault\s*=\s*"([a-z0-9_]+)"')

# Each entry maps a planted fault name to the package and exact unit test that
# must fail when `--cfg fault="<name>"` is enabled.
FAULTS = [
    {
        "name": "frame_skip_rotation_carry",
        "package": "world",
        "test": "physics::frame_tests::character_walks_and_jumps_inside_translating_spinning_and_tilted_ship_without_drift",
        "gpu": False,
        "summary": "Character controller skips rotating facing with a spinning local reference frame",
    },
    {
        "name": "frame_skip_local_gravity",
        "package": "world",
        "test": "physics::frame_tests::dynamic_crate_rides_sleeps_and_bounces_in_local_moving_frame_then_exits_with_momentum",
        "gpu": False,
        "summary": "Rigid solver applies world gravity instead of frame-local gravity inside a tilted ship",
    },
    {
        "name": "emitter_ignore_world_space",
        "package": "world",
        "test": "particles::tests::world_space_trail_preserves_90_degree_turn_and_rate_cut",
        "gpu": False,
        "summary": "World-space particle emitter overwrites past trail positions with current emitter pose (ER-09)",
    },
    {
        "name": "section_mask_ignore_write",
        "package": "world",
        "test": "budgets::tests::simulation_receiving_and_change_budgets_enforce_and_support_batches_and_section_masks",
        "gpu": False,
        "summary": "ActorChange drops sectionMask writes instead of forwarding them to Presentation (ER-07)",
    },
    {
        "name": "wind_weight_zero",
        "package": "art",
        "test": "visual::wind::tests::encode_weight_preserves_leaf_sway_range",
        "gpu": False,
        "summary": "Foliage vertex wind weight encoder returns 0 for every vertex (ER-14)",
    },
    {
        "name": "bc7_skip_mode5_alpha",
        "package": "art",
        "test": "material::bc7::tests::roundtrip_quality_across_gradients_cutouts_and_sub_block_mips",
        "gpu": False,
        "summary": "BC7 compressor skips Mode 5 independent alpha encoding on cutout masks",
    },
    {
        "name": "section_mask_ignore_hide",
        "package": "render",
        "test": "visual::tests::per_instance_section_mask_hides_damaged_pieces_from_draws_proxies_and_shadows",
        "gpu": False,
        "summary": "Renderer ignores per-instance section_mask bitmask and draws hidden pieces (ER-07)",
    },
    {
        "name": "foliage_wind_skip_pack",
        "package": "render",
        "test": "visual::tests::foliage_wind_packs_bits_pads_bounds_and_routes_shadows_only_when_blowing",
        "gpu": False,
        "summary": "Visual planner drops foliage wind bits from Object.meta[2] (ER-14)",
    },
    {
        "name": "wetness_ignore_material",
        "package": "render",
        "test": "visual::tests::per_material_and_instance_wetness_packs_cleanly_without_corrupting_tags",
        "gpu": False,
        "summary": "Object tag/wetness packer ignores per-material wetness and forces 1.0 (ER-15)",
    },
    {
        "name": "cloud_z_clamp",
        "package": "render",
        "test": "clouds::gpu_tests::cloud_noise_repeats_on_all_three_axes",
        "gpu": False,
        "summary": "Shared tile sampler clamps Z (address_mode_w) instead of repeating 3D cloud noise (ER-13)",
    },
    {
        "name": "lightning_solid_wash",
        "package": "render",
        "test": "clouds::gpu_tests::compose_lightning_stays_behind_walls_water_and_clouds",
        "gpu": True,
        "summary": "Sky lightning flash washes over solid walls and water instead of sky pixels only (ER-16)",
    },
    {
        "name": "coarse_drop_lock_borders",
        "package": "engine",
        "test": "model::pipeline::tests::coarse_lock_borders_and_error_bound_preserve_open_terrain_boundary",
        "gpu": False,
        "summary": "Coarse LOD simplification ignores lockBorders on open terrain chunks (ER-10)",
    },
    {
        "name": "audit_skip_overlaps",
        "package": "engine",
        "test": "audit::tests::scene_audit_catches_floating_overlaps_clearance_sightlines_and_reachability",
        "gpu": False,
        "summary": "scene.audit returns empty overlap list instead of testing collider pairs",
    },
]


def discover_source_faults() -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    crates_dir = ROOT / "crates"
    for rs in sorted(crates_dir.rglob("*.rs")):
        text = rs.read_text(encoding="utf-8", errors="replace")
        for m in FAULT_RE.finditer(text):
            name = m.group(1)
            rel = str(rs.relative_to(ROOT))
            found.setdefault(name, [])
            if rel not in found[name]:
                found[name].append(rel)
    return found


def validate_manifest(discovered: dict[str, list[str]]) -> list[str]:
    errors = []
    registered = {f["name"] for f in FAULTS}
    for name, files in sorted(discovered.items()):
        if name not in registered:
            errors.append(f"unregistered fault '{name}' found in {', '.join(files)}")
    for f in FAULTS:
        if f["name"] not in discovered:
            errors.append(f"manifest fault '{f['name']}' not found in crates/")
    return errors


def cargo_env(target_dir: Path) -> dict[str, str]:
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    # Never let stray global RUSTFLAGS leak into baseline or fault builds.
    env.pop("RUSTFLAGS", None)
    return env


def run_test(package: str, test_name: str, target_dir: Path, fault: str | None, timeout: int):
    t0 = time.monotonic()
    # Use `cargo rustc --lib --profile test` so `--cfg fault="<name>"` applies ONLY
    # to the target crate and reuses 100% of compiled dependencies without rebuilding them.
    build_cmd = [
        "cargo",
        "rustc",
        "--locked",
        "-p",
        package,
        "--lib",
        "--profile",
        "test",
        "--message-format=json",
    ]
    if fault is not None:
        build_cmd.extend(["--", "--cfg", f'fault="{fault}"'])
    build = subprocess.run(
        build_cmd,
        cwd=ROOT,
        env=cargo_env(target_dir),
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    if build.returncode != 0:
        dt = time.monotonic() - t0
        return build.returncode, dt, (build.stdout or "") + "\n" + (build.stderr or "")

    executable = None
    for line in (build.stdout or "").splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if (
            msg.get("reason") == "compiler-artifact"
            and msg.get("target", {}).get("name") == package
            and msg.get("executable")
        ):
            executable = msg["executable"]
    if not executable:
        dt = time.monotonic() - t0
        return 2, dt, f"Could not locate compiled test executable for package '{package}'."

    run = subprocess.run(
        [executable, test_name, "--exact", "--nocapture"],
        cwd=ROOT,
        env=cargo_env(target_dir),
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    dt = time.monotonic() - t0
    combined = (run.stdout or "") + "\n" + (run.stderr or "")
    return run.returncode, dt, combined


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="List all planted faults and exit.")
    parser.add_argument(
        "--filter",
        action="append",
        default=[],
        help="Substring filter on fault name or package (may be repeated).",
    )
    parser.add_argument("--no-gpu", action="store_true", help="Skip faults whose test requires a GPU adapter.")
    parser.add_argument("--gpu-only", action="store_true", help="Run only GPU faults.")
    parser.add_argument("--skip-baseline", action="store_true", help="Skip baseline passing check.")
    parser.add_argument("--timeout", type=int, default=300, help="Per-invocation timeout in seconds.")
    parser.add_argument("--json", dest="json_out", help="Optional path to write structured JSON report.")
    args = parser.parse_args()

    discovered = discover_source_faults()
    manifest_errors = validate_manifest(discovered)
    if manifest_errors:
        for err in manifest_errors:
            print(f"MANIFEST ERROR: {err}", file=sys.stderr)
        return 2

    selected = []
    for f in FAULTS:
        if args.no_gpu and f["gpu"]:
            continue
        if args.gpu_only and not f["gpu"]:
            continue
        if args.filter and not any(
            pat in f["name"] or pat in f["package"] for pat in args.filter
        ):
            continue
        selected.append(f)

    if args.list:
        for f in selected:
            kind = "gpu" if f["gpu"] else "cpu"
            files = ", ".join(discovered.get(f["name"], []))
            print(f"{f['package']:8s} {kind:4s} {f['name']:28s} {files}")
            print(f"         test: {f['test']}")
            print(f"         note: {f['summary']}")
        print(f"Total: {len(selected)} faults")
        return 0

    if not selected:
        print("No faults matched selection.", file=sys.stderr)
        return 2

    base_target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    baseline_target = base_target
    fault_target = base_target

    results = []
    failed = 0
    t_start = time.monotonic()

    if not args.skip_baseline:
        print(f"==> Verifying baseline tests pass ({len(selected)} faults)...")
        for f in selected:
            rc, dt, out = run_test(f["package"], f["test"], baseline_target, None, args.timeout)
            skipped_gpu = "adapter unavailable" in out.lower()
            ran_ok = rc == 0 and "1 passed; 0 failed" in out and not skipped_gpu
            if not ran_ok:
                reason = " (GPU adapter unavailable; use --no-gpu on headless hosts)" if skipped_gpu else ""
                print(
                    f"BASELINE FAIL [{f['package']}] {f['name']} -> {f['test']}{reason} (rc={rc}, {dt:.1f}s)",
                    file=sys.stderr,
                )
                for line in out.strip().splitlines()[-15:]:
                    print(f"  | {line}", file=sys.stderr)
                return 1
            print(f"  OK    [{f['package']}] baseline {f['test']} ({dt:.1f}s)")

    print(f"==> Injecting {len(selected)} planted fault(s)...")
    for f in selected:
        rc, dt, out = run_test(f["package"], f["test"], fault_target, f["name"], args.timeout)
        caught = rc != 0 and "test result: FAILED." in out
        status = "caught" if caught else ("passed_despite_fault" if rc == 0 else "build_error")
        results.append(
            {
                "name": f["name"],
                "package": f["package"],
                "test": f["test"],
                "gpu": f["gpu"],
                "status": status,
                "seconds": round(dt, 2),
            }
        )
        if caught:
            print(f"  CAUGHT [{f['package']}] {f['name']} ({dt:.1f}s)")
        else:
            failed += 1
            label = "MISSED (test still passed!)" if rc == 0 else f"BUILD/RUN ERROR (rc={rc})"
            print(f"  FAIL   [{f['package']}] {f['name']} — {label} ({dt:.1f}s)", file=sys.stderr)
            for line in out.strip().splitlines()[-15:]:
                print(f"    | {line}", file=sys.stderr)

    elapsed = time.monotonic() - t_start
    print(f"Fault check complete: {len(selected) - failed}/{len(selected)} caught in {elapsed:.1f}s.")
    if args.json_out:
        Path(args.json_out).write_text(
            json.dumps({"total": len(selected), "caught": len(selected) - failed, "results": results}, indent=2) + "\n",
            encoding="utf-8",
        )
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
