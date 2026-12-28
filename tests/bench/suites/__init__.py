"""Registry of all 15 Performance Parity Charter subsystem benchmark suites."""
from __future__ import annotations

from typing import Dict, List

from . import (
    animation,
    assets,
    audio,
    destruction,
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

SUITES_BY_KEY: Dict[str, object] = {spec.key: spec for spec in ALL_SUITES}

assert len(ALL_SUITES) == 15, f"Expected 15 charter subsystems, got {len(ALL_SUITES)}"
assert [s.index for s in ALL_SUITES] == list(range(1, 16)), "Subsystem indices must be 1..15"


def select_suites(selector: str) -> List[object]:
    """Resolve `all` or a comma-separated list of subsystem keys or 1-based indices."""
    tokens = [tok.strip().lower() for tok in selector.split(",") if tok.strip()]
    if not tokens or "all" in tokens:
        return list(ALL_SUITES)
    selected = []
    seen = set()
    for tok in tokens:
        spec = None
        if tok.isdigit():
            idx = int(tok)
            if 1 <= idx <= len(ALL_SUITES):
                spec = ALL_SUITES[idx - 1]
        elif tok in SUITES_BY_KEY:
            spec = SUITES_BY_KEY[tok]
        if spec is None:
            valid = ", ".join(s.key for s in ALL_SUITES)
            raise ValueError(f"Unknown subsystem '{tok}'. Valid keys: {valid}")
        if spec.key not in seen:
            seen.add(spec.key)
            selected.append(spec)
    return selected
