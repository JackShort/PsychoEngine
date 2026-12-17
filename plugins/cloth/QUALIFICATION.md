# Cloth qualification

The private 0.6.10 candidate targets the version 2 simulation ABI and version 1 GPU and deformation interfaces. The reference run uses core-209, kit SHA-256 `8d3c79e7bcbd4fee35cbfc56949f6ac1459bf653f178980736ca8bc88b0e8c24`. A different kit requires a new qualification run. The checks below define what must be measured. A particular result belongs to the matching immutable lock, sealed builds and device in the generated report.

## Reproduce

For source builds, set `AUTHORING_TOOLS` to the reviewed builder directory containing `cookguest.py` and its crate. Attach the authoring module after rebuilding the runtime. The first command alone creates a simulation-only manifest. To check a sealed local package, skip both build commands and keep its exact installed lock.

The installed test compares runtime edits to prepainted bends on seven surfaces. It includes a reversed link array, a split-UV fan, a net, a curved seam, a detailed cape with a reduced simulation and an annulus reaching the maximum physical counts. It also checks sixteen refused selections followed by a successful replacement, immutable document edits, query-only inspection, and deterministic restoration. The browser option checks submission counts and captures before, during and after panel deactivation. It uses a separate read and control attachment and reconnects the reader.

From the package directory in the private registry, set the variables in the [README](README.md). Choose a fresh output path outside the package, SDK and any other project. The browser harness requires the public SDK's WebGPU browser prerequisites. No services, downloads or privileged runtime controls are needed by the exported game.

```sh
python3 -B build.py
python3 -B "$AUTHORING_TOOLS/cookguest.py" . --test --attach
python3 -B tests/installed.py "$OUT-materials" --expect "$PIN" --browser
python3 -B tests/verify.py "$OUT" --expect "$PIN" --browser
python3 -B tests/film.py "$OUT" --render
python3 -B tests/channels.py "$OUT"
python3 -B tests/profile.py "$OUT" --subjects demo baked independent
python3 -B tests/profile.py "$OUT" --subjects muster --extended
python3 -B tests/ablation.py "$OUT"
python3 -B tests/timing.py "$OUT"
python3 -B tests/review.py "$OUT"
node tests/review-test.mjs "$OUT"
python3 -B tests/report.py "$OUT"
```

Run only one performance route at a time. Keep the machine, power mode, browser, resolution and OS unchanged between trials. For a short diagnostic, omit `--extended`. That gives one cold start and one eight-second warm route. The extended mode requests five cold starts and five warm 60-second routes per profile. The harness throttles local startup transfer to the reference links. It issues identical timed key sequences to the two Windward exports. GI cost uses separate matched forward passes. All WebGPU measurements depend on the tested device and concurrent workloads.

### Additional checks

Run `python3 -B cook/lod.py "$OUT/levels"` and `node cook/lod.mjs "$OUT/levels"` to switch an actual model across two projected representations at a fixed tick. [The cooker documentation](cook/README.md) describes the mesh identity, material-map and projection controls.

For an approved local Four Banners project set `ENSEMBLE_SOURCE` to its source folder and `ENSEMBLE_PROOF` to a fresh private destination. Run `python3 -B tests/ensemble.py` followed by `node tests/ensemble.mjs`. The original project stays unchanged. The latter script verifies all 240 cosmetic actor bindings, four live standards, the 200 people and 40 mounts, origin agreement against joint readbacks, camera independence and restore parity. The original cloaks and saddle blankets stay intact. Test shoulder favours and tail streamers on the solved palette and compare four distinct printed masks on the GPU. Keep the exported game and captures private. A functional route alone gives no full-battle timing qualification.

### Grouped garment checks

Run `python3 -B tests/grouped.py "$OUT/grouped-probes.json"` for synthetic installed-guest cases. Compare legacy and independent layouts at 200 wearers. At 240, check a single shared fit, three fits, individual records, mixed membership, reversed input and reversed set rows with explicit slots. Each equivalent layout must produce equal guest-state and channel digests. Verify dye, motif and damage independently. Compare host calls, metered fuel and transferred bytes. Bad dimensions, a stale key, slot collisions, over-capacity, duplicates and mixed legacy ownership must abort before a revision changes.

