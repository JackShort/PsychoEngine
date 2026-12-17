# Character Animation authoring

The installed tools produce editable JSON, typed component data and previews. They require the authoring ABI v1 host. The project keeps its own models, audio, animation clips and game scripts. No tool opens a file path, changes an actor, requests a runtime permission or writes guest configuration.

## First use

Call `plugin.tools` for `character-animation`. Check the release digest and the available methods. The examples below assume a host with installed authoring tools. The older simulation SDK can exercise the generated cases and scripts independently.

Use `script.run` to propose a new rig. The proposed edit stays in review.

```js
const id = "character-animation"
const tool = (await studio().plugin(id)).methods
const result = await tool.create({preset:"guide",id:"porterRig"})
const plan = {
  base:ctx.revision, id, document:"porter",
  invocation:result.invocation.id, source:result.files.source.id
}
const review = await call("plugin.apply",{...plan,dryRun:true})
return {plan,review,cost:result.cost}
```

Commit the reviewed plan only with an explicit new request key and the same revision. To replace an existing document, include its current digest as `expected` in `plugin.apply`. The optional `expectedSha256` edit argument below checks the normalized JSON source itself. These digests serve different purposes.

After saving the document, preview a left-hand target. Run `engine --session SESSION plugin.cook --args -` with a fresh request key and a reviewed release hash in place of the placeholder.

```json
{
  "id":"character-animation",
  "sha256":"REVIEWED_RELEASE_SHA256",
  "method":"probe",
  "args":{"effector":"palmL","target":[0.405,1.235,0.46]},
  "files":[{"id":"source","document":"porter"}],
  "requestKey":"porter-palm-preview"
}
```

Read the returned `case` artifact using `artifact.read`. Supply its JSON to `plugin.run` as `case` with `id:"character-animation"`. The first method response reports acceptance. The last reports the goal, achieved point, error, tolerance and limiting joint. An unreachable target is a useful probe. Large products may require paged artifact reads.

| Tool | Input | Result |
| --- | --- | --- |
| `describe` | Empty arguments | Fields, units, limits and example calls |
| `create` | A preset or a custom source, optional `id` and `patch` | Validated `source` |
| `edit` | Source with `patch`, `replace` or both | Revalidated `source` |
| `validate` | Source and any named sample inputs | Report only |
| `compile` | Same as validate | Source plus derived component entities, profile or request |
| `probe` | Source and recipe-specific arguments | Executable guest case or script preview |

Use `files.source` for a saved project document or `args.source` for a local trial. Each recipe has `version:1`, a `kind` and an `id`. Source size is limited to 512 KiB. A patch merges objects, replaces whole arrays and removes fields set to null. A replace list edits existing paths in order after the patch. For example, the following changes the first chain's swing and the common scale.

```json
{"patch":{"scale":1.1},"replace":[{"path":["chains",0,"swing"],"value":1.25}]}
```

The simulation consumes typed records. Use `entities` directly in a guest case. To use them in play, install each record on an entity under `components.Extensions["character-animation"]` through the project's scene APIs. Check ownership before modifying existing actors. Apply the document and any game changes separately.

## Rig

Start with `guide` or `limb`. Joint positions are fitted world positions. `scale` converts positions, radii and local tip offsets to metres. The optional joint `tip` is end-site metadata. The chain `tip` is the contact offset used by the solver. A parent can be a name, source index, null or −1. Quaternions use xyzw. Angle limits use radians. Roots precede children in the compiled profile even when input rows are out of order.

A chain owns three direct joints and has kind `point`, `support` or `palm`. Name each effector, supply a nonzero bend direction and use `flex:[low,high]` for the hinge range. The reach report gives the two-link distance interval, independent of swing limits. Optional missing roles and optional unavailable chains are listed in `skipped`. Digit links must descend from their assigned palm. Springs need a free child. The profile includes a digest of the compiled JSON before its digest field is added.

The `Rig` entity can serve multiple performers. Give each performer a `Posture` with the rig ID and the selected support mask. The preview uses the solved actor-space target without automatic planting. Mesh pinning, pose keys and the actual visual placement remain project operations.

## Speech

Use `dialogue` with a duration in seconds and a sample rate of 10–120 Hz. A cue is `[centreSeconds,label,radiusSeconds,gain?]` with gain 0–1. Use `rest`, `AA`, `AE`, `EE`, `OH`, `OO`, `MBP`, `FV`, `TL` or `SZ`. OH, OO and MBP anticipate their centre. MBP reduces jaw opening, rounding and spreading while the lips seal.

The authored track has quality 2. Use `Dialogue` with `line` set to the utterance ID, `requested:2`, `allowed:2` and `channels:15`. The probe interpolates at `time` in seconds, including across 64-frame page boundaries. It includes only the required pages. Use the full compile result for playback. The limit is 8,192 frames including the endpoint. Split at a pause when the report flags excessive overlap or duration. Audio recording, speech recognition and the optional signal estimator are outside this tool.

## Motion

Use `cycles` for a self-contained example. For a real project, run [capture.psy](capture.psy) with this input after preparing the character's locomotion index. Replace the asset and landmark names with the intended model's names.

```json
{
  "id":"shortSteps","asset":"body",
  "features":["ankle.L","ankle.R","wrist.L","wrist.R"],
  "contacts":["ankle.L","ankle.R"],
  "clips":[{"name":"pause","action":1},{"name":"stride","action":2}],
  "fallback":"pause"
}
```

