# Crowds 0.5.2 for PsychoEngine

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.5.1.

Use this package to move a formation through a bottleneck, coordinate visitors taking seats, or steer animals through water or air. A project supplies destinations, membership, roles and the reasons to act. A portable Wasm guest plans and coordinates movement. The engine resolves contacts, owns the simulation clock, saves state and renders the supplied GPU passes. No live agent is required to play.

Use the public SDK, simulation ABI 2 and `gpu.scene`. The current qualification target is core-211. Start a fresh simulation for this revision. Existing save files and replays should keep their original engine and plugin locks. The changed height and separation rules can change steering, controller diagnostics and later motion. Project scripts, component fields, permissions and authoring tools keep their existing interfaces.

## Neighbours across levels

Group members use world metres. For passive actors set `Member.footprint` to `[radius, verticalHalfExtent]` around the root. Bound capsules and spheres use their physical dimensions. For a capsule the half extent includes the radius. In a ground group, two upright footprints are eligible only when their closed height intervals overlap. Their horizontal distance determines range, ordering and reported clearance. A volumetric group uses full XYZ distance and velocity for both separation and closing warnings. Clearance is centre distance minus both radii. Negative clearance means overlap. In a mixed scene, the observing member's group selects the metric.

A route follows the actual supporting surfaces in the navigation graph. Use `navigation.inspect` to select a cell by the foot position and its support, since stacked cells can share an XZ column. Add one to a core cell index when passing it to `flowField`. [Three walkers](tests/bridges.py) use the same path on separate levels. [Their game script](examples/bridges.game.psy) checks the occupied cell, requested cell, resulting support and signed controller displacement during play. The disconnected variant leaves one walker on its own surface. This package does not create stairs, boarding rules or missing connections.

A ground walker also looks at the floor just ahead when the project has `play.navigation` or `pluginConfigs.navigation`. It follows the floor it stands on, so stairs lead up and down, and a deck above the ground, a bridge over water or the room below a deck are places of their own. It turns away from a wall and stops at the edge of a deck. Without `play.navigation` only the terrain is known as a floor.

### Lighting

Full figures read the two directional cascades and up to eight local candidates per fragment. Distant figures sample the cascades and first two local candidates per vertex. All receive shadows from scene geometry. This draw pass does not cast into the shadow maps. Local attenuation includes visibility. A proxy query that exhausts its visit budget can overestimate visibility. Only the first eight lights assigned to a tile can reach these passes. The graph reserves 1,200 bytes for lighting metadata once across both draws.

See [qualification](tests/README.md) for the fixture commands and earlier observations. No downloaded assets or paid services are required. The example worlds, characters, motion and UI use original procedural content.

## Installed authoring tools

After installation, use `plugin.tools` to discover the package's authoring methods. [Preview a recipe](cook/propose.psy) through `script.run` and follow [the document workflow](cook/README.md) to review, edit and validate it. The tools produce editable project data. Psychoscript composes the scene.

The physical contact and character passes submit the packed figure count from the published buffer. A 16-byte header precedes each array of 64-byte records. The renderer computes a whole-row count bounded by 256. The heterogeneous district buffer still uses its fixed draw. The sample script requests translation and, for controller projects, movement through `actorView`. Agent inspection through `play.actors` remains available.

## Try a project

Set `ENGINE_HOME` to the verified public SDK folder, `ENGINE` to its absolute launcher path and `ENGINE_STATE` to a private scratch directory. From this plugin in the official plugin checkout, use a fresh output location.

```sh
out=$(mktemp -d)
python3 -B tests/showcase.py "$out/market" market --trace
"$ENGINE_HOME/scripts/with-env" node tests/browser.mjs "$out/market"
"$ENGINE" serve "$out/market/blank/dist/web" --port 4178
```

Use C to change the camera, Space to hold or resume active trips and G to operate a gate on projects with a passage. Select the same actions in the rendered panel with a mouse or touch. Escape pauses the game and opens the controls menu for rebinding. The audience scene only offers the camera. When the player operates a scheduled passage or camera, that control takes precedence over later scheduled changes. The other schedules continue. The optional `angles` list in [walkers.json](profiles/walkers.json) adds views to the initial `view` without changing gameplay. Each entry has an eye and target in metres and a vertical field of view in degrees. The crowd view, active orders and counts are inspectable. Named recipes are editable JSON. Nothing here changes engine source or engine JavaScript.

