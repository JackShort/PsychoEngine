# Runtime control

The guest owns the support graph, material history, command ledger, effect admissions and future handoff. Ordinary project bodies own collision and motion. A Psychoscript call stages visual and body changes for the same fixed tick. [Generated types](../destruction.d.ts) define the exact wire shapes.

## Bind and advance

For installed box assemblies, use the [document compiler](../cook/README.md). For project meshes use the geometry library. Both paths produce the controller and per-actor component records accepted below.

1. Build a binding from the reviewed asset with `bind`. Its `controller` supplies the named group masks and join keys. The release controller must match the exact asset and revision used to create the slots.
2. Use the public authoring operations in [create.psy](create.psy) and [session.py](session.py) to instantiate the actors and bind the records. Each active collection needs `Collection`, `Links`, `Dispatch`, `Scheduled`, `History` and `ContactTail`. Physical slots have a `Node`. A cosmetic-only target needs just `Debris` and `History`. All targets and authored body IDs must be unique.
3. Include [runtime.psy](runtime.psy) and [control.psy](control.psy) in the world script. Call `destructionControl` exactly once per active collection on every tick. Pass an actor patch map owned by the game and a distinct persistent ledger, initially `{}`, for each target. Persist it in the project's schema-backed state. [The crossing](../examples/crossing.game.psy) shows a complete input, refusal and retry path.

```js
function step(f) {
  const actors = {}
  const x = f.extension("destruction")
  const d = destructionControl(f, collection, f.state.book, actors, x)
  if (d.available && f.pressed.open) {
    const queued = d.send("release", "detach", {group: "east", cause: 16})
    if (!queued.queued) f.state.notice = queued.detail
  }
  if (d.receipts.release) f.state.last = d.receipts.release
  return {actors}
}
return {step}
```

`collection` is the active binding's controller. Declare `open`, `book`, `last` and `notice` in the game. Include the two helper files above once. Do not add a second call to `destructionStep` when using `destructionControl`. A project that supports zero plugins can bypass the guest and supply a null extension to the controller, as the crossing does.
## Requests and ownership

A queued request has a label for the next receipt, a strictly increasing nonzero `request`, a `target` and an asset `revision`. `send` resolves named groups and bonds and supplies the envelope. A retained physical receipt and a separate cosmetic receipt make the latest accepted request in each stream safe to redeliver. `repeat` retries the controller's most recent accepted payload. Reusing a serial with different contents is refused. A successful proposal can span several handoffs. Check `effective`, `pending`, `topology` and the committed history before acting on the result.

| Method | Meaning |
| --- | --- |
| `inspect` | Read committed ownership, support, topology, active groups and counters. A selection with several owners has no single owner. |
| `support`, `connection` | Inspect the current support path of a stable numeric part key and the history of a specified join. |
| `select`, `apply` | Preview a selection or send a normalized load. Local fields use rest space. World fields sample current owner poses. |
| `field`, `cancel` | Read or stop a scheduled load using the original request number. Four schedules can overlap. |
| `detach` | Supply either one join or a member mask. A group release removes its pins and cuts crossing joins. Internal connections stay intact. |
| `anchor`, `connect` | Release pins, pin already supported members or reinstate a prepared join where compatible. |
| `impulse` | Stage a physical impulse in N·s at a world point, separately from damage. One pending impulse per collection. |
| `clearance`, `restore` | Query the rest volume, optionally shifted, and request restoration. An occupied volume, incompatible cluster or missing support refuses the change. The adapter checks occupation again just before handoff. |
| `event`, `events` | Read one sequence number or the next page of at most 32 events after a cursor. |
| `cue`, `retire`, `bursts`, `landings` | Emit, clean up, inspect or predict cosmetic lanes and landing cues. |

`commit` and `abortRestore` belong to the handoff adapter. It disables prior owners, enables the prepared replacements and supplies each child's initial velocity at its centre of mass. Angular velocity carries through. The guest verifies all active bodies and membership records before acceptance. The host rolls back a failed step.
## Spatial loads

