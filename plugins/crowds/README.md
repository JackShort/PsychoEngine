# Crowds

Groups of people, birds or fish that keep formations, follow shared routes, queue at counters and give way to each other. Members have a physical body. Thousands more can walk in lanes without one.

The players and pictures draw the walkers in lanes, the seated `audience`, and a figure for each member whose group has a `style`. Without one (`0`) a member shows only the model that you give its actor. Style `1` is a guard in uniform, `2` a visitor who sits down when a served place is reached, `3` is a bird, `4` a fish and `7` a seated person. `5` and `6` look like `2` and stay on their feet. The figure of a member is solid, with fewer parts further away. Walkers in lanes and the audience are flat figures that face the camera.

## Use it

Write the crowd in the [code of the scene](../../docs/scene-recipes.md):

```venom
crowd(1.0, speed: 1.4, separation: 0.5, clearance: 0.2)
for i in 1u64..9u64 {
    place("guest${i}", shape(capsule(0.27, 1.7), color: "#9a5b5b"), [i.to_f64(), 0.9, 6.0],
        with: [loose(capsule(0.27, 1.7), 70.0).with(r#"{"gravityScale":0,"friction":0}"#), member(i.to_f64(), 1.0)])
}
place("post", shape(cylinder(0.4, 2.0), color: "#777777"), [4.0, 1.0, 3.0], with: [solid(cylinder(0.4, 2.0)), avoided(0.4, 2.0)])
walkers(1.0, 40.0, [0.0, 0.0, -18.0], 30.0, columns: 4.0, speed: [1.0, 1.5])
```

- `crowd` says how a group moves, by its number. `member` makes a thing one of its people and `avoided` makes one that they walk around. `walkers` is a lane of people without bodies. `crowds` has what holds for all of them.
- `crowds.plan` checks the capacity of a group recipe and `crowds.query` reads a run.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("crowds")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

## Examples

- [use.venom](examples/use.venom) sends a small group to a place.

Run it with `script.run` in a blank project.

## Neighbours across levels

Group members use world metres. For passive actors give `member` a `size` of `[radius, verticalHalfExtent]` around the root. Bound capsules and spheres use their physical dimensions. For a capsule the half extent includes the radius. In a ground group, two upright footprints are eligible only when their closed height intervals overlap. Their horizontal distance determines range, ordering and reported clearance. A volumetric group uses full XYZ distance and velocity for both separation and closing warnings. Clearance is centre distance minus both radii. Negative clearance means overlap. In a mixed scene, the observing member's group selects the metric.

A route follows the actual supporting surfaces in the navigation graph. Use `navigation.inspect` to select a cell by the foot position and its support, since stacked cells can share an XZ column. Add one to a core cell index when passing it to `flowField`.

A ground walker also looks at the floor just ahead when the scene has a [`navigation`](../../docs/navigation.md). It follows the floor it stands on, so stairs lead up and down, and a deck above the ground, a bridge over water or the room below a deck are places of their own. It turns away from a wall and stops at the edge of a deck. Without it only the terrain is known as a floor.

## Bind members and send an order

Give each actor a solid sphere or upright capsule as its body and the part `member(id, group)`, which is the record `crowds.Member`. Member IDs are integers from 1, stable across frames. Groups are numbered from 1, with 0 reserved for detached members. An optional `slot` is one-based. Zero allocates the first unused slot by member ID, after reserving authored slots. Use a project-specific record for gameplay relationships.

Dynamic ground members use impulses in XZ. On level fixtures the centre sits at 0.9 m and gravity is disabled. Volume members use all three axes. Keep exactly one owner for each movement request. A kinematic controller reads a displacement in metres per tick. Position, traversal and contact always come from the engine.

Commands take a unique request key. Replies arrive on the next tick. Queries see the committed view at the start of a gameplay step. Use the actual returned tick when comparing observations.

### Movement owners

| `Member.owner` | Movement and observation |
| --- | --- |

For owner zero use `motor` to set step height and snap distance in metres, slope in degrees, slides and platform carry. The ground defaults are 0.3 m, 0.26 m, 50°, five slides and carry enabled. A ground request has a small downward component to retain support. A volume request has no snap. Query `controller({id})` for report tick, owner, solver flags, support key, normal, blocker, contact counts and requested and accepted displacements in metres. An owner-one project may submit something different. The support and blocker use FNV-1a entity keys, including `@terrain`. Sixteen contact rows are allocated per observed kinematic. A zero ready bit means no accepted movement report.

