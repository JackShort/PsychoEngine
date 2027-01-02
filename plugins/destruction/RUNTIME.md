# Runtime control

The plugin owns the support graph, the damage of each join, the ledger of requests and the plan for the next handoff. Ordinary bodies of the project own collision and motion. The game script moves visuals and bodies over in the same fixed tick. `sdk.types` gives the exact shapes.

## Bind and advance

1. `destruction.compile` (boxes) or `destruction.compileSolid` (meshes) returns a binding. Its `controller` has the named group masks and the keys of the joins. Its records go on the entities under `PluginData`.
2. Each active collection needs `Collection`, `Links`, `Dispatch`, `Scheduled`, `History` and `ContactTail`. Physical slots have a `Node`. A target with only cosmetic chips needs just `Debris` and `History`. All targets and body ids must be unique.
3. Read `handoff` on every tick. The plugin names the new owners in `next` one tick ahead of the change. When `effective` is the current tick, switch the bodies and send `commit`. Keep the number of the next request in the game state.

```venom
const TARGET: str = "lintel"
const REVISION: u32 = 3877871226u32

@derive(std.Json)
pub struct State { pub request: u32 = 1u32, pub refused: u32 = 0u32 }

@derive(std.Json)
struct Target { target: str }
@derive(std.Json)
struct Release { target: str, revision: u32, request: u32, group: u32, cause: u32 }
@derive(std.Json)
struct Receipt { accepted: bool, code: u32 }
@derive(std.Json)
struct Commit { target: str, revision: u32, effective: u32 }
@derive(std.Json)
struct Transfer { effective: u32, now: Vec<Option<str>>, next: Vec<Option<str>> }

fn has(owners: [Option<str>], id: str) -> bool {
    for owner in owners { if owner is .Some(s) && s == id { return true } }
    false
}

pub fn step(mut s: State, mut f: pe.Frame) {
    let wall = f.plugin("destruction")
    if f.result<Receipt>("release") is .Some(r) {
        if r.accepted { s.request += 1u32 } else { s.refused = r.code }
    }
    if f.pressed("open") {
        wall.call(mut f, "release", "detach", Release { target: TARGET, revision: REVISION, request: s.request, group: 6u32, cause: 16u32 })
    }
    let .Some(h) = wall.query<Target, Transfer>(mut f, "handoff", Target { target: TARGET }) else { return }
    if h.effective != f.tick { return }
    for owner in h.now {
        if owner is .Some(id) && !has(h.next.view_of(), id) {
            f.set_enabled(id, false)
            f.set_visible(id, false)
        }
    }
    for owner in h.next {
        if owner is .Some(id) && !has(h.now.view_of(), id) {
            f.set_enabled(id, true)
            f.set_visible(id, true)
        }
    }
    wall.call(mut f, "swap", "commit", Commit { target: TARGET, revision: REVISION, effective: h.effective })
}
```

The target, the revision and the number of the group come from the `controller` of the binding. These are the values of the preset `lintel` and its group `east`. Declare the action `open` in the game. [use.venom](examples/use.venom) shows the whole path.

## More than 32 parts

A set of parts is one integer mask in an assembly of up to 32 parts. In a wider one it is an array of 32-bit words, lowest parts first, with `ceil(parts / 32)` words. This holds wherever a mask appears: in components, in arguments and in answers. The form follows from the number of parts and never changes while the game runs. An argument can have either form. An integer stands for the first 32 parts.

| Data | Up to 32 parts and 96 joins | Wider |
| --- | --- | --- |
| Set of parts | Integer | Array of `ceil(parts / 32)` words |
| `Links.edge` | Mask of two parts | `[first, second]` part indices, lowest first |
| Flags of joins (`failed`, `goal`, `plan`) | 3 words | `ceil(joins / 32)` words, at least 3 |
| Rows for parts, such as `now` and `next` | 32 | One per part, at least 32 |
| Rows for joins | 96 | One per join, at least 96 |
| `History` | 336 | `max(96, joins) + 5 × max(32, parts) + 64`, at least 336 |
| `ContactTail` | 464 | 16 for each part, at least 512 |

