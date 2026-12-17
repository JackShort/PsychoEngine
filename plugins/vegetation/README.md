# Vegetation 0.6.2

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.6.1.

Vegetation builds plants and communities through public Psychoscript plus an optional simulation-v2 guest. The guest runs in WebGPU games and headless simulations. Generated terrain, models, shadows, foliage materials, wind animation, static collision and instance groups use ordinary engine facilities. A baked game has no ecology guest.

Start with [an executable query](examples/use.psy), the [species book](presets/species.json) and [eight communities](presets/biomes.json). Inspect the [authoring declarations](api/authoring.d.ts), [generated gameplay contracts](api/extensions.d.ts), [species schema](api/species.schema.json) and [biome schema](api/biomes.schema.json). The package manifest lists grants, bounded method arguments and fuel limits. The repository's tools and the pinned engine SDK are needed to rebuild the guest. The included Wasm requires no install script.

[Lantern Hill](examples/epoch.md) demonstrates three related tree models, stage-specific collision, winter and spring appearances and temporary contact bending. Run it as a baked game or opt into a live plot with Cloth and Vehicles.

## Conifer branch tips

Use the optional `needles` leaf shape on a conifer for hanging side sprays with a short upward turn at the end of each bough. The last card's centre vein crosses the branch tip. Its width scales down toward the upper crown. The same recipe with `shape:"frond"` retains the original fan arrangement. The spruce preset still uses that arrangement.

```js
const tree=vegetation.species(ctx.input.book,"spruce")
const recipe={...tree,leaves:{...tree.leaves,shape:"needles"}}
const plant=vegetation.generate(recipe,{age:.89,detail:.41,variant:0})
return vegetation.summary(plant,{skeleton:true})
```

The installed `create` tool accepts `{preset:"spruce",patch:{leaves:{shape:"needles"}}}`. Use the resulting source with the authoring library from this release. The option shares the existing frond material, wind rig, collision shapes and growth profile. An exclusion can prevent a spray from fitting. The generator skips that spray.

At two requested sprays per branch, the generator adds one more to retain both side sprays and a tip. Other counts retain the requested number. A two-spray spruce can therefore cost more triangles at low detail. Use `tests/needles.py` to measure the source geometry and repeat a model cook. Camera inspection is still needed to assess alpha coverage and simplified geometry.

## Create a project document

Call `plugin.package.install` with the current base revision, the package path and `dryRun:true`. Inspect `details.required` and the release digest. Repeat without dry run, using only the approved grants in `allow.vegetation` and a fresh request key.

Use a project session with the reviewed package installed. From a copy of the same release run the following commands, replacing the session value. The [preview program](cook/preview.psy) drafts a new oak in an unused document named `ridge`. Inspect the installed release hash before running it.

```sh
printf '%s\n' '{"id":"vegetation"}' | engine --session "$SESSION" plugin.tools --args -
engine --session "$SESSION" script.run cook/preview.psy --key preview-ridge-1
```

The [installed authoring tools](cook/README.md) use `read` and `execute`. The preview also calls `plugin.apply` in dry run mode. Use a session with `stage` and `commit` for the complete workflow. Review `result.plan`, `result.review` and `result.cost`. To save, send that plan plus a new `requestKey` to `plugin.apply` at the same revision. Use `plugin.documents` to read the source and its digest. Supply the prior digest as `expected` on replacement. Recompute after a revision change.

For CLI edits, send `plugin.cook` the installed `id`, reviewed release `sha256`, `method:"edit"`, `args:{patch:{...}}`, `files:[{id:"source",document:"ridge"}]` and a fresh request key. With `engine mcp --session "$SESSION" --tools plugin`, the session-specific `pkg_vegetation__edit` tool accepts the same files, args and request key plus `session`. It already pins the package, method and release. Inspect the returned JSON products before applying. Saving source leaves gameplay unchanged. Use the selected species in the generator below and publish the resulting assets for the game.

