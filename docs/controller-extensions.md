# Walk surfaces and physical controllers

Portable `simulation-v2` guests can read the active stage's [walk surface](navigation.md), choose their own movement intents, submit them to the engine's kinematic controller and consume the actual solver reports. The host owns collision resolution. The guest owns the algorithm that chooses a destination, velocity or sequence of steps.

Run `plugin.inspect` and inspect `host.simulation.controllers` for supported versions, byte sizes, phases and budgets. Request `sdk:"rust"` or `sdk:"c"` to retrieve [the Rust bindings](../sdk/simulation/mod.rs) or [the generated C header](../sdk/simulation/psy_v2.h) in `host.simulation.files`. These are additive ABI 2 imports. Each requires its own manifest capability and installation grant. Existing extensions need no changes.

| Import and arguments | Grant | Availability |
| --- | --- | --- |
| `psy_v2.navigation(query,out,capacity,start,0)` | `navigation.read` | Read-only, including query methods |
| `psy_v2.move(requests,count,0,0,0)` | `controller.write` | `prePhysics` system only |
| `psy_v2.movement(keys,rows,count,hits,hitCapacity)` | `controller.read` | `postPhysics` system only |

Arguments are i32 words. Counts and offsets are in records. Each pointer is a byte offset into private guest memory. The records use little-endian fields aligned to four bytes. Entity, profile and link tokens are FNV-1a of their exact UTF-8 IDs. Zero is absent. `GROUND` is the key of `@terrain`. Cell indices, polygon indices and edge offsets start at zero. `NAV_NONE` is an unavailable index. See the [shared record declarations](../sdk/simulation/types.rs) for the exact field order.

## Read the baked and live graph

Configure the level with `navigation.configure`. A guest can enumerate profiles with `NavQuery {version:1, table:NAV_PROFILES, profile:0, ignore:0, flags:0}`. An unconfigured level returns zero profiles. Pass the selected token as `profile` to read its rows. Use capacity zero for the total row count. With a positive capacity, each call writes up to 128 rows starting at `start` and returns the number written. A page past the end returns zero. Output storage must match the table.

| Record | Bytes | Data |
| --- | ---: | --- |
| `NavProfile` | 176 | Tick, grid bounds in XZ, exact spacing, layer and mask, capsule dimensions, step and slope limits, terrain and wading flags, row counts, static and live revisions |
| `NavCell` | 64 | One walkable floor span with XYZ contact point, unit normal, supporting entity, clearance, column, polygon, edge range and blocker |
| `NavEdge` | 32 | Directed `from` and `to` cells, total integer cost in millimetres, optional diagonal side cells, optional link key and blocker |
| `NavLink` | 88 | Declared passage, door or platform, aperture width, endpoint cells, authored landings, bidirectionality, extra cost in metres, controlling body, optional ride positions and docking status |

Profile rows follow profile ID order. Cell indices follow the bake. Multiple walkable floors can share a column with index `z * width + x`. For each cell, read `edge_count` rows starting at `first_edge`. Edges are sorted by destination then link. A directed edge already includes its link cost. Link rows follow declaration order. Jump, drop, climb and ladder links have kinds `NAV_JUMP`, `NAV_DROP`, `NAV_CLIMB` and `NAV_LADDER`. The engine runs their courses, so they and their edges always carry `NAV_UNAVAILABLE | NAV_BLOCKED` for a guest, and a cell removed by a runtime repair is unavailable too. A flying or swimming profile is flagged `NAV_VOLUME`: its cells are open poses, not floors. A profile too wide for a link gets `NAV_UNAVAILABLE | NAV_BLOCKED` with both endpoint indices set to `NAV_NONE`.

Clearance describes the tested capsule envelope above the step band. Its centre sits `clearance_lift` metres above the floor, and its crown reaches `clearance_height`. The radius includes profile padding. These are guaranteed dimensions for a clear cell, so use a separate cast for an exact ceiling measurement.

With `flags=0`, rows carry `NAV_LIVE`. The same sweeps, diagonal corner checks, door tests and moving platform support tests used by engine navigation set `NAV_BLOCKED`. A nonzero `blocked_by` identifies the obstruction. A blocked link can also have no physical blocker. Use `ignore` to exclude one enabled, solid, matching kinematic capsule or sphere. This requires a specific profile. The actor's dimensions, orientation, mask, layer and terrain settings must agree with that profile.

With `flags=NAV_BAKED`, use `ignore=0` to read static geometry only. Live blocker tests are skipped. The profile's live revision is zero. Changed static inputs fail the read, so declare moving obstacles as kinematic bodies or add them to `navigation.blockers` before baking.

Treat each revision as eight little-endian words representing 32 BLAKE3 bytes. Compare `static_revision` to `navigation.query`'s `meshRevision` and `live_revision` to its `navigationRevision` for the same stage, profile, actor and body snapshot. Static pages can be cached by profile and static revision. Recheck the live revision when combining pages across ticks or phases. A shared live view with `ignore=0` works well for a group. Use the layer and mask to control which obstacles participate.

## Stage moves, then read the solver

Declare both `prePhysics` and `postPhysics` for a guest that drives and observes actors. Attach a declared component to each controlled entity in `components.Extensions[plugin]` or through `plugin.bind`. Only enabled, solid kinematic bodies accept movement. The read grant also allows observation of other solid kinematics. Existing movement policies such as PS `navigate` can be monitored with the read grant alone.