The script returns `source` from the current `models.inspect` motion rows. Send it to `create`. Keep the endpoint sample even for looping clips. To reproduce a specific capture, pass the expected model digest. A size error calls for a smaller set of clips.

For a larger index, store separate motion documents with disjoint clips. Use a master source with the same `asset` and `digest`, the complete descriptor list and no inline `rows`. Create and edit can check that descriptor alone. Validate, compile and probe require the sample inputs. Bind the first as `samples`, then `samples2` through `samples7` for up to 2 MiB combined. Each input may also be a JSON artifact with `asset`, `digest` and `rows`. The master descriptors select actions, styles and contact overrides. The host records the original inputs. Refresh the capture whenever the model changes.

Optional `contactBounds:true` on the source adds a `ContactIndex` to the first entity next to `Library`. This costs 512 bytes for 128 masks. Keep both components and the returned sample pages from the same build. Recompile after any edit to contacts, clip order or timing. The extra index ranks switches by unavoidable contact changes before the detailed search. Omitting it preserves the old ranking. Compare your route with both options.

The selector supports eight landmarks and twelve contacts. Clip numbers begin at one in sorted order. The index holds up to 128 pages of 16 samples. Each clip starts a page. Distance curves use `[seconds,metres]` and split into monotone sections. Mirroring tags already reflected input. Probe using `velocity:[x,z]`, `facing:[x,z]`, `style`, `action`, a `mandatory` contact bitmask and a 1–4 page finalist budget. A distance in metres and a one-based segment can distinguish approaching and retreating poses at the same distance. An explicit three-point path overrides straight-line prediction. Inspect the returned clip number in `state[0][0]` against the report's clip list.

## Attention

The `attention` preset describes three ordinary Visual placements. Use `part:"Cast"` for the existing formation controller. Set `profiles` by asset, identify a writable joint and choose the observed tip. Set `plan.owner`, an optional anchor, a local or world focus point, reserved actors and the active slot budget. A longer fade delays the next ranking. A `plan.radius` in metres restricts new controls to a sphere around that point. Zero or an absent field leaves the range unrestricted. An incumbent receives the existing `margin` advantage. Set `plan.pairs` to an array of disjoint pairs of actor IDs to transition partners together. Reserving one spends two slots. A pair requires at least two slots and two changes. Up to 128 pairs fit. A partner outside the radius follows the nearer member. For upright characters looking toward fixed world points, optional `plan.headingHistory:true` uses the last two root samples to reconstruct yaw on re-entry. The [runtime guide](../README.md#reconstruct-a-turn-when-a-character-comes-back-into-range) covers excluded targets. The steady and fading bounds estimate active slots. They do not predict frame time.

Use the generated `request` as input to the installed `cook/attention.psy` through `script.run`. The request always has `apply:false`. A successful preview resolves the live rig pin, selected placements and writable pose keys. Confirm no other component map would be replaced before explicitly attaching to an authored actor. The pure authoring tool cannot inspect that live ownership.

To share repeated mesh and response settings across a stable, moving cast, set `shared:true` on a recipe with an attention plan. The attachment preview maps each member to its style. Individual cadence and capture still belong to the member. Use `gazeState({actor})` for the committed filter and point observations. Individual controls remain the default.

For a fixed take, the generated script input also accepts a separate [sampled route](../README.md#bound-a-directed-take). Include the complete world-space roster and focus at each ranking through the declared final tick. Supply this observation at preview and attachment time. The static recipe does not include the project trajectory. Free movement should omit this field.

## Reproduce the checks

From a complete plugin workspace, set `ENGINE_HOME`, `ENGINE` and `PIN` to a reviewed SDK with authoring support. Build the reviewed guest before installation. Use a new output directory outside the package.

```sh
python3 -B tools/cookguest.py plugins/character-animation --test --attach
node plugins/character-animation/cook/check.mjs --limits
python3 -B plugins/character-animation/cook/installed.py /path/to/new-output --limits
```

The pure Wasm harness checks round trips, deterministic products, bad edits and bounds. The installed check exercises CLI, Psychoscript, session-bound MCP discovery and runtime calls. It captures 15 original clips, validates three separate documents, tests both sides of a distance curve and resolves three authored character placements without an editor. The optional capacity run uses a separate 2,048-sample synthetic index with eight landmarks. The authoring VM uses a 64 MiB ceiling. Validation allows 1.8 billion fuel and compile and probe each allow 2.3 billion to process the largest pages. Other methods use one billion. These limits apply only to the offline tools. Every call reports actual cost.


### Preview linked actors

```js
const api=(await studio().plugin("character-animation")).methods
const draft=await api.create({preset:"attention",patch:{
  plan:{pairs:[["lead","peer"]],changes:2,radius:3,headingHistory:true}
}})
return {source:draft.files.source,report:draft.report}
```

The preset reserves `lead`. The proposed pair also reserves `peer`, filling both slots. Compile the draft to obtain a request, resolve it against the selected live actors and explicitly approve the placement edit. Inspect `report.reserved`, `report.pairs`, `report.radiusM`, `report.rankEveryTicks`, `report.steadyUpperBound` and `report.fadeUpperBound`. Geometry is read only by the project placement script and the running game.