After the approved direct ensemble run, set `GROUPED_PROOF` to a fresh private output folder outside the package and original project. Run the following commands under the same reviewed SDK.

```sh
python3 -B tests/controller_groups.py "$GROUPED_PROOF" --export
node tests/ensemble.mjs "$GROUPED_PROOF"
node tests/grouped-compare.mjs "$ENSEMBLE_PROOF" "$GROUPED_PROOF"
```

[The controller test](tests/controller_groups.py) opens a private branch at the original immutable revision. It verifies atomic previews, older revision refusal, idempotent edits, mixed ownership, unrelated component preservation, changed actor controls, owner handoff, root operation without a bound rig, collisions with authored garments, stale mesh rejection, replay and snapshot restore. All seven channel digests must agree at ticks 1, 8, 35, 70 and 120 across the independent, mixed and grouped representations. The final export contains two garment sets and four printed standards.

[The comparison](tests/grouped-compare.mjs) uses both exported WebAssembly players. It interleaves CPU-only steps in opposite orders, recording two blocks of 300 measured ticks after 45 warmup ticks per block. It separately reads back four complete Cloth buffers from each live WebGPU renderer at five views on both profiles. Compare byte hashes on the same device. Screen hashes are observations because asynchronous streaming and frame history can change pixels. The CPU comparison establishes simulation costs only. Use the extended trials for a full presentation assessment.

For a complete authored battle workload, run `python3 -B tests/profile.py "$ENSEMBLE_PROOF" --subjects ensemble --extended`, then `python3 -B tests/timing.py "$ENSEMBLE_PROOF"`. Include `ENSEMBLE_PROOF` when invoking the primary `tests/report.py` to include aggregate results. The private project, rig names, palette data and captures stay in the private folder.

[The CPU controls](tests/ablation.py) separately export the formation with no guest, idle guest, wardrobe only, standards only and a lower-density 4-node standard variant. Browser trials compare both orders with the regular formation, independent roots, and the two Windward players. Each trial warms up for 45 ticks, then records 180 browser wall-clock intervals around a single public simulation step without rendering. Use these controls only to isolate costs. Presentation, browser transfer, GPU and GI checks require the full route.

## What the checks establish

| Fixture | Check and evidence in the run directory |
| --- | --- |
| Irregular cape | [Cooking checks](cook/tests.py) require two preserved boundary loops, split UVs, 208 render vertices, 98 and 122 simulation faces, no missing map and ≤1 mm rest error. The source and rejected inputs are in `cook/`. |
| Material and constraints | `cook/report.json` records rotated-grain loading, a painted bend map and ambiguous overlap rejection. `measurements.json` records the 0.35 kg square, weighted pin, one-sided stop, drive, tether, material and runtime edit checks. |
| Rider | [Pose comparison](tests/contact.mjs) verifies the actual neck and clasp matrices. `rider/contact.json` contains all 232 ticks, including the first release observation at 181. A second test checks the triangle interiors against the seat, barrel, tail and two upper hind legs in `rider/silhouette.json`. Inspect `rider/courier.json` and `rider/frames/` for the corresponding WebGPU samples. |
| Collision | [Installed probes](tests/numerics.py) isolate terrain, mesh ledge, capsule crossing, fold separation and a one-contact overload. The net has real holes. Compare the swept sphere and capsule over an opening and a strip. [Offset sweeps](tests/capsule.py) also check axis clearance and momentum across the face interior, opposite and diagonal travel, initial support poses and contact limits. |
| Sail and weather | Compare still air, parallel, reversed and co-moving flow, then direct and externally supplied vectors in the same field. Check the 100 kg hull's measured impulse against attachment loads and reject duplicate submission. [Moving hull checks](tests/hull.py) include an independent velocity quantization control and 54 attachment samples per run. These cases use the public vector adapter without installing Atmosphere or Ocean. |
| Seams | Check middle segments 3–5, gaps, neighbouring stitches, load-driven failure, segment IDs and conserved mass in `measurements.json`. [Cache tests](examples/cache.mjs) replay the exact events through save and seek. |
| Independent owners | [The level crossing](tests/continuity.py) actually unloads owner a at tick 10. Compare carried node positions, velocities and pins with the control at 9, 11 and 24 in `transition/comparison.json`. Separately test slot deactivation, release and movement. |
| 200 wearers | `muster-results.json` and `independent-results.json` measure 200 garments and four standards under two transform strategies. Inspect tier transitions, motion, all four motifs, and rendered versus unrendered digests. See `performance/` for CPU, GPU, GI and startup samples. |
| Cinema | `film.json` pairs two 27-frame preview renders with matching centre ticks and an explicit sampling seed of zero. All decoded centre-pass pixels must agree across the two frame rates. `film-channels.json` decodes the object, depth, normal and motion OpenEXRs by frame. [Caster comparison](tests/shadows.mjs) uses a separate overhead WebGPU camera at those same 27 instants. It changes only two shadow flags. |
| Isolation | Check denied body actuation, missing baked input, stale binding, absent bone, duplicate transfer, cosmetic suppression and over-capacity refusal. `baked.json` references a sealed export after package removal. `zero-proof.json` verifies moving clip silhouettes and zero Cloth passes, buffers and component bindings in both profiles. Verify the kit hash again at the end. |