| Recipe | Activity | What to inspect |
| --- | --- | --- |
| [procession](profiles/procession.json) | Guide 50 walkers through the Amber Gate | Five columns approach, two cross and five regroup |
| [market](profiles/market.json) | Two pedestrian streams cross a market junction | Three positions, a cancellation and a temporarily closed counter |
| [junction](profiles/junction.json) | Meter 1,000 trips through an intersection | Shared crossing, live closure, two changed destinations and seven nearby stall customers |
| [arena](profiles/arena.json) | Seat twelve visitors through three aisles | A barrier closes at tick 36 and reopens at tick 217 |
| [aviary](profiles/aviary.json) | Follow a flock near a moving balloon | Height limits, nearest peers, prediction and heading alignment |
| [shoal](profiles/shoal.json) | Steer two schools around the reef | A current, an XYZ route and a return to the group |
| [walkers](profiles/walkers.json) | Walk eight capsules over a raised sill | Actual core step, support and displacement |
| [stream1000](profiles/stream1000.json) | Move 1,000 individual walkers in a pedestrian concourse | Lane checks, unique destinations and a closure |
| [stream5000](profiles/stream5000.json) | Coordinate 5,000 logical trips across two districts | Independent positions, shared corridors and staggered updates |
| [audience](profiles/audience.json) | Watch a bank of 10,000 spectators | Decorative figures, no contact bodies or gameplay owners |

For a smaller start, [use.psy](examples/use.psy) is an executable six-person test. [crowd.psy](examples/crowd.psy) authors a blank world and [crowd.game.psy](examples/crowd.game.psy) drives it at 60 Hz. [crowd.ui](examples/crowd.ui) uses portable game UI. The SDK authoring helper expands `@use` declarations. The issuing project is responsible for reviewing grants and pinning the resulting lock.

## Bind members and send an order

Add a solid sphere or upright capsule Body and a matching extension row to each actor. Member IDs are integers from 1 to 256, stable across frames. Group IDs are 1 to 16, with 0 reserved for detached members. An optional slot is one-based. Zero allocates the first unused slot by member ID, after reserving authored slots. Use a project-specific record for gameplay relationships. The guest accepts one numeric role and a mask of tags for compatibility.

```js
const components = {
  Body: {kind:"dynamic", shape:{type:"sphere", radius:.27}, mass:70,
         gravityScale:0, terrain:false, friction:0},
  Extensions: {crowds:{Member:{id:1,group:1,generation:1,priority:1,role:2,tags:5}}}
}
```

Dynamic ground members use impulses in XZ. On level fixtures the centre sits at 0.9 m and gravity is disabled. Volume members use all three axes. Keep exactly one owner for each movement request. A kinematic controller reads a displacement in metres per tick. Position, traversal and contact always come from the engine.

```js
return {step(f) {
  const c = f.extension("crowds").methods
  if (f.tick===1) {
    c.configure("walk",{group:1,limits:[1.6,5,6,.08],style:2})
    c.formation("pair",{group:1,shape:1,columns:2,spacing:[1.2,1.5]})
    c.move("plaza",{group:1,stamp:1,destination:[12,.9,7]})
  }
  if (f.tick===2) for (const key of ["walk","pair","plaza"]) {
    const result=f.results[key]
    if (!result.accepted) f.state.rejected=[key,result.code,result.detail]
  }
  if (f.tick%12===0) {
    f.state.group=c.inspect({group:1})
    f.state.first=c.trace({id:1})
  }
  return {}
}}
```

Commands take a unique request key. Replies arrive on the next tick. Queries see the committed view at the start of a gameplay step. In `plugin.run`, methods scheduled for the same tick see earlier commands in list order. Use the actual returned tick when comparing observations. Discover exact signatures with `plugin.inspect` or [crowds.d.ts](crowds.d.ts).

### Movement owners

