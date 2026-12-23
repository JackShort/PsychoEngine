# VFX for PsychoEngine

VFX brings editable particle effects, typed per-particle programs, fixed-tick simulation and WebGPU draws to a project. Agents can generate variants, measure them, compare rendered images and commit a selection through the same public tools used to create the game. The base engine's particle system works independently.

## Start from a blank project

VFX 0.12.0 requires a matching CLI and player with `gpu.productVariant.v1` and `@materialIds`. Check `plugin.inspect` before upgrading. The material input uses the existing `gpu.scene` grant. On SDK 215 keep VFX 0.10.0. Hosts without `@materialIds` can keep VFX 0.9. The standalone legacy graph retains its original inputs.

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

Omit `topic` for discovery. `asset`, `emitters`, `motion`, `modules`, `presentation`, `contacts`, `quality`, `graphics` and `runtime` explain the input contract and return current limits. `quickstart`, `resources`, `grid`, `decals`, `sheet` and `comparison` return Psychoscript programs. `workflow` includes a repair program and the matching `input`. The `examples` directory contains these programs and full project scripts. For files tagged `// @use`, use `with_libraries` in the SDK's `scripts/author.py` to include the local helper or the SDK scene library.

## Try a timed blast or a burning monogram

Use a separate blank project with VFX installed for each example. Load the scene with the SDK's `with_libraries` and pass its matching `.game.psy` source as `input.gameplay` to `script.run`. Both examples use 60 Hz gameplay time, fixed seeds and the standard VFX graph. They replace the gameplay script and stage geometry.

| Scene | Cue | Particle budget |
| --- | --- | --- |
| [Industrial blast](examples/industrial-blast.psy) and [trigger](examples/industrial-blast.game.psy) | Tick 30 starts two composed members. A flash and two waves of fire illuminate a split seam. Sparks sample five weighted points and expire on the floor. Smoke follows the flash. | 151 slots, one light, no ongoing emission |
| [PE monogram](examples/trace-mark.psy) and [input](examples/trace-mark.game.psy) | Hold H to ignite five strokes, one every nine ticks. Each spline shares its points with the metal inlay. The fire persists while held. Release to clear it immediately, then press again to start at the first stroke. | 64 slots per stroke, 320 total |

To drive the monogram from a host page, use the embedded player's frame input. Give the host a visible size and keyboard focus. Pass the export root as `url`. The held action reaches gameplay on the next simulation step.

```js
import {mount} from "./embed.mjs"

const host = document.querySelector("#monogram")
host.tabIndex = 0
const player = mount(host, {
  url: "./mark/",
  camera: {eye: [0, 1.05, 3.1], target: [0, 1.05, 0], fov: 44},
  frame: () => ({input: {hover: Number(host.matches(":hover, :focus-visible"))}})
})
await player.ready
// Call player.destroy() when removing the host.
```

From a source checkout with the CLI and WebGPU player built, run the following with a fresh output directory.

```sh
out=$(mktemp -d)
./scripts/with-env python3 -B plugins/vfx/tests/showcases.py plugins/vfx "$out"
./scripts/with-env node plugins/vfx/tests/showcases.mjs "$out"
```

The first command installs the local package in two private projects, builds and exports the scenes, checks per-emitter live counts and loss counters, then repeats a seek twice per scene. The second renders the recordings in Standard and Compact at 640 × 360. It compares each sampled tick with native simulation and checks for identical pixels when restoring the same active frame within each profile. Inspect `showcase.json` for slot and graph costs and each profile's JSON for projected quad area. The area estimate counts overlap and is independent of GPU timing.

## Project decals onto selected materials

Ask `view.diagnose` for `passes:["materialIds"]` in the target view. In Psychoscript, read exact integer samples at internal pixel coordinates measured from the top left. A diagnostic preview uses false colors, so use the raw channel for ID selection.

```js
const samples = await call("view.buffer", {
  artifact: view.buffers.context.materialIds, points: [[x, y]]
})
const id = samples.rows[0].values.kindPlusOne
```

Each positive value is the internal material kind plus one. Several objects can share a material and a single object can have multiple kinds. Recheck these values when the scene or asset cook changes. Zero means sky.

