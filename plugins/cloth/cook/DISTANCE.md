# Changing the detail of a cosmetic surface

An agent can keep one model and one entity while varying the cost of an indexed simulation. The [installed test](../tests/tiers.py) exercises a curved tear, a signed normal offset, two independent owners and a tapered cape with two UV islands. Run it in a fresh isolated session with `python3 -B tests/tiers.py` from the package root. The [Python cooker](handoff.py) prepares the two physical meshes offline. The six installed recipe methods support direct single-density assets. Neither tool needs a plugin-specific engine change.

## Prepare the records

Run from this directory with Python 3.9 or later. This example uses existing helpers and needs no network access.

```python
from example import curved
from handoff import refine_pair
from curves import refine
from fabric import bind

panel = refine_pair(
    curved(), lower={"triangles": 42},
    near=6, far=12, distant=[16, 22],
    lower_steps=2, lower_iterations=1, marker="p2_4",
    material={"preset": "canvas"},
    attachments=[{"id":"port","group":"port"},
                 {"id":"starboard","group":"starboard"}],
    fabric={"wind":[1.2,0,4.8],"climate":[0,0,0],"advection":0,"terrain":False})
cloth = refine(panel, segments=3)
operation = bind(cloth, "flag")
```

Review `cloth["tiers"]` and `cloth["report"]`. Pass the records to [the project preflight](../examples/plan.psy) before applying the operation. If the owner already has other plugins, supply its complete existing Extensions value as the third argument to `bind`. The hook and its queries have independent fuel reservations. The planner reports maximum work, bytes, casts and vertex counts across the declared levels. Its optional probe forces both transitions. Include all interacting actors in that probe.

[Refinement](curves.py) subdivides each original triangle into 4, 9 or 16 smaller faces. It fits a bounded cubic on suitable edges and skips ambiguous continuations. Closed stitch pairs use shared tangents. Open segments use independent geometry. The original simulation keeps its mass, anchors and reaction loads. Two fully pinned endpoints keep their edge straight. The method requires an unreduced upper mesh. It rejects an existing imported stream because that stream cannot accept new vertices. Use [model](../examples/yard/loom.py) to cook and bind the new geometry, or omit refinement when a detailed render mesh already exists. To use two physical densities with a detailed source, supply both `upper` and `lower` reductions. The high and low render faces, UV islands and order must agree.

The lower mesh must retain a subset of upper points, every active anchor and both sides of every tearable seam. The cooker checks the shared points and the inverse mappings. The projector transfers the exact velocity, position, current attachment target, damage history, airflow filter and active material edits at retained points. It reconstructs omitted points using signed offsets and the derivative of the face normal. Reduction discards high-frequency motion at those omitted points. The following solve may introduce a physical difference even when motion history is continuous. Use a representative route to select the lower step budget.

## Choose the distance at runtime

Pass metres through a public command in the project's Psychoscript. Keep a distinct key per owner. The following fragment assumes a known actor named `flag` and project-supplied distance in `f.state`.

```js
const e = f.extension("cloth")
if (f.results.detail && !f.results.detail.accepted) f.state.refused = true
const previous = e.methods.representation({target:"flag"})
e.methods.setDistance("detail", {target:"flag",distance:f.state.distance})
```

An authoritative surface declines the command. A cosmetic change cannot apply gameplay forces. Treat all quality readings as presentation diagnostics. Commands run before integration. A query observes the prior committed tick. Several distance writes in one tick resolve once using the last value. The upper solver becomes active at or inside `near`, the lower at or outside `far`. The optional distant pair is [exit, entry] in metres with `far <= exit < entry`. A missing pair disables the distant policy. `representation` reports `ready`, `tick`, `instance`, `authority`, thresholds, distance, steps, iterations and the following modes.

| Mode | What runs |
| --- | --- |
| 0 | No active indexed range for this owner |
| 1 | Upper physical mesh using authored substeps and iterations |
| 2 | Reduced physical mesh using authored lower substeps and iterations |
| 3 | Reduced mesh with one substep and one iteration. This preserves the authored render mesh, damage and attachments when no safe clip is available. |
| 4 | Verified cosmetic clip sample. The next ordinary tick resumes from its recorded final velocity. No physical solve is performed for this sample. |

