# Cloth and fitted garments

Use `models.prepare` to make a reusable textile panel. It can hang in the scene, follow a [character socket](characters.md), or play alongside an existing body animation. Preview with `dryRun:true` and inspect `details.report.preparation.drape` before publishing the asset. This uses the standard [model](models.md) pipeline, clip controls, coarse geometry, streamed geometry, previous weights for motion vectors and native pose inspection.

## Cook and dress

These commands create a lined silk panel and attach it to an existing character. Set `BODY` to the ID of the fitted body and take the values of `collar` from it. `REV` is the `revision` of `session.attach`, and later the `revision` that the edit before returned. The collar needs a node or role, the local offset in metres and its XYZW rotation. Use the parent's fitted bind axes to express these values. A typical local coordinate system has +X across the top seam, −Y down and −Z facing out from the wearer's back.

```sh
pe --session "$SID" models.prepare --base "$REV" --id mantle --key make-mantle \
  --author "Wardrobe study" --license "Original panel" --distribute false \
  --settings '{"coarseTriangles":214,"threshold":121}' --geometry '{
    "kind":"drape", "width":0.364, "hem":0.798, "length":1.082, "segments":[26,18],
    "fabric":"silk", "color":"#7e233a", "pleats":4.12, "depth":0.026, "wrap":0.023, "trail":0.218,
    "trim":{"color":"#ddb983","width":0.034},
    "supports":[
      {"a":[0,-0.246,0.12],"b":[0,-0.58,0.09],"radius":0.162},
      {"a":[0,-0.648,0.104],"b":[0,-0.85,0.166],"radius":0.208}
    ],
    "motion":{
      "name":"flutter", "seconds":2.4, "samples":20,
      "wind":[0.31,0.33,-3.26], "gust":[4.42,0.63,-2.93]
    }
  }'
PROFILE='{"sockets":{"collar":{"node":"spine","offset":[0,0.4,-0.165],"rotation":[0,0,0,1],"accepts":["cape"]}}}'
PARTS='{"mantle":{"asset":"mantle","socket":"collar","kind":"cape","clips":{"flutter":"wave-cloth"}}}'
pe --session "$SID" models.character --id "$BODY" --profile "$PROFILE" --parts "$PARTS" --table fit --lod fine
```

The fit is good if `compatible` is true, `rows[0].complete` is true and `rows[0].crossingPartTriangles` is 0. Otherwise move the collar and look again. Then build the dressed model:

```sh
pe --session "$SID" models.assemble --base "$REV" --id guide --source "$BODY" \
  --profile "$PROFILE" --parts "$PARTS" --key dress-guide
```

Set the resulting model as an actor's visual. To play the gait and garment together, set both from the game's `step`. The script can vary the layer's weight or speed, choose another start phase or use the same material and panel without motion.

```venom
@derive(std.Json)
struct Layer { clip: str, weight: f32, additive: bool, speed: f32, seconds: f32 }
@derive(std.Json)
struct Motion { layers: Vec<Layer> }

pub fn step(mut _s: State, mut f: pe.Frame) {
    f.set_clip("pilot", "walk_inplace")
    f.set_seconds("pilot", f.tick.to_f32() / 60.0f32)
    f.set_field("pilot", "animation", Motion { layers: [Layer {
        clip: "wave-cloth", weight: 1.0f32, additive: true, speed: 0.0f32
        seconds: (f.tick % 144u32).to_f32() / 60.0f32
    }] })
}
```

The socket inherits body motion. A socket part's optional `clips` maps source clip names to unique character action names. These clips may only animate morph weights on the selected donor pieces. The assembler redirects channels, copies only their keys and omits the donor's other tracks and markers. A missing target, mixed transform track or conflicting action fails selection. Replacing or detaching the part reassembles from the recorded source.

## Pattern and solver

