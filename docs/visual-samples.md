# Shared clip sampling for ordinary Visual models

A scene can animate hundreds of separate `Visual` entities from the same imported rig. Each entity owns its transform, clip, clock, rate, markers and visibility. The renderer samples each identical object-space pose once per frame, then shares its joint upload across instances when their previous poses also agree.

## Authoring

Set a clip and a phase in seconds on each actor. A script can choose phases independently or distribute many actors among a few distinct phases. Actors can leave a group by changing their clock or adding controls at any tick. The engine never rounds time to create a match.

```venom
@derive(std.Json)
pub struct State {}

pub fn step(mut _s: State, mut f: pe.Frame) {
    if f.tick != 1 { return }
    f.set_clip("first", "wave")
    f.set_seconds("first", 0.0f32)
    f.set_clip("second", "wave")
    f.set_seconds("second", 0.0f32)
    f.set_clip("third", "wave")
    f.set_seconds("third", 0.25f32)
}
```

The script assumes three entities with a `Driver` and a `Visual` bound to the same model. Available clips come from the model. A scene may also use an imported clip without a scripted driver.

The engine looks up the exact clipped or wrapped sample time within a single immutable rig. Different rigs with the same clip name stay separate. A transition, overlay, procedural foot contact, look target, inverse kinematics, scripted expression or a pose from the [character-animation plugin](../PLUGINS.md) sends that instance through its own evaluation. Independent placement happens after object-space sampling. Hiding and restoring an entity resets its previous pose for velocity. Seeking starts another sampling pass.

The renderer retains up to 32 exact clock entries per repeated rig and 64 current/previous pairs. A shared pool of 16,384 units accounts for nodes, skin joints and expression targets. If capacity runs out, remaining poses evaluate directly. Simulation attachment reads can reuse samples within one plugin invocation. They still pay the full per-actor budget and apply the appropriate world transform for each tick. Nothing in the cache is serialized.

## Read a frame

A warmed renderer exposes these counters in `JSON.parse(r.report()).geometry.visuals`.

| Counter | Meaning |
|---|---|
| `poseSamples` | Rig evaluations actually performed this frame |
| `sharedPoses` | Additional model placements served by earlier evaluations |
| `heldPoses` | Placements that kept the pose of an earlier frame, see [below](#crowds-in-the-distance) |
| `heldFigures` | Figures with bones that wait for their turn in this frame. A figure of several skins counts once, and one whose limbs moved too much to wait does not count |
| `heldFigurePixels` | Size on screen of the largest of them, 0 when none waits |
| `joints` | Logical joint rows over all placements, including repeats |
| `sharedPalettes` | Additional skinned placements using an earlier current/previous pair |
| `paletteJoints` | Joint rows uploaded this frame |
| `paletteUpload` | Uploaded bytes, 128 per joint for two full 4 × 4 matrices |

A common current pose does not imply a common motion vector. Two actors converging from different phases can share their pose and need separate uploads. Transforms, material parameters, object IDs, culling and indirect-light proxies stay per placement. Local shadow caching hashes skin matrices once per uploaded skin and keeps the instance transform in the caster signature.

## Crowds in the distance

To pose a character and to fit its boxes for the bounce light costs the same at any size on screen. The renderer always does so for as many characters as have 8,000 joints together, and a character that blends clips counts one and a half times. Up to there every character gets a new pose in every frame.

In a larger crowd, small characters keep their pose for up to three more frames and take turns. A pose is only kept while a walking limb would lag behind by less than one pixel: at 60 frames a second that begins at a size of about 85 pixels, and three frames are left out from about 30 pixels on. When fewer frames are enough for the 8,000 joints, fewer are left out. Meanwhile the bounds and the boxes go along with the character, and if it turns, they are fitted again. The number of boxes stays the same, so no light probe starts over because of it.

Skins that share the bodies of a `RagdollLink`, such as a head, its beard and a coat, are one figure. They take their turns together, by the size of the whole figure, so that none of them sinks into the next. A figure that bodies carry, as in a fall or a throw, goes along with its root body while its pose is kept, and gets a new pose early if its limbs have moved by more than the limit.

Every character is posed in every frame

- in films, at a cut, in a camera audit and while time stands still,
- if it wears simulated cloth or hair, sways in the wind or can break, or belongs to the hands in front of the camera.

The simulation poses on its own. Hits, ragdolls and what a script reads don't notice any of this.

For 500 walking characters of 81 joints and 81 boxes, 22 to 58 metres away, this saves the planner 1.7 ms a frame on one thread of an M2 Max, and 3.1 ms if each character blends two clips. A bit more than two in five of them are posed in a frame.

## Exercise the public route

This creates a blank project, prepares two articulated models, places 240 independent drivers, sets eight phases per rig through a game script, converges them, hides and restores one actor, and separates the phases again. It checks two native replays, verifies a web export, and compares nine checkpoints in Standard and Compact with native simulation. The browser test also restores the first save and repeats the route.

For a direct A/B check, put two players and a sealed asset directory beneath one private test root. `reference` and `candidate` each contain `player.js` and `player_bg.wasm`.

The paired comparison covered five locally prepared model routes without modifying their scripts, plugin modules or placements. Each route ran both profiles in Chromium with WebGPU at 640 × 360. All 60 observations matched the prior player on authoritative state, audit clocks and submission counts. The rendered object IDs, material IDs, depths and motion vectors matched byte for byte. Every observed frame had 240 visible placements, 3,840 submitted parts and 23,040 triangles.

| Route | Pose evaluations at tick 48 | Uploaded bytes at tick 48 |
|---|---:|---:|
| Stationary | 240 → 2 | 491,520 → 4,096 |
| Stationary with hooks | 240 → 2 | 491,520 → 4,096 |
| Sixteen moving phase groups | 240 → 16 | 491,520 → 32,768 |
| Kinematic movement | 240 → 16 | 491,520 → 32,768 |
| Varying follower phases | 240 → 30 | 491,520 → 61,440 |

The native planner test additionally compares complete joint rows, instance data, GI proxy bytes and shadow stamps with sharing enabled and disabled, including a previous-only mismatch, hidden actor and reset.

## CPU measurements

Run the same comparison with `--ticks=0,48 --width=1280 --height=720 --timing=120`, then repeat with the reference and candidate reversed and `--strict=0` to disable the new-counter requirement on the old build. Use separate output directories. Each browser runs 24 warmup draws and 120 measured draws in Standard. The camera stays fixed. Interpolation sweeps 40 fractions of tick 48, and the simulation digest must stay unchanged. The second half of the pair reverses the order to reduce the effect of machine load.

The table shows mean milliseconds per draw over 240 observations per build and row. Instance preparation is part of CPU draw time.

| Other browser work | Route | Instance preparation, prior → shared | CPU draw, prior → shared |
|---|---|---:|---:|
| Concurrent check | Stationary | 1.68 → 1.12 | 2.71 → 2.05 |
| Concurrent check | Sixteen moving phases | 2.46 → 1.56 | 3.91 → 2.80 |
| After check | Stationary | 2.60 → 1.99 | 4.14 → 3.61 |
| After check | Sixteen moving phases | 2.85 → 1.75 | 4.52 → 3.11 |

This was a shared machine. Absolute times varied substantially across runs, even after the concurrent browser check ended. Both pairs reduced mean instance preparation for these repeated poses. The measurements exclude simulation and script costs, browser scheduling waits, GPU completion and presentation. They cannot establish an end-to-end frame rate or predict gains with unique poses.
