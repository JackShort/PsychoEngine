# Interrupted geometry in Four Banners

This test follows a rider while detail is unavailable, including a delayed page arriving mid-shot. It checks geometry, visibility, temporal history and game state on the same trajectory. Run it on an authorized sealed Four Banners web export with a local WebGPU browser. It does not rebuild the game or change its files.

## Run the checks

Use Node 24, Playwright and the same WebGPU setup as [the original motion sweep](motion-sweep.md). Set `APP` to the exported `app-<build>` directory alongside `index.html`. Use fresh output directories outside the app. The first command checks the mask calculation, two synthetic temporal cases and a moving sentinel on the CPU. The last one reads only local evidence.

```sh
node tests/g10-raster-test.mjs
for profile in standard compact
do
  for take in 1 2
  do
    node tests/g10-interrupt.mjs --build="$APP" --profile="$profile" --case=sweep \
      --out="target/g10-$profile-$take"
  done
  node tests/g10-interrupt.mjs --build="$APP" --profile="$profile" --case=regions \
    --out="target/g10-$profile-regions"
  node tests/g10-interrupt.mjs --build="$APP" --profile="$profile" --case=sweep \
    --jitter=0 --out="target/g10-$profile-control"
  node tests/g10-motion.mjs --build="$APP" --profile="$profile" \
    --sweep="target/g10-$profile-1" --out="target/g10-$profile-motion"
  node tests/g10-worker.mjs --build="$APP" --profile="$profile" --out="target/g10-$profile-worker"
done
for profile in standard compact
do
  other=compact
  if test "$profile" = compact; then other=standard; fi
  node tests/g10-handoff.mjs --build="$APP" --profile="$profile" \
    --sweep="target/g10-$profile-1" --motion="target/g10-$profile-motion" \
    --other="target/g10-$other-motion" --out="target/g10-$profile-handoff"
done
node tests/g10-evidence.mjs --repeat --worker --controls --motion --handoff \
  target/g10-standard-1 target/g10-standard-2 target/g10-standard-regions target/g10-standard-worker \
  target/g10-compact-1 target/g10-compact-2 target/g10-compact-regions target/g10-compact-worker \
  target/g10-standard-control target/g10-standard-motion \
  target/g10-compact-control target/g10-compact-motion \
  target/g10-standard-handoff target/g10-compact-handoff > target/g10-evidence.json
```

The sweep and region tests instantiate the exported `Game` and `Renderer` on an otherwise empty page. The fixture loads the profile's material maps and rigs before drawing. Every file digest in the manifest, including declared compressed variants, is checked before and after the run. The Node reference executes the exported simulation without a renderer. Agreement here compares separate headless and presented runs of the same WebAssembly. Use the worker test below to cover the public entry point and its own streaming schedule.

## One continuous camera

The swept scene uses a 512 × 320 internal and presentation size, full-resolution temporal jitter, normal geometry thresholds, fog 1.35 and wind 1.55. The camera starts above the valley, skims the river, returns over the ridge, tracks the live standard of formation 9 and reaches the saddle of actor 87. Positions come from the committed rig. The camera resets only on its first frame. At three stops the camera, simulation clock and pose stay fixed for 48 more presentations while temporal reconstruction continues.

The renderer starts with the foundation and five pending geometry requests. Each release is tied to a simulation tick, independent of machine speed.

| Tick | Observation or delivery |
|---:|---|
| 0 | First valley view with five detail pages outstanding |
| 58 | Water hold with no detail |
| 70, 93 | Outcrops, then village |
| 124 | Truncated canopy response |
| 156 | Cloth hold with canopy, imports and arcade outstanding |
| 176 | Complete canopy |
| 194 | Corrupted arcade response |
| 205 | Imports |
| 245 | Rider and mount while the arcade is missing |
| 246 | Complete arcade and saddle hold |
| 268 | End of the moving camera |

The test releases real browser HTTP requests through a gate. Two responses are changed in memory. The renderer must reject them without publishing partial data, changing the game digest or changing the recording. The test requests new copies explicitly. It makes no assumption that the production worker retries a rejected payload.