An empty filter selects every eligible join. `group` requires one incident member, `material` matches the numeric material key, and `bond` selects an individual join. A scheduled load freezes the original selection and weights. The normalized distance `r` is measured from `point`. A join with `r ≤ 1` receives the preview weight `1 − r × falloff`. Keep `falloff` in [0,1]. Use `world: true` for world coordinates.

| Shape | Distance |
| --- | --- |
| 0 | Constant, no distance test |
| 1 | Sphere radius `extent[0]` |
| 2 | Largest component distance divided by the corresponding positive box half extent |
| 3 | Absolute distance along the axis of `extent`, divided by its length. This selects a slab. |
| 4 | Squared distance divided by squared radius `extent[0]` |

Use `amount` in normalized material units and `delay` and `duration` in fixed ticks. With `p = amount × weight` the five modes are as follows.

| Mode | Response |
| --- | --- |
| 0 | Accumulate `retained × retention + p`, capped at 100 million. Break at the threshold. |
| 1 | Test `p × (0.5 + 0.5 × brittle)` against the threshold once. |
| 2 | Lower the threshold by `p`, floored at 0.00001. Check the original threshold against the input and the new threshold against retained damage. |
| 3 | Mark selected joins for release. |
| 4 | Reduce retained damage by `p`, floored at zero. Restoring a failed join is a separate operation. |

Contact strain is opt-in. Set positive `impulse_scale` and `impact_radius` on the binding. A load uses the incident join's distance to the contact and the normal impulse above `impact_floor`. The guest reduces contributions per join before applying material response. It never applies the physical impulse a second time.
## Read events and diagnose refusal

`events({target,after})` returns parallel arrays. Read indices `0..count-1` only. Store `sequence[count-1]` as the next cursor. `through` is the committed head. `missed` counts unavailable older rows. `ahead` indicates a cursor beyond the current head, for example after loading an older save. Restore the matching script state. For external consumers, pin the run, tick, digest, target and revision, then deduplicate by collection revision, target and sequence. Distinguish an intentional new run from a replay.

Each row has a stable ID, tick, part, material, point, cause, input, applied load and optional bond. Kinds 1–9 are break, detach, restore, first landing, contact start, sleep, wake, repair and anchor. 10 identifies a contact impulse cause. 11 and 12 mark cosmetic water entry and a burst. Game rules should ignore `cosmetic` rows.

One collection retains 336 ordinary records. Up to 464 contact starts can append to a congested tick. The next appendix replaces the previous one. A suffix of 336 new ordinary rows also ages it out. The event cursor covers both storage areas. At most 25 page reads drain one full tick, within the host's 64 total method calls. Budget separately across multiple collections. Read records after each fixed step to avoid longer-term loss. The contact reader considers the first 64 host rows per owner and a sentinel. It ranks starts ahead of continuing contacts, then stronger impulses and earlier ties. At most 16 per owner are retained. `dropped` counts omissions from the scanned range, `overflowBodies` counts owners with additional unscanned rows and `extraContacts` counts starts in the appendix. Contact order within the retained subset is deterministic.

```sh
python3 -B author/destruction.py observe members --session "$session" --run "$run" --target "$target"
python3 -B author/destruction.py --out "$job/first.json" observe events \
    --session "$session" --run "$run" --target "$target" --limit 32
```
`observe` submits [the same Psychoscript](observe.psy) with `script.run`. Use `script_run` through MCP with that source and `input` containing `{op,run,target}`. Session access requires read and execute. These queries neither advance the simulation nor recreate a run. `profile`, `members`, `events`, `connections` and `pending` are available. A returned cursor can be resumed with `--cursor "$job/first.json"` while the snapshot remains current. For a later tick, tail events with `--after` and the last consumed sequence. `--limit` permits 1–96 rows for this authoring reader. Browser diagnostics depend on the SDK's live attachment facilities.

