# VFX

Editable particle effects: sparks, smoke, fire, spray, ribbons, decals and lights. An effect is a JSON document. It is simulated at 60 Hz on the CPU, so the game can read it and replays are exact. WebGPU draws it. The particle system of the engine works independently of this plugin.

## Use it

- The [code of the scene](../../docs/scene-recipes.md) says which effect the game has. `stock_effect("waterfall")` takes one that the engine brings, `effect("spray", [particles(…)])` writes one in code, and `setting("pluginConfigs.vfx.effect", …)` takes a whole document as JSON. No command of the plugin changes the project.
- The tools take `preset`, `effect` or `files:{source:{json}}`. They return a `report` and `products`. The product `source` holds the full effect.
- In the game script, `f.plugin("vfx")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, then the command, and the answer is in `f.result(key)` on the next tick. Use a new positive `request` number for each `play` and `burst`, and keep the `handle` that comes back.
- `vfx.describe {topic}` explains one part of the plugin with the current limits, for example `runtime`, `motion` or `workflow`. The topics `resources` and `decals` return whole programs for `script.run`.

This measures an effect without changing the project.

```sh
./pe --session "$SID" vfx.report '{"preset":"waterfall","seconds":4,"params":{"flow":2}}'
```

The numbers are in `report.measurement.emitters`. Drops reach the plane on step 42 (`drops.firstContactTick`), and their spray starts one step later. This program shows what a pool that is too small loses. It ends with 1,200 dropped births.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
      {"op":"vfx.create","args":{"preset":"waterfall","changes":[{"path":"emitters/spray/capacity","value":64}]}},
      {"op":"vfx.report","args":{"effect":"$last.products.0.json","seconds":4,"params":{"flow":2}}}
    ],"return":"$last.report.measurement.emitters.spray"}"#)
}
```

| Goal | Tools |
| --- | --- |
| Explore | `list` shows the presets. `read` returns the source and its keys. |
| Author | `create` and `validate` check an effect. `resource` builds a shape, a field, a gradient or a curve. |
| Reuse | `patch` and `diff` address emitters and modules by id. `derive` keeps a link to a parent, `rebase` moves it to a newer parent and `flatten` removes it. `compose` joins several effects. |
| Diagnose | `report` runs the simulation and names likely causes. `baseline` and `check` compare a change with earlier numbers. |
| Look | `sheet` plans a grid of shots for `render.sweep`, in `report.preview`. Each series puts `launch` into the state of the game script, which passes it to `playSet` on tick 1. `clip` plans a timeline. |
| Bake | `bake` makes cache pages or plans a flipbook. `publish` makes a library file. |

## Examples

This game script is [falls.game.venom](examples/falls.game.venom). It needs `stock_effect("waterfall")` in the code of the scene. It starts the waterfall, turns its flow up with the forward key and counts the falling drops. The two numbers are the `key` of the parameter `flow` and of the emitter `drops` in the answer of `vfx.report`.

```venom
@derive(std.Json)
pub struct State { pub falls: u32 = 0u32, pub drops: u32 = 0u32 }
@derive(std.Json)
struct Play { request: u32, seed: u32, position: [f32; 3] }
@derive(std.Json)
struct Flow { handle: u32, param: u32, value: [f32; 4] }
@derive(std.Json)
struct Emitter { emitter: u32 }
@derive(std.Json)
struct Answer { status: u32 = 0u32, handle: u32 = 0u32, live: u32 = 0u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let vfx = f.plugin("vfx")
    if f.tick == 1u32 {
        vfx.call(mut f, "falls", "play", Play { request: 1u32, seed: 7u32, position: [0.0f32, 0.0f32, 0.0f32] })
    }
    if f.result<Answer>("falls") is .Some(a) { s.falls = a.handle }
    if s.falls != 0u32 {
        let flow = 1.0f32 + f.input("moveY")
        vfx.call(mut f, "flow", "set", Flow { handle: s.falls, param: 3184006805u32, value: [flow, 0.0f32, 0.0f32, 0.0f32] })
    }
    if vfx.query<Emitter, Answer>(mut f, "stats", Emitter { emitter: 245270637u32 }) is .Some(a) { s.drops = a.live }
}
```

