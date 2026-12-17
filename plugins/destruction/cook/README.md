# Installed Destruction authoring

Create a box assembly, inspect its support graph, then preview the exact component records before binding them to gameplay. The installed tools run as pure Wasm through the public package ABI. They keep source documents separate from live simulation. Use the installed solid methods for a convex shell. The [geometry library](../author/preparation.md) handles larger meshes, nonconvex regions and relief.

## Start with a proposed lintel

Install the reviewed release with the grants from `plugin.package.inspect`. Confirm its digest in `plugin.package.list`. Call `plugin.tools` with `{"id":"destruction"}`. Each entry includes an example, a release hash and a dynamic MCP name. The command `plugin.cook` takes `id`, `sha256`, `method`, `args`, an optional `files` list and a request key. Reuse the same request key only for a retry of the same invocation.

Run [proposal.psy](proposal.psy) with `script.run` in an authorized project. This returns the lintel's physical characteristics, a dry run and a proposed save. Inspect both the impact on the project and the plan's release before committing. Call `plugin.apply` with those `save` fields and a fresh request key. The same workflow works from the CLI and MCP.

The initial document named `arch` contains three rectangular members. The left member anchors the span. Removing `seam.foot.middle` leaves one anchored piece and two joined, unsupported pieces. This read-only projection can be run before any body is created.

~~~js
const api=(await studio().plugin("destruction")).methods
const input=[{id:"source",document:"arch"}]
const report=await api.connections({failed:["seam.foot.middle"]},input)
return {
  digest:report.report.hash,
  support:report.report.projection.paths.tip,
  components:report.report.projection.components,
  missing:report.report.missingOwners
}
~~~

If `missing` contains a mask, the proposed split does not have a reserved physical owner. Reconfigure the pool or break the collection into smaller assemblies. `complete:false` means the bounded search stopped before finding every reachable combination.

## Methods

| Method | Result |
| --- | --- |
| `describe` | Editable example, units, material definitions, method examples and limits. |
| `material` | Named physical preset with optional property overrides and the origin of each value. |
| `create` | A checked source. Choose `lintel`, `rail`, `wall`, `free` or supply the complete source. |
| `edit` | A revised document after an atomic list of 1 to 48 test, add, replace or remove operations. |
| `fracture` | Two to 32 weighted slabs along a local axis. Splitting a piece turns its old name into a group and updates every group containing it. Reassign any explicit joins touching that member first. |
| `inspect` | A part's stable key, mass, dimensions, material response, incident joins and path to an anchor. |
| `connections` | A nonmutating connectivity test. Supply the optional list `failed` with join names. Inspect affected parts, support paths and missing owners. |
| `validate` | A checked source on success or `report.ok:false` and a diagnostic. |
| `prepare` | The geometry recipe, owner bounds, masses, principal axes, excess collider volume and support summary. |
| `inspectSolid` | Validate an outward-wound triangle shell and return the source and proposed geometry, interfaces and owner shapes. |
| `compileSolid` | Return the same measurements plus model surfaces, a runtime binding and a one-tick simulation probe. |
| `compile` | The source, geometry recipe, playable binding and isolated one-tick `probe`. Read the probe artifact and pass it as `case` to `plugin.run` with `id:"destruction"`. |

## Editable document

Select a preset, supply `args.source` or select one JSON file named `source`. The four presets are self-contained. Empty arguments select the lintel for assembly methods. When editing, check the canonical input hash with `args.expected`, using the previous `report.hash`. For a file read, `files[].sha256` checks the exact transport bytes. For replacement, `plugin.apply.expected` checks the prior saved document digest. Each invocation and its result files stay paired.

Use a version 1 source. Distances are metres, mass is kilograms, velocities use metres per second and spin uses radians per second. A geometric piece is an axis-aligned box in the assembly's local frame.

~~~json
{
  "version": 1,
  "id": "keystone",
  "material": "stone",
  "pieces": [
    {"id":"left","centre":[-0.5,1,0],"size":[1,0.4,0.8]},
    {"id":"right","centre":[0.5,1,0],"size":[1,0.4,0.8],"material":"concrete"}
  ],
  "anchors": ["left"],
  "groups": {"span":["left","right"]},
  "rate": 1,
  "cosmeticPieces": 160
}
~~~
Names are 1 to 56 ASCII characters. Start with a letter, then use letters, digits, dots, dashes or underscores. Avoid reserved object property names. A generated child name must fit too. Up to 32 members, 96 joins, 96 named groups, 64 pooled dynamic owner shapes and 2,048 requested cosmetic lanes are available. Fewer than 64 owners may be live at once. The `active` setting caps this at 32. A dynamic group uses a box in its principal frame. A `proxy.excess` warning means the box volume exceeds the source by over 10%.