A failed clip check selects mode 3. The `refusal` field distinguishes missing playback (1), stale solver or binding (2), wrong tick (3), discontinuity (4), stitch mismatch or load-driven tearing (5), moving placement or rebasing (6), missing motion data (7), damaged sample (8), environmental interaction (9), incompatible mounting (10), changed starting state (11), and excessive displacement or velocity (12), and an invalid integer sample or conflicting formats (13). Zero indicates that no clip failed. A malformed *asset* such as an invalid transfer map still fails the tick. This is independent of the optional clip fallback.

## Capture and reuse

Set `capture=True` in the recipe for a recording run. Use [decode](../examples/cache.mjs) on the exported player's committed ticks with an object mapping owner IDs to exactly bound assets. A cache holds `solver:102`, integer `first` and `last` and one frame per tick in `frames`. Preserve the sealed build, asset hashes, recording and environment alongside the samples.

Use `clipFrame(cache, "flag", tick)` on the captured frames before serializing them. It preserves the exact f32 bit patterns of positions and velocities, including negative zero. A cut, topology change, unknown solver or missing velocity makes a sample ineligible. The helper returns one ClipFrame record. Initialize the actor with `{enabled:false,words:Array(896).fill(0)}` at `Extensions.cloth.ClipFrame`. A project may supply a bounded table of accepted samples. When an entry is unavailable, leave the lower live solver active.

```js
const frame = frames[f.tick]
if (frame) e.write("flag", "ClipFrame", frame)
else e.write("flag", "ClipFrame", {enabled:false})
```

An enabled record has 896 u32 lanes. Lanes 0–7 carry version 1, solver, topology, binding, tick, count and two checksums. Lanes 8–17 store current and previous XYZ origins, XYZ wind and pressure using IEEE 754 binary32 bits. Lanes 18–24 hold event count, discontinuity, two damage masks and three pin masks. Lanes 25–31 and every unused point must be zero. Starting at lane 32, each of 96 points consumes nine words for current XYZ, previous XYZ and final XYZ velocity. The guest rejects nonfinite values. See [the packing test](../tests/clip.mjs).

For a single preloaded sample without gameplay writes, `distantSample(cache, "flag", tick)` supplies equivalent `Playback` and `ClipMotion` fields. Do not enable both formats at the same time. Core-191 rounds gameplay numbers to eight places after the decimal point. A rounded clip can trigger the live fallback. The integer representation avoids rounding while keeping all changes inside the public component API. The 60 KiB gameplay script limit applies to inline sample tables. Keep full recordings outside game scripts.

Only adjacent whole ticks on a static, unrotated owner with fixed owner-local pins are eligible. The lower simulation must have exactly the recorded history and complete explicit wind vector. A fixed pose can have an already torn seam or released mount. Scene, body, terrain and self contacts, spatial weather, moving pins, rebases and automatic break loads use the live path. A pluck, changed material or new cut invalidates an incompatible sample. Scalar checksums catch stale trusted project data and do not authenticate packages. Use normal package integrity and project permissions. For standalone retiming and shutter interpolation use ordinary playback on a separately bound single-density asset.

## Development channels

Each active range sends 64 bytes to `qualityTrace` with the owner, tick, topology, binding, physical count, chosen density, mount mask, event count, edit count, marker position and velocity before integration, plus hashes of the edits and events. `qualityError` adds 48 bytes with prior topology, retained count and maximum and RMS round-trip error in metres and m/s. Those errors precede the new solve. During capture `qualityMotion` adds 1,568 bytes per requested owner. Two four-word headers contain tick, owner, topology, binding, starting checksum, ending checksum, physical count and solver. The remaining 96 float4 rows hold final velocity in XYZ.

The normal deformation packet stays at 22,016 bytes per active indexed owner. In a reconstructed lower presentation, word 3 of slot 4 is `2 | (displayCount << 8)`. The first physical points still own constraints, diagnostics and contacts. Omitted upper points use the unused tail up to the display count. At slots 672–1183 the numeric first lane becomes `256 + x + 96*y + 9216*z` for display corners x, y, z. Version 1 retains ordinary physical face IDs. The `edgeCurves` channel uses 2,080 bytes per occupied row through the final curved owner. Its first two rows carry the owner, topology, binding, amount and masks of held stitches. The remaining 512 words select four seven-bit node indices and a high four-bit interpolation fraction in twelfths. Zero selects the original projection.