| Property | Default | Meaning |
| --- | --- | --- |
| `width`, `hem`, `length` | 0.48, 0.76, 0.94 | Pin span, lower span and nominal drop in metres. Each accepts 0.04–10. |
| `segments` | [24,16] | 4–48 columns by 4–32 rows. The whole first row is pinned. |
| `pleats`, `depth` | 3.5, 0.025 | Fold count up to half the columns and nominal depth up to 20% of the smallest dimension. |
| `wrap`, `trail` | 0.035, 0.24 | Forward curl at the sides and backward sweep at the bottom. Maximum 48% of width and 100% of length. |
| `fabric`, `color` | linen, #ffffff | Silk, linen, wool or leather in lowercase. Controls compliance, damping, grain, roughness and sheen. Use an RGB hex tint. |
| `trim` | absent | Facing with a raised edge and stitch detail. Width in metres from 1 mm to 23% of the smallest dimension. |
| `supports` | [] | Up to eight socket-local capsules. Endpoints within ±25 m, radius 0.001–10 m. Coincident endpoints define a sphere. A pin inside a support fails cooking. |
| `motion` | absent | Omit for a fixed shape. An empty object requests the default 2.4 s `flutter` cycle with 16 sampled shapes. |
| `motion.seconds`, `motion.samples` | 2.4, 16 | 0.5–8 seconds, 4–32 shapes. Reduce duration, segments or supports if the 55 million solver work estimate is exceeded. |
| `motion.wind`, `motion.gust`, `motion.gravity` | [0,0,−2.6], [2.2,0.32,−2.5], 9.81 | Constant and periodic accelerations per local axis, up to ±32 m/s². Gravity acts along −Y and accepts 0–39.24 m/s². |

Pass `settings.surface` to use a licensed project surface. An untrimmed panel preserves its maps. Trim bakes the facing into each resolution of an opaque surface. Without a source surface the cooker generates the weave, normal response and roughness. Normal model derivation and distribution checks apply to the assembled character and all inputs.

The cooker advances at a fixed rate of at least 90 Hz. Two cycles settle the fabric before one capture cycle. Six alternating constraint sweeps resolve warp, weft, shear, bending and capsule support, with long-range restraints to the seam and weak directional recovery across the weave. Sparse controls receive 32 extra relaxation sweeps. A periodic cubic B-spline blends at most four sampled shapes at once, with matching position and derivative at the loop seam. Playback samples the resulting clip. There is no ongoing cloth solver state to restore or warm up on seek.

Inspect `quality` for the fixed step, projection count, number of pins, peak axial stretch and compression, maximum displacement, pin drift and support penetration. Distances use metres. Stretch uses a fractional ratio. The cooker checks the rest shape and four samples per spline segment, rejecting motion at 20% peak tensile strain. Capsule projection constrains vertices before simplification. Folds can still self-intersect. Moving bodies, other parts and intermediate playback poses require separate fit checks. Use `models.character` with `table:"fit"` on both levels at representative times. This detects proper triangle crossings and excludes coplanar contact and full containment.

## Measurement on a private body

The authoring test requires a prepared +Z biped with `spine_03` and `walk_inplace`. It reads the local asset and prepares a fresh private fixture without an acquisition or export. It checks the public call, probes the actual posed triangles to set collar depth, compares preview and publication, and records native checkpoints. The browser test reads the built WebGPU player.

In a local run on the licensed walking character, an initial 117 mm collar offset had 64 intersecting garment triangles at bind. Probing outward found clear samples at 165 mm. The final offset included a 4 mm allowance. The 513-vertex panel had 2,799 constraints and used 660 steps. At 80 phase checks the largest stretch was 2.34%, compression 2.95% and seam error below 0.000001 m. The prepared panel occupied 319,427 bytes before packaging.