- `anchors` lists member or group names. For a moving base, set `support` to a separate project body. The one-tick probe uses an identity frame for that support. For a free body, set `free:true` and remove anchors.
- `rest`, `velocity` and `spin` are three-vectors. Velocity applies at the aggregate centre of mass. Each enabled part receives its share of the angular motion.
- Per-piece `color` is a six-digit sRGB hex string. `material` selects the physical preset and default colour. `properties` may override density, friction, restitution, brittleness, resistance and retention. Use `material` to inspect the effective values.
- By default, facing patches touching over a positive area become joins. Corners and edges do not. Positive `joinGap` permits an explicit mortar allowance of up to 0.25 m. Material between two facing patches masks the area behind it. Partial occlusion changes both strength and centroid.
- With `motion:"query"` the controller asks the guest for a source pose when a body changes hands. A game can set `play.sdk.actorView` to `"none"` if no other code reads actors. The default `"snapshot"` uses the existing actor view.
- The optional `body` record sets policy on dynamic owners. Use booleans for `terrain`, `canSleep`, `ccd` and `lockRotation`. `gravityScale` accepts −100 to 100, `buoyancy` accepts 0 to 100 and `linearDamping` and `angularDamping` accept 0 to 1,000 per second. The cooker derives the shape, mass, centre, moments, principal basis, velocity and ownership. Both assembly and solid documents support these fields.
- Disable automatic joins with `automatic:false`. Each explicit `joins` entry has `id`, `first`, `second`, `area`, `centre` and unit `normal`, plus optional `threshold`, `material` and `properties`. An explicit join takes precedence. Only one join may connect each pair.
- `poolLimit` bounds reusable owners. `rate` caps join releases per tick. `impulseScale`, `impactFloor` and `impactRadius` enable and limit contact response. Use the [control guide](../author/runtime.md) to drive the simulation.

Operations use JSON Pointer paths without escape sequences. Use `-` to append to an array. Test and replace require an existing value. The transaction fails if any operation fails or the resulting assembly is invalid. Equivalent whole-valued numbers share a canonical spelling across JSON, file and script inputs.
## Enter play

A saved document is an editable source. Apply the reviewed `binding` to the game through the ordinary project controls. [mount.psy](mount.psy) creates a small procedural test on an isolated blank project. It checks the binding hash, preserves the installed package under `game.play` and hands collision ownership to the controller. The [installed test](installed.py) supplies the public scene helpers and gameplay code. The component and physics records work with the same [runtime adapter](../author/runtime.psy) as textured assets prepared by the geometry library. Authored destructible scenery should use published mesh parts and project materials where surface detail or open geometry matters.

## Reproduce

Use a registry checkout with the common tools, a reviewed SDK supporting authoring ABI v1, simulation ABI v2 and GPU `instanceRows`, plus Node and Python 3. The tests consume the built guests. Only rebuilding needs Rust and the pinned Cargo dependencies.

~~~sh
export ENGINE="$ENGINE_HOME/engine"
job=$(mktemp -d)
python3 -B cook/comparison.py
python3 -B cook/stress.py "$job/boundaries.json"
python3 -B cook/installed.py "$job/lintel"
node cook/check.mjs "$job/lintel"
~~~

The projection example above is executed twice, before and after the edit. The tests compare the nine geometry paths, verify the host's document guards, then step, restore and replay the release. A second argument to `check.mjs` selects a matching fixed-draw control folder. The browser comparison then requires the exact same captures and chip observations in addition to the state hashes. Run `python3 -B ../../tools/cookguest.py . --test --attach` in a separate writable copy to rebuild and run the native tool tests.
 
## Cut a solid

Start with the built-in tapered slab. This creates a preview artifact in the current session and leaves the project revision unchanged. Inspect `report.selection`, `report.collision`, `report.warnings` and the interfaces in `geometry` before committing.

~~~js
const d = (await studio().plugin("destruction")).methods
const args = {ops:[{op:"replace",path:"/pattern",value:{
  type:"radial",centre:[0,0,0],normal:[0,0,1],divisions:5,seed:42,variation:.08
}}]}
const prep = await d.inspectSolid(args)
return {report:prep.report,geometry:prep.files.geometry.id,source:prep.files.source.id}
~~~

Call `compileSolid` with the reviewed arguments. It also returns `binding`, `surfaces` and `probe`. Run the last one through `plugin.run` before mounting the binding. Use the same revision, release and explicit project grants for all follow-up calls.

A solid source requires `version:1`, an `id` and a `pattern`. Add one `mesh` object to replace the example slab. Use metre positions, a flat list of outward-wound triangle indices, optional per-vertex `normals` and `uv`, and optional per-face material names under `materials`. Keep duplicated vertices at texture or normal seams. The topology check welds positions for connectivity and preserves those separate attributes. Check the slot named by `interior`, which defaults to `inside` and must differ from every exterior slot.