## Prepare a specimen

Include [plants.psy](authoring/plants.psy) before an authoring program run through `script.run`. The workshop also uses `script.submit` with a 60 million step ceiling and 128 MiB heap for large crowns. It may retry a pure inspection on reaching the interactive budget. Cooking an asset remains a single write. Supply the book as JSON input. The following example returns a preview without committing anything.

```js
const candidates = vegetation.search(ctx.input.book, {
  form:"tree", habitat:"woodland", heightM:[8,24], assets:["bark","broad"]
})
const oak = vegetation.species(ctx.input.book,"valley-oak")
const plant = vegetation.generate(oak,{
  age:.5, variant:2, slope:[.12,-.06], light:[.4,1,.2],
  obstacles:[{min:[3,0,-4],max:[7,9,4]}]
})
return {candidates:candidates.map(x=>x.id), ...vegetation.summary(plant,{skeleton:true})}
```

Positions and lengths use metres. Angles with a `Deg` suffix use degrees. The slope is the local height derivative along X and Z. Each exclusion is a local axis-aligned box. Branches use swept clearance tests. Inspect root contact error, shortened and pruned branches, knots, radii, leaf anchors, wind joints, trunk proxy and padded bounds before preparing assets. For the same species, seed and variant, adding blooms leaves the woody skeleton unchanged. Age ranges from zero to one. Generate separate ages for topology changes. Runtime growth can instead scale prepared variants and hide leaves while retaining the branches.

Use `await vegetation.prepare(plant,{base:ctx.revision,id,surfaces,dryRun:true})` to validate model preparation using a map from recipe surface names to project assets. Set `dryRun:false` to stage wood, crown and optional bloom models at successive revisions. The result includes each reference's visual, geometry hash, LOD report and input rights. Supply your rights in `grant` for generated meshes. For imported material use `vegetation.imported` with a registered source, optional custom rig, animations and clip. Missing skinning is reported per piece. The static fallback produces no wind motion. The figure in [tests/bindings.py](tests/bindings.py) is an original four-vertex glTF with explicit rights. Never reuse the sample rights for someone else's content.

### Close detail and existing cooks

Use `premium:true` at detail 0.75 or higher for shaped tree collars and curled broadleaf sprays. This is an explicit choice. The default is `premium:false` and detail 1. The twelve-oak example enables it for specimens viewed at close range. The supplied habitat and gameplay examples use 0.41 and up to 0.8 respectively. They retain their original geometry budgets. For upright stems, the lowest rim is clamped to at least 9% of the local stem radius below the supplied ground plane at all detail levels. This adds no vertices or triangles. Pass a local slope for individual sloping sites. A model shared across different terrain samples has one ground plane. The new bark and broadleaf maps use 512 pixel tiles. Older materials remain available in their prepared revisions.

A collar samples the stem surface and follows the bark coordinates into the branch. The root flare follows the original paths on eligible single stems. Tight attachments and short roots fall back to the simpler geometry. Supplied obstacles disable this extra shaping to respect swept clearances. A tilted base still extends down to the local ground when close detail is requested. If that extension or the trunk is obstructed, generation rejects the build. The generator retains the same seed streams, branches, wind rig, leaf anchors and collision proxies between the two detail choices.

Keep the original workshop JSON with a prepared project. To reopen it in place, call `ws.prepared(record, revision=cooked_revision)`. Omit the revision to inspect the revision in the record itself. This reads each model digest, rejects mismatches and returns the same visual references without generating new models or moving the project head. Build the selected revision to preserve its original appearance, material bindings and package pins. Calling `ws.generate` starts a new cook if the current library, recipe or inputs differ.

## Plan and commit a population

