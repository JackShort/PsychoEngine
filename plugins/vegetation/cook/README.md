# Vegetation authoring tools

These tools are pure Wasm. They edit a species or a population plan before project-dependent work begins. They use the package’s own [species](../presets/species.json) and [biomes](../presets/biomes.json). All source inputs and products are JSON. The authoring module never changes a project or binds a runtime configuration.

Inspect the installed release and methods with `plugin.tools`. Use its release SHA-256 and a fresh request key for `plugin.cook`. The host records the precise source, arguments and results. This example uses the public Psychoscript client in an authoring session.

```js
const veg = (await studio().plugin("vegetation")).methods
const result = await veg.create({
  preset:"valley-oak",
  patch:{id:"hill-oak",trunk:{heightM:12},seed:32,flowers:{density:.38}}
})
const plan={base:ctx.revision,id:"vegetation",document:"ridge",
            invocation:result.invocation.id,source:result.files.source.id}
return {plan,review:await call("plugin.apply",{...plan,dryRun:true})}
```

After review, commit the same plan with a new request key. Supply the document as `files:[{id:"source",document:"ridge"}]` to `plugin.cook` when editing or compiling. To replace an existing document, pass its prior digest to `plugin.apply` as `expected`. Any change to the base requires a new invocation. Use the host’s `artifact.read` to read the named JSON products.

| Method | Input and result |
| --- | --- |
| `describe` | Optional `habitat`, `form` and `heightM` range. Returns matching species, all communities, examples and capacities. |
| `create` | A preset name with optional `patch` and `layer`. Returns `source`. |
| `edit` | A source and one or both edit arguments. Nested objects merge. Arrays replace existing arrays. A layer’s species weights replace the previous set. Returns `source`. |
| `validate` | A source. Checks names, units, bounds and dependencies. Reports a canonical digest. |
| `compile` | Species produce a `profile` argument object for `methods.species`. Populations produce a `scatter` queue of public `geometry.scatter` requests. |
| `sample` | A species source with optional `variant`, `ages`, `days` and `health`. Returns `samples` with seeded dimensions and seasonal response. |

## Species and live growth

The normalized source works directly with `vegetation.generate(source,options)` and `Workshop.generate(source,**options)`. Use a new identifier when forking a preset. The geometry declaration stays fixed. External surfaces retain their own permissions and need project-side preparation. Validate the mesh, site and costs with a dry run. The authoring tool cannot detect missing project assets or obstacles.

Compile each live profile with a distinct integer `slot` from 1 through 16 and a project species ID from 5 upward. With no arguments the tool proposes slot 1, species ID 101 and a suggested guild. Inspect the choice before use. For six successive profiles pass slots 1 through 6. The ID defaults to 100 plus the slot. Guilds are 1 for deciduous trees, 2 for conifers, 3 for meadow plants and 4 for marsh plants.

```js
// In the gameplay module, pass the decoded profile from project data.
if (f.tick === 1) {
  f.extension("vegetation").methods.species("hillOak", profile)
}
if (f.tick === 2 && !f.results.hillOak?.accepted) f.state.profileFailed = true
```

Assign `profile.slot` on the corresponding Plot component. Sampled radii and stem length are function inputs before bending and pruning. Seasonal cover uses fixed health and the chosen day, ignoring competition and weather. Multiply mature flowering by the age row's flowering scale. Live plant size starts at 0.05, while the authored mesh uses the first growth knot. Runtime simulation remains authoritative.

## Populations

```json
{
  "preset":"woodland",
  "patch":{
    "bounds":[-28,-34,28,20],"cellM":28,"density":0.81,
    "blend":{"axis":"x","atM":12,"widthM":10,"neighbour":"meadow"}
  },
  "layer":{"name":"cover","fields":{"densityHa":3350}}
}
```

Use `layer.community` for a neighbouring biome. A population source plugs into `Population.preview`. Plan fields cover named biomes, blended edges, roads, streams, landmarks, site rules, soil, sunlight, protected regions, exclusions, masks, overrides, propagation and reverse traversal. A source can refer to a custom species by ID. Prepare each ID listed in `requiredSpecies` first.

The following example edits a woodland document. Replace the candidate key with one returned by your plan.

```json
{
  "patch":{
    "region":{"holes":[[[4,1],[4,5],[9,4],[9,1]]]},
    "exclusions":[{"center":[3,8],"radiusM":1.25}],
    "masks":[{"kind":"soil","bounds":[-3,-6,5,2],"grid":[[0.4,0.8],[0.3,0.9]]}],
    "overrides":{"survey/0.0/0/canopy/0":{"at":[-15,-18],"protect":true}},
    "propagation":{"steps":2,"chance":0.45,"radiusM":5}
  }
}
```

Use `null` at an override ID to clear just that record. A new record replaces the previous move, removal or protection. Check `unmatchedCount` and review the first 32 missing IDs in `unmatched`. The planner checks conflicts at actual sites before commit. Masks use a scalar or rectangular grid in [0,1]. Columns follow X and rows follow Z. A grid may contain up to 128 rows and columns. Up to 128 masks, 128 holes, 256 exclusions and three propagation steps are supported. Use a circle, ring or bounds per exclusion.

The report counts candidates before competition or terrain rejection. `candidates` includes landmarks and deterministic offspring. `byLayer` counts base scatter only. `propagated` reflects removed parents. A stricter per-document `candidateLimit` can cap the total. A scatter batch contains `args` for `call("geometry.scatter",{revision:ctx.revision,...batch.args})`, plus ordered records for the caller. The full planner assigns positions, queries terrain, resolves competition and proposes a project patch. The tool checks 256 cells, 4,200 candidates including landmarks and 2,048 scatter centres per batch. It never commits proposals.

## Reproduction

Run the shared authoring build with `--test`, then `node cook/check.mjs` from the package directory. Supply a Vegetation evidence directory as the final argument to compare every recorded candidate ID in the four reference habitats and six gameplay profiles. These checks instantiate a fresh guest for every invocation. Host integration separately verifies resource accounting, permission checks and document application.