Choose a single owner for every physical actor. The [walkers project](profiles/walkers.json) uses eight kinematic capsules. [controllers.py](tests/controllers.py) also verifies an intentionally conflicting script against the same controller grant.

| `Member.owner` | Movement and observation |
| --- | --- |
| 0 | The guest applies impulses to a dynamic body or stages one `Move` per active kinematic in batches of 32. The engine resolves the contacts. `Member.motion.xyz` reports accepted m/s. |
| 1 | The project sends its own controller actions. `Member.motion.xyz` carries the current requested velocity for use on the next tick. `trace` and `controller` still report accepted motion. The example authoring flag is `controller:"project"`. |
| 2 | A pre-existing controller owns the entire character. The guest samples the root through `transform.read` and monitors its neighbourhood. There are no guest movement requests or extra models for these actors. |

For owner zero use `motor` to set step height and snap distance in metres, slope in degrees, slides and platform carry. The ground defaults are 0.3 m, 0.26 m, 50°, five slides and carry enabled. A ground request has a small downward component to retain support. A volume request has no snap. Query `controller({id})` for report tick, owner, solver flags, support key, normal, blocker, contact counts and requested and accepted displacements in metres. `requested` is the guest's proposal. An owner-one project may submit something different. The support and blocker use FNV-1a entity keys, including `@terrain`. Read the installed SDK's `controller-extensions.md` for flag values and controller restrictions. Sixteen contact rows are allocated per observed kinematic. A zero ready bit means no accepted movement report.

The [observer helper](examples/observe.psy) pages `plugin.subjects`, validates rider and mount pairs, previews a stable mapping and attaches it through `plugin.bind`. Supply `groups` by controller source ID and optionally `categories` by kind. Each category may set `offset`, `role` and `footprint` as radius and half-height in metres. Look up the committed data with `play.actors` and fields `translation`, `subject` and `extensions`. Members keep stable slot, group, generation and reciprocal partner ID. An observer excludes itself and its partner from neighbour counts.

For an observer, `Member.social` stores nearest ID, retained count, minimum gap in metres and closing conflicts. No neighbours gives zero ID and gap. `Member.tick` stamps the entire published sample. The optional `monitor` period is 1 to 16 ticks, default one. The helper sets it from `stride`. All initial samples publish on tick 1, then IDs stagger by period. The game controller, private pose, displacement and gait phase advance every tick. The diagnostic fields can be up to `monitor - 1` ticks old. Use a period of one for current observations. Body-driven members publish each tick and use `trace.neighbours` to inspect steering.

## Changes in 0.2.1

Each occupied cell has its own list. Colliding hashes probe a 1,024-slot table with an odd step that can visit every slot. At most 256 members occupy at most 256 cells. The query still visits members within a cell in the same stable order. It maintains eight entries by distance and ID and moves only occupied entries when inserting a peer. A limited scan may miss closer members in a crowded cell. Inspect `truncated` and the application’s worst-case occupancy before relying on a sample.

A fully passive population skips the steering snapshot. Worlds with no interaction points skip reservation arbitration. Each monitored root still contributes a fresh pose on every tick. These changes preserve ownership, query cadence, permissions and the public API. Project and replay locks still identify the exact package version. Start a fresh recording after upgrading and keep the previous lock for earlier replays.

The [adversarial fixtures](tests/exact_cells.py) check all 256 neighbour lists under hash collisions and dense overlap. The guest fits its post-physics budget on both. A smaller fuel count alone cannot predict the frame rate of a full game.

## Coordinates and movement

The world uses metres, seconds, radians and +Y up. Headings are normalized XZ pairs. A formation's local +Z points forward. Local +X points to its right. Angles turn toward local +X. A simulation tick is 1/60 s. `configure` writes a complete group profile, including defaults for omitted fields. Set rarely changing steering preferences with `steering`. An individual `goal` overrides formation travel. Set `enabled:false` to restore the group order. `move` replaces the persistent destination. A nonzero `stamp` makes retries idempotent. `stop` cancels group travel. `pause` with a group ID temporarily brakes that group while preserving its order, own goals and bookings. Use group zero to hold the district lanes. Occupancy, external movement and expiry clocks remain live.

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