For an observer, `Member.social` stores nearest ID, retained count, minimum gap in metres and closing conflicts. No neighbours gives zero ID and gap. `Member.tick` stamps the entire published sample. The optional `monitor` period is 1 to 16 ticks, default one. The helper sets it from `stride`. All initial samples publish on tick 1, then IDs stagger by period. The game controller, private pose, displacement and gait phase advance every tick. The diagnostic fields can be up to `monitor - 1` ticks old. Use a period of one for current observations. Body-driven members publish each tick and use `trace.neighbours` to inspect steering.

## Coordinates and movement

The world uses metres, seconds, radians and +Y up. Headings are normalized XZ pairs. A formation's local +Z points forward. Local +X points to its right. Angles turn toward local +X. A simulation tick is 1/60 s. The command `configure` of the game script writes a complete group profile, including defaults for omitted fields. Set rarely changing steering preferences with `steering`. An individual `goal` overrides formation travel. Set `enabled:false` to restore the group order. `move` replaces the persistent destination. A nonzero `stamp` makes retries idempotent. `stop` cancels group travel. `pause` with a group ID temporarily brakes that group while preserving its order, own goals and bookings. Use group zero to hold the district lanes. Occupancy, external movement and expiry clocks remain live.

| Input | Components and units |
| --- | --- |
| `limits` | speed m/s, acceleration m/s², facing rate rad/s, arrival tolerance m |
| `bounds` | minimum and maximum centre elevation in metres for a flying or swimming member |
| `current` | XYZ world velocity in m/s. Steering limits speed relative to the medium |
| `weights` | separation, cohesion, alignment, predictive avoidance |
| `radii` | preferred extra clearance m, neighbourhood radius m, horizon seconds, reserved |
| `influences` | flee, follow, signed orbit, deterministic wander |
| `distances` | flee range m, preferred follow distance m, orbit radius m, wander rate rad/s |
| `stride` | Maximum ticks between open-space steering updates, 1 to 16 |
| `priority` | Positive weight. The lower priority member takes a larger share of a predicted correction |

After physics, each member enters the grid at its committed position. A shared ground layer uses nine XZ cells with a height test. Above 30 members, separate horizontal layers can compete for the scan limit. It checks the current band first and skips adjacent bands when all occupied bands are isolated. A mixed ground and volume grid also gives Y enough reach for an overlapping upright pair. Bands only select candidates. The final distance and height tests always use the actual members. The next step reads a frozen frame. Each member checks at most 30 cell candidates and keeps the nearest eight of those sampled, ordered by squared distance and ID. `truncated` counts discarded neighbours plus a scan-limit signal. Treat it as a lower bound. In crowded environments reduce the query radius or split the work. Core contact still enforces hard separation. Give a body the part `avoided(margin, weight)` for explicit predictive steering around oriented boxes, spheres and upright capsules. Relative linear motion is sampled at five times over the look-ahead interval. The physical solver still handles fast contact between those samples.

Steering returns to full frequency before a gate, a reservation, near a destination and while routing through intermediate cells. At 60 Hz, members with a reachable active trip compare remaining cost each second. Less than 0.035 m of progress starts a yielding correction. A second slow interval strengthens the lateral detour. Three flag a stall, with no teleport. Three materially opposing headings within a rolling 120-tick gap produce a reversal diagnostic held for 60 ticks. Authorized waits are separate. `trace.velocity` derives from true displacement. `requested` and `wish` are m/s. `accepted` is a one-tick displacement in m. `facing` is a unit vector and `phase` is a normalized travel cycle.

## Group recipes

| `formation.shape` | Rule |
| --- | --- |
| 0 | All aim at the anchor, useful for an arrival region |
| 1, 2, 3 | Grid, single line and single column. `spacing` is lateral and longitudinal pitch |
| 4, 5 | Circle or arc in radians at `radius` m |
| 6 | Wedge. The leading slot has zero offset |
| 7 | Seed-rotated sunflower distribution inside a disc |
| 8, 9 | Project-sampled spline points or explicit offsets in local XYZ |

For shapes 8 and 9, call `offsets` in pages of 16 padded entries. Set `count` to the real number. Roles are optional. The assignment considers up to 16 available candidates starting at the previous slot. It prefers compatible roles, then penalizes changes by `switchCost` m. Send a move before assigning when the new anchor must influence travel costs. A sampled spline is still project-supplied geometry. Confirm actual navigation separately.

`gate` requires a centre, opening width and approach along the formation heading. It derives an integer lane count from the largest compatible diameter plus both clearances. An ordered predecessor controls each lane. The target stays narrow until the rear clearance passes the far edge. Policy 0 waits for all, policy 1 splits and excludes clearance failures and unreachable members from quorum, and policy 2 checks a nominated leader. Use `quorum` as a fraction for policies 0 and 1. Oversized members on an outside file can move sideways into a holding bay. Interior clearance failures require a new project goal. A group supports one active gate. Supply the next one after the previous crossing.