| Pattern type | Settings to try |
| --- | --- |
| `planes` | `planes:[{point:[0,0,0],normal:[1,.2,0]}]` splits all intersected pieces. |
| `masonry` | `courses:3, blocks:3, stagger:.5` adds staggered courses with paired interfaces. |
| `voronoi` | `count:7, seed:9` divides the volume along site bisectors. |
| `radial` | `centre:[0,0,0], normal:[0,0,1], divisions:6` cuts a wheel of sectors. |
| `clustered` | `clusters:[[-.2,0,0],[.3,0,0]], count:6, seed:6` concentrates sites. |
| `directional` | `grain:[1,0,0], count:5, seed:1` biases the metric along a grain direction. |

The cooker integrates volume, centre and inertia per unit mass from signed tetrahedra. It pairs cap polygons by overlap, including a long seam meeting multiple staggered neighbours. A slot in `surfaces` may specify `color`, `metallic`, `roughness` and an existing project `surface`. Newly exposed faces use `texelsPerMetre / textureSize` texture repeats per metre. Read back each slot and its source-face or cut-plane mapping in `surfaces.models`.

The installed tool accepts one closed convex shell with at most 512 triangles, 32 fragments, 96 joins, 64 candidate dynamic owners, 4,096 generated triangles and 96 distinct models. These are separate ceilings. A combination can also reach the byte or execution budget. `complete:false` means some connected subsets have no reserved owner. Test the splits needed by gameplay or partition the structure into smaller assemblies.

### Collision and inertia

`collision:"innerBox"` fits an interior box and reports the estimated covered volume for every owner. The largest extent box can cross a fresh seam and impart an artificial sideways impulse. The fit keeps each body inside its own region. Sparse coverage is possible, especially for groups around an opening.

`collision:"convex"` requires every potential owner to be convex. The default `"auto"` policy selects a convex boundary wherever the faces close, support the complete set, fit 64 vertices and preserve the assembled volume. It reports each fallback and its reason. The cooker removes intermediate cuts and collinear splits before assigning outward triangles. It checks that every oriented edge has an opposing mate. A group surrounding a missing piece retains its opening. Its conservative fallback may understate contact. No policy replaces the actual inertia tensor with the inertia of the contact proxy.

### Build an open frame

For a box assembly choose `collision:"compound"` to preserve the empty space between members. The default `"bounds"` encloses each owner with a box. For solid fractures, `"compound"` requests the same strict behavior even if an individual owner could fit one larger convex hull. One member keeps its own convex collider. Two or more stay as separate hulls in a single body. Hulls are rebased at the group's mass centre. The cooker tests the supporting planes at physics precision in that frame. Shared faces are legal. Interior overlap, more than 16 leaves, 256 vertices or 496 triangles per owner, or an unsupported boundary cause an error during preparation.

The probe checks the static shape contract for every possible owner. Playback advances only active bodies. [The moving portal](../tests/portal.py) checks the beam, posts and passage on the installed result. [The twin hull](../tests/pontoons.py) supplies the same body records to Ocean.

### Fitted input and publication

Use `fittedSolid` in `fitted.psy` before publishing a registered model. It reads pinned, verified `models.mesh` pages and reconstructs each selected part in fitted metres. It applies rest morphs and skin palettes, transforms normals by the inverse transpose and reverses mirrored triangles. Inspect material slots and warnings before assigning the project surfaces.
 
For example, load `fitted.psy` and `publish.psy` in the same authoring invocation. Pass the reviewed release SHA-256 under `ctx.input.release`. Choose a project model whose fitted centre lies on the cutting plane or change the plane to suit it.

~~~js
const {mesh,sourceAsset} = await fittedSolid({id:"tile",pieces:[0],distribute:false})
const source = {
  version:1,id:"panel",material:"ceramic",mesh,sourceAsset,anchors:["part00"],
  pattern:{type:"planes",planes:[{normal:[1,.07,.33],point:[0,0,0]}]}
}
return await publishSolid({
  release:ctx.input.release, args:{source}, commit:ctx.input.commit,
  continuation:ctx.input.continuation
})
~~~

Omit `commit` for a dry run. Review the complete proposal, then repeat the action with `commit` equal to that proposal and a fresh request key. Each model on the page is dry-run before any write. A commit uses one operation per model. If interrupted, replan from the first page at the new revision. Matching cached assets are verified against their actual bytes, credit and grant before reuse.