After physics, each member enters the grid at its committed position. A shared ground layer uses nine XZ cells with a height test. Above 30 members, separate horizontal layers can compete for the scan limit. If no occupied interval bridges the lowest top and highest base, the guest splits the column into height bands twice the largest half extent. It checks the current band first and skips adjacent bands when all occupied bands are isolated. A mixed ground and volume grid also gives Y enough reach for an overlapping upright pair. Bands only select candidates. The final distance and height tests always use the actual members. The next step reads a frozen frame. Each member checks at most 30 cell candidates and keeps the nearest eight of those sampled, ordered by squared distance and ID. `truncated` counts discarded neighbours plus a scan-limit signal. Treat it as a lower bound. In crowded environments reduce the query radius or split the work. Core contact still enforces hard separation. Bind `Obstacle:{margin,weight}` on up to 32 bodies for explicit predictive steering around oriented boxes, spheres and upright capsules. Relative linear motion is sampled at five times over the look-ahead interval. The physical solver still handles fast contact between those samples.

Steering returns to full frequency before a gate, a reservation, near a destination and while routing through intermediate cells. At 60 Hz, members with a reachable active trip compare remaining cost each second. Less than 0.035 m of progress starts a yielding correction. A second slow interval strengthens the lateral detour. Three flag a stall, with no teleport. Three materially opposing headings within a rolling 120-tick gap produce a reversal diagnostic held for 60 ticks. Authorized waits are separate. `trace.velocity` derives from true displacement. `requested` and `wish` are m/s. `accepted` is a one-tick displacement in m. `facing` is a unit vector and `phase` is a normalized travel cycle.

## Group recipes

Use [crowdPlan](examples/lib/crowds.psy) with editable profile data. The planning pass resolves group names, slots, command counts, body overlap, duplicate names and capacities before committing any actors. The projected slot list covers grid and explicit offsets. For generated shapes, query the instantiated guest for exact targets. `bindings` returns rows for existing actors. Supply a project-specific merger to `apply(merge)`. Creation of new actors uses the SDK scene helper.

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

Use `join` for changing a member's group and slot, including merging and splitting. Group zero detaches it and releases a booking. An individual goal survives a group change. `replace` requires an enabled actor and a strictly newer generation. It resets personal travel, animation phase and service state. `generation` on later member commands defaults to 1. Reuse requires passing the newer value explicitly. Components mirror assigned slots, groups and generations for direct inspection.

## Shared routes

A graph has up to 256 one-based nodes and 2,048 directed edges. Use `nodes` to submit XYZ centres and floor labels. Use `links` for pages of 32 rows `[from,to,positiveCost,usableWidthM]`. A link's flags must be a subset of the field's `allow` mask. Include both directions for two-way travel. The width must fit the field diameter. A body larger than its route profile is refused. Explicit floor identity and vertical coordinates distinguish overlapping surfaces. Supply only physical connections your project can traverse.

`flowField` defines one of eight public handles. Matching destination, profile, region, cost policy, radius, flags and congestion settings share a cached reverse shortest-path tree. At most 24 nodes across all pending fields settle per tick. A round-robin cursor enforces each field's additional `budget`. Closing an active link invalidates affected fields immediately. No stale next step is emitted while rebuilding. A settled part of a replacement can be followed early. A ready field distinguishes unreachable vertices from pending work.

Optional congestion refreshes every `interval` ticks, or stays off at zero. A smoothed count divided by four scales the penalty, capped at `penalty`. Replacing an earlier next step also costs `threshold` units. Inspect `planner` for work, age, shared consumers, cache hits, invalidations and expansions. `flowCell` gives the legal successor, link, direction, remaining cost and smoothed density. See the [independent shortest-path check](tests/flow.py).

### Import an engine navigation surface

Set up the engine walk profile and dynamic blockers through `navigation.configure`. See [the project script](examples/surface.game.psy) and [its complete test world](tests/surface.py). Read the handle with `surface({index,ignore,baked})` as a command before `flowField`. The profile index starts at zero. The optional ignore key must be a compatible controller. The default view includes live blockers. For a static-only import set `baked:true` and omit the actor. The command replies with its FNV-1a profile token in `detail`. Use the same token for `configure.profile` and `flowField.profile`. Set field radius to the profile radius. Profile, cell, directed edge and declared link pages are copied through the public navigation import. The largest supported graph has 256 cells, 2,048 directed edges and 32 declared links. Larger inputs produce code 6 before any graph is replaced. Host limits on live obstacle checks also apply.