| Refusal | Recovery |
| --- | --- |
| 1 absent, 2 stale | Check the binding and use the original pinned revision. |
| 3 serial | Reuse the exact most recent accepted payload or allocate a new serial. |
| 4 range, 5 empty | Check numeric bounds and preview the selection. |
| 6 pool, 7 capacity | Prepare all transient clusters and verify the active owner budget. |
| 8 occupied | Clear the restoration site and submit a fresh request. |
| 9 conflict, 10 busy | Inspect support, pending owners and scheduled fields before another edit. |
| 11 missing, 12 ownership, 13 malformed | Check active bodies, slot identity and component data. |

## Presentation

[effects.psy](effects.psy) converts source admissions into bounded first-landing notices with stable keys and 48 kHz sample offsets. [environment.psy](environment.psy) shows how to pass a sampled wind vector, read water height and react to entry. The renderer computes up to 2,048 chip lanes from 64 source packets with a maximum of 32 chips each. CPU state stores the source ledger and admission counts. Per-chip poses and visibility are presentation data. A GPU chip never owns collision or navigation. The prediction uses the authored floor, so it does not account for a moving obstacle.
## Keep per-tick reads small

By default, `destructionControl` reads the committed `handoff` query once. It includes the collection revision, the owner maps, pending release tick, status, support mask, event sequence and the two last accepted serials. This preserves the fields needed to perform a body switch without copying geometry, every proxy, and the command history every tick. `d.supported` and `d.sequence` expose the pre-step support mask and event cursor. Compute membership with `((d.supported & group) >>> 0) === group` for a nonempty valid group. Detailed contact counts stay available through `inspect`.

For a static mount or a free assembly, set `collection.ownerReads = "changes"` if the script needs owner maps only on transfer ticks. The first call still reads `handoff`. Subsequent calls read `signal`, which returns the same metadata without `now` and `next`. If the effective tick is due, the controller also reads `handoff` and validates the full transfer, including clearance on restore. Allow one additional query on those ticks. A moving support always takes the full path. Leave this option unset if the caller inspects owner IDs every tick.

A quiet collection opens the contact journal only on an actual sleep transition, landing or new contact. An unchanged journal whose emitters are all retired or expired still validates the emitter and clears the presentation channel. Its source table stays dormant until a new event arrives. A reduced or zero allocation continues to age normally.

There are two paths for the parent's committed pose and velocity.

- `binding(asset, motion="query")` sets `collection.motion = "query"` in the controller. An installed document specifies `motion:"query"` on the source. Both `compile` and `compileSolid` retain this in the prepared controller. The local `simulate` and `bake` drivers choose an empty actor view for this setting. With no other actor reads, use `game.play.sdk.actorView = "none"`. A courier or tracking camera may need just `{"fields":["translation"],"components":[]}`. Staging writes to known actors works in either view.
- `motion="snapshot"` is the default for existing projects and works with the projection below. Use it if the project already transfers physics fields for most receiving bodies or if there is little headroom for more scene queries. Add the fields that your game needs.

~~~json
{
  "fields": ["translation","rotation","worldCenterOfMass","velocity","angularVelocity","enabled"],
  "components": []
}
~~~

In query mode `ownerMotion({target, source})` requires a body carrying that collection's `Node` or its named rigid support. Missing and unrelated body data return `available:false`. A disabled pool body can still have a pose, so check `enabled` separately. The helper reads each affected source once per tick and reuses its result across all children. A moving support is sampled each tick while it has held pieces. Detached pieces need no further reads until ownership changes. Both paths apply the same point-velocity rule and the plugin verifies staged bodies before committing the new owner map.

In inspection tools, request `handoff` and `events` as two entries of `extensionQueries`. Keep the instance, build, committed tick, query rows, renderer stamp and presented-frame information together. An input and a handoff can occur on different ticks. The next draw may cover several fixed steps. Reconnect to the original instance to follow a live change.