At seven matched walking poses with and without the flutter layer, there were zero proper crossings in 16,100 garment triangle tests across both levels. At three measured poses, the 27 retained pins at high detail and nine at low detail stayed fixed. The largest paired hem displacement was 272 mm. At 800 × 640 in Chromium 147 on Apple Metal, compare `standard/static-59.png` with `standard/moving-59.png` and the corresponding `*-profile.png` views. The red albedo mask changed by 3,669–24,099 pixels across eight view pairs in Standard and 3,648–24,081 in Compact. Both profiles reproduced native clip weights and game digests, the collar matrix within 0.000001 and identical serialized state after seek and restore. Mask counts depend on this material, camera and renderer.

## Stock actor detail

Crowd capes and fitted saddle cloths use a separate low-cost path. The same metric patterns generate folds and differentiate the surface. Two weighted pose rows per garment respond to gait, travel, direction and wind, leaving the collar or belt fixed. The existing skin palettes carry these rows through the main, shadow, visibility and previous-pose paths. The stock materials reuse the installed cotton and leather when available. Camera cuts and replays need no extra simulation history.

Run the matched camera test twice against the same private battle content, choosing the previous and candidate `--client` directories. Pass `--compact=true` to test the other profile.

At tick 193 on a staged Four Banners build, the previous and candidate clients had the same gameplay digest, actor IDs, 200 soldiers, 40 mounts, eight vehicles, 272 palettes and 1,679,872 palette bytes. The overview used five actor draws and 202,960 triangles in each. The close rear view kept 14 draws and increased submitted triangles from 1,090,025 to 1,094,373. Reported geometry memory increased 6,008 bytes. The standard rear visible cape's unit normal spread rose from 0.178 to 0.474. The saddle blanket stayed visible in both cameras, wind changed the hem and the rider's seat, stirrup and rein errors remained zero. A jittered motion sweep on staged content also passed its roster, contact, temporal and replay assertions with 13,739 hoof and 40,483 boot samples.

The stock changes require no new downloads or asset pages. The tested candidate's Brotli-compressed Wasm was 33,770 bytes larger than the reference, including concurrent engine changes. These counters describe the sampled builds. Use the release startup and frame benchmark for timing qualification.

## Interactive presentation GPU simulation

For visual effects, garments, and hair grooms that need live physical response without disturbing deterministic 60 Hz gameplay digests or lockstep/projected replays, the renderer provides opt-in presentation-only GPU compute solvers:

### Opt-in stateful GPU particles (`world::particles::Config`)

Existing emitters stay on the stateless analytic `emit_particles` kernel unless one of these backward-compatible opt-in fields is present (omitted fields serialize identically to prior releases):

| Field | Purpose |
| --- | --- |
| `gpuSim` | Explicitly opt into the ping-pong stateful GPU compute path (`simulate_sub_particles` + `simulate_particles` in `emission.wgsl`). |
| `turbulence` | 3D divergence-free curl-noise field (`strength`, `frequency`, `scrollSpeed`). |
| `collideScene` | Real 3D collisions against the scene `BoxProxy` BVH (`acceleration`) with optional Reverse-Z `depthBuffer` fallback, `restitution`, `friction`, and `radiusScale`. |
| `attractor` | Point/vortex force center (`center`, `strength`, `radial`, `swirl`, `axis`, `radius`, `local`). |
| `ribbon` | Velocity-stretched sparks (`segments: 1`) or connected multi-segment 3D world-space ribbons (`segments: 2..16`, `width`) rendered in the shared `particles.wgsl` pass. Their length follows time at any frame rate: a ribbon spans the last `segments` ticks of 1/60 s, and a spark the flight of one tick times `stretch`. |
| `subEmitter` | Secondary impact bursts (`burstCount`, `spread`, `speed`, `color`, `lifetime`, `radius`, `onCollision`, `onWater`) allocated via an atomic sub-spawn ring cursor on collision or water entry. |
| `liquid` | All particles of the emitter [form one wet surface](liquid-particles.md) that gushes, tears and drips, lit by the scene, instead of sprites. |