* **Every draw in the first pass** checks the 272 submitted identities, draw batches, nonempty fallback ranges, 40 mounted pairs, static indirect counters and the GPU hierarchy audit. This checks branch coverage, range validity, page ownership, substitutions and stable proxy identity. It detects a missing branch even if another surface covers it on screen.
* **Every simulation tick** checks the separate headless digest. The fully resident replay repeats the same camera and holds. At 33 checkpoints the test requires equal projection and submitted pose records, then compares the frontmost IDs. The same checkpoints include isolated rigid placements from the committed cuts. If a cast pixel appears in only one pass, the other must supply a foreground occluder at that address. The test also checks advancement without drawing, seeks and restoration of both endpoint recordings.
* **Hidden actors** get a separate isolated raster pass at the opening and a second full-field control after the resident replay. A rider, mount and moving standard get additional isolated checks in close-up. If an isolated pixel is hidden in context, another ID must appear at no greater camera-space depth, allowing 2 mm for raster differences.
* **Contacts** compare the submitted pelvis and saddle socket, stirrups, rein joins and grip. The threshold is below 1 mm. Terrain contact traces measure calibrated boot and hoof pivots. They do not inspect every triangle of the deforming skin.

## Coverage and history

The independent `regions` test freezes tick 188 and examines the 20 changeable slots and 11 permanent slots. It uses each explicit placement in the manifest and one representative where the geometry is scattered procedurally. Only this test disables jitter and requests zero geometric error. Paired projections compare all parents with all pages, plus each page immediately before and after its own installation. An object-ID mask can still contain another instance with that same ID. Read the single-page and simultaneous measurements together, especially for foliage and scatter.

Coverage uses exact square erosion. A protected pixel at radius 5 has a complete 11 × 11 neighborhood of the same resident ID, entirely inside the viewport. Radius 2 and 9 results are recorded as well. The swept measurements also record how often the earlier sample instead had a nearer surface. A missing ID in a context view can come from a legitimate foreground occlusion. Neither a valid branch partition nor a nonempty fallback proves equal silhouettes.

The screenshots at the three stops show the settled views after the holds. The masks and initial history checks precede those holds. The three holds read actual HDR input, previous history, output, motion vectors and the jittered inverse projection. The previous frame's output must become the next history byte for byte. Water samples use the reference river footprint and unprojected solid depth. Cloth samples use the submitted banner IDs and material slots. Exit masks track changes of frontmost identity on cast and arcade pixels, including disocclusions.

For each mask, the test maps nonnegative HDR channels with `x/(1+x)`, then measures the largest absolute channel difference. An input residual exceeds 0.05 against the current jitter-compensated bilinear sample at all five probe times, 0, 2, 5, 9 and 16. A second test compares holds 16 and 32 with hold 48 at the same jitter phase, after checking the actual offsets. The sustained-trail gate fails if output differs by more than 0.05 where the input is within 0.01. The raw counts including unstable inputs remain available. These are sampled bounds on reconstruction. A retained input difference alone does not establish a persistent trail.

Each run writes `summary.json` with separate `core` and `stress` outcomes. The default command fails if a core invariant fails. Add `--strict=1` to require every stress test too, including pixel-level mask agreement and zero retained input differences. `measurements.json` keeps the raw counts, addresses of representative missed pixels, camera route, contact traces, page checks and every frame's audit. `--jitter=0` and `--force=1` are optional diagnostic controls for a sweep. Keep those controls separate from the default repeated comparison.

## Continuous movement control

`g10-motion.mjs` repeats the camera and page timetable without the three holds. It uses the same simulation and presentation code, with the geometry bytes already fetched and delivered at the recorded ticks. It checks consecutive history buffers and offsets at ticks 45–68, 143–173, 189–210 and 230–268. The windows cross the water, cloth, rejected arcade delivery, imports publication and final arcade publication. The last frame must match the same tick-268 digest.

The measurement follows a possible old foreground color both at a fixed display pixel and using the motion vector at the actual jitter-corrected sample. The moving measurement computes the shader's history coordinate and uses its nearest pixel as the prior identity. The real shader interpolates the prior image. The test follows one discrete path at each address.

