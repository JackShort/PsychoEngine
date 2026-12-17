# Fixed-tick VFX simulation

[mod.rs](mod.rs) is the shared, allocation-free Rust reference used by the cook and the simulation-v2 [guest](guest.rs). The plugin owns the simulation. The host supplies immutable [plan](../plan.rs) bytes, observations, a bounded checkpoint and committed channel publication. With no plan installed the system is idle and methods report missing configuration. A malformed or incompatible plan returns guest code 11 before publication.

## Calling from Psychoscript

Enable `game.play.sdk = {version:1}`. Commands use an effect key and return their result in `f.results` on the next gameplay tick. Queries take only the argument object and read the last committed fixed tick. Obtain the plugin ID and parameter and emitter keys from the installed package and cooked plan. Numeric keys use 32-bit FNV-1a over UTF-8. The following starts the test waterfall with parameter `flow` set to 2 on its first frame.

```javascript
function step(f) {
  const methods = f.extension("vfx").methods
  if (f.tick === 1) {
    methods.playSet("start", {
      request: 1, seed: 17, position: [0,0,0], owner: null,
      count: 1, params: [3184006805,0,0,0],
      values: [[2,0,0,0],[0,0,0,0],[0,0,0,0],[0,0,0,0]]
    })
  }
  const state = f.state
  if (f.tick === 2) {
    if (f.results.start.status !== 1) throw new Error("VFX start failed")
    state.handle = f.results.start.handle
  }
  if (state.handle) state.live = methods.inspect({handle: state.handle}).live
  return {state}
}
return {step}
```

Use [manifest.json](manifest.json) for exact method fields, fixed array widths and fuel caps. Authored IDs identify slots in the plan. A returned `handle` identifies a particular running instance. Never cache its array index as an identity.

| Operation | Behavior |
| --- | --- |
| `play`, `playSet` | Start one instance. Position is an owner-local offset when an owner is given. Supply 0–4 distinct manual parameter IDs and padded vec4 values to `playSet`. Every override must pass validation before allocation. Both the initial value and smoothing target change together. |
| `set`, `value` | Set a manual target or read its current and target lanes. Scalars occupy x. The plan can bind values to instance age, speed or cumulative travel instead. |
| `burst`, `receipt` | Queue a count for an emitter or inspect a request. A pending burst waits through pause. The applied receipt reports requested, admitted and dropped counts for that request, including partial acceptance. |
| `pause`, `resume`, `stop` | Freeze age, births and pending events, retain fractional spacing on a stationary resume, restart the strip after motion during pause, or stop with mode 0 drain, 1 fade for `fadeTicks` or 2 clear. |
| `place`, `attach`, `detach` | Move a free instance, bind to a world transform plus local offset, or keep the last resolved world position on release. |
| `socket`, `skin` | Resolve an animated node or weighted point against the current committed rig. A failed replacement leaves the existing binding intact. |
| `surface` | Supply wet/dry state and a local moving contact plane with sample tick, point, normal and velocity. |
| `comfort` | Toggle reduced flash per instance. Reads keep both the original tint and the final published draw tint. |
| `quality` | Set a deterministic reference-view budget for this instance. No dependence on actual display timing. |
| `queuedEvent` | Read a pending group by zero-based queue index. Status 5 means that index is absent. |
| `inspect`, `stats`, `particle` | Inspect an instance, one emitter's counters and bounds, or a dense live row scoped to an emitter. Particle identities survive compaction. The zero-based row index can change. |

Status codes are 1 accepted, 2 duplicate, 3 expired handle, 4 invalid, 5 missing, 6 full, 7 queued and 8 partial. A duplicate never submits another burst. Use positive, unique request numbers. The 256-entry receipt history protects pending bursts, and active starts reserve their number even after history eviction. An expired handle cannot affect a newly allocated instance. Lifecycle values are 1 playing, 2 draining, 3 fading and 4 paused.

## Named events version 1