Sparks and ribbons have their own brightness, so they glow in the dark. For blood, soil or debris set `sceneLight: true` in the emitter's `simulation`. It works on both kinds of emitter, analytic and stateful, and covers every sprite the emitter draws: billboards, ribbons of any length and `subEmitter` bursts. They then return the sun, sky and lamps as plain dust returns the sun and sky, and lose the hot core.

```json
{"simulation": {"sceneLight": true, "ribbon": {"segments": 1}, "subEmitter": {"color": "#5a0a0c"}}}
```

- `color`, and an actor's `tint` and `emission`, still multiply the result. Leave `emission` at 1. Do not dim it by hand for the night.
- Without the glow, a thin streak's soft edge shows and it looks slimmer by day. Set `ribbon.width`, a half-width in metres, above the particle radius if it is hard to see.
- Lamps cast shadows on these particles, from their shadow map or the box proxies. The sun does not, as for all dust.
- Without the setting nothing changes. `dust`, `smoke` and `mist` keep taking the sun and sky but no lamps.
- A scene with such an emitter draws all its particles through a second pipeline that also reads the lamps. Other scenes do not build it.

Stateful particles follow the game, not the picture. A new render size, a window resize, another anti-aliasing mode or a camera cut resets the picture's history (`f.settings.y`) and leaves live particles alone. After a loaded save, a seek, or a quality change, which opens a new renderer, every particle still alive returns at its own age and flies its path again in one frame, against the scene as it is now. Two things do not return: `subEmitter` droplets already in the air, and the part of a ribbon drawn so far. Films, stills and clips [simulate their way to each picture](cinema.md#cloth-hair-ribbons-and-droplets) and have both. An emitter with more births in flight than `capacity` may keep a different selection of them.

All stateful simulation clamps `dt` to `[0, 0.1]` (below 10 frames per second its particles slow down), draws from a PRNG seeded per birth, and stays within WebGPU portable limits (`<= 7` storage buffers, `1` depth texture, zero extra forward bindings).

### Births, spaces and hidden actors

These rules hold for every emitter with a `simulation`, analytic or stateful, in the browser and on the desktop.

**Births** are counted on every 60 Hz tick, not on every frame. A pulse gives the same particles at any presentation rate, up to `capacity`, however long the emitter was idle first and even if it rises and falls between two frames. Beyond `capacity`, births are thinned evenly over a lifetime. `rate` goes up to 20,000 per second, so one tick at `60 * n` throws `n` particles, up to 333, where the count has to change from pulse to pulse and an authored `burst` cannot. Changing the rate leaves live particles alone.

**Size and speed** can change while the game runs, along with the rate and color: `{emitter: {rate: 400, size: 3, speed: 1.7}}`. `size` (0.01 to 100) multiplies the radius, `volume` and ribbon width, and `speed` (0 to 100) multiplies `velocity` and `spread`. Both start at 1 and hold until they are set again. A particle keeps the values of its birth, so one pooled emitter can throw dust for a small foot and then for a large one while the first cloud is still in the air. `acceleration`, `drag`, `wind` and `lifetime` stay as authored. To enlarge an effect that falls under gravity, raise `speed` by the square root of `size`.

**A burst** (`burst`, 0 to `capacity`, default 0) is born whole at the moment a pulse starts, on top of the rate. The first frame that shows the pulse shows all of it, at any frame rate. Without it, a rate fills the first tick evenly, so a fast display sees a flash build up.

| Change | Starts a pulse |
| --- | --- |
| `rate` goes from 0 to above 0 | Yes, at the beginning of that tick, where the emitter was then |
| `rate` changes between two values above 0 | No. Set it to 0 for at least one tick to burst again |
| The emitter enters with its rate set: game start, spawn, level entry, a streamed area loading | Yes. With `start`, once that time has passed |
| Hidden and shown again | No. It carries on out of sight, and a pulse that starts there bursts there |
| Hidden at rate 0, then shown with a rate in one tick | Yes |
| Loaded save, seek, new renderer | No new one. A burst in flight returns at its own age |