On a foreground ID change, the initial display color and the new input must differ by more than 0.10 in the same mapped HDR metric. A candidate must stay closer to the old color than to the new input, continue to differ from the input by more than 0.05 and never return to its original ID. The test reports the peak duration and counts at one, two, three and five consecutive frames. Tracks end at window boundaries. A synthetic trail follows a moving address for five frames to verify sensitivity. This is a conservative indicator of stale foreground colors. Similar textures, motion-vector error and genuine translucency can also resemble the old color. Add `--strict=1` to fail on any five-frame candidate.

The `g10-handoff.mjs` control runs two more uninterrupted flights. The first follows the same delivery timeline. The second has all detail available from its opening frame. Both flights use the same simulation digests, projections, reset and lens jitter sequence. At tick 245 the ID buffers must differ. From 246 through 258 every ID must agree. The test records output differences over 0.05 and how long those differences last at each screen address. It separately counts sustained differences with paired inputs within 0.01. Use `--strict=1` to fail on a five-frame streak in that stable-input subset. The test also revisits any five-frame examples near the handoff from either motion run and reports the distance to the history address. The comparison tests a residual caused by late delivery. It cannot rule out an artifact common to both flights.

## Unmodified public worker

`g10-worker.mjs` serves the original launch document and starts Watch through its visible control. It selects the rider group through the actual UI, holds the arcade request until the worker reports fallback substitutions and then allows the request to continue. It checks worker feedback and compares two complete public HUD snapshots to a separate headless run at their observed ticks. The worker samples statistics periodically. Its frame and tick counts vary with machine speed. Only the controlled sweep has per-frame audits and a full digest trace.

No pass is a frame-rate benchmark. The explicit waits, audits, image readbacks, screenshot capture and simulated network interruptions change cadence. Passing on this finite set of views does not guarantee all angles, all foliage or all gameplay inputs.

## Measured route on the sealed export

[The combined record](evidence/g10-interrupt.json) covers Four Banners build `5571c7aadb0b7690e9a5` in Chromium 147.0.7727.15 on WebGPU with the Apple Metal backend. Each profile ran twice in separate browser launches. The 195 file representations passed verification. The non-temporal records, including every draw audit, projected masks as counts, pair measurements, cameras and recording receipts, hashed identically across repeats of each profile. The HDR readbacks had small changes in some input samples. Peak changes and the number of output samples over threshold were the same on both runs.

| Measurement per sweep | Standard | Compact |
|---|---:|---:|
| Primary presentations, including opening and holds | 413 | 413 |
| Valid hierarchy partitions | 413 | 413 |
| Placed node decisions audited | 152,810 | 152,810 |
| Fallback substitutions | 4,796 | 3,724 |
| First and last moving ticks with substitutions | 22 to 245 | 30 to 245 |
| Matched fully resident projections and poses | 33 | 33 |
| Allocated actor records | 112,336 | 112,336 |
| Distinct identities seen on screen | 272 | 272 |
| Cast pixels with a different foreground ID | 2,011 | 1,973 |
| Changes without a nearer or depth-matched occluder | 0 | 0 |
| Visible rider 87 pixels, ticks 245 and 246 | 2,403 and 3,130 | 2,384 and 3,084 |
| Visible mount 10087 pixels, ticks 245 and 246 | 5,719 and 9,000 | 5,456 and 8,747 |
| Paired checks on moving and held frames | 10,720 and 5,760 | 10,720 and 5,760 |
| Mounted tier transitions | 41 | 13 |
| Peak seat drift | 0.00394 mm | 0.00394 mm |
| River footprint at tick 58 | 10,781 | 10,843 |
| Banner cloth across ticks 155 and 156 | 12,218 | 12,218 |
| Exited cast pixels at the saddle handoff | 14,454 | 14,410 |
| Retained cast input residuals at cloth and saddle | 1 and 0 | 2 and 2 |
| Largest component of retained residuals | 1 pixel | 1 pixel |
| Largest same-phase change, holds 16 or 32 against 48 | 0.03157 or less | 0.04346 or less |
| Same-phase changes over 0.05 | 0 | 0 |