These are single programs for `script.run`.

- [quickstart.venom](examples/quickstart.venom) writes an effect as a document and measures it for two seconds.
- [sweep.venom](examples/sweep.venom) draws a contact sheet of an effect at several times and distances. [compare.venom](examples/compare.venom) draws two effects and compares the pictures. Both take their edits back and need the authoring player.
- [rosette.venom](examples/rosette.venom), [impact.venom](examples/impact.venom) and [grid.venom](examples/grid.venom) use functions of their own for the birth of a particle, for the sparks of an impact and for the picture alone.
- [falls.venom](examples/falls.venom) changes the stock waterfall. [industrial-blast.venom](examples/industrial-blast.venom) composes a flash, fire, sparks and smoke into one timed blast.
- [field.venom](examples/field.venom) builds a vector field and a curve as files and packs them into one effect.
- [graphics.venom](examples/graphics.venom) gives particles a mesh and a flipbook of your own.
- [decals.venom](examples/decals.venom) projects marks onto chosen materials. [force-frames.venom](examples/force-frames.venom) lets the forces of the portal turn with the actor that carries it.
- [repair.venom](examples/repair.venom) finds a pool that is too small, enlarges it and checks the repair against a baseline.
- [portal.venom](examples/portal.venom) puts the portal and a script for it into the project. The others leave the project as it was.

## Use your own mesh and flipbook

One `graphics.geometry` and one `graphics.sheet` serve all emitters of an effect. The first shapes the particles of a `{"type":"mesh"}` renderer. The second fills the sprites of `{"type":"sprite","appearance":"flipbook"}`.

- **Mesh.** `fine` holds 3 to 768 corners, three for each triangle. `coarse` is optional and draws particles smaller than 16 pixels. `material` is linear red, green and blue plus the roughness, and the tint of the particle multiplies it. The mesh is centred and scaled to the width of the particle.
- **Flipbook.** `file` and `sha256` name a PNG that you pass in `files`. Add `tileWidth`, `tileHeight`, `columns` and `rows`, and `padding` if every tile has a border. The whole sheet may have 262,144 pixels. `fps` plays the frames at that rate. Without it they spread over the life of the particle. `loop`, `interpolate` and `colorSpace:"srgb"` are optional. The atlas of `vfx.bake` fits.

`vfx.create` puts the pictures into the effect, as `graphics.sheet.pixels`. The code of the scene takes the effect from its product `source`, with `setting("pluginConfigs.vfx.effect", …)`. No player then opens a file, and the browser and the desktop draw the same texels. [graphics.venom](examples/graphics.venom) does this.

## Project decals onto selected materials

Ask `view.diagnose` for `passes:["materialIds"]` in the target view. Then `view.buffer` reads exact integer samples at internal pixel coordinates measured from the top left. A diagnostic preview uses false colors, so use the raw channel for ID selection.

Each positive value is the internal material kind plus one. Several objects can share a material and a single object can have multiple kinds. Recheck these values when the scene or asset cook changes. Zero means sky.

```json
{"type":"decal","materialFilter":{"version":1,"mode":"allow","ids":[2,7]}}
```

Place this entry in an emitter's `render` list. The projection accepts only the listed receivers. Use `deny` to exclude them, or omit `materialFilter` to project on all eligible receivers. Provide 1–8 distinct positive unsigned 32-bit integers. Each emitter controls its own decal layer, including in composed systems. Other layers, simulation, collision, lifetime and the existing plane and slope checks are independent of this selection.

1. Run the [decals example](examples/decals.venom) through `script.run`. It marks flat ground. Change `mode` to `deny` to exclude that kind, or leave out `materialFilter` for the control.
2. Put the effect of the product `source` into the code of the scene with `setting("pluginConfigs.vfx.effect", …)` and look at the picture.