A `burst` above `capacity` is refused. If the burst and the rate together exceed `capacity`, analytic emitters thin both evenly, burst included. Stateful ones keep the burst already in the air and refuse later births. Allow `burst + rate × lifetime`.

| | `space: "world"` | `space: "local"` (default) |
| --- | --- | --- |
| `velocity`, `spread`, `volume` | Turned by the emitter's rotation at each birth | World axes |
| `acceleration` | World axes | World axes |
| Color and opacity | Taken at birth | Analytic: the emitter's current ones. Stateful: taken at birth |
| Live particles when the emitter moves | Stay where they are | Move with it, ribbons included. `subEmitter` droplets stay where they are |
| A pulse that adds up to a fraction of a birth | The fraction is dropped when the rate returns to 0 | Rounded to the nearest whole birth. The rest carries over |

Use `space: "world"` for a directional effect on an actor that turns, and for an emitter that is moved to a new place for each burst. A local one would take the last burst along.

**Hiding, stopping and destroying** differ:

| Change | Live particles | Emission |
| --- | --- | --- |
| `rate: 0` | Finish their lives | Stops |
| `visible: false`, or a disabled body | Disappear at once, and show again if they are still alive when the actor does | Carries on out of sight |
| Destroying the actor or returning it to its pool | Gone for good | Ends. A new spawn starts empty |

**To let blood, smoke or sparks finish after the thing they came from is gone**, put the emitter on an actor of its own, without a `parent`. Give the emitter a `simulation`, place the actor at the source, and pulse the rate:

```venom
// `spray` is an entity with a Driver and an Emitter {rate: 0, simulation: {space: "world", ...}}
@derive(std.Json)
struct Burst { snap: bool, translation: [f32; 3], rotation: [f32; 4], emitter: Rate }
@derive(std.Json)
struct Rate { rate: f32 }

pub fn step(mut _s: State, mut f: pe.Frame) {
    let hit = f.pressed("action")
    if !hit { f.set_emitter_rate("spray", 0.0f32); return }
    let at = f.pose("crate")
    f.set_visible("crate", false)
    f.change("spray", Burst {
        snap: true, translation: at.translation, rotation: at.rotation, emitter: Rate { rate: 300.0f32 }
    })
}
```

Hiding or destroying `crate` does not touch `spray`. If `spray` comes from a pool, destroy it only once its `lifetime` has passed. An emitter on `crate` itself disappears with it, and so does one attached to it that has no Driver. When the actor itself has to stay, set `rate: 0` and leave it visible until the particles are gone.

A hidden emitter with a rate above 0 is in mid-flow when it shows again. Set its rate to 0 as well if it should start afresh.

An emitter without a `simulation` keeps no births. All its particles disappear as soon as its rate is 0 or its actor is hidden, so it suits steady smoke or dust and not bursts.

### Interactive XPBD cloth & Verlet hair-strand grooms (`sim_xpbd.wgsl`)

`plugins/cloth/src/xpbd.blood` (`ClothTopology`, `ClothCollider`, `ClothParams`), `plugins/cloth/src/hair_ties_groom.blood` (guide strands), `plugins/cloth/src/xpbd_sim.blood` (`XpbdClothSim`) and `plugins/cloth/src/xpbd_hair.blood` (`HairStrandGroomSim`) pair a CPU reference with the standalone WGSL compute kernel `plugins/cloth/shaders/sim_xpbd.wgsl`:

- **XPBD Cloth:** Graph-colored vertex-disjoint distance stretch constraints, bending constraints on the signed angle between neighbouring triangles (exact for flat cloth too, and a rest fold keeps its side), air forces on each triangle (drag along its normal, `dot(n, v_rel) * n`, and `lift` along its face), sphere and capsule collider push-out with Coulomb friction, pinned socket anchors, and opt-in strain-based tearing (`max_stretch_ratio`) that cleanly splits overstretched edges without NaNs or exploding vertices.
- **Hair-Strand Grooms:** Follow-the-Leader / XPBD Verlet guide-strand chains, up to 4,096 per piece, taken from the strands that the importer grows on hair cards, with head-bone root attachment lock, tunable head-velocity inertia, skull/neck/shoulder capsule push-out, wind flutter, and 4-guide smooth skinning onto render hair cards and ribbons.

