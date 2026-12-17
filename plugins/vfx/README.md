# VFX for OuterEngine

VFX brings editable particle effects, typed per-particle programs, fixed-tick simulation and WebGPU draws to a project. Agents can generate variants, measure them, compare rendered images and commit a selection through the same public tools used to create the game. The base engine's particle system works independently.

## Start from a blank project

Build the package from the monorepo with `python3 -B plugins/vfx/build.py` or use a reviewed release. In a project session, run `plugin.package.inspect` on the absolute package path. Review the release hash, permissions, runtime reservations and authoring tools. Install with `plugin.package.install` using `id`, `path`, `sha256`, the current `base` revision, explicitly reviewed `allow.vfx` permissions and a fresh `requestKey`. Run `plugin.tools` with `id:"vfx"` to confirm the installed pin. Installing VFX starts no effects.

For a first experiment, send this source to `script.run`. It uses the current project and returns a private reference measurement without changing any game files.

```js
const {methods:fx} = await studio().plugin("vfx")
const result = await fx.report({preset:"waterfall", seconds:4, params:{flow:2}})
const {drops,spray} = result.report.measurement.emitters
return {source:result.report.digest, requested:drops.requested,
        impact:drops.firstContactTick, child:spray.firstChildTick,
        live:spray.live, dropped:spray.dropped, cost:result.cost}
```

Expect 640 requests. Drops reach the plane on step 42 and their spray starts one step later. At step 240 there are 288 live spray particles and zero capacity drops. Try `changes:[{path:"emitters/spray/capacity",value:64}]` in the same call. The shorter pool loses 1,200 requests. The physical proxy here is a plane. For scene geometry and moving water, see the contact section below.

## Ask the package

The same tools work over the CLI and MCP. With a session ID, use `engine --session SESSION plugin.cook --args -`. Send JSON like this on stdin with the inspected release hash.

```json
{"id":"vfx","sha256":"RELEASE","method":"describe","args":{"topic":"quickstart"},"requestKey":"guide-pollen-1"}
```

For MCP use `engine mcp --session SESSION --tools plugin`, discover `pkg_vfx__describe` and pass `{"session":"SESSION","args":{"topic":"quickstart"},"requestKey":"guide-pollen-2"}`. Review `report.details.source`, then execute it through `script.run`. Pollen creates an original effect twice, from a fluent declaration and a plain document. Its two source hashes must agree. A successful two-second run admits 60 particles with 45 at peak.

Omit `topic` for discovery. `asset`, `emitters`, `motion`, `modules`, `contacts`, `quality`, `graphics` and `runtime` explain the input contract and return current limits. `quickstart`, `resources`, `sheet` and `comparison` return Psychoscript programs. `workflow` includes a repair program and the matching `input`. The `examples` directory contains these programs and full project scripts. For files tagged `// @use`, use `with_libraries` in the SDK's `scripts/author.py` to include the local helper or the SDK scene library.

## Build an effect

Pass `effect` with the full document, `preset` with a built-in name, or `[{id:"source",document:"falls"}]` as the second methods argument. Edit a copy using named paths. For a revision-aware replacement always supply the expected source digest. The package keeps IDs stable across unrelated field changes.

| Goal | Tool and evidence |
|---|---|
| Explore | `list` shows six editable presets. `read` returns resolved source and record keys. `describe` returns focused examples. |
| Author | `create` and `validate` return immutable source and compiled plan products. `resource` builds a reusable shape, vector or distance field, gradient or curve. |
| Reuse | `derive` pins a parent. `patch` and `diff` use emitter and module IDs. Review `rebase` conflicts, then `flatten` to remove the parent. Use `compose` to share one runtime between independent members. |
| Diagnose | `report` and `explain` run the fixed-step reference. Use `baseline`, `check` and explicit field thresholds to test changes. |
| Preview | `sheet` proposes a shot grid. `clip` proposes a timeline. Run the engine render operation to produce frames. `inspect` proposes a read request and `profile` interprets the captured evidence. |
| Deliver | `bake` creates cache pages or plans a flipbook. `publish` returns a local library artifact with dependency pins and makes no network request. |

Use metres, seconds, radians and +Y up. Supply linear RGBA or sRGB hexadecimal tints. Inspect `report.parameters` for numeric keys, types, ranges, binding and which changes apply to existing particles. Put reusable logic in checked `particleUpdate` modules. The compiler verifies reads, attributes, writes and instruction limits before producing the plan. Programs cannot issue engine commands. See [campfire](presets/campfire.json) for a cooling program and [field](examples/field.psy) for explicit fallback data.