The [Workshop](authoring/workshop.py) runs the same scripts over a session-bound CLI client. Its cache key covers the generator, recipe, options and surface IDs. It checks live asset digests before reuse. [Population](authoring/population.py) uses [populate.psy](authoring/populate.psy) for seeded scatter, sampling, competition, explanations and bounded propagation. The Python adapter packages resolved rows as instance groups and owns review and commit receipts.

```python
from authoring.workshop import Workshop
from authoring.population import Population, required, explain

# client is a session-bound guestbuild.Project. folder stores inspection data.
ws = Workshop(client, folder)
ws.materials()
cfg = dict(id="north", seed=815, biome="woodland",
           bounds=[-40,-40,40,40], cellM=40,
           roads=[dict(points=[[-40,1],[40,6]], width=3.8)],
           rules=dict(maxSlopeDeg=35, roadClearanceM=4))
models = {key: ws.generate(key, age=.85) for key in required(cfg)}
community = Population(ws, models)
plan = community.preview(cfg)
print(plan["affectedCells"], plan["stats"], explain(plan,[0,0]))
receipt = community.commit(plan, "north/1")
```

Asset preparation writes reusable models before the population preview. The preview itself is read-only and validates the proposed scene. Density is per hectare. Road and shore distances use the edge of the supplied corridor. Masks support soil, sunlight and density. Exclusions accept a circle, bounds or polygon. Use `blend` for a transition with one shared competition pass. See the [four habitat inputs](tests/landscapes.py) and [trail exercise](tests/placement.py).

Keep the committed plan, candidate IDs and overrides with the project. Move a tree with `overrides[id]={"at":[x,z],"protect":True}` and suppress a plant with `{"remove":True}`. Pass the last committed plan as `previous` in the same session. Resolve the current actor via `plan["index"][id]["entity"]` after compaction.

Pass a list of cooked models for a species to mix its variants. A candidate chooses its specimen by an independent score of the candidate ID and specimen ID, then picks the closest cooked age in that family. Reordering the list or suppressing a neighbour cannot switch families. Include every intended age for each variant. Competition uses the largest declared widths in the list. Existing exported populations keep their original prepared references. Regenerating a project that used several variants at the same age can change its selections.

Save the committed population alongside the workshop's `models` and `materials` directories. Retain the digest separately in a trusted project record. Pass a session on the same head revision to resume without recooking. A changed recipe library, altered model record, byte verification failure or newer head stops the restore before loading its cache.

```python
from authoring.workshop import save
import json

state, expected = community.checkpoint(plan, "north/1")
save(folder / "stand.json", state)
# After opening another session on this project
fresh = Workshop(other_client, folder)
community, prior = Population.reopen(
    fresh, json.loads((folder / "stand.json").read_text()), expected=expected)
next_plan = community.preview(prior["configuration"], previous=prior)
```

The adapter checks the current revision, candidate configuration, catalogue and plan digest before reuse. Each preview and commit independently calls `asset.inspect` with `verify:true` for every distinct prepared model and referenced material. See `assetsVerified` for the engine digests, content hashes and measured bytes. A changed input stops the edit. Inspection needs a public SDK supporting verified asset reads.

| Change | Work performed |
|---|---|
| Road centreline or width | Recheck edge distances against the cached rejection in the absence of a road. |
| Soil, sunlight, density masks, streams, polygons, exclusions or site rules | Recheck the incoming light, density draw, shore distance and site rules. Reuse all terrain samples. |
| Moved, protected or removed individual | Regenerate deterministic candidate identities and propagation chains. Sample only new and moved sites. Invalidate competition near the old and new locations before resolving the priority order. |
| Terrain, species, seed, biome or unrelated revision | Run a full pass. The previous cache is also ignored on a new session or when its signature changes. |

A changed occupant invalidates downstream neighbours and propagated children, including those across cell boundaries. Inspect `work.mode`, `work.scatter` (base candidates enumerated), `work.terrainSamples`, `work.examined`, `work.retained`, `work.halo` and `work.cells`. Site tests can still visit every cached row. Competition and terrain work are counted separately. All paths write only changed or retired groups. Resolve conflicts and unmatched edits before committing. Direct edits to generated actors are outside the planner. Use `revision.revert` on the single population patch to undo it.