```json
{"type":"decal","materialFilter":{"version":1,"mode":"allow","ids":[2,7]}}
```

Place this entry in an emitter's `render` list. The projection accepts only the listed receivers. Use `deny` to exclude them, or omit `materialFilter` to project on all eligible receivers. Provide 1–8 distinct positive unsigned 32-bit integers. Each emitter controls its own decal layer, including in composed systems. Other layers, simulation, collision, lifetime and the existing plane and slope checks are independent of this selection.

1. Run the [decals example](examples/decals.psy) returned by `describe({topic:"decals"})` through `script.run`. Its default marks flat ground. Pass `{"mode":"deny","ids":[2]}` to exclude that kind. Pass `{"filtered":false}` for the control.
2. Preview the returned `visibility` input through the `visibility` example. Check the selected `materialFilter` and `coverage.positiveWeight`. Projection counters and hardware depth counts include candidates that can receive zero weight.
3. Review the example's `edit` before applying it. For filtered effects, `plugin.apply` requires `buffers.surfaces` from the same invocation as `source` and `config`. Always build the buffer map from `report.graphics`. An effect with no filters emits no `surfaces` product.
4. `inspect` requests the full table automatically on a filtered effect. Set `surfaces:true` to verify an empty table after removal. Pass the observation to `profile` or `explain`. Read `diagnostics.surfaces` for matching tick, frame, markers and sorted receiver IDs. An unavailable table leaves the receiving policy unverified.

### What an unfiltered effect costs

The same package supports both cases. A single material filter anywhere in a composition emits the `surfaces` product, even on a dormant emitter. The ordinary sprite draw and its two coverage meters then read `@materialIds`. Removing all policies omits that product. The public graph allows the host to select the original `sheets` shader for all three passes when the input is absent. No application flag is needed. Other products such as `looks` and `atlas` are independent.

To inspect this decision from Psychoscript, run the [decals example](examples/decals.psy) with `{"filtered":false}` and again with `{"filtered":true}`. Compare `selection.bound`, `selection.materialIdBytesPerPixelIfSpecialized` and `edit.buffers`. The same selection estimate is available on `report.budget.graph.selection` for a cooked effect. The static graph and its reservations describe the full admission cost. Requesting an empty table with `surfaces:true` does not create a policy.

The policy table always reserves 576 bytes. The material image costs 4 × internal width × internal height bytes once across all readers. At 640 × 360 this adds 921,600 bytes when required. An immutable export without a policy can omit that image if it has no other reader. A mutable session or another package may retain it. Check the actual renderer allocation named `plugin.materialIds` and the requesting passes for the frame of interest. Memory eligibility alone does not predict GPU time.

On frames with a renderer package report, read `diagnostics.graph.productVariant.mode` from `profile` or `explain`. The `absent` mode uses the shader without material matching. The `bound` mode reads the policy. The `conservative` mode keeps the full shader available across input changes. If the observation lacks this field, the selected mode is unknown. Keep the original product and request a readback when verifying the markers themselves.

## Build an effect

Pass `effect` with the full document, `preset` with a built-in name, or `[{id:"source",document:"falls"}]` as the second methods argument. Edit a copy using named paths. For a revision-aware replacement always supply the expected source digest. The package keeps IDs stable across unrelated field changes.

| Goal | Tool and evidence |
|---|---|
| Explore | `list` shows editable presets. `read` returns resolved source and record keys. `describe` returns focused examples. |
| Author | `create` and `validate` return immutable source and compiled plan products. `resource` builds a reusable shape, vector or distance field, gradient or curve. |
| Reuse | `derive` pins a parent. `patch` and `diff` use emitter and module IDs. Review `rebase` conflicts, then `flatten` to remove the parent. Use `compose` to share one runtime between independent members. |
| Diagnose | `report` and `explain` run the fixed-step reference. Use `baseline`, `check` and explicit field thresholds to test changes. |
| Preview | `sheet` proposes a shot grid. `clip` proposes a timeline. Run the engine render operation to produce frames. `inspect` proposes a read request and `profile` interprets the captured evidence. |
| Deliver | `bake` creates cache pages or plans a flipbook. `publish` returns a local library artifact with dependency pins and makes no network request. |