Use `join` for changing a member's group and slot, including merging and splitting. An individual goal survives a group change. `replace` requires an enabled actor and a strictly newer generation. It resets personal travel, animation phase and service state. `generation` on later member commands defaults to 1. Reuse requires passing the newer value explicitly. Components mirror assigned slots, groups and generations for direct inspection.

## Shared routes

A graph has up to 256 one-based nodes and 2,048 directed edges. Use `nodes` to submit XYZ centres and floor labels. Use `links` for pages of 32 rows `[from,to,positiveCost,usableWidthM]`. A link's flags must be a subset of the field's `allow` mask. Include both directions for two-way travel. The width must fit the field diameter. A body larger than its route profile is refused. Explicit floor identity and vertical coordinates distinguish overlapping surfaces. Supply only physical connections your project can traverse.

`flowField` defines one of eight public handles. Matching destination, profile, region, cost policy, radius, flags and congestion settings share a cached reverse shortest-path tree. At most 24 nodes across all pending fields settle per tick. A round-robin cursor enforces each field's additional `budget`. Closing an active link invalidates affected fields immediately. No stale next step is emitted while rebuilding. A settled part of a replacement can be followed early. A ready field distinguishes unreachable vertices from pending work.

Optional congestion refreshes every `interval` ticks, or stays off at zero. A smoothed count divided by four scales the penalty, capped at `penalty`. Replacing an earlier next step also costs `threshold` units. Inspect `planner` for work, age, shared consumers, cache hits, invalidations and expansions. `flowCell` gives the legal successor, link, direction, remaining cost and smoothed density.

### Import an engine navigation surface