Use one surface or one authored graph per simulation. Editing core edges through `link`, switching map sources or changing the imported profile is refused. Send another `surface` request after authoritative geometry changes. A cached static/live revision pair avoids copying unchanged rows. A changed pair invalidates all dependent trees. The current owner schedules these refreshes, so a moving door is read at the next sample after its body commits. The physical solver remains authoritative between refreshes.

Convert core cell and edge array indices to one-based guest handles. `surfaceInfo` exposes counts, revision and both engine revision hashes as eight little-endian u32 words. `edge` includes source, target, cost in metres, aperture width, passability, link and blocker keys and source flags. The `floor` from an imported `flowCell` identifies its supporting body. The planner follows cell centres. Specialized transport such as boarding a moving platform needs project logic.

## Queues and positions

Create an `interactionPoint` with one to eight local offsets and optionally bind it to an owner body. Distances are metres and times are ticks. The supplied `origin`, offsets, forward direction, waiting origin and waiting step follow the owner transform. Preserve the point ID while editing. A closed bit mask starts at bit 0 for seat 1. A tag mask names required member tags. A positive `aging` interval promotes an older waiting request by one class. Eligibility checks include altitude and range of seat IDs. Route masking or a missing physical approach can still block service. Inspect the member before starting a timed activity.

A `reserve` command accepts a request. A zero token on acknowledgment means arbitration is pending. Match by point, member ID and generation. The guest resolves simultaneous requests using priority with aging, request tick and stable member ID. If no slot is specified, it picks the nearest clear position. Repeating the same request preserves its token. A valid reservation is separate from physical occupancy, checked against position and facing tolerances. `queue` returns owners, tokens, occupied and closed bit masks, rank pages, ages and invalidations. `release` requires the current token. Pass zero to cancel a still-pending request. Expiry, closure, owner loss and retirement release the claim. A body still covering the space prevents reassignment. The project decides activity duration and how to clear a released position.

## Inspection

`page` returns 32 member IDs from `first`. Zero entries are vacant. Positions are world metres. Motions contain accepted XYZ velocity and status. Poses contain facing and gait cycle. Detail contains slot, current columns, crossing tick and error. Services contain point, rank, seat and occupancy. For exact ticks and token values use `trace`. `inspect.states` partitions all enabled group members once. Arrival includes occupied reservations. `density` takes XYZ half extents and optionally a group. Ground counts are divided by horizontal square metres, volume counts by cubic metres. An XZ heatmap is also generated from each full recorded project.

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

Read `events({after})` until sequence zero or the latest sequence. Start at zero, then persist the last handled sequence to deduplicate side effects on replay. The ring stores 96 events. A positive `lost` requires reconciling from current state. Event kinds are 1 for terminal or fault state, 2 for crossing, 3 for request, 4 for grant, 5 for release, 6 for expiry, 7 for occupancy, 8 for departure and 9 for invalidation.

A command acknowledgment contains `accepted`, `code`, `detail` and `tick`. Zero means accepted. Failure codes are 1 missing or inactive, 2 stale generation, 3 stale order, 4 inconsistent values, 5 field mismatch, 6 capacity, 7 missing graph data, 8 overlap, 9 absent slot, 10 unknown point or seat, 11 stale token, 12 conflicting request, 13 missing tags, 14 altitude, 15 duplicate stream, 17 missing surface profile, 18 conflicting graph source 20 unknown operation, 21 unsupported junction geometry or cadence, and 22 blocked entry or exit. The host validates primitive bounds and permissions first. A guest trap, failed hook, duplicate member, illegal body or exhausted budget aborts the tick. A returned negative command acknowledgment rejects that command alone.

## Two-way pedestrian crossings

The `junction` command pairs two existing one-way strips in a planar crossing. Supply `stream` and `other` after issuing both `stream` commands. The order of these two arguments does not affect the decision. Use the [Citrus Exchange project](profiles/junction.json) for a complete schedule.