The Python adapter first plans in the interactive VM. If that read-only query reaches the 20 million step limit, it checks the project revision and submits the same inputs once to a worker with a 60 million step cap and a 128 MiB heap. A concurrent edit invalidates the result. Read `work.execution` to see which path completed the plan. Terrain, scene, candidate and asset limits still apply. The adapter never retries a write through this fallback. Direct Psychoscript callers can select `script.submit` for a large solve.

The [dense scene test](tests/pressure.py) keeps the 200 × 200 m terrain fixed and changes the grid to 16 × 16 cells. It checks reverse traversal, duplicate commit, a rerouted path, new clearing and changed soil. Compare the full and incremental execution modes in `pressure/dense.json`. A separate transport test simulates concurrent revisions and exceptions.

The default is at most 4,200 proposed candidates, 256 cells, 2,048 cluster centres in a single read and three propagation generations. The limits checked by the adapter are 8,192 instances per group, 16,384 total entities, 4,096 total physics bodies and 16 MiB of expanded recipe data. The final dry run includes pre-existing scene usage. Overages fail explicitly. Estimates count authored geometry before culling. Renderer memory and actual draw counts are sampled separately.

## Live plots

Install with `plugin.package.install` after reviewing [plugin.json](plugin.json). The guest reads the world seed, tick, transforms, terrain, weather and its own components. It writes plot outputs and uses typed method arguments and replies. It requests no GPU, network or filesystem grant. It owns 28,696 bytes of saved state, uses two Wasm pages and has a 1,500,000-fuel post-physics budget. Each typed method has a lower independent ceiling.

Attach `Extensions.vegetation.Plot` to one entity per individual or patch. Assign a nonzero stable project integer and set `patch:true` for a colony. Up to 128 plots can be active. Four seed guilds cover deciduous trees, conifers, meadow plants and marsh plants. A project can define 16 species profiles with arbitrary IDs from 5 upward. Define them on the initial tick. [The playable example](examples/grove.game.psy) uses six. `plantFields.traits` in [fields.psy](runtime/fields.psy) converts resolved recipes to data for `methods.species`. Set the corresponding `profile` slot on each plot. Reusing an occupied ID, changing the guild of an occupied slot or providing non-monotonic growth knots fails.

| Method | Meaning |
| --- | --- |
| `site({point})`, `survey({points})` | Terrain at XZ in metres, normalized suitability and guild scores. Site slope is 1 minus the upward normal. Survey takes exactly 16 points. |
| `status({})`, `progress({})` | Committed tick, season, day, totals, limits, elapsed days, next update, neighbour work, saved removals, dormant count and dormant limit. |
| `plant({plot})`, `phenotype({plot})` | Health, stature, competition, soil state, actual age, seasonal transitions, flowering, stable identity, seed bank and removal event. |
| `page({offset})` | Up to 32 records, padded to 32. Iterate to count. Continue until offset reaches the total. |
| `climate`, `calendar` | Temperature in Celsius, rain in mm/day, water table in metres and weather coupling. Days run from 0 to 364. Advance 0–7 game days per 1–3,600 ticks. Zero days refreshes seasons without aging. |
| `disturb`, `sow` | XZ centre, radius in metres, normalized dose and a guild for sowing. Results include effective tick, affected count, first 16 IDs and truncation. |
| `remove` | Permanently retire an active stable ID with a unique nonzero event ID. Retrying the same pair returns the original tick. The separate retirement table holds 128 IDs. |
| `airflow`, `flow` | Optional supplied wind, gust and source timing. No dependency on another plugin. |