Source `on:"module"` requires `version:1`. The [example](../presets/cooling-sparks.json) uses the existing effect schema 1. Each subscription watches one named custom update and one scalar output. A rising edge requires `before < threshold && after >= threshold`. A falling edge requires `before > threshold && after <= threshold`. The snapshot keeps that step's custom attributes even when another update overwrites them.

After successful integration and appearance, each particle emits its triggered groups in subscription order, before contact and death callbacks. Position, velocity and tint come from this pre-contact state. The normal is zero. Delivery uses the next unpaused simulation step. At birth the child receives just the lanes selected by `copy` plus its own defaults. Existing `inherit`, `tint` and `follow` settings still apply.

`queuedEvent({index})` is a read-only view of all pending groups. With a valid plan the result includes `version:1`, status, committed `tick` and `groups`, including for an absent index. On success, `kind` is 0 first contact, 1 contact, 2 death, 3 birth or 4 module. Use `emitter` and `name` together to resolve module event keys from the report. Built-in events use name zero. The row includes the instance handle, parent particle ID, target key, count, emittedTick, ordinal, position, normal, velocity, tint and four source attribute lanes. Paused groups keep their emission tick and ordinal. A queue index is transient.

Only named events require binary plan VFX4 (76,320 bytes). This adds 128 nine-word records after the VFX3 lamp table, indexed by source emitter and subscription slot. Each record contains a name key, update index, scalar lane, falling flag, f32 threshold and four destination lane selectors. Each selector holds the source lane plus one, with zero preserving the child initializer. The internal event code is 4 plus subscription index. Plans without named events retain VFX2 (71,456 bytes) or VFX3 with native lights (71,712 bytes). The simulation-v2 ABI, permissions and 403,752-byte checkpoint stay unchanged. Restore only with the matching plan and package. Older guests need an upgrade before loading VFX4.

Run `python3 tests/module_events.py PACKAGE FRESH_OUTPUT --pressure` from the package source against the pinned SDK. This compares native and exported player digests through play and restore, then exercises the queue and pool limits in another project.

## Replace a cooked input

`State::reconfigure(previous, next)` checks both plans against one committed checkpoint. It validates every active instance before changing any state. An active instance needs the same system key and a matching effect key in the new plan. A removed active member rejects the entire transition. Inactive members can change independently. Keep the package and simulation ABI fixed.

Manual controls use qualified keys and the owning effect. Numbers, integers, booleans, vectors and colors keep current and target values when type and binding agree and both values fit the new bounds. Removing smoothing applies the target immediately. Active enum controls reject migration because the numeric plan cannot prove that ordinal labels stayed the same. New controls and derived bindings start with authored defaults. The next step samples bindings again.

The simulation retains its tick, handle generation, receipt history and event serial. Each active instance retains its handle, resolved seed, request number, attachment and pause or stop state. A new emitter schedule starts at age zero on the next unpaused step. The previous transform is reset to avoid motion across the edit. Topology, live rows, position history, stale surface samples and event queues are cleared. Empty particle cells retain only their generation tokens to prevent immediate ID reuse. Queued explicit bursts receive rejected receipts with the full requested count dropped. Retrying one cannot enqueue a duplicate.

The returned counts distinguish cleared particle rows, pending event groups, their child requests and cancelled explicit bursts. Control counts refer to parameters per retained instance. A snapped value counts as kept. A rejection reports the reason and, when available, the incompatible handle and key. It reports no work applied.

Run `rustc --edition 2024 --test sim/tests/transition.rs -o /tmp/vfx-transition-test` from the plugin source, then `RUST_MIN_STACK=8388608 /tmp/vfx-transition-test --test-threads=1`.

## Simulation and budgets

