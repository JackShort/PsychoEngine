# Shared clip sampling for ordinary Visual models

A scene can animate hundreds of separate `Visual` entities from the same imported rig. Each entity owns its transform, clip, clock, rate, markers and visibility. The renderer samples each identical object-space pose once per frame, then shares its joint upload across instances when their previous poses also agree.

## Authoring

Set a clip and a phase in seconds on each actor. A script can choose phases independently or distribute many actors among a few distinct phases. Actors can leave a group by changing their clock or adding controls at any tick. The engine never rounds time to create a match.

```js
function step(f) {
  if (f.tick !== 1) return {}
  return {
    actors: {
      first:  {clip: "wave", seconds: 0},
      second: {clip: "wave", seconds: 0},
      third:  {clip: "wave", seconds: 0.25}
    }
  }
}
return {step}
```

The script assumes three entities with a `Driver` and a `Visual` bound to the same model. Available clips come from the model. A scene may also use an imported clip without a scripted driver.

The engine looks up the exact clipped or wrapped sample time within a single immutable rig. Different rigs with the same clip name stay separate. A transition, overlay, procedural foot contact, look target, inverse kinematics, scripted expression or [plugin joint layer](animation-bindings.md) sends that instance through its own evaluation. Independent placement happens after object-space sampling. Hiding and restoring an entity resets its previous pose for velocity. Seeking starts another sampling pass.

The renderer retains up to 32 exact clock entries per repeated rig and 64 current/previous pairs. A shared pool of 16,384 units accounts for nodes, skin joints and expression targets. If capacity runs out, remaining poses evaluate directly. Simulation attachment reads can reuse samples within one plugin invocation. They still pay the full per-actor budget and apply the appropriate world transform for each tick. Nothing in the cache is serialized.

## Read a frame

A warmed renderer exposes these counters in `JSON.parse(r.report()).geometry.visuals`.

| Counter | Meaning |
|---|---|
| `poseSamples` | Rig evaluations actually performed this frame |
| `sharedPoses` | Additional model placements served by earlier evaluations |
| `joints` | Logical joint rows over all placements, including repeats |
| `sharedPalettes` | Additional skinned placements using an earlier current/previous pair |
| `paletteJoints` | Joint rows uploaded this frame |
| `paletteUpload` | Uploaded bytes, 128 per joint for two full 4 × 4 matrices |

A common current pose does not imply a common motion vector. Two actors converging from different phases can share their pose and need separate uploads. Transforms, material parameters, object IDs, culling and indirect-light proxies stay per placement. Local shadow caching hashes skin matrices once per uploaded skin and keeps the instance transform in the caster signature.

## Exercise the public route

```sh
python3 -B tests/visual_samples.py --engine target/release/engine --client target/client --browser
```

This creates a blank project, prepares two articulated models, places 240 independent drivers, sets eight phases per rig through Psychoscript, converges them, hides and restores one actor, and separates the phases again. It checks two native replays, verifies a web export, and compares nine checkpoints in Standard and Compact with native simulation. The browser test also restores the first save and repeats the route.

For a direct A/B check, put two players and a sealed asset directory beneath one private test root. `reference` and `candidate` each contain `player.js` and `player_bg.wasm`.

```sh
node tests/visual_samples.mjs --root=target/check --content=app --reference=reference --client=candidate --actors=240 --out=target/check/report
```

The [paired evidence](evidence/visual-samples.json) covers five locally prepared model routes without modifying their scripts, plugin modules or placements. Each route ran both profiles in Chromium with WebGPU at 640 × 360. All 60 observations matched the prior player on authoritative state, audit clocks and submission counts. The rendered object IDs, material IDs, depths and motion vectors matched byte for byte. Every observed frame had 240 visible placements, 3,840 submitted parts and 23,040 triangles.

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

The table shows mean milliseconds per draw over 240 observations per build and row. Instance preparation is part of CPU draw time. The evidence file includes medians, 95th percentiles and the per-run means for instance preparation.

| Other browser work | Route | Instance preparation, prior → shared | CPU draw, prior → shared |
|---|---|---:|---:|
| Concurrent check | Stationary | 1.68 → 1.12 | 2.71 → 2.05 |
| Concurrent check | Sixteen moving phases | 2.46 → 1.56 | 3.91 → 2.80 |
| After check | Stationary | 2.60 → 1.99 | 4.14 → 3.61 |
| After check | Sixteen moving phases | 2.85 → 1.75 | 4.52 → 3.11 |

This was a shared machine. Absolute times varied substantially across runs, even after the concurrent browser check ended. Both pairs reduced mean instance preparation for these repeated poses. The measurements exclude simulation and script costs, browser scheduling waits, GPU completion and presentation. They cannot establish an end-to-end frame rate or predict gains with unique poses.