In a typed script the field of a set is a `u32` for up to 32 parts and a `Vec<u32>` above that. A group lies in a set if `group & set` equals `group` in every word.

One assembly can have 4,096 parts, 16,384 joins and 8,192 prepared or active bodies. These limits only keep a damaged file from asking for huge buffers.

Mind the limits around the plugin:

- The controller of 320 parts is about 120 KB of JSON, and every save copies the state. Write the target, the revision and the sets that the game needs into the script or a [library](../../docs/libraries.md). Keep only the number of the next request in the state.
- A project has its own budget for bodies. A held assembly needs a kinematic body and a dynamic one for each part, and one for each cluster.
- One API request holds 64 MiB. Create the bodies of a very large assembly with several `scene.patch` calls.
- `destruction.compile` gives the held bodies of a wide assembly one collision `group`, so that they do not report contacts with each other. Do the same if you make the bodies yourself.

## Loose groups without a body

A group of parts that comes loose needs a body with exactly these parts. If none was prepared, the change is refused with code 6 and nothing breaks. With `split: true` on `Collection` the group is divided instead. The largest prepared body that fits into the group is taken first, or the first one of the pool if several are as large, and then the largest that fits into the rest. A group is only refused if one of its parts is in no body at all.

The joins between the resulting bodies break for good. Their break events name the same cause as the break that loosened the group, with `input` 0. They break in the same handoff and do not count towards `rate`, which limits only the changes that were asked for. A tick can therefore have more break events than `rate`, and the event ring has room for all of them. Joins inside one of the bodies stay whole.

A part body is always enough, so prepare one for each part and add the groups that look best in one piece. `destruction.compile` does this above 32 parts. Below that it searches for connected groups up to `poolLimit` as before.

## Requests and ownership

A queued request has a label for the next receipt, a strictly increasing nonzero `request`, a `target` and an asset `revision`. The `groups` and `bonds` of the controller have the numbers for the names. The answer has `accepted`, `code`, `affected` and `effective`. A retained physical receipt and a separate cosmetic receipt make the latest accepted request in each stream safe to redeliver. To retry, send the most recent accepted request again unchanged. Reusing a serial with different contents is refused. A successful proposal can span several handoffs. Check `effective`, `pending`, `topology` and the committed history before acting on the result.

| Method | Meaning |
| --- | --- |
| `inspect` | Read committed ownership, support, topology, active groups and counters. A selection with several owners has no single owner. |
| `support`, `connection` | Inspect the current support path of a stable numeric part key and the history of a specified join. |
| `select`, `apply` | Preview a selection or send a normalized load. Local fields use rest space. World fields sample current owner poses. |
| `field`, `cancel` | Read or stop a scheduled load using the original request number. Four schedules can overlap. |
| `detach` | Supply either one join or a member mask. A group release removes its pins and cuts crossing joins. Internal connections stay intact. |
| `anchor`, `connect` | Release pins, pin already supported members or reinstate a prepared join where compatible. |
| `impulse` | Stage a physical impulse in N·s at a world point, separately from damage. One pending impulse per collection. |
| `clearance`, `restore` | Query the rest volume, optionally shifted, and request restoration. An occupied volume, incompatible cluster or missing support refuses the change. The game script checks occupation again just before the handoff. `layer`, `mask` and `overlaps` of `Collection` say which bodies can occupy the volume, with the meaning they have in `Body`. |
| `event`, `events` | Read one sequence number or the next page of at most 32 events after a cursor. |
| `cue`, `retire`, `bursts`, `landings` | Emit, clean up, inspect or predict cosmetic lanes and landing cues. |