Set up the engine walk profile and dynamic blockers with the words [`navigation`, `walker` and `blocker`](../../docs/navigation.md#configure-a-level). Read the handle with `surface({index,ignore,baked})` as a command before `flowField`. The profile index starts at zero. The optional ignore key must be a compatible controller. The default view includes live blockers. For a static-only import set `baked:true` and omit the actor. The command replies with its FNV-1a profile token in `detail`. Use the same token for `configure.profile` and `flowField.profile`. Set field radius to the profile radius. Profile, cell, directed edge and declared link pages are copied through the public navigation import. The largest supported graph has 256 cells, 2,048 directed edges and 32 declared links. Larger inputs produce code 6 before any graph is replaced. Host limits on live obstacle checks also apply.

Use one surface or one authored graph per simulation. Editing core edges through `link`, switching map sources or changing the imported profile is refused. Send another `surface` request after authoritative geometry changes. A cached static/live revision pair avoids copying unchanged rows. A changed pair invalidates all dependent trees. The current owner schedules these refreshes, so a moving door is read at the next sample after its body commits. The physical solver remains authoritative between refreshes.

`surfaceInfo` exposes counts, revision and both engine revision hashes as eight little-endian u32 words. `edge` includes source, target, cost in metres, aperture width, passability, link and blocker keys and source flags. The `floor` from an imported `flowCell` identifies its supporting body. The planner follows cell centres. Specialized transport such as boarding a moving platform needs project logic.

## Queues and positions

Create an `interactionPoint` with one to eight local offsets and optionally bind it to an owner body. Distances are metres and times are ticks. The supplied `origin`, offsets, forward direction, waiting origin and waiting step follow the owner transform. Preserve the point ID while editing. A closed bit mask starts at bit 0 for seat 1. A tag mask names required member tags. A positive `aging` interval promotes an older waiting request by one class. Eligibility checks include altitude and range of seat IDs. Route masking or a missing physical approach can still block service. Inspect the member before starting a timed activity.

A `reserve` command accepts a request. A zero token on acknowledgment means arbitration is pending. Match by point, member ID and generation. If no slot is specified, it picks the nearest clear position. Repeating the same request preserves its token. A valid reservation is separate from physical occupancy, checked against position and facing tolerances. `queue` returns owners, tokens, occupied and closed bit masks, rank pages, ages and invalidations. Pass zero to cancel a still-pending request. A body still covering the space prevents reassignment.

## Inspection

`page` returns 32 member IDs from `first`. Zero entries are vacant. Positions are world metres. Motions contain accepted XYZ velocity and status. Poses contain facing and gait cycle. Detail contains slot, current columns, crossing tick and error. Services contain point, rank, seat and occupancy. For exact ticks and token values use `trace`. `inspect.states` partitions all enabled group members once. Arrival includes occupied reservations. `density` takes XYZ half extents and optionally a group. Ground counts are divided by horizontal square metres, volume counts by cubic metres.

| State | Meaning | State | Meaning |
| --- | --- | --- | --- |
| 0 | Idle | 10 | Yielding |
| 1 | Moving | 11 | Stalled |
| 2 | Arrived | 12 | Reversing |
| 3 | Planning or seeding neighbourhoods | 13 | Closed or paused |
| 4 | Unreachable | 14 | Retired |
| 5 | Invalidated | 15 | Expired |
| 6 | Approaching | 16 | Excess clearance needed |
| 7 | Inside passage | 17 | Owner unavailable |
| 8 | In queue | 18 | Regrouping |
| 9 | Occupying | 19 | Assigned and approaching |

Read `events({after})` until sequence zero or the latest sequence. Start at zero, then persist the last handled sequence to deduplicate side effects on replay. The ring stores 96 events. A positive `lost` requires reconciling from current state.

A command acknowledgment contains `accepted`, `code`, `detail` and `tick`. Zero means accepted. Failure codes are 1 missing or inactive, 2 stale generation, 3 stale order, 4 inconsistent values, 5 field mismatch, 6 capacity, 7 missing graph data, 8 overlap, 9 absent slot, 10 unknown point or seat, 11 stale token, 12 conflicting request, 13 missing tags, 14 altitude, 15 duplicate stream, 17 missing surface profile, 18 conflicting graph source, 20 unknown operation, 21 unsupported junction geometry or cadence, and 22 blocked entry or exit. The host validates primitive bounds and permissions first. A returned negative command acknowledgment rejects that command alone.

## Two-way pedestrian crossings

The `junction` command pairs two existing one-way strips in a planar crossing. Supply `stream` and `other` after issuing both `stream` commands. The order of these two arguments does not affect the decision.

* Supply disjoint pairs, up to four among eight strips, each at stride 1. The absolute sine of the angle must be at least 0.1. Origin heights may differ by at most 0.02 m. Initial front rows must be upstream of the request threshold and every destination must clear the far side. A `redirect` or `barrier` cannot obstruct an active crossing. Borderline destinations still require runtime validation.
* The protected interval is computed in metres along each heading. Its half-length is the opposing half-width plus this strip’s half-width projected onto the opposing normal, both radii, requested clearance and a 0.05 m rounding margin, all divided by the absolute sine of the angle. A held center is outside the other strip’s swept disks for the full width. The project keeps unrelated strips, fixtures and physical members outside these paths.

## Scale and presentation

Logical streams have stable, one-based identities of their own, after those of the members. Each `walkers` is an independent, straight, certified pedestrian strip, and there can be up to 128. Each has a forward direction, lane count, lateral and longitudinal spacing, body radius, speed range, acceleration and destination distance. Keep independent strips clear of each other or register a junction before their approach. A deterministic seed adds small trip variation. Within each lane the leader advances first. Followers cannot overtake or violate the configured gap. A `barrier` closes or opens a cross section. A `redirect` can change one destination if the new distance respects its neighbours. Inspect `population` and page `pedestrians` in cells of 32. State vectors are speed, remaining distance, update age and arrival tick. A lane trip has no physical controller, navigation request, perception or stall booking. A junction can reserve an entire crossing for one approach. Use a physical member for anything that can leave its lane or interact with other gameplay bodies.

Logical records carry identity, position, velocity, destination and arrival. All progress uses the 60 Hz simulation clock. A lane group with stride 8 staggers work by column. Steering age is at most seven ticks. The 10,000 optional `audience` figures have only layout, seat and appearance data. Shader animation derives from presentation time. The `distant` pass reserves 15,000 six-vertex instances. It submits the next multiple of four above or equal to the active total, including seats. With no active records it submits zero. This is the submission count before depth testing and visibility. The simulation publishes one unsigned index per four active entries in the `drawRows` channel, up to 15,000 extra bytes at capacity. Four equal layers read the same dense prefix, so the final partial row clips at most three entries. The figures and contact passes each have capacity 256. Procedural motion responds to accepted velocity and gait. Asset-based animation remains the project's choice.

A separate four-workgroup compute pass maintains a 4,096-byte detail table indexed by member ID. Hysteresis spans 14 to 18 scale-adjusted metres on Standard and 10 to 14 on Compact. After initialization up to 32 stable IDs can transition per frame. Film uses full procedural detail. The visible subset, animation geometry and camera are independent of steering and service state.

After removing the last audience entry, an empty publication clears both committed buffers if there are no logical travellers. A channel may be absent before the first nonempty publication. Inspect `submittedInstances`, `submittedVertices` and `executed` on the active pass.
