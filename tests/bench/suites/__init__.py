"""Registry of all 15 Performance Parity Charter subsystem benchmark suites plus opt-in guard suites."""
from __future__ import annotations

from typing import Dict, List

from . import (
    animation,
    assets,
    audio,
    destruction,
    frame_budget,
    gameplay,
    lighting,
    memory,
    multithreading,
    native_vs_wasm,
    navigation,
    particles,
    physics,
    rendering,
    streaming,
    terrain,
)

ALL_SUITES = [
    rendering.BENCHMARK,        # 01. Rendering
    physics.BENCHMARK,          # 02. Physics
    animation.BENCHMARK,        # 03. Animation
    destruction.BENCHMARK,      # 04. Destruction
    particles.BENCHMARK,        # 05. Particle & volumetric effects
    lighting.BENCHMARK,         # 06. Lighting
    terrain.BENCHMARK,          # 07. Terrain & geometry
    navigation.BENCHMARK,       # 08. Navigation
    audio.BENCHMARK,            # 09. Audio
    assets.BENCHMARK,           # 10. Asset processing
    streaming.BENCHMARK,        # 11. Scene loading & streaming
    gameplay.BENCHMARK,         # 12. Gameplay execution
    memory.BENCHMARK,           # 13. Memory management
    multithreading.BENCHMARK,   # 14. Multithreading
    native_vs_wasm.BENCHMARK,   # 15. Native & WebAssembly execution
]

GUARD_SUITES = [
    frame_budget.BENCHMARK,     # 16. Frame Budget & Upload Guards (opt-in / --guards)
]

ALL_REGISTERED_SUITES = [*ALL_SUITES, *GUARD_SUITES]
SUITES_BY_KEY: Dict[str, object] = {spec.key: spec for spec in ALL_REGISTERED_SUITES}

assert len(ALL_SUITES) == 15, f"Expected 15 charter subsystems, got {len(ALL_SUITES)}"
assert [s.index for s in ALL_SUITES] == list(range(1, 16)), "Subsystem indices must be 1..15"


def select_suites(selector: str, *, include_guards: bool = False) -> List[object]:
    """Resolve `all`, `guards`, or a comma-separated list of subsystem keys or 1-based indices.

    `all` preserves backward compatibility by selecting the 15 Performance Parity Charter suites.
    Pass `guards`, `frame_budget`, or `include_guards=True` to include opt-in guardrail suites.
    """
    tokens = [tok.strip().lower() for tok in selector.split(",") if tok.strip()]
    selected: List[object] = []
    seen = set()

    def _add(spec: object) -> None:
        if spec.key not in seen:
            seen.add(spec.key)
            selected.append(spec)

    if not tokens:
        for spec in (GUARD_SUITES if include_guards else ALL_SUITES):
            _add(spec)
        return selected

    for tok in tokens:
        if tok == "all":
            for spec in ALL_SUITES:
                _add(spec)
            continue
        if tok == "guards":
            for spec in GUARD_SUITES:
                _add(spec)
            continue
        spec = None
        if tok.isdigit():
            idx = int(tok)
            if 1 <= idx <= len(ALL_REGISTERED_SUITES):
                spec = ALL_REGISTERED_SUITES[idx - 1]
        elif tok in SUITES_BY_KEY:
            spec = SUITES_BY_KEY[tok]
        if spec is None:
            valid = ", ".join(s.key for s in ALL_REGISTERED_SUITES)
            raise ValueError(f"Unknown subsystem '{tok}'. Valid keys: {valid} (or 'all', 'guards')")
        _add(spec)

    if include_guards:
        for spec in GUARD_SUITES:
            _add(spec)
    return selected