Use metres, seconds, radians and +Y up. Supply linear RGBA or sRGB hexadecimal tints. Inspect `report.parameters` for numeric keys, types, ranges, binding and which changes apply to existing particles. Put reusable logic in checked `particleUpdate` modules. The compiler verifies reads, attributes, writes and instruction limits before producing the plan. Programs cannot issue engine commands. See [campfire](presets/campfire.json) for a cooling program and [field](examples/field.psy) for explicit fallback data.

In a [streamed world](../../docs/streaming.md#floating-frame), forces, collision planes and programs keep working in the frame the level opened in. A program reads and returns positions in that frame. A place in the plan therefore stays where it is in the world after the origin moves. If a script sets such a place as a parameter later, convert it into the opening frame first.

## Move a force with its source

A portal carried by an actor can orbit the center of that actor and still fall under world gravity. In 0.12.0, each `orbit`, `vortex`, `attract`, `repel` or `gravity` update takes its own `frame`. Omission means `"world"`, preserving the original motion. This example uses metres and radians per second.

```json
[
  {"id":"turn","type":"orbit","origin":[0,0.4,0],"axis":[0,0,1],"strength":2,"frame":"instance"},
  {"id":"fall","type":"gravity","value":[0,-9.81,0],"frame":"world"}
]
```

* `frame:"instance"` uses the free instance's position or the current owner, socket or weighted skin pose plus the attachment offset. An origin is a point. Its offset follows rotation and scale, then the instance translation is added. An axis or gravity vector uses only the basis. Under nonuniform scale the direction changes, while the spin rate and authored acceleration magnitude stay fixed. Rotation follows the right-hand rule about the transformed axis in world space.
* Emitter `space:"local"` carries existing particles with a moving source. With `space:"world"` an attraction point can move through a cloud whose particles stay behind. The force frame is independent of this choice.
* Missing attachments suspend instance forces while other updates and ageing continue. Check `inspect.attachmentStatus` and `stats.missingAttachments`. A collapsed transformed axis or acceleration direction contributes nothing on that step. An axis must have length above 1e-8 for an instance orbit or vortex.

Call `describe({topic:"motion"})` and pass `report.details.frames.example.source` to `script.run` with `input:{}`. The [preview](examples/force-frames.psy) prepares named overrides for the installed portal without committing any changes. Set `input.effect` to an inline effect or supply an array such as `input.modules:["gravity","orbit"]` to choose which types to move. Read `report.emitters[i].forceFrames` on the inspected effect for module IDs, update indices, frames and explicit overrides. For moving anchors use actual gameplay and the `particle` query. The offline `report` uses a fixed position and identity orientation. The random-access `sample` rejects instance forces.

Earlier guests reject plans containing these new operations. When rolling back to 0.11, restore the previous source and compiled input together. An explicit world declaration compiles to the same bytes as an omitted frame, but its source still needs the new parser.

## Author and inspect a birth program

VFX 0.7.0 adds `particleSpawn` to the bounded Psychoscript subset. Run `describe({topic:"birth"})` and supply `report.details.source` to `script.run` with `input:{}`. [The rosette](examples/rosette.psy) constructs two uses of one original function, one drawing an additive ribbon and one drawing points. The result includes the editable effect, a portable library artifact, two before-and-after traces for the same birth and a camera request. Pass `result.visibility` as the input to the visibility example below. To try your own function, supply `input.source` as a string taking `(p,inputs,dt)` and returning the same three outputs. The particle compiler validates it without executing that string as a gameplay script.

Declare a module once in `effect.modules`, then attach it by local ID to an emitter's `spawn.modules`. The following example places each birth on a ring. A module can use the same typed math, curves, gradients, texture and field sampling as `particleUpdate`. The compiler accepts local constants and a final object containing the declared writes. Loops and calls to host functions are rejected.

```js
const ring = {
  id:"ring", version:1, stage:"particleSpawn", inputs:{radius:.5},
  source:`function ring(p,inputs,dt){
    const t=p.birthRandom.x*6.283185
    return {position:p.position+vec3(cos(t),sin(t),0)*inputs.radius}
  }`,
  writes:["position"]
}
const effect = {schema:1,id:"halo",modules:[ring],emitters:[{
  id:"dots",capacity:48,spawn:{rate:24,modules:[{id:"place",module:"ring"}]},
  init:{life:1,width:.04},render:[{type:"sprite",blend:"add"}]
}]}
const {methods:fx} = await studio().plugin("vfx")
const result=await fx.previewBirth({effect,emitter:"dots",seed:7,ordinal:12})
return result.report.birthSample
```

* The fixed-tick guest evaluates the listed birth steps once, after shape sampling, attachment transformation and event inheritance. Each step sees the prior step's writes. After the last step, previous position and origin start at the new position. Appearance curves and birth events use the result. Later update steps start on the following tick. Manual parameter changes affect future births. Existing rows keep their values unless an update or live appearance control changes them.
* Read `p.birthRandom` as four values in [0,1) keyed by system and instance seed, emitter ID, full birth ordinal and the local call ID. Reordering declarations preserves these streams. Use explicit attribute slots, matching types and initial values to share state across stages. Attribute writes use the declared bounds. The packet has four custom lanes.
* For an ordinary birth, `previewBirth` samples one ordinal at a stationary, unrotated anchor with optional `position` and manual `params`. It returns a CPU trace including each step's random values, incoming and outgoing state, plus final appearance. The preview excludes admission, smoothing, automatic bindings and live motion. For gameplay verify the actual `particle` query, tick and ordinal. For visible pixels use a camera sweep.
* Each system permits eight programs and each emitter permits 16 combined spawn and update steps. The fixed tick shares 1,024 birth-program credits in normal admission order. Each call costs eight credits plus its VIR1 instruction count. Ordinary births cost zero credits. Both kinds share the original 2,048 birth cap. Inspect `report.emitters[i].spawnPrograms` for the per-birth charge and cap in isolation. `stats.birthLimited` counts requests excluded by either shared limit. Credits bound program work. Measure total host fuel with `plugin.run` before scaling a complex effect.

## Program a response to a particle event

VFX 0.8.0 adds `particleEvent`. Run `describe({topic:"impact"})`, then pass `report.details.source` to `script.run` with `input:{}`. [The impact example](examples/impact.psy) sends a moving droplet into a plane. Its children fan out using the measured contact normal and incoming speed. Try your own bounded function as `input.source`. The result includes a recorded event, a child trace, a second trace with a narrower spread, and `visibility` for the camera workflow below.

Use an incoming `events` edge and a child with `spawn:{eventOnly:true,modules:[{id:"spray",module:"scatter"}]}`. Set the referenced module's stage to `particleEvent`. Calls can mix with ordinary `particleSpawn` steps in order. A child with a response program rejects manual bursts. Each admitted child runs the calls once on the next unpaused simulation step, after inheritance and before appearance. The same credit limit, output types and four attribute lanes apply. The fixed-tick CPU guest commits the result for WebGPU rendering. No extra grants, GPU passes or checkpoint storage are required.

| Read-only member of `p` | Value at delivery |
| --- | --- |
| `eventPosition`, `eventVelocity` | Queued world point and parent velocity in m and m/s. Contacts use the point on the surface and velocity before collision response. |
| `eventNormal`, `eventTint` | Unit contact normal or zero for other events, and the queued linear RGBA. The raw values are independent of the edge's `inherit` and `tint`. |
| `eventKind` | 0 firstContact, 1 contact, 2 death, 3 birth or 4 named module. For named events use [copy](#emit-a-named-event-from-a-custom-module) to pass selected scalar attributes. |
| `eventIndex`, `eventCount` | Original zero-based sibling and requested count. A full pool can admit only the prefix or, with replacement, the suffix. |
| `eventParent`, `eventTick`, `eventOrdinal` | Parent particle ID, emission tick and event group serial. Tick and serial use their low 24 bits. No live lookup of a retired parent occurs. |

To replay one child, use a committed `queuedEvent({index})` result or one of the first 16 admitted groups in `report.measurement.events.samples` for response targets. Check `truncated`, `spawnPrograms.routes`, `queueDropped` and `birthLimited`. Preserve the matching source digest, instance seed and **child** birth ordinal. The queue's `ordinal` identifies a group. A new emitter receiving a single group starts its child ordinals at zero. For multiple groups capture the child's actual `particle.ordinal`. Supply evaluated parameter values at delivery for overrides.

```js
const {methods:fx}=await studio().plugin("vfx")
const {effect,seed,emitter,expected,event,eventIndex,ordinal,params}=ctx.input
const replay=await fx.previewBirth({effect,seed,emitter,expected,event,eventIndex,ordinal,params})
return replay.report.birthSample
```

Replay validates the current source digest and route, including source, target, kind, name key and count. It accepts supplied snapshots for experiments and cannot authenticate their origin or prove admission. It inherits the event location, so omit `position`. Distinguish duplicate edges by target or count. Inspect `trace` to see the inherited values before any changes. The raw event stays fixed across steps. In gameplay, pause holds queued snapshots and a structural reconfiguration clears them.

## Program a visual change on the GPU

From VFX 0.5.0, give an emitter a `presentation` object. The WebGPU particle pass evaluates this example against each live display row. Declare `gain` as a number parameter with a default and a range. Send `set` during play to change existing particles.

```js
const presentation = {
  version:1, stage:"presentation", id:"pulse",
  inputs:{amount:{param:"gain"}},
  source:"function pulse(p,inputs,dt){return {size:p.size*(1+inputs.amount*sin(p.age*6))}}",
  writes:["size"]
}
```

Use one typed function per emitter. Read `p.position`, `p.previous`, `p.velocity`, `p.size`, `p.rotation`, `p.tint`, `p.age`, `p.life`, `p.normalizedAge`, the low 24 bits of the birth ID via `p.id` and the fixed step `dt` in seconds. Literal and parameter inputs support scalar values, vectors and linear colors. Enum bindings read the current ordinal. Expressions support local constants, constructors, swizzles, arithmetic, vector math, smoothstep, comparisons and conditionals. Return the declared subset of position, velocity, rotation, size and tint. Output alpha cannot exceed incoming alpha. Reduced flash bypasses the program. Use a separate emitter for native lamps.

The display row already includes appearance curves, quality and fade. Motion translates both interpolation endpoints by the same displacement. Velocity changes sprite orientation or stretch where the renderer uses it. No visual result feeds the next step. Repeated views, tick jumps and restored scenes start from the supplied committed row. Independent analytic water surfaces retain their simulation inputs. For persistent attributes, table sampling, contacts, event logic and lifetime changes, use a `particleUpdate` module. Guest queries, headless reports and particle caches describe simulation values. Use rendered frames to assess visual coverage.

Inspect `report.emitters[i].presentation` for source locations, cost bounds and reads. Call `previewDisplay` with `effect`, `emitter` ID, `particle` and optional evaluated `params` to compute a CPU reference in `report.displaySample`. Supply a display row including its previous position, rotation and optional `reducedFlash`. Floating-point transcendental results can vary across devices. Keep intermediate magnitudes below 10³⁰. For actual measurements, read GPU ranges `source` and `extra` before the program, `particles` and `endpoints` afterwards, then compare matched captures. [Authoring](examples/display.psy) and [gameplay](examples/display.game.psy) show two instances, a live edit, pause and cleanup.

The cook checks at most 24 instructions per program including constants and writes. Without grids, it emits a data product of 800 bytes per emitter through the highest programmed slot. Pass `buffers.looks = made.files.presentation.id` to `plugin.apply` with the source, config and any other graphics products from that invocation. A project can change the function by cooking and binding a new input to the same installed package. The player uses the package shader on Standard and Compact. There is no project shader compilation step, new permission, or native dependency.

The display graph reserves 49,920 bytes for instructions, controls and previous endpoints plus the grid reservation below. A program publishes 272 bytes per instance through the highest active slot, at most 4,352 bytes per tick. Without programs, the guest publishes an empty display channel, the cook omits the product and the shader copies rows without evaluating instructions. The additional shaders still contribute to device pipeline startup. Use pass timestamps on the target device to estimate runtime costs.

## Build a visual field on the GPU

From VFX 0.9.0, use `describe({topic:"grid"})` and run `report.details.source` with `script.run`. The [wave example](examples/grid.psy) produces a reusable effect, a CPU reference and a visibility experiment. Pass its `visibility` output to the `visibility` topic program. The visible crest bends while the committed particles stay in a straight line. This stage derives **presentation only**. Collisions, events, physical motion, native lamps, guest queries and the particle cache keep their simulation values.

Add this object as `presentation.grid`. Read the field in the display function, for example with `return {position:p.position+vec3(0,p.field.x,0)}` and `writes:["position"]`. Declare `height` as a numeric effect parameter.

```js
const grid = {
  version:1, id:"tide", stage:"grid", plane:"xy",
  origin:[-1.8,.5,0], extent:[3.6,1], iterations:2,
  inputs:{gain:{param:"height"}}, writes:["field"],
  source:`function tide(p,inputs,dt) {
    const wave = sin(p.position.x*3.6+p.age*8)
    return {field:vec4(wave*inputs.gain,wave,p.position.y,p.id)}
  }`
}
```

* The `generate` pass evaluates the function at 64 world-space points per matching active instance before `publish`. The 8×8 lattice includes both boundaries. Select `xy` (default), `xz` or `yz`. Supply two extents of 0.001–100,000 metres and an optional 3D origin, default zero. The other coordinate stays fixed. Inputs are cell position, row-major cell ID 0–63, elapsed instance seconds `p.age`, fixed `dt`, literals and live parameters. Pause holds the instance clock. Each evaluation starts from these inputs with no prior GPU history.
* Return one signed vec4, clamped to ±10,000 per lane. Each of 0–4 optional smoothing iterations combines half the current value and one eighth of each axial neighbor. The boundaries repeat the edge cells. The display function gets the bilinear sample at the original committed position, clamped to the grid. Reduced flash bypasses both programs.
* Inspect `report.emitters[i].presentation.grid` for reads, input bindings, product offsets, costs and tile layout. Run `previewDisplay` with `instanceTick` from the instance's `inspect.ageTicks`, evaluated `params` and a committed `particle`. Read `displaySample.grid.initial`, `cells`, `coordinate` and `sample` for the CPU reference. Keep `instanceTick` separate from particle age and the game tick.
* For a live measurement add `grid:"foam"` and the current `handle` to [probe-live](examples/probe-live.psy), or to `inspect` before `runtime.query`. Read `diagnostics.grid` in `profile` or `explain`. This opt-in 1,056-byte tile reports 64 filtered cells in row-major order when `applied` is true. Check the active document, input digest, tick and frame. Dormant tiles have no readable cells.

The plan accepts up to four grids including linked members. Each grid gets its own 24 instructions per cell. The `looks` product for a grid plan contains 12,800 bytes of emitter slots and 832 bytes per grid. Every installed 0.9 graph reserves an additional 70,912 GPU bytes and a fixed 4,096-lane update dispatch. An inactive, reduced or unrelated slot only invalidates its tile and skips the program and filter. This also holds for projects with zero grids. Active instances evaluate matching grids even between births or off camera. No new channel, checkpoint array or capability is required.

## Measure visible rows and overdraw

VFX 0.6.0 adds an optional private camera experiment. Run `describe({topic:"visibility"})` on the installed VFX methods. Use `report.details.source` with `script.run` or run [visibility.psy](examples/visibility.psy) directly with input like this.

```json
{
  "settings":{"preset":"waterfall","seconds":[1,2],"distancesM":[4,8],
              "target":[0,1.5,0],"direction":[0,0,1],"vfov":48,
              "resolution":[384,216],"profile":"standard"},
  "emitter":"drops","draw":"sprite","rowLimit":2,
  "edits":[{"tick":90,"param":"flow","value":1.5}],
  "reducedFlash":false
}
```

Supply an effect in `settings.effect` or an editable source in `files` instead of a preset. Choose 1–8 camera/time combinations on 60 Hz boundaries starting at tick 2, or tick 3 with reduced flash. Use up to eight numeric edits and capture after the edits. Each edit sends a live `set` to the private instance. The program checks that measured and unmeasured images, clocks, camera settings and classification counters match before reporting results. It leaves the project revision and development game alone.

* Use `shots[i].coverage.positiveWeight` for covered pixels, fragment writes, overlap, mean and peak hits. Inspect `coverage.image` with `artifact.read` for the heat map. The host counts actual writes with positive source weight after shader discard and hardware depth. Later blending can hide a contribution. Multiple emitters and draws can cover the same pixels. Never sum pixel counts to obtain a union.
* `withoutDepth` keeps clipping, soft fades, texture transparency and shader discard. `depthRejectedPositive` counts the difference attributable to the hardware depth test. Saturation at 2,048 hits makes totals lower bounds and disables the subtraction. `estimatedQuadPixels` and `centerDepthPassed` are separate projection diagnostics.
* `rowLimit` selects up to eight live rows for individual measured sweeps. `visible.count` is exact after an exhaustive scan or a measured zero. A partial scan reports bounds instead. Position in the dense packet can change each tick. Preserve tick, frame, particle ID and draw together. For trails a row denotes an outgoing segment.
* Choose `sprite` for the combined distortion, projected decal and alpha sprite layers, `glow` for additive sprites, `trail` or `radiant` for alpha or additive ribbons. Mesh, light and analytic water draws support whole-pass observation only. Set `wholeDraw:true` for an extra whole-pass measurement when the draw executes. The host rejects measurement of an unsubmitted pass.

For custom controllers use the `visibility` cook with `probe:{version:1,emitter:"drops",draw:"sprite"}` and optionally a zero-based `probe.particle`. Bind the returned products to a private sweep candidate in the same way as [sweep](examples/sweep.psy). Select `measureDraw:{plugin:"vfx",pass:plan.report.probe.passes.tested}` or the `withoutDepth` pass. The cook alone measures nothing. Use an ordinary `create` or `validate` cook when committing a shipping configuration.

The program makes three sweeps, one per individual row tested and one if whole-pass validation is enabled. A measured tile adds an RG16F attachment of four bytes per internal pixel. Every VFX graph reserves an extra 8,192 bytes and eight optional draws. Ordinary inputs submit zero diagnostic instances. A probe streams four bytes per selected row, with one clipped sentinel when empty. It can submit up to 245,760 extra vertices. Device startup, readbacks and pass timing may include diagnostic overhead.

For a live game use [probe-live](examples/probe-live.psy) with `input:{attachment,document,handle,capture:true}` to retain camera, image, active revision and frame-tagged counters. On Core 212 the live API cannot instrument a draw. Call `profile` with an actual sweep tile in `observation` to read `diagnostics.drawCoverage`. A draw attachment carries no independent emitter identity. Use the private experiment above when attributing a measurement to a particular emitter.

On a development host supporting live draw coverage, add `measureDraw:"radiant"` to the probe input for a whole additive ribbon pass. Read `profile.drawCoverage` at the returned GPU frame and tick. Set `capture:true` for the color artifact and, where available, a heat map in `profile.drawCoverage.image`. Omit the selector to skip instrumentation. This option is independent of the private per-emitter sweep.

## Preview and commit

Run [sweep](examples/sweep.psy) in a clean scene with `input:{}`. This measures two flow values at three times and three distances. The candidate contains a private controller and never replaces the live script. [compare](examples/compare.psy) takes `left` and `right` effect arguments plus shared `capture` options. A changed camera makes the pair incomparable. Thresholds apply only to matched captures.

Once satisfied, run a clean cook at the revision being edited. For a first install the following returns a dry run.

```js
const fx = (await studio().plugin("vfx")).methods
const made = await fx.create({preset:"waterfall"})
const edit = {id:"vfx",base:ctx.revision,document:made.report.id,
    invocation:made.invocation.id,source:made.files.source.id,
    config:made.files.config.id,buffers:{}}
for(const [id,entry] of Object.entries(made.report.graphics))
    edit.buffers[id]=made.files[entry.product].id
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

Keep the system ID and all active member IDs. Reordering emitters or controls is safe. Keep the name, type and binding of each active manual control, and ensure its current and target values fit the new bounds. Numbers, integers, booleans, vectors and colors carry over. Retain the selected labels of enums and resource controls. New parameters start at their defaults.

Active handles keep the resolved seed, attachment, pause state, birth priority and reduced-flash setting. The clock for each effect restarts, particles and pending child events are cleared, and unresolved explicit bursts get rejected receipts. Fresh render channels become available on the next simulation step. Use the `runtime` topic to inspect transition counts and rejection reasons.

## Select resources by name

[Prism fan](presets/prism-fan.json) has two palettes, scales, weighted masks and vector fields. Its [authoring script](examples/choices.psy) resolves option keys once. Press C in [gameplay](examples/choices.game.psy) to change every control together.

```json
{
  "params":{"palette":{"type":"gradient","values":["ember","ice"],"default":"ember"}},
  "resources":{
    "ember":{"type":"gradient","data":{"keys":[[0,[3,0.28,0.02,1]],[1,[1,0.03,0.01,0]]]}},
    "ice":{"type":"gradient","data":{"keys":[[0,[0.02,1.3,3,1]],[1,[0.05,0.32,1,0]]]}}
  }
}
```

Bind this parameter on an update such as `{"id":"tint","type":"colorOverLife","asset":{"param":"palette"}}`. Use type `curve` for scalar lifetime curves. For type `asset`, set `kind` to `mask`, `spline`, `mesh`, `vectorField` or `distanceField`. Each option names a resource or pinned dependency. Put the binding on the shape, vector field update or SDF contact. All choices of a shape need the same number of points. Field choices share dimensions, origin and spacing. The 32-curve plan limit and 32 points per emitter include every alternative.

In `report.parameters`, find the parameter's `key` and an entry under `choices`. Pass these keys to `choose` as `{handle,param,choice}`. This applies on the command tick without restarting the effect. A new spawn shape affects future births. Spline followers, fields and lifetime curves use the current selection on existing particles. Read the key from `value.choice` and its name from `profile` under `observed.parameters[name].choice`. Reports and sheets accept labels. Numeric `set` and `startSet` take the current ordinal in lane zero.

VFX5 appends selectors and 96-bit label identities to the cooked plan. The public key is the first 32 bits. The cook rejects collisions within a parameter. Migration resolves both current and target choices by identity, including reordered enums. Removing the selected label rejects the swap and identifies the parameter. A numeric use of an enum still reads its ordinal in the new order. Legacy VFX2–4 plans remain readable. Recompile a legacy active enum at a clean restart before migrating it.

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

The `emitters` topic describes the version 1 contract. Named events use VFX4 or VFX5 binary plans. Effects without named controls or events retain VFX2 or VFX3. Keep the matching package and plan with each checkpoint.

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

From 0.8.1 each emitter's `appearanceSources.alpha` and `appearanceSources.width` list the initial value, the last particle program that assigns a new base value, and the curves that multiply it. The `inspect` path identifies where to start. A true `zeroFromSource` means that the authored value is zero and no program replaces it. In other cases, check the program, inherited event values, live parameters, curves and instance fade together. A contributor alone may not explain the result. Reference measurements and live opacity findings include this information in `evidence.inputs`. The [repair example](examples/repair.psy) checks the repaired value against a measured baseline.

To diagnose a specific frame, pass the same `observation` as `profile` to `explain`. Read `report.explanation.findings` alongside `report.diagnostics`. Each finding includes the scope, a rule, an inspection path, measured evidence and a suggested check. Tick values describe committed state. Cumulative counters cover the period since reset. Frame counts combine emitters. A center behind the sampled depth does not establish full occlusion. Missing measurements are flagged under `available`. Up to 128 findings are returned, with `total` and `truncated` for overflow.

Use `expectedInputDigest` for a strict check against the active renderer input. [Probe-live](examples/probe-live.psy) supplies it and returns both the profile and the explanation. Omitting `observation` retains the existing fixed-step reference. Keep reference settings such as `seconds` out of an observed request.

The live profile keeps `build` and `revision` for the launch. Use `inputBuild` and `inputRevision` for the active scene after a swap, seek or rollback. The renderer supplies `inputDigest` and `inputResetTick` when available. Pass `inputRevision` to [probe-live](examples/probe-live.psy) when the active revision differs from the project head. The script requires an active document and checks its revision and compiled digest against the observed frame.

Export using `build.create`, `build.verify` and `export.web`. The game loads the selected runtime and cooked inputs without the authoring service. On removal, first switch off any required gameplay dependency and keep the last verified build until its replacement passes. Package tests and SDK examples are available through `plugin.package.test`.