The native caller holds `State::EMPTY`, validates once with `sim::valid`, keeps the plan immutable and calls `state.step(&plan, tick, &mut environment)` for every 60 Hz tick in sequence. Repeating or rewinding the tick argument alone does nothing. Restore the matching checkpoint to seek. The simulation samples attachments, advances existing particles, delivers the prior tick's event groups, emits scheduled and explicit births and packs outputs. Neither a second view nor a second shutter sample can step the simulation. New particles start at age zero. Contacts and event delivery carry independent ticks and parent IDs.

The plan has up to 16 emitters with disjoint capacities totaling at most 2,048 slots. Up to 16 instances share those pools. A tick can admit at most 2,048 births and queue 256 groups of child events. Acyclic event references and bounded programs are checked at activation. Queue losses, birth limits, pool drops, recycled particles and missing samples have distinct counters. The fixed checkpoint occupies 403,752 bytes. Each hook has 4,000,000 fuel, 16 memory pages and bounded host calls. The full-pool and event proofs cover specific workloads. A combination of many field samples, custom programs or transformed particles can exhaust fuel at a lower live count. The host then rolls back the failed tick. Budget and test actual plans before shipping.

The optional `quality` score is `pixels * importance / (cost * (1 + distance / referenceDistance))`. Default thresholds 1, 8 and 32 select rates 0, 0.25, 0.5 and 1. Later transitions require a 15% margin by default. A fractional accumulator thins continuous and distance births. Existing particles age normally. Explicit bursts remain eligible at tier zero. Supply observations from a recorded deterministic policy so view count and frame pacing do not alter replay.

For [animated sources](tests/moving.py), call `plugin.animation.bind` with the cooked mesh fingerprint. Use [models.mesh](../../../docs/model-mesh.md) for the placed asset key, part path key, mesh words, pose keys and inverse binds. The position for `skin` is a mesh-local point before skinning. Four column-major inverse binds occupy 64 floats. Positive weights must sum to one. Zero lanes are ignored. For a live morph, the caller supplies an updated morphed point. Each influence must resolve at the same pose tick. A missing binding stops generation until recovery and increments `missingAttachments`. The first recovered sample starts a new trail. Inspect `attachmentStatus`, `attachmentTick` and `binding` (0 free, 1 owner, 2 socket or bone, 3 skin).

[The water fixture](tests/water.psy) uses `f.scene` to read the core lake and submits its observed tick. Contacts use one local tangent plane per instance, extrapolated by velocity for up to one tick. A stale or future sample is counted and skipped. A dry sample skips water contact. This approximates the local surface across an emitter. Large effects spanning dissimilar heights need separate observations and instances. Terrain samples and authored planes are separate collision modes.


## Channel wire format

The simulation publishes four channels in `postPhysics`. All coordinates are metres in world space. Time values are seconds. Read the last two words of particle data as integer bit patterns before arithmetic. Treat the published length as authoritative.

| Channel | Maximum | Layout |
| --- | --- | --- |
| `particles` | 2,048 × 64 bytes | Dense in emitter order and live order. Four vec4 records give position.xyz and age, velocity.xyz and lifetime, linear RGBA after appearance and fade, then width in metres, height/width ratio, flags and active birth ID. |
| `extras` | 2,048 × 16 bytes | Matching dense order. Previous position.xyz and rotation. Paused rows repeat current position. |
| `veils` | 256 × 96 bytes | Sparse descriptors at `emitter + 16 * instance` for live velocity-aligned water line sprites. Inactive rows are zero. Publication stops after the highest active row. |
| `lamps` | 16 × 64 bytes | SDK `PointLight` records for native transport. Stable ID, priority, scattering, zero, position.xyz, radius, previous.xyz, previous lumens, linear RGB, lumens. Zero rows clear the package's lights. |

The optional emitter setting `init.scalePosition.param` names a scalar draw multiplier. The plan stores its one-based index in emitter flag bits 8–15. The separate output flags below carry renderer information. Position and previous position use their corresponding instance origins with the current multiplier. Birth and pause repeat the current point. This affects the particle, extras and lamp channels. Collision, velocity, bounds queries and analytic veils remain in simulation space.

