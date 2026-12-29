#!/usr/bin/env python3
"""Unified 15-subsystem cross-engine benchmark runner (Rust origin/main vs Venom origin/venom).

Examples:
  python3 -B tests/bench/run.py --list
  python3 -B tests/bench/run.py --dry-run --rust-home /tmp/pe-rust-main
  python3 -B tests/bench/run.py --subsystems physics,audio,assets --only venom --quick --out target/bench-smoke
  python3 -B tests/bench/run.py --subsystems all --rust-home /tmp/pe-rust-main --repeats 2 --out target/bench-report
"""
from __future__ import annotations

import argparse
from pathlib import Path
import sys
import time
from typing import Any, Dict, List

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

from common import (  # noqa: E402
    BenchContext,
    DEFAULT_RUST_HOME,
    ROOT,
    build_report,
    discover_browser_env,
    discover_node,
    execute_subsystem,
    make_default_engines,
    render_markdown,
    write_reports,
)
from suites import ALL_SUITES, GUARD_SUITES, select_suites  # noqa: E402


def print_list() -> None:
    print("PsychoEngine 15-Subsystem Performance Parity Benchmark Suite")
    print("=" * 98)
    print(f"{'#':>2}  {'Key':<15} {'Subsystem':<30} {'Primary Metric':<30} {'Unit':<8}")
    print("-" * 98)
    for spec in ALL_SUITES:
        print(
            f"{spec.index:2d}  {spec.key:<15} {spec.name:<30} "
            f"{spec.primary_metric:<30} {spec.primary_unit:<8}"
        )
        print(f"    Surfaces: {' | '.join(spec.surfaces)}")
        print(f"    Reuses:   {', '.join(spec.reuses)}")
    if GUARD_SUITES:
        print("-" * 98)
        print("Opt-In Frame-Budget & Guardrail Suites (--guards or --subsystems frame_budget)")
        print("-" * 98)
        for spec in GUARD_SUITES:
            print(
                f"{spec.index:2d}  {spec.key:<15} {spec.name:<30} "
                f"{spec.primary_metric:<30} {spec.primary_unit:<8}"
            )
            print(f"    Surfaces: {' | '.join(spec.surfaces)}")
            print(f"    Reuses:   {', '.join(spec.reuses)}")
    print("=" * 98)
    print(
        "Select with: --subsystems all | --guards | --subsystems frame_budget | "
        "--subsystems physics,audio,assets | --subsystems 1,2,9"
    )


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Permanent 15-subsystem cross-engine benchmark suite (Rust vs Venom, Native & Wasm).",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="list all 15 charter subsystems, primary metrics, and reused drivers, then exit",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="validate prerequisites, artifacts, and ABBA schedule without executing benchmarks",
    )
    parser.add_argument(
        "--subsystems",
        default=None,
        help="comma-separated subsystem keys or 1-based indices, 'all' (15 charter suites), or 'guards' (default: all)",
    )
    parser.add_argument(
        "--guards",
        action="store_true",
        help="run opt-in frame-budget & upload-attribution guard suites (or append them to --subsystems)",
    )
    parser.add_argument(
        "--only",
        choices=["both", "venom", "rust"],
        default="both",
        help="run both engines in ABBA order (default) or a single engine for smoke/baseline runs",
    )
    parser.add_argument(
        "--rust-home",
        type=Path,
        default=DEFAULT_RUST_HOME,
        help=f"Rust origin/main checkout root (default: {DEFAULT_RUST_HOME})",
    )
    parser.add_argument(
        "--rust-engine",
        type=Path,
        help="Rust CLI binary (default: <rust-home>/target/release/engine)",
    )
    parser.add_argument(
        "--venom-home",
        type=Path,
        default=ROOT,
        help="Venom origin/venom checkout root (default: repository root)",
    )
    parser.add_argument(
        "--venom-engine",
        type=Path,
        default=ROOT / "target/release/engine",
        help="Venom CLI binary (default: target/release/engine)",
    )
    parser.add_argument(
        "--rust-client",
        type=Path,
        help="Rust Wasm client directory (default: <rust-home>/target/client)",
    )
    parser.add_argument(
        "--venom-client",
        type=Path,
        default=ROOT / "target/client",
        help="Venom Wasm client directory (default: target/client)",
    )
    parser.add_argument(
        "--rust-client-threaded",
        type=Path,
        help="Rust threaded Wasm client directory (default: <rust-home>/target/client-threaded)",
    )
    parser.add_argument(
        "--venom-client-threaded",
        type=Path,
        default=ROOT / "target/client-threaded",
        help="Venom threaded Wasm client directory (default: target/client-threaded)",
    )
    parser.add_argument(
        "--rust-native-player",
        type=Path,
        help="Rust desktop player binary (default: <rust-home>/target/native/psychoengine-player)",
    )
    parser.add_argument(
        "--venom-native-player",
        type=Path,
        default=ROOT / "target/native/psychoengine-player",
        help="Venom desktop player binary (default: target/native/psychoengine-player)",
    )
    parser.add_argument(
        "--rust-web",
        type=Path,
        help="optional pre-exported Rust city web root (reused by rendering/Wasm suites)",
    )
    parser.add_argument(
        "--venom-web",
        type=Path,
        help="optional pre-exported Venom city web root (reused by rendering/Wasm suites)",
    )
    parser.add_argument(
        "--repeats",
        type=int,
        default=None,
        help="ABBA blocks per subsystem (default: 2 full / 1 quick; each ABBA block runs 2 samples/engine)",
    )
    parser.add_argument(
        "--quick",
        action="store_true",
        help="reduced inner iteration counts for fast smoke verification",
    )
    parser.add_argument(
        "--browser",
        action="store_true",
        help="enable full Chromium WebGPU rendering passes (city-parity.mjs)",
    )
    parser.add_argument(
        "--channel-tolerance",
        type=int,
        default=0,
        help="maximum per-channel pixel difference tolerated for rendering parity (default: 0)",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=ROOT / "target/bench-report",
        help="output directory for report.json, report.md, and caches (default: target/bench-report)",
    )
    parser.add_argument(
        "--fail-on-regression",
        action="store_true",
        help="exit non-zero if any subsystem reports PRIORITY >10%% regression",
    )
    return parser