## Preview and commit

Run [sweep](examples/sweep.psy) in a clean scene with `input:{}`. This measures two flow values at three times and three distances. The candidate contains a private controller and never replaces the live script. [compare](examples/compare.psy) takes `left` and `right` effect arguments plus shared `capture` options. A changed camera makes the pair incomparable. Thresholds apply only to matched captures.

Once satisfied, run a clean cook at the revision being edited. For a first install the following returns a dry run.

```js
const fx = (await studio().plugin("vfx")).methods
const made = await fx.create({preset:"waterfall"})
const edit = {id:"vfx",base:ctx.revision,document:made.report.id,
    invocation:made.invocation.id,source:made.files.source.id,
    config:made.files.config.id}
return {edit,review:await call("plugin.apply",{...edit,dryRun:true})}
```

Send `edit` to `plugin.apply` with a new request key to commit. For replacement, include the existing `expected` document digest in both calls. The host rejects stale invocations and mismatched products. Use the returned revision for subsequent `scene.patch` operations. [falls](examples/falls.psy) shows the complete binding. Its `input` takes the release hash in `release`, `capacity:384` and the source of [falls.game](examples/falls.game.psy) as `gameplay`. Set `play.sdk.version` to 1. The script handles L for low flow and C to close the spillway.

For a project mesh or flipbook, pass the declared asset keys and the packed hashes returned by `asset.inspect {id,verify:true}`. Include the generated `forms` and/or `atlas` entries in `edit.buffers` from the same invocation. See [graphics](examples/graphics.psy) for the exact mapping. Use at most 768 nonindexed triangle vertices per geometry tier and 262,144 pixels including gutters. The optional mask samples the selected channel and multiplies existing alpha. The shader supports transparent sprites, ribbons, meshes, projected decals, local light contributions and distortion. Use `describe` with `topic:"graphics"` for the per-pass reads, writes and budgets.

## Runtime, contacts and budgets

Read `f.extension("vfx").methods` inside a gameplay hook. Commands take a result key and arguments. Read their result in `f.results[key]` on the next step. Queries synchronously observe the last committed tick. Use unique positive request numbers for `play` and `burst`, retain the returned handle and inspect `receipt` for partial admission. A duplicate cannot emit again. Handle generations prevent a late command from editing a reused slot. Read the `runtime` topic for all argument and return types, including attachment, sampling and lifecycle methods.

The simulation advances at 60 Hz in post-physics. Several views of a tick reuse its rows. A contact event crosses into the next step and records its parent ID. A pause freezes pending births. A teleport breaks distance emission by default. Keep deterministic input, commands, seeds, package locks and the matching checkpoint to reproduce a shot.

[Contacts](examples/contacts.psy) shows a ray and sphere sweep, filtering, a local signed distance field and a missing-sample fallback. Use a plane for a floor or send `surface` observations to track moving water. Submit world point, normal, velocity and wet flag with the observation tick. The fixed-tick authoring reference has no external scene. A missing provider increments `surfaceMisses` and takes the declared fallback. A valid query returning no hit leaves the particle moving.

- `budget.sceneCasts` counts potential requests if each slot runs all its contact modules. At most 128 casts run per hook. Inspect each emitter's cumulative `sceneCasts` and `castLimited` to separate work submitted from work skipped.
- Sixteen instances share up to sixteen emitter pools with a combined 2,048 slots. One step admits up to 2,048 births and queues 256 event groups. The checkpoint is 403,752 bytes. A full workload can reach the four-million fuel cap before all slots fill. The engine rolls back failed ticks.
- The default adaptive policy ranks observations by projected size, distance, importance and cost. Four rate tiers and a hysteresis margin limit churn. Explicit bursts remain eligible. Supply recorded observations to `quality` so display timing cannot change births. Set `quality:"fixed"` for locked comparisons.
- Per-emitter `fallback` takes `through` (highest reduced tier from 0 through 2), a single sprite or ribbon in `render`, and an optional `minimumRatePercent`. This lower bound applies to continuous and distance rates on every tier. Capacity and fuel limits still apply. Use `trailPercent` to fade older ribbon points or set `appearance:"flipbook"` to switch to a supplied sheet. Read `particle.renderFlags`, `drawOpacity`, `fallback` and `rateScale` for the active result. [Adaptive beacon](examples/adaptive.psy) demonstrates independent cue and tail choices in [gameplay](examples/adaptive.game.psy).
- `comfort` takes a handle and `reducedFlash:true`. It turns off additive lighting, emissive shading and distortion, replaces isolated flashes and meshes with dim sprites, and applies a 120 ms fade at each end of particle life. Inspect `reducedFlash` on the instance and `drawTint` on a live row. This setting only affects the selected VFX instance. Check the game's final composite separately.
- The graph reserves particle, mesh, atlas and diagnostic buffers. Read `budget.graph` for the exact byte counts. `stats` distinguishes pool loss, event loss, budget loss and adaptive thinning. Recheck expensive plans in an actual game on each intended profile.