```js
const m=f.extension("crowds").methods
if(f.tick===1){
 m.stream("east",{stream:1,count:12,columns:3,origin:[-6,0,0],direction:[1,0,0],distance:18})
 m.stream("north",{stream:2,count:12,columns:3,origin:[0,0,-6],direction:[0,0,1],distance:18})
 m.junction("pair",{stream:1,other:2,clearance:.12,quantum:180})
}
if(f.tick===2){
 for(const id of ["east","north","pair"]){
  if(!f.results[id].accepted)f.state.error=[id,f.results[id].code,f.results[id].detail]
 }
}
if(f.tick>2)f.state.crossing=m.crossing({stream:1})
```

* Supply disjoint pairs, up to four among eight strips, each at stride 1. The absolute sine of the angle must be at least 0.1. Origin heights may differ by at most 0.02 m. Initial front rows must be upstream of the request threshold and every destination must clear the far side. A `redirect` or `barrier` cannot obstruct an active crossing. Inspect `crowdPlan(recipe).preview.budget.junctions` before building. Borderline destinations still require runtime validation.
* The protected interval is computed in metres along each heading. Its half-length is the opposing half-width plus this strip’s half-width projected onto the opposing normal, both radii, requested clearance and a 0.05 m rounding margin, all divided by the absolute sine of the angle. A held center is outside the other strip’s swept disks for the full width. The project keeps unrelated strips, fixtures and physical members outside these paths.
* A free crossing goes to the first requesting approach. A tie uses the lower stream number initially, then alternates. Under contention a grant admits at least one traveller before yielding after `quantum` simulation ticks. Closing `admission({stream,open:false})` prevents additional entries immediately. The previous owner keeps the token until every admitted member has crossed its exit. Reopen with `open:true`. `pause` with group 0 freezes both streams and their clock.
* `crossing` reports the other strip, center, protected section, owner, token sequence, elapsed grant time, drain flag, current grant, counts of grants, admissions, exits, current occupancy, demand, waiting and maximum continuous wait in ticks. `checks` counts active members checked against the protected interval. `population.checks` counts predecessor checks. Neither is a physics contact count. Pair the per-traveller `pedestrians.heldTicks` with its ID. Wait counters saturate at 16,777,216 ticks.
* `tick` reports the most recent guest transaction. `integrated` reports the last motion step. In a probe a same-tick command before a query can expose new controls and the previous motion sample. Gameplay queries read a committed input snapshot. Persist the exact package lock for replay. Use a fresh game for this preview because the persistent guest layout changed.

The junction fixture has two streams of 500 travellers sharing a crossing and seven additional physical customers with individual stall reservations. The project cancels one booking and temporarily closes the middle slot. It transfers each of six remaining bookings to a departure goal after the counter reports uninterrupted occupancy. Set `counter.dwell` in multiples of six ticks. Set one destination per member in `counter.exit`. The separate cancellation goal belongs to the event sequence. The game freezes service progress during a hold. The reservation lease remains a failsafe at 360,000 ticks. The populations are separate. This preview does not assign routes through a network of intersections, promote a lane traveller into a physical customer or predict physical traffic through a crossing.

## Scale and presentation

Logical streams have 5,000 additional stable, one-based identities numbered 257 through 5,256. Define up to eight independent, straight, certified pedestrian strips. Each has a forward direction, lane count, lateral and longitudinal spacing, body radius, speed range, acceleration and destination distance. Keep independent strips clear of each other or register a junction before their approach. A deterministic seed adds small trip variation. Within each lane the leader advances first. Followers cannot overtake or violate the configured gap. A `barrier` closes or opens a cross section. A `redirect` can change one destination if the new distance respects its neighbours. Inspect `population` and page `pedestrians` in cells of 32. State vectors are speed, remaining distance, update age and arrival tick. A lane trip has no physical controller, navigation request, perception or stall booking. A junction can reserve an entire crossing for one approach. Use a physical member for anything that can leave its lane or interact with other gameplay bodies.