## Review separately

- Inspect the intact, three-stitch and full-gap frames at both qualities. Check the same motif, an open passage through the tear, stable trim, lighting and lack of a duplicate rigid model. Compare the baked fallback at the matched wide and close camera placements.
- Use the courier captures to check contact, the released clasp and teleport. Compare the matched held-clasp branch in `rider/fastener.json`, both WebGPU reports and the bounded interpolated triangles in `rider/intervals.json`. The latter checks the recorded capsule and box, excluding the declared teleport interval. Vertex, edge-midpoint and centroid samples provide a penetration test for this take. They cannot establish continuous non-intersection of arbitrary geometry.
- Check all five diagnostic modes against the actual controls. The structural and density views rasterize the simulation triangles even on a denser render mesh.
- Inspect the contact sheets and the two shutter plans. The seal, EXR comparisons and paired deck-shadow measurement are numerical evidence. Subjective visual sign-off stays separate.
- The 200-wearer project isolates clothing on original formation stand-ins. It omits Four Banners battle logic, other principal actors and encounter workload. Full-battle and cross-device performance remain unqualified. An unavailable timing sample must remain unavailable.

## Limits

The package uses explicit limits for editable physical assets. A profile cannot remove an authoritative panel. Wardrobe uses a separate visual grid with inexpensive distant motion. It has a body envelope, stable authored damage and emblem masks. It does not automatically convert an arbitrary sheet to this grid. Live hero examples use locked coarse indexed model streams with a 6.5 m displacement bound. The two-sided procedural fallback remains available for unbound geometry, with fewer engine passes. The upper work estimate is an admission guard. The host still meters every call.

Generated reports include the SDK and package hashes, exact raw traces, profile observations and any missing evidence. Inputs contain only original procedural geometry, supplied transforms and package materials. Keep film and capture directories with their reports. No credentials or remote publishing step is part of this protocol.

Run `python3 -B tests/tiers.py` on the installed candidate. This checks same-tick edits at initialization, airflow continuity, curved lower projection, signed rest offsets, two-owner ordering, damage and malformed records. Compare the public `representation` query against both the solver channels and the shader positions on the target profile.

### Direct lighting on three independent cloth paths

Run the focused comparison in fresh output paths. Set `PREVIOUS` to the path of a reviewed local 0.5.4 package to include the optional comparison. Neither output directory should be inside a package.