## Prioritize new births

Instances sharing a pool start at priority 0. Use `startPriority` for the first burst. It takes the `startSet` arguments plus integer `priority` from 0 through 255. Use effect 0 for a standalone system and a member key for a library. Change the priority later with `priority` and read it with `inspect`.

Higher priorities admit births first. Ties keep the original order of pending events, then authored emitter order and ascending instance slot. Paused groups stay queued. A drop pool keeps its existing particles. A replace-oldest pool may recycle the oldest particles until it reaches a higher-priority owner. It cannot skip over that owner. The policy reserves no slots for future ticks. It does not change queue insertion, lamp selection, quality thinning or the birth budget.

Check burst receipts for individual admission and `stats.dropped` for cumulative capacity loss. `stats.birthLimited` counts requests past the shared tick budget. Retrying a start request cannot change an existing priority. See [the example](examples/priority.game.psy).

## Reconfigure a running effect

The host calls `reconfigure` during a live VFX input change. It supplies the previous and replacement cooked plans in one transaction. Ordinary gameplay cannot supply a previous plan. The command rejects direct calls.

Keep the system ID and all active member IDs. Reordering emitters or controls is safe. Keep the name, type and binding of each active manual control, and ensure its current and target values fit the new bounds. Numbers, integers, booleans, vectors and colors carry over. Active enums reject the change because the cooked plan stores only their numeric ordinals. New parameters start at their defaults.

Active handles keep the resolved seed, attachment, pause state and reduced-flash setting. The clock for each effect restarts, particles and pending child events are cleared, and unresolved explicit bursts get rejected receipts. Fresh render channels become available on the next simulation step. Use the `runtime` topic to inspect transition counts and rejection reasons.

## Emit a named event from a custom module

Use the [cooling-sparks preset](presets/cooling-sparks.json) to trigger child particles from a scalar update. Its ember emitter has this entry in `events`.

```json
{
  "on":"module", "version":1, "name":"cooled", "module":"loseHeat",
  "attribute":"heat", "crossing":"falling", "threshold":0.5,
  "emit":"sparks", "count":2, "inherit":0.3, "copy":{"heat":"glow"}
}
```

Version 1 watches a **local update ID**. Here `loseHeat` calls the shared `cool` program. Each time heat starts above 0.5 and finishes at or below 0.5, two sparks inherit 30% of the parent velocity and receive its heat in their glow attribute. The default `rising` watches the reverse transition. Holding the value at the threshold produces no additional groups. A later crossing can trigger again.

Give each event a unique name per source emitter. Use a numeric custom attribute written by that step. Optional `copy` entries map written numeric attributes to declared numeric child attributes whose bounds include the source range. Unmapped lanes retain their initial values. Each emitter has eight subscriptions shared with birth, contact and death. Cycles are rejected.

Check `report.emitters[].moduleEvents` for event keys and maximum requests. A timed report includes the first 16 accepted groups in `measurement.moduleEvents.samples`. Its `truncated` flag concerns this sample list. For actual losses, compare `queueDropped` and `dropped` on the child emitter. For live reads, use `queuedEvent({index:0})` on the committed tick or add `events:1` through `events:16` to `inspect` and read `diagnostics.observed.events` in `profile`.

See [authoring](examples/module-events.psy) and [playback](examples/module-events.game.psy). With default parameters the first event occurs on tick 17 and the sparks appear on tick 18. The playback example pauses on tick 18 and resumes on tick 19 with the same pending event.

The `emitters` topic describes the version 1 contract. Named events select VFX4 binary plans. Existing effects retain VFX2 or VFX3. Keep the matching package and plan with each checkpoint.

## Native point lights

The default `{"type":"light"}` uses screen-space lighting. To light the world, replace that renderer in an emitter's `render` array with

```json
{"type":"light","transport":"native","lumens":1200,"radius":4,"priority":20,"scattering":0.2}
```

The package requests `lights.write` and `channel.write`. Native mode requires `lumens` from 0 to 200000 and `radius` from 0.1 to 100 metres. Optional unsigned 32-bit `priority` and `scattering` from 0 to 4 default to zero. Live alpha scales lumens. Each linear RGB component clamps to 0–1. Add a sprite alongside the light to draw its source. A native light never draws a screen-space light, including when suppressed.