Each 128-byte impact row supplies 32 debris lanes. Both debris draws use `instanceRows` with a four-byte stride, keeping a fixed lane index for each admitted chip. No draw is submitted with an empty channel. The compute pass still clears stale records. Inspect the maximum vertex budget separately from the submitted count, the per-lane lifetime and quality culling.
## Inspect cosmetic choices

Use `emission` to follow one material from a structural or cosmetic event to the input of the chip batch. Pass the exact keys from a committed event. The source key is the bond when present, otherwise the part. `specific` reports a matching `FragmentPolicy` entry. A missing palette material returns `available:false`. The style numbers are 0 chip, 1 shard, 2 splinter, 3 grit, 4 flake and 5 prism. A flagged water entry applies a separate splash appearance after source selection.

```js
const d = f.extension("destruction").methods
const e = d.event({target, sequence})
if (e.available) {
  const selected = d.emission({target, material:e.material, part:e.part, bond:e.bond})
  if (selected.available) {
    const lease = d.landings({target, sequence, wind:0})
    f.state.fragments = {
      source:selected.source,
      requested:selected.count,
      admitted:lease.admitted,
      material:e.material,
      style:selected.style
    }
  }
}
```

Keep `fragments` declared in the project state. This query reports a policy, including when a non-emitting event carries the same material. Check `bursts` for actual admission and cleanup totals. The [paired test](../tests/policy.py) uses one physical material for three sources, saves while a break is pending and replays it. Its [browser check](../tests/policy.mjs) reads both source packets and computed lanes from the same presented frame.
## Carry other plugin records through a split

`destructionMount(binding, companions)` creates one complete `Extensions` assignment per actor. Keys in `companions` must name existing binding records. Each value holds other namespaces. For example, `{"barge.piece7":{"ocean":{"Piece":{}}}}` enables exact hydrostatics for that active dynamic body. The install and grants of both packages stay explicit. The helper rejects a companion that replaces the Destruction namespace.

For the [twin-hull trial](../tests/pontoons.py), each potential owner receives its own closed geometry. Its dynamic body has `buoyancy:0` so the Ocean guest provides a single water load. The test keeps the cooker’s heterogeneous inertia even when the displacement proxy uses uniform geometric density. The `ocean/examples/pieces.psy` authoring operation returns a namespace for each potential owner. Keep the source body and attach just that namespace. Regenerate the records after any geometry change.
On the first frame the two pontoons each occupy 0.66 × 0.38 × 3.8 m underwater. The deck is dry. The expected displacement is 1.90608 m³, the centre of pressure lies 0.19 m under the surface and the section area is 5.016 m². Moving mass towards starboard changes the torque and leaves that water volume alone. The test compares against the implicit angular damping term. Later it checks the change in total momentum against gravity and Ocean forces, including both separation ticks. A bound record with no enabled body must clear its last force and displacement.

A query during `step` observes the previous commit. The [cargo check](../tests/cargo.py) samples those reads separately from `play.actors` after the step. Its [WebGPU check](../tests/cargo.mjs) compares each active and inactive record in the browser with the same native tick. Neither comparison shifts a receipt forward to mask a late handoff.
## Reading active records

Version 0.11 uses `psy_v2.get_range` with the same `components.read` authority as ordinary reads. The runtime requests complete typed elements. Read-only scans stop at the committed record count, including the full ring after wrap. Single-event queries load just the selected entry. A page splits at physical boundaries and continues through a separate contact appendix when needed. The logical sequence number, cursor contract, stable event ID and retained history are unchanged.

The debris table stores a generation number per emitter. An entry from an earlier generation cannot supply a first-landing cue. The collector writes only on a change, reloading excluded cells before a full-field commit so a save with nonzero padding remains reproducible. Full tables still require the complete transfer. Size hook budgets for the maximum active history, then profile representative scenes using the installed project.