Flag bits 0–7 select sprite, mesh, ribbon, decal, light, distortion, additive and emissive rendering. Bits 8–11 select velocity alignment, soft depth, axis alignment and a ribbon break. Bits 12–15 carry the appearance index, bits 16–23 the emitter index, bits 24–27 the instance index and bit 28 pause. A break persists for that particle's lifetime.

The [native point light option](../README.md#native-point-lights) replaces output bit 4 with bit 29. An emitter using this mode sets plan flag bit 7. V3 appends 16 four-word records containing lumens, radius, scattering and priority. V4 retains these records and zeros unused entries. In the checkpoint, native particles hold their submission rank or suppression reason in unused particle flag bits 3–7. A fresh guest reconstructs the previous flux by stable ID before each integration. It never depends on an earlier instance's scratch memory.

Each veil has six vec4 records. These contain start.xyz and effective rate, end.xyz and instance time, launch velocity.xyz and lifetime, gravity.xyz and contact height (−1,000,000 if none), representative live tint and opacity, then count, youngest age, oldest age and signed representative width. Negative width means paused. This is an optional analytic rendering aid. Its records come from the same live emitters and introduce no additional simulation.

## Reproduce the evidence

Run at the engine source root with a built host and player, an offline Rust toolchain including `wasm32-unknown-unknown`, Node, Python 3 and `b3sum` or a built debug `blake3` dependency.

```sh
python3 -B plugins/vfx/sim/tests/probe.py --engine target/release/engine --client target/client
```

The test creates temporary blank projects, compiles the same reference and guest, and uses public project, plugin, run and export operations. [The compact evidence](tests/evidence.json) preserves the exact checks and fingerprints. Headless Node loads the exported player's Wasm. The 24, 60 and 120 Hz runs exercise presentation scheduling with common logical ticks. They make no timing or rendered-image claim.

* At 240 ticks the waterfall fixture admits 640 parent drops and records 530 first contacts. Three children per contact yield 1,584 delivered requests plus six still queued. Lowering child capacity from 384 to 64 changes live children from 288 to 64 and loses 1,200 births. Eight raw publication checkpoints per capacity and native state snapshots at ticks 80 and 240 agree with fresh guest instances.
* The separate event stress case exercises 2,048 child requests lost at the group limit and another 512 at the pool limit. A 2,048-live burst peaks at 3,325,638 metered post-physics fuel units. The 97-tick quality sequence denies 34 continuous requests while preserving an explicit burst at zero reference coverage.
* The water project observes real lake motion, pauses, resumes and checks restoration and seeking. The moving character project compares a moving body offset, an animated socket and a weighted vertex of a procedural character. It rejects a stale mesh fingerprint while the prior binding keeps moving. Native and exported state digests agree at ticks 30, 60 and 90. The extra native check covers all four active skin influences and rejects inconsistent pose ticks.


### Metered custom program

The original [portal cost fixture](../tests/portal-cost.json) runs typed code that rescales particle positions and saves the prior radius in a custom attribute. The simulation groups motion, collision and appearance modules once per emitter and evaluates them in their declared order within each phase. The guest interpreter separates arithmetic, data loading and extended operations to keep unrelated branches out of its innermost metered loop. The register format, validation and 4,000,000 fuel limit are unchanged.

Run `python3 -B plugins/vfx/sim/tests/ir_cost.py PATH_TO_BUILT_PACKAGE`. This creates a temporary project, compiles and applies the original program, samples post-physics fuel through `plugin.run` and executes 240 ticks of Psychoscript through the gameplay host. The old package exhausted fuel at tick 91. A separate diagnostic meter counted 4,111,478 units for that tick. The revised package consumed 1,118,977 and stayed at 1,258,132 at tick 120. The tick 90 state and particle digests match the original host. Ticks 120 and 240 match the original guest run in a stand-alone Wasm instance without fuel metering. This test deliberately uses the custom program, independently of the optional presentation scale.