#### Live renderer wiring (`PresentationSim`)

`plugins/cloth/src/live_*.blood` wires `XpbdClothSim`, `HairStrandGroomSim` and their GPU runs live into the renderer with zero overhead on ordinary scenes:

- **Automatic discovery & explicit opt-in:** Non-clustered, non-viewmodel pieces activate automatically for `Tress::Strands` hair-strand grooms (both base and streamed detail LODs when `allow_strands` is enabled) and for cloth. Cloth is every piece of a model whose settings have [`liveCloth`](#settingslivecloth), and any `Family::Fabric` piece with a cloth material tag (`cape`, `cloak`, `mantle`, `drape`, `banner`, `flag`, `curtain`, `cloth_sim`, `live_cloth`, `xpbd_cloth`). Pieces with blend shapes and pieces of fewer than 8 triangles are left out. Static `Family::Fabric` meshes without opt-in stay rigid at rest with zero live-sim allocations.
- **Shaders ahead of the level:** The simulation has 12 compute pipelines. When the coming level has cloth or hair, they compile behind the running game, and the level opens once they are there. The renderer keeps them for every later level. A game that starts with cloth compiles them while it loads. Films and captures need none. A capture shows live cloth and hair at rest and says so in its [`notices`](quality-notices.md). `tests/e2e/first_use.py` changes to such a level and fails on a pause of over a second.
- **Zero extra forward bindings & `SLAB_FLAG` coexistence:** Live displacements and recomputed cloth normals are emitted directly by `sim_xpbd.wgsl` (`xpbd_sync_pose`, `xpbd_emit_hair_deltas`) and `cloth_wrap.wgsl` (`wrap_normals`, `wrap_vertices`) into ping-pong `Sample::Frame` / `Space::Offset` banks inside the existing `@binding(26) model_deltas` buffer during `Pass::Deformation` (before shadow cascades, Reverse-Z depth prepass, and forward shading). Stream descriptors chain their inner morph/slab word (`refs.w` -> word 3), preserving full coexistence with morph targets and Wave 3A `SLAB_FLAG` Substrate descriptors as well as exact current/previous motion vectors.
- **Detail levels of cloth:** Each piece has one simulation, always on the coarse mesh. `xpbd_wrap.blood` binds every vertex of the coarse and the fine mesh to the coarse triangle closest to it at rest, and the GPU moves the vertices with those triangles. Triangles are rounded by the normals of their corners, so a fine mesh does not show the edges of the coarse one. A fine mesh that arrives is bound at 1,024 vertices a frame, and the moving coarse mesh stays in view until that is done. A change of level neither stops nor resets the simulation. The first frame after it also gets the pose of the frame before, for its motion vectors. A model whose coarser levels share the vertices of the finest (`model.levels` with `sharedVertices`) has no second mesh. Its vertices are sorted so that a coarse level uses the first ones only, and the GPU moves no more of them than the level in the picture needs. Shadows draw that level or a coarser one. When a garment comes closer, the vertices that it gains start at rest.
- **Determinism & cuts:** Timesteps clamp to `[0, 1/30]` s, a reset of the picture's history (a new render size, a window resize, a camera cut) leaves live cloth and hair moving and binds `old == now` for that frame (zero motion streaks). They snap cleanly back to rest when a save or another scene is loaded, when game time runs backwards or jumps more than a second, when the piece was not drawn in the last frame, and when its actor moves more than 1.5 m in the frame of a camera cut. Films, stills and clips [simulate their way to each picture](cinema.md#cloth-hair-ribbons-and-droplets), deterministically on the CPU reference solver. `replaceModels`/`replaceScene` reset simulation state cleanly.
- **Telemetry (`report().geometry.presentationSim` and `report().geometry.visuals.presentationSim`):**

| Key | Meaning |
| --- | --- |
| `activeCloth` | Number of active live XPBD cloth pieces submitted this frame. |
| `activeGrooms` | Number of active live hair-strand groom pieces submitted this frame. |
| `vertices` | Total simulated render vertices across active cloth and groom pieces. |
| `fineVertices` | How many of them belong to fine cloth meshes. |
| `stiffFine` | Fine cloth meshes that stay stiff, because the delta buffer had no room for them. |
| `stiff` | Models whose cloth or hair stays still although it was to move, each with `what` (`cloth`, `hair`, `fine cloth` or `fine hair`), `why` and the number of `pieces`. |
| `limit` | Bytes that all live cloth and hair may take in the delta buffer, 0 without any. |
| `tears` | Cumulative torn edge count across active cloth instances. |
| `bytes` | Total GPU bytes allocated for XPBD compute buffers and ping-pong delta banks (`0` when unused). |
| `gpuDispatches` | Cumulative GPU compute dispatches encoded by live cloth and hair. |

#### `settings.liveCloth`

Give it in the `settings` of `models.prepare`, or of `asset.import` for a model. `true` uses the defaults, `false` keeps a tagged piece stiff and an object sets values. The coarse mesh is simulated, and the fine mesh follows it near the camera. `coarseTriangles` therefore sets how small the folds can be and what the simulation costs. Cloths of up to 3,200 triangles that load together are simulated in one step on the graphics card, so many of them cost about as much as one. Folds that only the fine mesh has keep their shape and turn with the cloth.

All live cloth and hair of a scene share 256 MiB, or what one buffer of the graphics card may hold if that is less, which can be 128 MiB in a browser. Each mesh takes 64 bytes per vertex of it, coarse meshes and hair first, in the order of the scene. A piece without room stays still while the rest of the level runs, and a [notice](quality-notices.md) names its model, the reason and what to change. The same goes for models with `liveCloth` that can't move at all, for example because they are clustered. A fine mesh without room stays stiff near the camera only and counts in `stiffFine`. Then use fewer `triangles`, or set `threshold:8192` to keep the moving coarse mesh in use.

| Field | Default | Meaning |
| --- | --- | --- |
| `gravity`, `wind` | [0,−9.81,0], [0,0,0] | Acceleration in m/s² and wind velocity in m/s, in world axes. The wind from the weather is added. |
| `drag`, `lift` | 0.45, 0.12 | Air forces across and along the face, 0–8 and 0–4. They act on what moves against the wind, so a cape also trails behind a runner in still air. The default is close to real air: a hanging sheet leans 42° in a wind of 2 m/s and 63° in 4 m/s. |
| `damping` | 1.8 | Loss of speed per second, 0–20. |
| `stretchCompliance`, `shearCompliance`, `bendCompliance` | 0.00001, 0.00008, 0.0025 | Zero is rigid. |
| `friction`, `thickness` | 0.35, 0.004 | Against colliders and the world, 0–1 and 0–0.25 metres. |
| `substeps`, `iterations` | 4, 4 | 1–16 each. `substeps` counts for 1/60 s: a frame of 1/30 s takes twice as many and one of 1/120 s half, so the cloth is as stiff at any frame rate. With 1 or 2, that only holds up to 60 or 120 frames per second. |
| `maxStretchRatio` | none | Edges stretched past this ratio tear. Above 1 and below 10. Cloth that can tear is simulated on the CPU. |
| `colliders` | none | Up to 64 `{a,b,radius}` capsules or `{center,radius}` spheres in fitted model coordinates. They follow the bone that moves most of the piece. |
| `limbs` | true | Whether the limbs of the wearer push the cloth. |

Cloth also meets the world without any setting: it rests on boxes, slides down slopes and is pushed by what moves. It meets **the bodies of the physics world and the ground, not what is drawn**. A chair that is only a model lets a cape through. Give it a [body](physics.md), static and with a simple shape. Then:

- Spheres, capsules, boxes, cylinders, cones and convex solids count as they are, and a compound by its parts. A body of triangles counts as ground: cloth lies on top of it and passes through its walls and undersides. Make a wall that cloth should hang against from boxes.
- Each cloth meets the 16 bodies or parts nearest to its pins, and only what it can reach from there. Sensors, bodies in a flat game (`plane`) and a body that surrounds the pins don't count.
- The body of the cloth's own actor doesn't count either, because a cape hangs inside the capsule of its wearer. The limbs of the wearer push it instead.
- Only the points of the coarse mesh touch. Something thinner than its triangles, like a spike, pokes through, and so does the sharp edge of a box that a cloth is bent over, by up to half the length of a triangle's side. More `coarseTriangles` help.
- Cloth doesn't meet itself or other cloth.
- The ground below a cloth is a grid of 24 by 24 heights, so a step or a kerb gets a slope about an eighth of the cloth's length wide.

The wearer's limbs need no setting either. Each bone that moves at least 12 vertices of a skinned mesh gets a capsule along them, as wide as the middle of the limb, and follows the animation. A cloth meets the 24 largest: those of its own model, and of every model that the same actor moves, whether the cape is a part of the character or an entity below it. Other cloth and hair don't count. In a cape that is a skinned part of the character's own model, a limb gets thinner where the cape rests closer than that, and one that the cape runs through at rest is left out. Authored `colliders` and limbs add up, so a cape meets both. Add `colliders` for shapes that no bone moves, like a backpack. Set `limbs:false` where they already describe the body, or if a cape should pass through its wearer. `limbs` in the report counts them.

Full lists for 30 walking capes of 512 triangles cost 0.5 ms a frame on the processor and 0.06 ms on an RTX 4090 Laptop GPU. A scene without cloth looks nothing up. How many bodies a level has hardly matters while they rest, because cloth uses the tree that the physics tick keeps: with 10,000 at rest, 30 capes look theirs up in 0.03 ms. With all 10,000 falling it is about 2 ms, in a tick of 11 to 18. Hair meets only its own `colliders`.

`{"liveCloth":{"wind":[0,0,-6],"colliders":[{"a":[0,1.4,0],"b":[0,0.9,0],"radius":0.18}]}}` is a cape in a head wind that rests on a torso.

#### `settings.liveGroom`

[Hair strands](materials.md) move by default. `false` keeps them as they were made, and an object changes how they move. `gravity`, `wind`, `drag`, `friction`, `thickness` and `colliders` work as for cloth, with the defaults 0.4 for `drag`, 0.3 for `friction` and 0.005 for `thickness`. Without `colliders`, a skull is fitted to the roots. The rest is for hair:

| Field | Default | Meaning |
| --- | --- | --- |
| `damping` | 3.2 | Loss of speed, 0–20. |
| `ftlDamping` | 0.6 | How much a strand holds back when its length is corrected, 0–0.95. |
| `inertia` | 0.85 | How far the hair stays behind when the head moves, 0–1. At 0 it is carried along. |
| `maxHeadStep` | 1.5 | Metres the head may move in one frame before the hair starts again from rest, 0.05–20. |
| `substeps` | 3 | 1–12, for 1/60 s as for cloth. |

#### Hair strands and their guides

Up to 4,096 strands of a piece are simulated. Every vertex of the others follows the four of these guides that are nearest to it at rest (`hair_ties.blood`). The guides are found when the detailed level of the hair arrives, and all placements of the model share them. Until then the hair draws its cards alone.

No frame waits for this search. A computer does it on other threads, a browser in parts of 1,024 vertices a frame. A head of 9,000 strands, which is 190,000 vertices, takes 30 to 45 ms on a computer and about three seconds in a browser that draws 60 frames a second. A film or a still waits for it.