Logical records carry identity, position, velocity, destination and arrival. All progress uses the 60 Hz simulation clock. A lane group with stride 8 staggers work by column. Steering age is at most seven ticks. The 10,000 optional `audience` figures have only layout, seat and appearance data. Shader animation derives from presentation time. The `distant` pass reserves 15,000 six-vertex instances. It submits the next multiple of four above or equal to the active total, including seats. With no active records it submits zero. A 1,000-person market therefore submits 1,000 distant instances. This is the submission count before depth testing and visibility. The simulation publishes one unsigned index per four active entries in the `drawRows` channel, up to 15,000 extra bytes at capacity. Four equal layers read the same dense prefix, so the final partial row clips at most three entries. The figures and contact passes each have capacity 256. Procedural motion responds to accepted velocity and gait. Asset-based animation remains the project's choice.

A separate four-workgroup compute pass maintains a 4,096-byte detail table indexed by member ID. Hysteresis spans 14 to 18 scale-adjusted metres on Standard and 10 to 14 on Compact. After initialization up to 32 stable IDs can transition per frame. Film uses full procedural detail. The visible subset, animation geometry and camera are independent of steering and service state. Test-only `filmIds:true` on a lane or audience emits exact raw RGB IDs during an offline sample. Turn it off for beauty films. [visible.mjs](tests/visible.mjs) counts active IDs with at least one surviving sample after depth testing. This is a matched unjittered view, separate from the real-time timing run.

After removing the last audience entry, an empty publication clears both committed buffers if there are no logical travellers. A channel may be absent before the first nonempty publication. Inspect `submittedInstances`, `submittedVertices` and `executed` on the active pass. Diagnostic IDs still reserve 1–5,000 for logical travellers and 5,001–15,000 for seats, even when logical occupancy changes. Start a new session after updating because the archive includes a changed guest and channel schema.

### Load-weighted reservations

The published ceilings are 4,000,000 before physics and 3,800,000 after physics. For smaller deployments pass the helper's result as `budgets` to `plugin.package.install`. To edit an installed project use [budget.psy](examples/budget.psy) with `{crowds:someBudget,apply:true}`. Omit apply to preview. An empty `crowds:{}` restores published ceilings. These project overrides preserve the package lock and module digest. They change the project revision and replay compatibility. Check `plugin.inspect.reservations.guests.crowds`, run the package suite and profile the largest intended scene before exporting. A system overrun aborts the entire tick.

```sh
python3 -B examples/reservations.py --birds 8
python3 -B examples/reservations.py --controllers 8
python3 -B tests/budget.py
```

For a mix of up to 12 active members the helper reserves 85,000 plus 14,000 per dynamic walker, 17,000 per bird and 22,000 per controller before physics. It reserves 65,000 plus 13,000 per member and another 6,000 per controller afterward. Command limits are 20,000 configure, 115,000 formation and 50,000 move. Query limits are 42,000 inspect, 18,000 trace and 28,000 page. Other calls keep their general ceilings.

| Core 176 fixture | Peak pre / post | Proposed pre / post |
| --- | ---: | ---: |
| Six near dynamic walkers | 65,256 / 22,011 | 169,000 / 143,000 |
| Eight birds, one moving obstacle | 107,284 / 39,464 | 221,000 / 169,000 |
| Eight grounded kinematic walkers | 92,112 / 32,685 | 261,000 / 217,000 |
| Twelve birds, one moving obstacle | 152,952 / 66,243 | 289,000 / 221,000 |

The unit is interpreter fuel. Qualification covers 180 ticks of the published layouts, the package fixtures and the six-person executable under each tested project override. [budget.py](tests/budget.py) also checks the unchanged lock, publisher ceiling refusal, an intentional overrun with zero committed changes and restoration of the defaults. Exclude streams, large graphs, substantial queue arbitration, custom assignments and many moving obstacles from these small profiles unless separately measured.

## Maintenance

Building from source uses the official checkout's `tools/guestbuild.py` and public SDK headers. Use `python3 -B build.py`. It rebuilds Wasm, links the shaders, generates method declarations through `plugin.inspect`, installs into an isolated blank project and runs the package tests. Players only require the released files. See [qualification](tests/README.md) before making performance or compatibility claims.