Interactive and background scripts review up to 40 models per page. The available page size shrinks as more calls go to verifying earlier models and reading source data. Pass the returned `continuation` to the next preview and its matching commit. The receipt pins the source, release, revision, model range and all previously accepted digests. Only a `ready:true` reply returns the binding artifact for placement. Use `script.submit` and `job.wait` for background processing. Carry the same revision receipts between background jobs. Use a unique key for each new page and retry a page with its original key. The 64-model fixture requires two pages of 40 and 24 models in either profile. A partial page can leave registered, unused models at the head revision. Start a new preview there to verify and reuse them.

The publisher rereads the registered geometry and rejects changed positions, normals, UVs, topology, source identity and attribution. A registered source needs its own distribution grant and an explicit request to distribute derivatives. Anonymous triangle input stays private. Each fitted surface passes the original model ID and digest through `models.prepare.derivedFrom`. The host verifies the source and preserves its credit chain and distribution restrictions alongside the grants of any referenced surfaces. The original example slab is available without a source model.
## Control fragments from the recipe

Both the assembly and solid compilers accept `source.effects`. Inspect `describe` for an executable example. The palette is keyed by the material preset on a physical piece or its join. The compiler rejects an unused material. Project texture names such as `outerGlaze` are separate from this key. The albedo of a chip is an explicit color in the recipe. Changing it preserves all surface assets and physical mass properties.

```json
{
  "effects": {
    "palette": {
      "stone": {
        "color": "#925632",
        "finish": [0.76, 0.018, 0.035, 0.37],
        "style": "chip",
        "count": 28
      }
    },
    "launch": [0.0, 2.2, 0.0, 2.4],
    "physics": [0.054, 11.0, 9.81, 0.38],
    "cleanup": [4.6, 0.4, 3.4, 1],
    "cues": 2,
    "wind": 0.1,
    "floor": 0.0,
    "splash": false
  }
}
```
Choose `#rrggbb` in sRGB or three linear reflectances in [0,1]. `finish` stores roughness, metallic fraction, transmission tint and grain amplitude in that order. All four are in [0,1]. Set `style` to `chip`, `shard`, `splinter`, `grit`, `flake` or `prism`. `count` requests 0 to 1,024 chips per event. Each request can admit up to 32 lanes on one shared source row. The collection's `cosmeticPieces` capacity and the pool of 64 rows also apply. Visual distance and the graphics profile can reduce how many of these admitted lanes are drawn.

| Setting | Interpretation |
| --- | --- |
| `launch` | World velocity XYZ and nonnegative spread per axis, in metres per second |
| `physics` | Reference radius in metres, spin in radians per second, positive gravity in metres per second squared and restitution from 0 to 1 |
| `cleanup` | Slide drag per second, settling seconds, lifetime between 0.01 and 60 seconds and exit mode. Use 0 for fade, 1 for shrink or 2 for sink |
| `cues` | First-landing notice limit per source, from 0 to 32 |
| `wind` | Response to wind, from 0 to 4 |
| `floor` | World Y of the cosmetic landing plane in metres |
| `splash` | Enable water-entry handling in the effect policy |

The library binding inherits `recipe.effects`. Pass `effects` to `binding` for deliberate project overrides. Palette overrides merge by material. A profile can change `count` and keep the authored finish. Set `effects=False` on the binding to omit the cosmetic component entirely. In a solid use `cosmeticPieces:0` to suppress admissions. See [runtime controls](../author/runtime.md).
### Give individual breaks a different appearance

Use `properties` on the collection, a piece or an explicit join. A profile can set `density`, `friction`, `restitution`, `brittleness`, `resistance`, `retention`, `interior` and a complete `cosmetic` pair of `style` and `count`. Density is in kilograms per cubic metre. `inspect` includes the part's `origin` and its incident `responses`. Each connection exposes where the threshold came from. `inspectSolid` reports the shared material response and chosen cut-surface slot. Top-level `interior` takes precedence over `properties.interior`.

Start with the material preset, apply collection properties and then apply local properties. A join with its own `material` starts from that preset. Local `threshold` supplies the final resistance to a single hit. The presentation palette can override style or count across the whole material. Color and finish are shared by the material. The following fragment of a source document changes the emission policy for one connection.

```json
{
  "properties": {"cosmetic": {"style": "prism", "count": 5}},
  "joins": [{
    "id": "lip",
    "first": "foot",
    "second": "middle",
    "centre": [-0.5, 1.9, 0],
    "normal": [1, 0, 0],
    "area": 0.28,
    "properties": {"cosmetic": {"style": "shard", "count": 7}}
  }]
}
```

In a project using `compile`, merge these fields into the source returned by `create` with the `lintel` preset. Call `inspect` with `part: "middle"`. Use `compile` on the same source and keep the entire component map when mounting the returned binding. The optional `FragmentPolicy` table stores only exceptions to the material palette. It does not require a new permission.