In a [streamed world](../../docs/streaming.md#floating-frame), forces, collision planes and programs keep working in the frame the level opened in. A program reads and returns positions in that frame. A place in the plan therefore stays where it is in the world after the origin moves. If a script sets such a place as a parameter later, convert it into the opening frame first.

## Move a force with its source

A portal carried by an actor can orbit the center of that actor and still fall under world gravity. This example uses metres and radians per second.

```json
[
  {"id":"turn","type":"orbit","origin":[0,0.4,0],"axis":[0,0,1],"strength":2,"frame":"instance"},
  {"id":"fall","type":"gravity","value":[0,-9.81,0],"frame":"world"}
]
```

* `frame:"instance"` uses the free instance's position or the current owner, socket or weighted skin pose plus the attachment offset. An origin is a point. Its offset follows rotation and scale, then the instance translation is added. An axis or gravity vector uses only the basis. Under nonuniform scale the direction changes, while the spin rate and authored acceleration magnitude stay fixed. Rotation follows the right-hand rule about the transformed axis in world space.
* Emitter `space:"local"` carries existing particles with a moving source. With `space:"world"` an attraction point can move through a cloud whose particles stay behind. The force frame is independent of this choice.
* Missing attachments suspend instance forces while other updates and ageing continue. Check `inspect.attachmentStatus` and `stats.missingAttachments`. A collapsed transformed axis or acceleration direction contributes nothing on that step. An axis must have length above 1e-8 for an instance orbit or vortex.

`vfx.describe {"topic":"motion"}` lists the forces. Set `frame` on each force that is to move. Read `report.emitters[i].forceFrames` of `vfx.report` for module IDs, update indices, frames and explicit overrides. For moving anchors use actual gameplay and the `particle` query. The offline `report` uses a fixed position and identity orientation. The random-access `sample` rejects instance forces.

## Author and inspect a birth program

A birth program is a small function `(p,inputs,dt)` in the `source` of a module. It returns the attributes that the module lists in `writes`. This text has its own small language, which looks like JavaScript. The particle compiler checks it, and it never runs as gameplay code.

Declare a module once in `effect.modules`, then attach it by local ID to an emitter's `spawn.modules`. The following example places each birth on a ring. A module can use the same typed math, curves, gradients, texture and field sampling as `particleUpdate`. The compiler accepts local constants and a final object containing the declared writes. Loops and calls to host functions are rejected.

```sh
./pe --session "$SID" vfx.previewBirth '{"emitter":"dots","seed":7,"ordinal":12,"effect":{
  "schema":1,"id":"halo",
  "modules":[{
    "id":"ring","version":1,"stage":"particleSpawn","inputs":{"radius":0.5},"writes":["position"],
    "source":"function ring(p,inputs,dt){ const t=p.birthRandom.x*6.283185; return {position:p.position+vec3(cos(t),sin(t),0)*inputs.radius} }"
  }],
  "emitters":[{
    "id":"dots","capacity":48,"spawn":{"rate":24,"modules":[{"id":"place","module":"ring"}]},
    "init":{"life":1,"width":0.04},"render":[{"type":"sprite","blend":"add"}]
  }]
}}'
```

The result is in `report.birthSample`.

* Read `p.birthRandom` as four values in [0,1) keyed by system and instance seed, emitter ID, full birth ordinal and the local call ID. Reordering declarations preserves these streams. Use explicit attribute slots, matching types and initial values to share state across stages. Attribute writes use the declared bounds. The packet has four custom lanes.
* For an ordinary birth, `vfx.previewBirth` samples one ordinal at a stationary, unrotated anchor with optional `position` and manual `params`. It returns a CPU trace including each step's random values, incoming and outgoing state, plus final appearance. The preview excludes admission, smoothing, automatic bindings and live motion. For gameplay verify the actual `particle` query, tick and ordinal.

## Program a response to a particle event

A response program runs for each child of an event. With this module, the children of a droplet that hits a plane fan out with the measured contact normal and speed.

```json
{
  "id":"scatter", "version":1, "stage":"particleEvent", "inputs":{"spread":0.8},
  "source":"function scatter(p,inputs,dt){ const speed=max(0,0-dot(p.eventVelocity,p.eventNormal)); const side=vec3(p.birthRandom.x-0.5,0,p.birthRandom.y-0.5); return {velocity:(p.eventNormal*0.5+side*inputs.spread)*speed} }",
  "writes":["velocity"]
}
```

Use an incoming `events` edge and a child with `spawn:{eventOnly:true,modules:[{id:"spray",module:"scatter"}]}`. Set the referenced module's stage to `particleEvent`. Calls can mix with ordinary `particleSpawn` steps in order. A child with a response program rejects manual bursts. Each admitted child runs the calls once on the next unpaused simulation step, after inheritance and before appearance. The same credit limit, output types and four attribute lanes apply.

| Read-only member of `p` | Value at delivery |
| --- | --- |
| `eventPosition`, `eventVelocity` | Queued world point and parent velocity in m and m/s. Contacts use the point on the surface and velocity before collision response. |
| `eventNormal`, `eventTint` | Unit contact normal or zero for other events, and the queued linear RGBA. The raw values are independent of the edge's `inherit` and `tint`. |
| `eventKind` | 0 firstContact, 1 contact, 2 death, 3 birth or 4 named module. For named events use [copy](#emit-a-named-event-from-a-custom-module) to pass selected scalar attributes. |
| `eventIndex`, `eventCount` | Original zero-based sibling and requested count. A full pool can admit only the prefix or, with replacement, the suffix. |
| `eventParent`, `eventTick`, `eventOrdinal` | Parent particle ID, emission tick and event group serial. Tick and serial use their low 24 bits. No live lookup of a retired parent occurs. |

To replay one child, use a committed `queuedEvent` result or one of the first 16 admitted groups in `report.measurement.events.samples` for response targets. Check `truncated`, `spawnPrograms.routes`, `queueDropped` and `birthLimited`. Pass it to `vfx.previewBirth` as `event`, with `eventIndex` and the digest of the report as `expected`. Preserve the matching source digest, instance seed and **child** birth ordinal. The queue's `ordinal` identifies a group. A new emitter receiving a single group starts its child ordinals at zero. For multiple groups capture the child's actual `particle.ordinal`. Supply evaluated parameter values at delivery for overrides.

Replay validates the current source digest and route, including source, target, kind, name key and count. It accepts supplied snapshots for experiments and cannot authenticate their origin or prove admission. It inherits the event location, so omit `position`. Distinguish duplicate edges by target or count. Inspect `trace` to see the inherited values before any changes. The raw event stays fixed across steps. In gameplay, pause holds queued snapshots and a structural reconfiguration clears them.

## Program a visual change on the GPU

An emitter can have a `presentation` object. The particle pass on the GPU evaluates it for each live particle. Declare `gain` as a number parameter with a default and a range. Send `set` during play to change existing particles.

```json
{
  "version":1, "stage":"presentation", "id":"pulse",
  "inputs":{"amount":{"param":"gain"}},
  "source":"function pulse(p,inputs,dt){return {size:p.size*(1+inputs.amount*sin(p.age*6))}}",
  "writes":["size"]
}
```

Use one typed function per emitter. Read `p.position`, `p.previous`, `p.velocity`, `p.size`, `p.rotation`, `p.tint`, `p.age`, `p.life`, `p.normalizedAge`, the low 24 bits of the birth ID via `p.id` and the fixed step `dt` in seconds. Literal and parameter inputs support scalar values, vectors and linear colors. Enum bindings read the current ordinal. Expressions support local constants, constructors, swizzles, arithmetic, vector math, smoothstep, comparisons and conditionals. Return the declared subset of position, velocity, rotation, size and tint. Output alpha cannot exceed incoming alpha. Reduced flash bypasses the program. Use a separate emitter for native lamps.

The display row already includes appearance curves, quality and fade. Motion translates both interpolation endpoints by the same displacement. Velocity changes sprite orientation or stretch where the renderer uses it. No visual result feeds the next step. Repeated views, tick jumps and restored scenes start from the supplied committed row. Independent analytic water surfaces retain their simulation inputs. For persistent attributes, table sampling, contacts, event logic and lifetime changes, use a `particleUpdate` module. Use rendered frames to assess visual coverage.

Inspect `report.emitters[i].presentation` for source locations, cost bounds and reads. Call `vfx.previewDisplay` with `effect`, `emitter` ID, `particle` and optional evaluated `params` to compute a CPU reference in `report.displaySample`. Supply a display row including its previous position, rotation and optional `reducedFlash`. Floating-point transcendental results can vary across devices. Keep intermediate magnitudes below 10³⁰.

The cook checks at most 24 instructions per program including constants and writes. Without grids, it emits a data product of 800 bytes per emitter through the highest programmed slot.

The display graph reserves 49,920 bytes for instructions, controls and previous endpoints plus the grid reservation below. A program publishes 272 bytes per instance through the highest active slot, at most 4,352 bytes per tick. The additional shaders still contribute to device pipeline startup. Use pass timestamps on the target device to estimate runtime costs.

## Build a visual field on the GPU

A grid can bend a visible crest while the committed particles stay in a straight line. This stage derives **presentation only**.

Add this object as `presentation.grid`. Read the field in the display function, for example with `return {position:p.position+vec3(0,p.field.x,0)}` and `writes:["position"]`. Declare `height` as a numeric effect parameter.

```json
{
  "version":1, "id":"tide", "stage":"grid", "plane":"xy",
  "origin":[-1.8,0.5,0], "extent":[3.6,1], "iterations":2,
  "inputs":{"gain":{"param":"height"}}, "writes":["field"],
  "source":"function tide(p,inputs,dt) { const wave=sin(p.position.x*3.6+p.age*8); return {field:vec4(wave*inputs.gain,wave,p.position.y,p.id)} }"
}
```

* The `generate` pass evaluates the function at 64 world-space points per matching active instance before `publish`. The 8×8 lattice includes both boundaries. Select `xy` (default), `xz` or `yz`. Supply two extents of 0.001–100,000 metres and an optional 3D origin, default zero. The other coordinate stays fixed. Inputs are cell position, row-major cell ID 0–63, elapsed instance seconds `p.age`, fixed `dt`, literals and live parameters. Pause holds the instance clock. Each evaluation starts from these inputs with no prior GPU history.
* Return one signed vec4, clamped to ±10,000 per lane. Each of 0–4 optional smoothing iterations combines half the current value and one eighth of each axial neighbor. The boundaries repeat the edge cells. The display function gets the bilinear sample at the original committed position, clamped to the grid. Reduced flash bypasses both programs.
* Inspect `report.emitters[i].presentation.grid` for reads, input bindings, product offsets, costs and tile layout. Run `vfx.previewDisplay` with `instanceTick` from the instance's `inspect.ageTicks`, evaluated `params` and a committed `particle`. Read `displaySample.grid.initial`, `cells`, `coordinate` and `sample` for the CPU reference. Keep `instanceTick` separate from particle age and the game tick.

The plan accepts up to four grids including linked members. Each grid gets its own 24 instructions per cell. The `looks` product for a grid plan contains 12,800 bytes of emitter slots and 832 bytes per grid. An inactive, reduced or unrelated slot only invalidates its tile and skips the program and filter. Active instances evaluate matching grids even between births or off camera.

## Runtime, contacts and budgets

Inspect `receipt` for partial admission of a request. A duplicate cannot emit again. Handle generations prevent a late command from editing a reused slot. Read the topic `runtime` for all argument and return types, including attachment, sampling and lifecycle methods.

The simulation advances at 60 Hz in post-physics. Several views of a tick reuse its rows. A contact event crosses into the next step and records its parent ID. A pause freezes pending births. A teleport breaks distance emission by default.

Use a plane for a floor or send `surface` observations to track moving water. Submit world point, normal, velocity and wet flag with the observation tick. The fixed-tick authoring reference has no external scene. A missing provider increments `surfaceMisses` and takes the declared fallback. A valid query returning no hit leaves the particle moving.

- `budget.sceneCasts` counts potential requests if each slot runs all its contact modules. At most 128 casts run per hook. Inspect each emitter's cumulative `sceneCasts` and `castLimited` to separate work submitted from work skipped.
- The default adaptive policy ranks observations by projected size, distance, importance and cost. Four rate tiers and a hysteresis margin limit churn. Explicit bursts remain eligible. Supply recorded observations to `quality` so display timing cannot change births. Set `quality:"fixed"` for locked comparisons.
- `comfort` takes a handle and `reducedFlash:true`. It turns off additive lighting, emissive shading and distortion, replaces isolated flashes and meshes with dim sprites, and applies a 120 ms fade at each end of particle life. Inspect `reducedFlash` on the instance and `drawTint` on a live row. This setting only affects the selected VFX instance. Check the game's final composite separately.
- Read `budget.graph` for the exact byte counts. `stats` distinguishes pool loss, event loss, budget loss and adaptive thinning. Recheck expensive plans in an actual game on each intended profile.

## Prioritize new births

Instances sharing a pool start at priority 0. Use `startPriority` for the first burst. It takes the `startSet` arguments plus integer `priority` from 0 through 255. Use effect 0 for a standalone system and a member key for a library. Change the priority later with `priority` and read it with `inspect`.

Higher priorities admit births first. Ties keep the original order of pending events, then authored emitter order and ascending instance slot. Paused groups stay queued. A drop pool keeps its existing particles. A replace-oldest pool may recycle the oldest particles until it reaches a higher-priority owner. It cannot skip over that owner. The policy reserves no slots for future ticks. It does not change queue insertion, lamp selection, quality thinning or the birth budget.

Check burst receipts for individual admission and `stats.dropped` for cumulative capacity loss. `stats.birthLimited` counts requests past the shared tick budget. Retrying a start request cannot change an existing priority.

## Select resources by name

A parameter can choose between named resources. The [prism fan](presets/prism-fan.json) has two palettes, scales, masks and vector fields.

```json
{
  "params":{"palette":{"type":"gradient","values":["ember","ice"],"default":"ember"}},
  "resources":{
    "ember":{"type":"gradient","data":{"keys":[[0,[3,0.28,0.02,1]],[1,[1,0.03,0.01,0]]]}},
    "ice":{"type":"gradient","data":{"keys":[[0,[0.02,1.3,3,1]],[1,[0.05,0.32,1,0]]]}}
  }
}
```

Bind this parameter on an update such as `{"id":"tint","type":"colorOverLife","asset":{"param":"palette"}}`. Use type `curve` for scalar lifetime curves. For type `asset`, set `kind` to `mask`, `spline`, `mesh`, `vectorField` or `distanceField`. Put the binding on the shape, vector field update or SDF contact. All choices of a shape need the same number of points. Field choices share dimensions, origin and spacing. The 32-curve plan limit and 32 points per emitter include every alternative.

In `report.parameters`, find the parameter's `key` and an entry under `choices`. Pass these keys to the command `choose` as `handle`, `param` and `choice`. This applies on the command tick without restarting the effect. A new spawn shape affects future births. Spline followers, fields and lifetime curves use the current selection on existing particles. Read the key from `value.choice`. Reports and sheets accept labels. Numeric `set` and `startSet` take the current ordinal in lane zero.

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

Check `report.emitters[].moduleEvents` for event keys and maximum requests. A timed report includes the first 16 accepted groups in `measurement.moduleEvents.samples`. Its `truncated` flag concerns this sample list. For actual losses, compare `queueDropped` and `dropped` on the child emitter. For live reads, use the query `queuedEvent` with `index` 0 on the committed tick.

With default parameters the first event occurs on tick 17 and the sparks appear on tick 18.

## Native point lights

The default `{"type":"light"}` uses screen-space lighting. To light the world, replace that renderer in an emitter's `render` array with

```json
{"type":"light","transport":"native","lumens":1200,"radius":4,"priority":20,"scattering":0.2}
```

Native mode requires `lumens` from 0 to 200000 and `radius` from 0.1 to 100 metres. Optional unsigned 32-bit `priority` and `scattering` from 0 to 4 default to zero. Live alpha scales lumens. Each linear RGB component clamps to 0–1. Add a sprite alongside the light to draw its source. A native light never draws a screen-space light, including when suppressed.

A newly submitted light starts at zero previous lumens, so it fades in over one tick. Paused lights hold position. The last particle retiring clears the stream.

A native light reaches every surface within `radius`, as a point lamp of the scene does, and with `scattering` it also shows in haze. It casts no shadow, so it shines through walls: keep `radius` small indoors. It gives no bounced light. One picture takes at most 128 lights from all plugins together, after the scene's own lamps: the highest `priority` first, then those that look largest from the camera, which is the distance divided by `radius`, then the order in which they came. At most 64 lamps of any kind light one place.

The query `lightStats` counts `submitted` and `suppressed` before host admission. Suppression includes `overCapacity`, `policy` for reduced flash or lower detail, `dark` for zero flux or black tint and `outside` for either endpoint beyond ±10000 metres on any axis.

## Ordered trails

A ribbon knot consumes one particle slot. Strips use the committed order for each instance and emitter. Shared Hermite tangents smooth the curve. The UV coordinate accumulates distance in metres, resetting at every break. Width and color curves run on the knots.

A stationary pause preserves the pending distance to the next knot. If the source moved during a pause, resuming starts a fresh strip without filling the skipped interval. Capacity drops, invalid positions and teleports split the strip. Set `spawn.bridge:true` only when lines spanning skipped samples and teleports are intentional. Read `stats.dropped`, `stats.birthLimited` and the rendered counts for knots, segments and breaks.

## Sample independent motion

Call `vfx.sample` with `{"preset":"campfire","emitter":"glow","seed":7,"ordinal":0,"ages":[10,0,15,40]}`. It returns up to 64 ages in the supplied order at 60 ticks per second. Each birth uses the same seed, ordinal, shape and spread as the live simulation. The closed form for constant acceleration matches the kick followed by drift step, subject to accumulated floating point rounding. It computes a hypothetical birth at a fixed `position`. It does not predict admission, run preceding steps, emit events or reserve a live particle.

The runtime query `sample` takes `emitter`, `seed`, `ordinal`, `position` and `ageTicks`, where `emitter` is the compiled key. Status 1 returns the motion and appearance at that age, 3 means expired, 4 rejects a stateful emitter and 5 means unknown emitter. `unsupportedAt` is a one-based module index when available. This path supports static shapes in world space, initial velocity, constant gravity and unbound appearance curves. Keep contacts, moving frames, inherited velocity, parameter-controlled appearance, events and custom code on the regular stepper.

## Inspect a running game

Use the queries `stats`, `inspect`, `particle` and `value` of `f.plugin("vfx")` in the game script. `render.capture` gives the picture.

Particles, ribbons and decals of the simulation show in every player, in stills, sweeps and films. An emitter with a `capacity` of 4096 or more, or with `gpuSim`, keeps its particles on the graphics card. Only a running player shows those, and a still names them in `notices`. A path traced picture shows no effects and says so in `pathTrace.notTraced`.

Every particle, instance and parameter result carries the queried tick, including missing rows (status 5), expired handles (3) and rejected requests (4). Check status before using other fields.

Each emitter of a report has `appearanceSources`. It lists what sets the alpha and the width: the first value, the last program that writes it and the curves that multiply it. A true `zeroFromSource` means that the authored value is zero and no program replaces it. In other cases, check the program, inherited event values, live parameters, curves and instance fade together. A contributor alone may not explain the result. After a repair, compare the new value with a `vfx.baseline` through `vfx.check`.