```sh
python3 -B tests/receivers.py "$OUT-lit"
node tests/receivers.mjs "$OUT-lit"
python3 -B tests/receivers.py "$OUT-previous" --baseline "$PREVIOUS"
node tests/receivers.mjs "$OUT-previous"
```

Both profiles require executed grid, indexed and cosmetic drawing stages. The new release must reject an install without `gpu.scene`, record both cascades, account once for the 1,200-byte upload and report the expected four or one sun comparison taps. Three central patches sample scene-linear RGB on the actual rendered attachment. The moving off-camera blocker reveals the sun for one tick. A separate same-tick test adds three coloured sources, inserts an opaque occluder and restores the sources without changing simulation state. The previous release is a negative control. Camera cuts and disabled effects keep history out of the comparison.

### Fast contact admission

Run `python3 -B tests/limits.py "$OUT-load.json"` on an installed-tool release, then run the [capsule sweep suite](tests/capsule.py). The planner, installed authoring tool and live guest must agree on accepting two substeps and refusing three on a dense two-support panel. The heaviest cases use fast 24 m/s capsules. Require a work diagnostic before activation, status 52 on the direct execution path and an unchanged project revision, with no exhausted fuel. Four simultaneous ordinary panels and the aperture controls must remain usable.

### Declarations and rider shape continuity

A clean low-level install during the build supplies the public TypeScript declarations. The installed-package check compares the exact bytes of `lib/extensions.d.ts` with `plugin.inspect` using `id="cloth"` and `sdk="typescript"` in another clean project. Custom authoring declarations remain in `lib/cloth.d.ts`.

The generated rider uses four swivelling legs. The headless rider check reads the actual exported poses and verifies the hip pivots remain inside both body and thigh at whole and quarter steps. It excludes interpolation cuts, checks hoof clearance and tests the cloth against each thigh on the committed frames. This measures contact on the simplified generated model.

Run `python3 -B tests/capsule.py "$OUT-capsule.json"` and `python3 -B tests/clearance.py "$OUT-capsule.json" "$OUT-bounds.json"` for per-triangle motion bounds. The latter independently subdivides the known translating contact intervals, using conservative maximum motion to bound untested instants. Its proof excludes discrete mode, broken budgets, stale inputs, cosmetic previews and layer exclusions. Run `python3 -B tests/oblique.py "$OUT-wide.json"` to compare fuel on five large topologies with four combinations of angle, radius and offset. This separate stress test checks admission and finite results. It does not certify collision clearance.

### Contact admission and recovery

Run both commands in order on a fresh output directory. The [admission test](tests/recovery.py) compares the same 96-vertex, 160-face panel at the original and expanded capacities. It checks direct probes, installed authoring estimates, opt-in reserves, failed retries and actual project edits followed by restore and seek. Unapproved increases and excessive work must both leave the project unchanged.

```sh
python3 -B tests/recovery.py "$OUT-recovery"
python3 -B tests/contact_bounds.py "$OUT-recovery"
```

[The independent geometry test](tests/contact_bounds.py) checks both rotating support axes over the complete launch interval. It evaluates actual particle meshes and CPU reconstruction of render bindings. Each subinterval subtracts a bound for translation and rotation from its midpoint clearance, plus a 5 µm margin. Both the physical and displayed meshes must have more than 1 mm lower-bounded clearance on all three launch trajectories. This probe does not read back GPU pixels.

### Paired contacts and holes

Use a clean path for each run. The first diagnostic takes 40 geometric samples. Four begin with intersecting surfaces and are reported separately from the 36 clear starts. Passing these four requires a positive overlap reading and separated final faces. Every valid launch must instead have strictly positive bounded clearance over every physical and mapped face. The aperture check sends two capsules through the actual hole at six offsets and compares every position with a control which has no bodies. The overlap check exercises both advisory and strict authoring choices, including a fixed point inside a box.

```sh
python3 -B tests/paired_capsules.py "$OUT-pairs" all
python3 -B tests/aperture.py "$OUT-aperture.json"
python3 -B tests/overlap.py "$OUT-overlap.json"
```