1. In `prePhysics`, submit a page of up to 64 `Move` records. Each 40-byte request includes `version=1`, the entity token, a world-space displacement for this tick, step height and snap distance in metres, slope limit in degrees, slide count and optional `MOVE_CARRY`. Displacement includes the vertical component. Step and snap range from 0 to 2 m, slope from 0 to 89 degrees, and slides from 1 to 8. The Rust constructor `Move::new` supplies the engine defaults. The host returns the staged count and charges one output per request.
2. The engine resolves one owner per actor per fixed 1/60 s step. A second guest, a duplicate row, a scripted target, velocity, enabled-state change, teleport, `moveAndSlide` or held `navigate` for that actor fails the entire tick. A facing rotation alone composes with the guest's translation. A frozen actor stays in place.
3. In `postPhysics`, request up to 64 entity tokens at a time. The host returns the number of 68-byte `Movement` rows in input order. Each row contains the tick, final translation, actual displacement, support key, support normal, flags and a range of 44-byte `Hit` records. Look for `MOVEMENT_READY` before using a result. No request means no new movement report. A frozen actor reports `MOVEMENT_LOCKED`. Other bits report grounded, blocked and stepped motion.

The hit array is shared by the returned page. Read `hits[first_hit..first_hit + hit_count]`. A short array keeps full movement data and sets `MOVEMENT_TRUNCATED` when `total_hits` exceeds the copied count. Pass zero capacity to omit contacts, or allocate 16 hits per actor for every recorded hit. The two output arrays must be disjoint.

The Rust SDK derives each navigation table from the destination type. This example assumes `members` is also granted through `components.read`. The guest can choose its own displacement per actor.

```rust
use psy::*;

fn before_step() {
    let mut cells = [NavCell::default(); 128];
    let n = navigation(key("walk"), 0, 0, 0, &mut cells);
    if n == 0 { return; }
    let mut ids = [0; 64];
    let mut requests = [Move::default(); 64];
    let mut start = 0;
    loop {
        let n = members(key("Walker"), start, &mut ids);
        if n == 0 { break; }
        for i in 0..n {
            requests[i] = Move::new(ids[i], [0.035, -0.01, 0.0]);
        }
        move_batch(&requests[..n]);
        start += n;
    }
}

fn after_step(ids: &[u32]) {
    let mut rows = [Movement::default(); 64];
    let mut hits = [Hit::default(); 1024];
    let n = movement(ids, &mut rows, &mut hits);
    for row in &rows[..n] {
        if row.flags & MOVEMENT_READY == 0 { continue; }
        let start = row.first_hit as usize;
        let contacts = &hits[start..start + row.hit_count as usize];
        // Consume row.displacement and contacts in the guest.
    }
}
```

## Size a stage

The stage accepts 256 guest controller requests per tick across all installed modules. A 256-body stage fits four 64-actor pages or eight 32-actor pages in each direction. Allow at least 256 outputs for the movement hook plus any unrelated writes. A 64-actor report page with the maximum hit data needs 4,352 bytes for rows and 45,056 bytes for contacts. These requests use the physical controller directly. The separate built-in route follower limit still applies to scripted `navigate` goals.

A single guest invocation may read up to 65,536 navigation rows in pages of 128, build eight live views and spend 4,096 live checks. The candidate bound sums each check's potential live blockers up to 2,097,152. A diagonal can cost three checks. A moving bridge can cost up to 193. Use baked pages for bulk topology, then inspect live cells or edges where needed. Cost records expose `navRows`, `navViews`, `navChecks`, `navCandidateBound`, `controllerMoves` and `movementRows`. All imports still charge ordinary host calls, transfer bytes and row visits. A stricter project or manifest limit can be reached first.

## Reproduce the public test

From the engine checkout with a matched CLI and browser player, Rust's wasm32 target, the browser harness and a fresh output directory, run the following commands.

```sh
python3 -B tests/extensions_header.py
python3 -B tests/controllers.py target/controllers --browser
```

The [CLI fixture](../tests/controllers.py) retrieves the public SDK, compiles a [standalone guest](../tests/fixtures/controllers.rs), installs it in a blank project and exports a sealed build. The [browser comparison](../tests/controllers.mjs) loads the exported player and checks both the committed game digest and the guest's published bytes. No external service is used.

On release pair 175 the [native receipt](evidence/controllers/native-175.json) and [Chromium receipt](evidence/controllers/browser-175.json) identify sealed build `2656614f35f7b123b610`. The fixture moved 256 kinematic bodies in alternating 32- and 64-member pages. It checked two profiles, two 128-cell live pages, 1,840 directed edges and a moving door. The wider profile could not use that aperture. The guest's static and live revisions matched the public navigation query. The first actor's reported displacement, grounded state, support and hits matched Psychoscript through collision and release. The native test exercised 39 refusals including two plugins attempting a combined 257 moves and a competing scripted route. Chromium matched 16 native digest checks and 13 guest packets, including restoration and rewind.

Each native `packets` row is the test guest's 44-word summary. Words 0–11 capture the tick, movement, support and page counters. Words 12–23 describe the graph, door and page width. Words 24–31 and 32–39 contain the static and live revisions. Words 40–43 count diagonals, directed link edges, first-actor hits and the result flags with a zero-length hit buffer. The guest also checks every edge, cell and movement record before publishing the summary.

An [independent observer](evidence/controllers/observer-175.json) with only `controller.read` and its own component write grant watched a script-controlled actor in a second project. After the actor moved, the next idle tick returned zero hits and no ready flag. Freezing the actor at the same boundary returned `MOVEMENT_LOCKED`. Resuming the fork matched the control run.

This fixture verifies the guest interface and solver behavior. It does not measure rendering throughput or implement group path planning.
