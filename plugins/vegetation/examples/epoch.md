# Lantern Hill

Run the following commands from this checkout with the reviewed SDK launcher in `ENGINE`, the SDK root in `ENGINE_HOME` and a fresh output path. Install the browser dependencies specified by the SDK separately.

```sh
python3 -B tests/hill.py "$OUT"
node tests/hill.mjs "$OUT"
```

This prepares a sapling, mature tree and old tree, exports a standalone game under `$OUT/baked/<build>`, records the controls, inspects collision and checks two browser profiles. Serve the exported directory on localhost to play. The generated assets and linked project scripts work without any installed plugin. The clock advances only when asked to grow.

To exercise a live individual, review the three package grants in [epoch.py](epoch.py) first. Pass the exact archive SHA-256 of each companion from a separately reviewed release record. Do not compute a default pin from the candidate being tested. The fixture verifies the entire pair before preparing any assets. It passes the same pins to the preview and the committing install. The vehicle geometry helper is read through the public package API at the installed digest. It creates a new project with an isolated package lock. Supply a different empty output path. The result includes both the baked game and a second game under `$LIVE/live/<build>`.

```sh
python3 -B tests/hill.py "$LIVE" --cloth ../cloth --vehicles ../vehicles \
  --cloth-sha256 "$CLOTH_SHA256" --vehicles-sha256 "$VEHICLES_SHA256"
node tests/hill.mjs "$LIVE" --live
```

The Python equivalent accepts `install(p,cloth,vehicles,digests={"cloth":cloth_sha256,"vehicles":vehicles_sha256})`. Changing a companion version requires reviewing its digest. A permission or dependency change also needs a separate review of the fixture's exact grant list. The optional [pin tests](../tests/companion.py) exercise refused and successful installs with the same four companion arguments and no output directory.

## Try it

Use **Enter** to visit, **G** for the next growth stage, **Space** to cycle seasons, **C** to change view, **W** to cycle wind and **F** to cross on foot. With companions, **V** drives the car across two more strips of grass. On-screen controls support touch. The tree and the Cloth pennant receive the same vector and source tick. The coupe uses four loaded wheel contacts from Vehicles. Wind comes from the project. The exercise compresses 350 simulated days into three authored ages for inspection.

## Reuse the libraries

* Prepare one or more ages of the same specimen using the workshop. Keep the checked references, geometry hashes and capsules. Pass the records in ascending order to [standAssets.plan](../authoring/stages.psy), along with a stable positive integer, scene ID prefix and world origin. Use `solid:false` for decoration. Apply the returned creation operations once. Budget for every prepared role and capsule across the up to 12 stages.
* Include [plantStages](../runtime/stages.psy) in a project and pass its `sync` function the prior display record and a committed age sample. The [example](epoch.game.psy) uses the identity and normalized age from `phenotype`. Save the returned display record in project state. A stage changes at the midpoint between consecutive ages, with ties within 0.0000001 resolved toward the older stage. The switch is discrete. Each change swaps the visible actors and activates the matching tilted trunk capsule for the next physics step. This uses a fixed pool. The base model stays stationary. Pass `occupied:true` from a clearance query to defer growth. The example keeps both trails clear of the tree. A removed specimen remains retired in the saved record. Use a fresh identity for regrowth.
* Supply a project appearance with `name`, RGB `wood` and `leaf`, optional RGB `flower`, and booleans `cover` and `bloom`. The helper `season(0..3)` provides winter, spring, summer and autumn. While the live clock is paused, the example uses committed leaf and flower coverage with a 1% cutoff. During the accelerated growth preview it holds the selected season. Individual branch shedding and shape interpolation are outside this example.
* Include [fields](../runtime/fields.psy) and [plantTracks](../runtime/contacts.psy). Use one unique ID per contact and keep the `link` history and `bend` memory in project state. Pass grounded state and world-space positions in metres. Only active, loaded wheels contribute. The adapter reads up to 12 wheels. Provide at most eight simultaneous sources per patch or filter them by proximity. Extra sources are skipped in order and set `clipped`. The default sweep resets across gaps longer than 2.5 m or between landings. Grass returns to rest in 36 ticks. Damage and navigation remain project decisions.

The test emits the build records, observed guest ticks, UI nodes, stage and contact observations, seek and reload results, and unedited browser captures. It checks both sides of each age transition against collision rays from the prior committed step. Compare ticks 3, 22 and 46 for age, 46 through 80 for seasons, 99 and 117 for wind, 248 and 385 for foot contact and recovery, and 538 through 640 for wheel contact and recovery. These are small scene checks. Use the separate habitat and 128-plot tests for population scale.