All 40 horses moved. The maximum change in seat offset stayed within 0.00787 mm. Stirrup and rein errors stayed within 0.00382 mm and 0.00024 mm respectively. Isolated observations accounted for all three fully occluded actors at the opening and all eight occluded actors in the separate closing overview. The 40 mounted pairs, crew allocations, army membership and render batches remained intact. The simulation followed all 269 headless digests and finished at `c9de4771c0e83770302835f58aa94668ce3ac2e6311c353e9a511d7b130b665b` in each playback, seek and restore check.

A separate no-jitter replay retained zero input residuals on both profiles. The same-phase maximum stayed below 0.03713 on Standard and 0.04813 on Compact. Disabling jitter did not remove the 86 isolated contour misses described below.

### Moving foreground

The continuous camera tests compared 112 consecutive history links per profile, 146,800,640 bytes each. All matched the previous output exactly. The longest candidate following a motion vector was three frames for a cast pixel, two for the arcade and four for other geometry on both profiles. No projected candidate lasted five frames. At fixed screen addresses one Standard candidate lasted five frames. Compact had none. The Standard candidate at (238, 49) began when ID 2029 disappeared at tick 246.

The resident control reproduced that address exactly on ticks 246–250 on both profiles. Its current input, output and foreground ID agreed with the interrupted run on every sample. The actual motion-compensated history coordinate lay 2.55 to 3.12 pixels away. The fixed-address screen test remains a recorded residual, but it gives no evidence of a ghost caused by the delayed page.

| Paired uninterrupted flights | Standard | Compact |
|---|---:|---:|
| Different IDs before the handoff at tick 245 | 192 | 166 |
| Different IDs after the handoff at ticks 246–258 | 0 / 2,129,920 | 0 / 2,129,920 |
| Output differences over 0.05 after the handoff | 10 | 9 |
| Of those, input within 0.01 | 3 | 8 |
| Longest sustained difference at one screen pixel | 1 frame | 2 frames |
| Five-frame differences | 0 | 0 |

### Remaining contour differences

To repeat the comparison on an existing prepared model, use [`models.refinement`](clustered-geometry.md#change-a-prepared-model) with `mode:"on"` and the same options for each build. Change only `contourSupport`. Check the prepared byte hash and scene inputs before comparing camera routes.

Every expected region retained a valid parent. All 61 delayed placement or scatter views and all 11 permanent views had nonempty projections. Each profile used 266 measured static draws, one for each side of each pairing. The stress tests also measure spatial agreement inside each ID. Both profiles show differences there.

| Protected samples, reported as misses / checked | Standard | Compact |
|---|---:|---:|
| Static, outside the canopy page at radius 5 | 0 / 805,664 | 0 / 709,589 |
| Static, whole tree ID at radius 5 | 168 / 40,412 | 161 / 19,743 |
| Static, whole tree ID at radius 9 | 3 / 19,772 | 2 / 2,210 |
| Moving, 76 isolated rigid observations at radius 5 | 86 / 664,228 | 86 / 664,067 |
| Moving, 76 isolated rigid observations at radius 9 | 0 / 507,229 | 0 / 507,045 |

The static five-pixel tree misses include 35 centers on bark per profile. All those neighborhoods included cutouts. Only five samples per profile had an entirely opaque 11 × 11 square within a tree, so the data cannot establish general trunk coverage. The isolated moving misses belonged to arch 2026 on seven close approaches between ticks 193 and 212. They persist when every other ID is excluded from the committed draw list. This isolates a real contour discrepancy from intervening foliage.

In the public 960 × 600 observer tests the worker made one arcade request per profile. The last waiting observation reported 26 Standard or 22 Compact substitutions. A later observation showed the page resident and no substitutions. Public HUD snapshots matched the headless observer at ticks 92 and 110 on Standard and 53 and 117 on Compact. These are observed snapshot ticks, independent of the statistics frame cadence.

The structural, attachment, history and simulation gates passed. The stricter silhouette, current-input and fixed-address five-frame tests retained differences. The evidence supports coverage of every required region and stable output in the sampled holds. It does not support pixel-identical fallback geometry or a general absence of artifacts.
