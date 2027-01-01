# Notices about lost quality

When a limit makes the picture worse than the project asked for, the engine says so in a sentence: what is lost, why, and what to change. Nothing has to be turned on.

```json
{"kind": "detail_cut",
 "message": "Clustered models draw 1.5 times coarser than asked: the detail in view does not fit in the 512 MiB of graphics memory kept for it.",
 "hint": "Raise game.budgets.rendering.geometryPoolMiB, or the clustered.pixelError of the densest models."}
```

## Where they appear

* `render.capture`, `render.sweep` and `view.diagnose` return them as `notices`, each once for all views. A sweep has them on every tile. The field is absent when nothing is lost.
* A running desktop game writes a line that starts with `picture:` to standard error once a loss has lasted for ten reports, about 320 frames. Every kind is told once. A [crash report](native-player.md) keeps the last such lines too.
* `inspect` of the desktop player has them under `metrics.graphics.notices`, and `renderer.report().notices` in the page.

Models that ask for clusters and can't have them are also [warnings of `build.create`](clustered-geometry.md), before anything runs.

## Kinds

| `kind` | What it means |
| --- | --- |
| `memory_cut` | Other programs use the card, so a [memory pool](graphics-memory.md) got less than the project asked for |
| `detail_cut` | All clustered models are coarser, because their pages don't fit in memory or their triangles don't fit in the frame |
| `detail_waiting` | The named models draw a coarser shape until their pages are loaded |
| `placements_cut` | Some placements draw their coarsest shape, because the frame ran out of triangles |
| `models_not_clustered` | The named models asked for clusters and kept whole levels |
| `cloth_stiff`, `hair_stiff` | [Live cloth or hair](cloth.md#settingslivecloth) of the named models stays still. In a capture it always does |
| `cloth_detail_stiff`, `hair_detail_stiff` | The same for the fine mesh only, which shows near the camera |
| `maps_cut` | Materials on screen draw from smaller maps than they ask for |
| `tiles_off` | [Virtual textures](virtual-texturing.md) can't stream |
| `lamps_cut` | More lamps meet in one place than can light it |
| `lamp_shadows_cut` | Lamps found no room in the [shadow atlas](local-shadows.md) |
| `lamp_shadows_waiting` | Lamps have tiles and use simpler shadows while their maps update |
| `decals_cut` | More decals overlap than one place can hold |
| `particles_left_out` | A capture shows one moment, and the particles of the named [emitters](../plugins/vfx/README.md) live on the graphics card |
| `cloth_left_out` | The named entities have a sheet or a garment of the [cloth plugin](../plugins/cloth/README.md), which the players do not draw yet |
| `past_left_out` | A capture of the browser does not play fire, smoke, live cloth and hair up to its moment |
| `rays_simplified` | [Traced](mesh-tracing.md) light sees boxes in place of the models |

`visuals.refinement.waiting` lists the models behind `detail_waiting` with their missing pages, and `errorScaleCause` is `"pool"` or `"output"` while `errorScale` is above 1.

`packages/render/src/notices.blood` makes the sentences from the finished report and nothing else. A new limit needs its number in the report and a few lines there.