def main(argv: List[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.list:
        print_list()
        return 0

    try:
        if args.guards and args.subsystems is None:
            selected = select_suites("guards")
        else:
            selected = select_suites(args.subsystems or "all", include_guards=args.guards)
    except ValueError as exc:
        parser.error(str(exc))

    repeats = args.repeats if args.repeats is not None else (1 if args.quick else 2)
    if repeats < 1:
        parser.error("--repeats must be >= 1")

    engines = make_default_engines(
        rust_home=args.rust_home,
        rust_engine=args.rust_engine,
        venom_home=args.venom_home,
        venom_engine=args.venom_engine,
        rust_client=args.rust_client,
        venom_client=args.venom_client,
        rust_client_threaded=args.rust_client_threaded,
        venom_client_threaded=args.venom_client_threaded,
        rust_native_player=args.rust_native_player,
        venom_native_player=args.venom_native_player,
        rust_web=args.rust_web,
        venom_web=args.venom_web,
    )

    out_dir = args.out.resolve()
    ctx = BenchContext(
        out_dir=out_dir,
        cache_dir=out_dir / "_cache",
        engines=engines,
        only=args.only,
        repeats=repeats,
        quick=args.quick,
        dry_run=args.dry_run,
        browser=args.browser,
        channel_tolerance=args.channel_tolerance,
        node_bin=discover_node(),
        browser_env=discover_browser_env(),
    )

    print(
        f"[bench] Running {len(selected)} subsystem(s) | only={ctx.only} | "
        f"repeats={ctx.repeats} | quick={ctx.quick} | dry_run={ctx.dry_run}",
        flush=True,
    )
    for label in ctx.active_labels():
        av = engines[label].availability()
        print(
            f"[bench]   {label:<5}: cli={'OK' if av['engine_ready'] else 'MISSING'} "
            f"wasm={'OK' if av['client_ready'] else 'MISSING'} "
            f"threaded={'OK' if av['client_threaded_ready'] else 'MISSING'} "
            f"player={'OK' if av['native_player_ready'] else 'MISSING'}",
            flush=True,
        )

    results: List[Dict[str, Any]] = []
    started = time.perf_counter()
    total_suites = max(15, max((s.index for s in selected), default=15))
    for spec in selected:
        print(f"[bench] -> [{spec.index:02d}/{total_suites:02d}] {spec.name} ({spec.key}) ...", flush=True)
        row = execute_subsystem(ctx, spec)
        results.append(row)

        # Print concise live status line
        r_p50 = row.get("engines", {}).get("rust", {}).get("primary", {}).get("p50")
        v_p50 = row.get("engines", {}).get("venom", {}).get("primary", {}).get("p50")
        unit = row["primary_unit"]
        delta = row.get("delta_pct")
        r_s = f"{r_p50:.3f}{unit}" if r_p50 is not None else "—"
        v_s = f"{v_p50:.3f}{unit}" if v_p50 is not None else "—"
        d_s = f"{delta:+.2f}%" if delta is not None else "—"
        print(
            f"[bench] <- [{spec.index:02d}/{total_suites:02d}] {spec.key:<15} rust={r_s:<14} venom={v_s:<14} "
            f"diff={d_s:<9} status={row['status']}",
            flush=True,
        )
        # Checkpoint partial report after every subsystem
        report = build_report(ctx, results)
        write_reports(out_dir, report)

    total_s = time.perf_counter() - started
    final_report = build_report(ctx, results)
    json_path, md_path = write_reports(out_dir, final_report)

    print("", flush=True)
    print(render_markdown(final_report))
    print(f"[bench] Completed {len(results)} subsystem(s) in {total_s:.1f}s", flush=True)
    print(f"[bench] JSON report:     {json_path}", flush=True)
    print(f"[bench] Markdown report: {md_path}", flush=True)

    has_error = any(r["status"] in ("ERROR", "PARITY_FAIL") for r in results)
    has_priority = any(r["status"] == "PRIORITY >10%" for r in results)
    if has_error:
        return 1
    if args.fail_on_regression and has_priority:
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