Each tick the package publishes up to 16 lamps by descending priority, then ascending stable particle ID. The host admits authored and film lights first and breaks guest ties by package ID then particle ID. A newly submitted light starts at zero previous lumens. Paused lights hold position. The last particle retiring clears the stream.

Read `f.extension("vfx").methods.lightStats({})` or use `inspect` then `profile` and read `diagnostics.observed.nativeLights`. The query counts `submitted` and `suppressed` before host admission. Suppression includes `overCapacity`, `policy` for reduced flash or lower detail, `dark` for zero flux or black tint and `outside` for either endpoint beyond ±10000 metres on any axis. GPU counters for screen-space lights remain separate.

## Ordered trails

A ribbon knot consumes one particle slot. Strips use the committed order for each instance and emitter. Shared Hermite tangents smooth the curve. The UV coordinate accumulates distance in metres, resetting at every break. Width and color curves run on the knots.

A stationary pause preserves the pending distance to the next knot. If the source moved during a pause, resuming starts a fresh strip without filling the skipped interval. Capacity drops, invalid positions and teleports split the strip. Set `spawn.bridge:true` only when lines spanning skipped samples and teleports are intentional. Read `stats.dropped`, `stats.birthLimited` and the rendered counts for knots, segments and breaks. The [pool test](examples/knots.psy) records two streams sharing 2,048 slots.

## Sample independent motion

Call `sample` with `{preset:"campfire",emitter:"glow",seed:7,ordinal:0,ages:[10,0,15,40]}`. It returns up to 64 ages in the supplied order at 60 ticks per second. Each birth uses the same seed, ordinal, shape and spread as the live simulation. The closed form for constant acceleration matches the kick followed by drift step, subject to accumulated floating point rounding. It computes a hypothetical birth at a fixed `position`. It does not predict admission, run preceding steps, emit events or reserve a live particle.

The read-only runtime query takes `{emitter,seed,ordinal,position,ageTicks}`, where `emitter` is the compiled key. Status 1 returns the motion and appearance at that age, 3 means expired, 4 rejects a stateful emitter and 5 means unknown emitter. `unsupportedAt` is a one-based module index when available. This path supports static shapes in world space, initial velocity, constant gravity and unbound appearance curves. Keep contacts, moving frames, inherited velocity, parameter-controlled appearance, events and custom code on the regular stepper. See [motion.psy](examples/motion.psy) and [its in-game comparison](examples/motion.game.psy).

## Inspect a running game

Attach read-only to the development instance and pass the attachment, bound document and desired handle to [probe-live](examples/probe-live.psy). Set `capture:true` to retain an image. The response links camera, committed tick, GPU frame, package passes, counters and individual samples. A late timing sample carries its age. An unsupported timer is explicitly unavailable. Center depth tests and projected quad area estimate visibility. They cannot establish exact covered pixels.

Every particle, instance and parameter result carries the queried tick, including missing rows (status 5), expired handles (3) and rejected requests (4). Check status before using other fields. A mismatch between guest and presentation ticks invalidates the batch.

To diagnose a specific frame, pass the same `observation` as `profile` to `explain`. Read `report.explanation.findings` alongside `report.diagnostics`. Each finding includes the scope, a rule, an inspection path, measured evidence and a suggested check. Tick values describe committed state. Cumulative counters cover the period since reset. Frame counts combine emitters. A center behind the sampled depth does not establish full occlusion. Missing measurements are flagged under `available`. Up to 128 findings are returned, with `total` and `truncated` for overflow.

Use `expectedInputDigest` for a strict check against the active renderer input. [Probe-live](examples/probe-live.psy) supplies it and returns both the profile and the explanation. Omitting `observation` retains the existing fixed-step reference. Keep reference settings such as `seconds` out of an observed request.

The live profile keeps `build` and `revision` for the launch. Use `inputBuild` and `inputRevision` for the active scene after a swap, seek or rollback. The renderer supplies `inputDigest` and `inputResetTick` when available. Pass `inputRevision` to [probe-live](examples/probe-live.psy) when the active revision differs from the project head. The script requires an active document and checks its revision and compiled digest against the observed frame.

Export using `build.create`, `build.verify` and `export.web`. The game loads the selected runtime and cooked inputs without the authoring service. On removal, first switch off any required gameplay dependency and keep the last verified build until its replacement passes. Package tests and SDK examples are available through `plugin.package.test`.
