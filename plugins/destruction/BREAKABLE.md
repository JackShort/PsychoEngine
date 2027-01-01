# Break a finished model

Give the engine a finished building and it breaks: hits knock pieces out of it, what loses its support comes down, floors crush what they land on, and heaps of rubble stay. The model may have any number of triangles and uses [clustered detail](../../docs/clustered-geometry.md) before and after it breaks.

The pieces are made ahead of time, but the finished model stays on screen until the first piece comes off. An untouched building therefore costs what it did before.

## Cut a model

```sh
engine destruction.breakable '{"session":"SESSION","base":"REVISION","asset":"office","recipe":{"pieces":140},"health":4000}'
```

It makes the asset `office.broken` beside `office` and attaches it to every entity that shows `office`. Run it again after the model or the recipe changed. The report tells how many pieces, joins and triangles came out.

| Recipe | Default | Meaning |
| --- | --- | --- |
| `pieces` | `120` | About how many pieces to make. More pieces look finer and fall more freely. |
| `size` | | Metres of a usual piece, `[x, y, z]`, instead of `pieces`. |
| `jitter` | `0.3` | How uneven the pieces are, `0` to `0.5`. |
| `rough` | `0.45` | Metres by which the edge of a break wanders. |
| `grain` | `1.1` | Solids up to this many metres long, like bricks, stay whole. |
| `material` | `concrete` | Default weight, friction, resistance, and brittleness, as in `destruction.create`. |
| `materials` | `{}` | Map of glTF material names to physics presets (`glass`, `wood`, `brick`, `concrete`, `stone`, `metal`, `ice`, `plaster`) for multi-material models. |
| `autoMaterials` | `true` | Automatically infer per-part physics presets from glTF material names when `materials` does not override them. |
| `pattern` | `voronoi` | Fracture pattern: `voronoi`, `masonry` (running-bond bricks), `directional` (wood/beam splinters), `clustered` (dense focal zones), `radial` (concentric spiderweb rings), or `planar` (exact custom slicing planes). |
| `levels` | `0` | Multi-level clustering depth (`0` to `4`). Higher levels group touching pieces into nested parent clusters that break apart along coarse seams first and shatter into finer children on secondary impacts. |
| `clusterScale` | `2.5` | Spatial growth factor per cluster hierarchy level. |
| `ops` | `[]` | Procedural modifier stack (`anchor`, `unbreakable`, `material`, `joinStrength`, `weakPlane`, `cluster`) evaluated after cutting. |
| `paint`, `uv` | | Vertex color and texture place of the faces inside a break. |
| `rubble` | `0.5` | Share of the crushed material that stays as heaps. `0` leaves none. |
| `seed` | `1` | Another number makes other pieces. |

The model needs no preparation. The cutter finds its separate solids, closes every cut, and keeps small solids whole, so a break runs around the bricks. It measures where pieces touch to know what carries what. Things that lie on the ground and rise little stay in place: a floor slab, steps, the lowest course of a wall, an old heap with the bits on it. A model with a skeleton or blend shapes cannot be cut.

`{"attach":false}` only makes the asset. By hand, an entity needs both forms in its Visual and one component:

```json
{
  "Visual": {
    "kind": "model", "asset": "office", "form": "whole",
    "parts": [{"kind": "model", "asset": "office.broken", "form": "broken"}]
  },
  "PluginData": {"destruction.Breakable": {"model": "office.broken", "health": 4000}}
}
```

A part without a `form` has that of its parent. Parts with the form `whole`, such as signs and lamps, vanish when the building breaks.

| `destruction.Breakable` | Default | Meaning |
| --- | --- | --- |
| `model` | | The asset with the pieces. |
| `health` | `1000` | Damage that wears the whole building out. |
| `reserve` | `2.5` | How many times its usual load a join bears. Lower values fall sooner. |
| `collapse` | `0.3` | Share of the health at which the rest comes down. `0` keeps what still has support. |
| `collision` | `true` | Whether what is left replaces the entity's own body. |
| `impactDamage` | `true` | Automatically fracture when heavy/fast external physics bodies collide with the model. |
| `impactThreshold` | auto | Optional impulse threshold (N·s) above which external collisions apply damage. |
| `impactScale` | auto | Optional damage-per-excess-impulse multiplier for collision fracturing. |
| `impactRadius` | auto | Optional impact radius (m) for collision damage. |
| `debris` | `true` | Automatically emit GPU cosmetic shards, dust, and water-entry splashes on breaks. |
| `propagation` | `0` | Strain propagation factor (`0` to `4`) across neighboring standing joins. |
| `clusterStrength` | `1.8` | Intra-cluster join strength multiplier per hierarchy level. |
| `removeAfterTicks` | `0` | Optional sleep-removal delay (ticks) after which resting chunks crumble into rubble heaps. |
| `clusterGroup` | | Optional Cluster Union group name welding adjacent breakable entities into one shared structural load graph. |

## Use it in a game

```js
const stone = f.plugin("destruction").methods
stone.strike("shell-" + f.tick, {point: hit, radius: 5, damage: 300, cause: shooter})
const {health, falling} = stone.condition({target: "office"})
```