`overlaps` is a mask of the layers that the returning parts pass through. Left out, it is 0. Give the bodies of the parts the same value, so that a part that returns through a curtain also moves through it. See [pass through some layers](../../docs/physics.md#pass-through-some-layers).

`commit` and `abortRestore` end a handoff. Before `commit` the script disables prior owners and enables the prepared replacements. If the old owner has moved, the script also sets the pose of each child and its initial velocity at its centre of mass. Angular velocity carries through. If `restoring` has parts, check `clearance` first and send `abortRestore` when the volume is occupied. The plugin verifies all active bodies and membership records before it accepts. A failed step is rolled back.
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

Contact strain is opt-in. Set positive `impulse_scale` and `impact_radius` on the binding. A load uses the incident join's distance to the contact and the normal impulse above `impact_floor`. The plugin reduces contributions per join before applying material response. It never applies the physical impulse a second time.
## Read events and diagnose refusal

`events({target,after})` returns parallel arrays. Read indices `0..count-1` only. Store `sequence[count-1]` as the next cursor. `through` is the committed head. `missed` counts unavailable older rows. `ahead` indicates a cursor beyond the current head, for example after loading an older save. Restore the matching script state. For external consumers, pin the run, tick, digest, target and revision, then deduplicate by collection revision, target and sequence. Distinguish an intentional new run from a replay.

Each row has a stable ID, tick, part, material, point, cause, input, applied load and optional bond. Kinds 1–9 are break, detach, restore, first landing, contact start, sleep, wake, repair and anchor. 10 identifies a contact impulse cause. 11 and 12 mark cosmetic water entry and a burst. Game rules should ignore `cosmetic` rows.

One collection retains 336 ordinary records. Up to 464 contact starts can append to a congested tick. The next appendix replaces the previous one. A suffix of 336 new ordinary rows also ages it out. The event cursor covers both storage areas. At most 25 page reads drain one full tick. [Larger assemblies](#more-than-32-parts) have more of both, so read pages until `count` is 0. Read records after each fixed step to avoid longer-term loss. The contact reader considers the first 64 contact rows per owner and a sentinel. It ranks starts ahead of continuing contacts, then stronger impulses and earlier ties. At most 16 per owner are retained. `dropped` counts omissions from the scanned range, `overflowBodies` counts owners with additional unscanned rows and `extraContacts` counts starts in the appendix. Contact order within the retained subset is deterministic.

`destruction.query` takes a `run` and optionally the `target` entity. It returns `tick`, `active`, `collections`, `nodes` and `debrisPackets` without advancing the run.

| Refusal | Recovery |
| --- | --- |
| 1 absent, 2 stale | Check the binding and use the original pinned revision. |
| 3 serial | Reuse the exact most recent accepted payload or allocate a new serial. |
| 4 range, 5 empty | Check numeric bounds and preview the selection. |
| 6 pool, 7 capacity | Prepare all transient clusters or set `split`, and verify the active owner budget. |
| 8 occupied | Clear the restoration site and submit a fresh request. |
| 9 conflict, 10 busy | Inspect support, pending owners and scheduled fields before another edit. |
| 11 missing, 12 ownership, 13 malformed | Check active bodies, slot identity and component data. |

## Presentation

The renderer computes up to 2,048 chip lanes from 64 source packets with a maximum of 32 chips each. CPU state stores the source ledger and admission counts. Per-chip poses and visibility are presentation data. A GPU chip never owns collision or navigation. The prediction uses the authored floor, so it does not account for a moving obstacle.
## Keep per-tick reads small

Read the committed `handoff` query once per tick. It includes the collection revision, the owner maps, pending release tick, status, support mask, event sequence and the two last accepted serials. This preserves the fields needed to perform a body switch without copying geometry, every proxy, and the command history every tick. `supported` and `sequence` are the pre-step support mask and event cursor. Detailed contact counts stay available through `inspect`.

For a static mount or a free assembly, read `signal` instead if the script needs owner maps only on transfer ticks. It returns the same metadata without `now` and `next`. If the effective tick is due, also read `handoff` for the full transfer. Allow one additional query on those ticks. A moving support needs `handoff` every tick, because its held pieces follow it. Do the same for an assembly of more than 32 parts, where the owner maps are long.

A quiet collection opens the contact journal only on an actual sleep transition, landing or new contact. An unchanged journal whose emitters are all retired or expired still validates the emitter and clears the presentation channel. Its source table stays dormant until a new event arrives. A reduced or zero allocation continues to age normally.

The query `ownerMotion` with `target` and `source` returns the parent's committed pose, velocities and centre of mass in the world. It requires a body carrying that collection's `Node` or its named rigid support. Missing and unrelated body data return `available:false`. A disabled pool body can still have a pose, so check `enabled` separately. Read each affected source once per tick and reuse its result across all children. A moving support is sampled each tick while it has held pieces. Detached pieces need no further reads until ownership changes. The plugin verifies staged bodies before committing the new owner map.

Each 128-byte impact row supplies 32 debris lanes. Both debris draws use `instanceRows` with a four-byte stride, keeping a fixed lane index for each admitted chip. No draw is submitted with an empty channel. The compute pass still clears stale records. Inspect the maximum vertex budget separately from the submitted count, the per-lane lifetime and quality culling.
## Inspect cosmetic choices

Use `emission` to follow one material from a structural or cosmetic event to the input of the chip batch. Pass the exact keys from a committed event. The source key is the bond when present, otherwise the part. `specific` reports a matching `FragmentPolicy` entry. A missing palette material returns `available:false`. The style numbers are 0 chip, 1 shard, 2 splinter, 3 grit, 4 flake and 5 prism. A flagged water entry applies a separate splash appearance after source selection.

```venom
const TARGET: str = "lintel"

@derive(std.Json)
pub struct Fragments { pub source: u32, pub requested: u32, pub admitted: u32, pub material: u32, pub style: u32 }
@derive(std.Json)
pub struct State { pub sequence: u32 = 1u32, pub fragments: Option<Fragments> = .None }

@derive(std.Json)
struct Row { target: str, sequence: u32 }
@derive(std.Json)
struct Event { available: bool, material: u32, part: u32, bond: u32 }
@derive(std.Json)
struct Choice { target: str, material: u32, part: u32, bond: u32 }
@derive(std.Json)
struct Policy { available: bool, source: u32, count: u32, style: u32 }
@derive(std.Json)
struct Cue { target: str, sequence: u32, wind: f32 }
@derive(std.Json)
struct Lease { admitted: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let d = f.plugin("destruction")
    let sequence = s.sequence
    let .Some(e) = d.query<Row, Event>(mut f, "event", Row { target: TARGET, sequence }) else { return }
    if !e.available { return }
    s.sequence += 1u32
    let choice = Choice { target: TARGET, material: e.material, part: e.part, bond: e.bond }
    let .Some(selected) = d.query<Choice, Policy>(mut f, "emission", choice) else { return }
    if !selected.available { return }
    let .Some(lease) = d.query<Cue, Lease>(mut f, "landings", Cue { target: TARGET, sequence, wind: 0.0f32 }) else { return }
    s.fragments = .Some(Fragments {
        source: selected.source
        requested: selected.count
        admitted: lease.admitted
        material: e.material
        style: selected.style
    })
}
```

This query reports a policy, including when a non-emitting event carries the same material. Check `bursts` for actual admission and cleanup totals.
## Carry the records of other plugins through a split

`PluginData` is one component. When the script changes it on a body, include the records of every plugin that the body uses. A floating piece, for example, needs the `ocean.Piece` record beside its Destruction records. Set `buoyancy:0` on such a body, so that only the Ocean plugin supplies the water load. Make the records again after any change of the shape.

A query during `step` observes the previous commit.
## Reading active records

Read-only scans stop at the committed record count, including the full ring after wrap. Single-event queries load just the selected entry. A page splits at physical boundaries and continues through a separate contact appendix when needed. The logical sequence number, cursor contract, stable event ID and retained history are unchanged.

The debris table stores a generation number per emitter. An entry from an earlier generation cannot supply a first-landing cue. The collector writes only on a change, reloading excluded cells before a full-field commit so a save with nonzero padding remains reproducible. Full tables still require the complete transfer.