```js
const m = f.extension("vegetation").methods
m.airflow("windAck",{
  enabled:true, mean:[6,0,-.8], gust:[7,0,-1.2],
  sourceTick:f.tick-1, responseTicks:0
})
const field = m.flow({})
const air = plantFields.air(field,[1.7,0,.6])
const animation = plantFields.wind(air,0,f.tick/60)
```

Commands take a project receipt key. Queries observe the last committed state. The guest rejects stale or future active wind source ticks. Wind is XYZ in m/s and tracks mean plus gust with gain `1 / (1 + responseTicks)`. The response supplies ready, active, tick, receivedTick, sourceTick, mean, gust, requested, wind, clipped and responseTicks. Disable the source to restore the declared project wind. The visual helper accepts yaw in radians and an optional fourth argument `{depth,height,current:[vx,vz]}` to blend in submerged XZ motion. It samples prepared clips for trunk sway, delayed flex and flutter. The project can feed one wind sample to a pennant or another consumer. Coating and swept contacts work independently of aging.

Call `plantTracks.bend(positions, sources, memory, tick, recoverTicks, maxSources)` with the previous frame's returned memory. The default limit is eight swept contacts. Choose 1–16 and check `clipped`. For a twelve-wheel vehicle with two boot contacts use 14. A foot at the exact stem centre maintains the last lean while loaded. Set `heading:[x,z]` on a foot or wheel group for a new, stationary landing. Its default direction is positive Z. Release triggers smooth recovery over the configured ticks.

Living plots interact through a 10 m spatial index. Each receiver samples at most 12 neighbours on a pulse. Dense buckets rotate their sample order. The deferred count reports skipped candidates, without promising all of them at the next pulse. No late growth accrues during preview. Carry `extensions:["vegetation"]` in the level transition and keep stable specimen IDs unique across cells. Up to 128 living plots can sleep outside the 128 active slots. Their age, seed bank, damage and soil records stay frozen. Loading a cell checks membership even while aging is paused. Returning plots resume with the saved record and current local light and weather. Another 128 records preserve permanent removals. Capacity overflow stops the tick before commit with status 25. The project can restore its previous checkpoint and choose a different streaming boundary. See [the paused-cell and overflow test](tests/archive.py). Persist the same removals in authoring overrides if rebaking scenery. A project owns harvesting, navigation and replacement physics. See [the same-tick handoff](tests/handoff.psy) and [the streaming fixture](tests/cells.psy).

### Compatibility

Version 0.2 expands the private simulation state to include dormant plots. Continue old saves and replays with the matching 0.1 package and build. For new games rebuild the assets, preview the population and begin a fresh recording. The wind command and query are unchanged. The canopy now uses angled lateral sprays and a correlated crown envelope. Close trunks interpolate the shaft and retain every branch attachment. Periodic cellular bark adds fissures, lichen and grain, with edge padding for leaf cutouts.

## Reproduce the checks

From this directory in the plugin monorepo, point `ENGINE_HOME` at the reviewed SDK and `ENGINE` at its launcher. Use an installed Rust wasm32-unknown-unknown target, Python 3, Node and the SDK's Playwright browser environment. Set `PIN` to the reviewed SDK hash. Each command creates isolated state. Pick a fresh output directory.

```sh
export ENGINE="$ENGINE_HOME/engine"
OUT="$(mktemp -d)"
python3 -B build.py
python3 -B ../../tools/cookguest.py . --test --attach
python3 -B tests/plots.py "$OUT/live"
python3 -B tests/cells.py "$OUT/cells"
python3 -B tests/archive.py "$OUT/archive"
python3 -B tests/species.py "$OUT/oaks"
python3 -B tests/needles.py "$OUT/needles"
python3 -B tests/placement.py "$OUT/trail" --export
python3 -B tests/planning.py "$OUT/trail"
python3 -B tests/pressure.py "$OUT/pressure"
python3 -B tests/landscapes.py "$OUT"
python3 -B tests/grove.py "$OUT/grove"
node tests/species.mjs "$OUT/oaks"
node tests/residency.mjs "$OUT/oaks"
node tests/landscapes.mjs "$OUT/trail" "$OUT/woodland" "$OUT/jungle" "$OUT/meadow" "$OUT/alien"
node tests/route.mjs "$OUT/woodland" "$OUT/jungle" "$OUT/meadow" "$OUT/alien"
node tests/grove.mjs "$OUT/grove" --both
python3 -B tests/evidence.py "$OUT"
```