- `strike` damages everything breakable within `radius` of `point`. Add `target` to hit only one building, which then takes all of the damage however little of it is near. With `to`, the blow runs along a line, for a rail or a beam. `impulse` in newton seconds throws the pieces. Without it they fly just clear of the wall.
- `applyField` / `cancelField` / `fields` apply immediate or scheduled spatial fields (`uniform`, `sphere`, `box`, `slab`, `cylinder`, `ray` with `none`/`linear`/`quadratic` falloff) in modes `strain`, `impulse`, `radialVelocity`, `crumble`, `anchor`, `releaseAnchor`, `wake`, `sleep`, and clearance-checked partial `repair`.
- `union` / `unweld` / `unions` dynamically weld or detach multiple breakable entities in a shared Cross-Entity Cluster Union so support and collapse propagate across entity seams.
- `cacheRecord` / `cachePlay` / `cacheSeek` / `cacheStop` / `cacheLoad` / `cacheExport` / `caches` record deterministic destruction cache tracks and replay or scrub them forward/backward with zero rigid-body physics overhead.
- `pauseWrecks` takes `{paused: true}` to hold all live buildings at their last completed tick. Pass `{paused: false}` to resume on the next Wreck tick. `wreckClock({})` returns `{paused, tick}`. Repeating a setting has no effect. Scripts, camera motion and the rest of the world keep running.

  A hold freezes loose bodies, impacts, settling, live debris, scheduled fields, cleanup deadlines and recording. A save preserves the hold and pending work. New changes to live buildings, including strikes, repairs and field cancellations, return `BUSY`. Existing cache playback can still run, loop or seek. Playback skips cues crossed during a hold so they do not arrive in a burst on resume.
- `inspectBreakable` inspects live structural load ratios (`force / strength`), piece states, cluster hierarchy IDs, active lump colliders, and ready-to-render `debugLines` for `debug-draw` overlays without mutating intact models.
- `condition` returns `health`, `most`, `standing`, `pieces`, `moving`, `top` in metres above the entity, `broken` and `falling`.
- `collapse` brings a building down at once. `repair` makes it whole again.
- `breaks` returns up to 64 rows after a sequence number, oldest first, for dust, sound and damage to units. Each has a `kind`, `point`, `size` in metres, `volume` in cubic metres, `speed`, `cause` and per-piece `material`. The last 512 rows are kept, and when `debris: true` they automatically feed the 3-pass WebGPU cosmetic debris and water-splash pipeline.

| Kind | When |
| --- | --- |
| `hit` | A blow that broke nothing yet. |
| `loose` | A lump came off. |
| `crumble` | A piece turned into rubble. |
| `land` | A lump hit something at 3 m/s or more. |
| `collapse` | The rest began to come down. |

[breakable.game.venom](examples/breakable.game.venom) reads them for dust.

### Inspect a collapse while the camera still moves

Call `holdWrecks` with `{on: true}` before any blows in a tick. Repeating the same setting has no effect. The last completed pose and debris age stay visible while scripts, the camera, assemblies and the shared physics solver continue.

`holdWrecks` stops live building simulation, scheduled fields, cleanup, cache recording **and playback**. Queries still work. Other breakable commands return `BUSY` (10). Save any planned impacts in your game until you send `{on: false}`. The next Wreck tick runs immediately, with deadlines, notice timestamps and command `effective` ticks excluding the held time. Saves and replays preserve this clock.

If loose chunks already have bodies in shared physics, `holdWrecks` returns `BUSY` and leaves the simulation running. Set `game.pluginConfigs.destruction.looseBodies` to `0` for unrestricted inspection with this command. Venom's `pauseWrecks` option also holds active shared bodies and lets existing cache playback continue independently. Resume each hold with the command that started it.

The damage of a blow comes off the building's health in full. It is spread over the pieces in reach and spills over to the next ones when these are worn out. A building also loses the health of what falls off it.

A building breaks the same way in the browser and in the desktop player, so a recording of one plays on the other. `scripts/animation-parity.sh collapse_parity pe-destruction` shoots a tower down on both and compares all of it. The plugin's `clippy.toml` keeps out the functions that round differently from system to system, such as `f32::powf`.

## What it costs

- A building that was never struck takes no time, no GPU debris packets, no active broken TLAS nodes, and nothing in a save.
- A loose lump uses a single convex hull for 1-part fragments or a multi-convex compound collider (`Shape::Compound`, up to 128 parts) for multi-part chunks so concave arches and L-walls keep their openings while falling. `looseBodies` in `game.pluginConfigs.destruction` caps active rigid bodies (`160` by default); overflow lumps fall analytically against the ground.
- Loose lumps and what is left standing keep the `layer`, `mask`, `overlaps` and `surface` of the entity's own body. A `repair` field puts no piece back where a body stands that the entity collides with.
- What came to rest becomes part of the building's static body and costs no more than a wall. When its support goes, it falls again (or optionally crumbles into rubble after `removeAfterTicks`).
- Navigation automatically detects in-place static shape replacement (`replace_own`) and incrementally rebakes breached walls and collapsed rubble into the walkable NavMesh under `rebakePerTick`.
- Mesh tracing (`traced`) pre-builds shared per-piece BLASes with inactive TLAS slots while intact, then withdraws the whole hull and refits only moved rigid pieces dynamically in the TLAS per frame (emitting zero updates at rest).
- Multiplayer `mode: "projected"` quantizes broken piece transforms compactly into the shared `TickSlab` (omitting standing identity pieces, going dormant at rest with 0 bytes/tick, and respecting spatial relevancy).
- On the graphics card, the pieces of a building take room for clusters only while it is broken. Copies of a model share its geometry. While the building is in view, the shape its pieces would have at that distance [loads ahead](../../docs/clustered-geometry.md#what-stays-in-memory), so the first hit does not show a coarse one.
- Entities with a breakable model may be scaled. All copies of one size share the same tables.

## Limits

- One model has at most 4,096 pieces (up to 256 largest pieces are dynamically mesh-traced in the TLAS per broken instance; smaller fragments still cast shadows and probe occlusion).
- The [assemblies](RUNTIME.md) of `destruction.compile` are another tool, for a few hand-made parts that a game script controls one by one.