Open `index.html` in the output directory. Browser receipts, unmodified frames and inspection guides are separate files. Camera clips use fixed 15 fps sampling, with browser WebCodecs encoding after rendering. The interactive game is in `grove/grove/dist/active`. Serve that directory over localhost or HTTPS. Space advances the season, C cycles views, D opens a gap, G toggles growth and sowing, W toggles wind, T cycles coatings, F and V move contact proxies, and R fells the landmark.

## Qualification

Use the public core-206 SDK to reproduce the installed authoring checks for this release. The historical habitat captures used 0.2.1 and core-176. Grounding checks followed on 0.2.2. Generate a fresh report for the current release on your target device before quoting costs. Paths in the table start at the output folder.

| Fixture | Evidence and acceptance |
| --- | --- |
| Species | Four variants, three ages, five matched views under each of two lights, exact repeat cook and unchanged branches after adding flowers. Side light `oaks/amber/sheet.png` · Backlight `oaks/rim/sheet.png` |
| Shape and materials | Inspect root contact, swept clearance, cutout coverage, finite mesh streams and quantized weights. Bind-pose guides `oaks/guides.html` · Imported model `oaks/import.json` |
| Four habitats | Woodland `woodland/sequence/canopy.webm`, jungle `jungle/sequence/canopy.webm`, meadow `meadow/sequence/canopy.webm` and alien `alien/sequence/canopy.webm`. Each baked player must report zero guest records. |
| Placement and competition | 200 × 200 m with 4 m road-edge clearance, reversed cell order and shade-tolerant and demanding plants `trail/light.json` at matched sites. |
| Local edit and undo | Compare every candidate against a fresh solve after road, individual and site changes. Check the checked session restart in `trail/reopen.json`, adaptive work in `trail/sites.json` and three installed document round trips in `trail/installed-sites.json`. Verify a protected move, two deletions, no duplicate commits, stale rejection and exact undo. Edit receipt `trail/result.json` · Before `trail/before/standard/trail.png` · After `trail/after/standard/trail.png` |
| Weather and contact | A script supplies a shared gust to the tree line and pennant. Check two contact shapes, recovery and same-tick coatings. Capture `grove/screens/active/capture.json` · Current `live/current.json` |
| Live growth | Six profiles and 128 active plots with independent scenery. Match 21 native and browser checkpoints per profile. Verify paused streaming `archive/128/travel.json`, refusal `archive/128/moor.json`, removal `cells/stream.json`, collider handoff `cells/handoff/change.json`, save, seek, reload and uninstall `grove/differences.json`. |
| Scale and failure | Inspect costs, denied grants, missing assets and explicit budget errors. Work and fuel `live/results.json` |

Review close bark joins, leaf silhouettes, seasonal appearance, wind motion and backlighting separately from numeric pass criteria. Collars deliberately overlap beneath the bark. Cooked contact samples `oaks/wood.json` check the attachment vertices and edge midpoints against the visible stem over thirteen wind poses. Crown coverage `oaks/range.json` measures an individual oak at two bearings and eleven distances before and after loading full detail on both profiles. These are matched stills. Motion between samples needs separate visual review. Broadleaf sprays use masked ribbons, which can be apparent edge-on. The authored character and wheel sweeps are independent of optional character, cloth and vehicle packages. GPU timings describe the measured run and can vary under shared workloads.
