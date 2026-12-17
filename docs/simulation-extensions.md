# Portable simulation extensions

A `simulation-v2` plugin supplies its own simulation algorithm in a core WebAssembly module. The host provides typed entity data, staged physics state, terrain and atmosphere sampling, bounded queries, force submission and binary output channels. Headless Rust and the exported browser player execute the same guest bytes in Wasmi. A project can also install a component schema or a [GPU graph](extension-gpu.md) without any CPU guest. The [integer-v1 interface](plugins.md) remains available in the same project.

Use [provider slots](providers.md) to replace an existing query, render pass or field through the same public interface. The engine retains the corresponding default for use after removal.

Attach guests to existing games through [controller subjects](passive-plugins.md). Limit a package mix with [per-project hook and method budgets](plugin-budgets.md).

Use [walk surfaces and physical controllers](controller-extensions.md) for paged reads of the current level's baked and live navigation graph, batched kinematic movement and post-step hit reports.

Read [animated joints and sockets](animation-bindings.md) through `animation.read` with `psy_v2.bone` or `psy_v2.joint_read`. Grant `animation.write` and declare the `animation` hook to submit weighted local poses with `psy_v2.joint_write`. Bind the cooked rig with `plugin.animation.bind` and inspect stable keys with `plugin.animation.inspect`.

Use [point emitters](plugin-lights.md) to supply fixed-tick world lights from a simulation channel. The engine resolves source budgets, interpolation, world tiles and physical light transport.

## Reproduce the full example

Start in the engine directory with the developer environment on PATH. Rust needs the `wasm32-unknown-unknown` target.

```sh
cargo build -p engine --bin engine
cargo build -p world --features compiler --example trace
python3 -B tests/extensions.py
```

For browser verification use a portable player built from the same revision. The fixture exports an isolated blank project through public tools, compares every native and Wasm state, restores and seeks in the sealed player, then runs the actual exported game in Chromium.

```sh
EXTENSIONS_PROOF=target/extensions-proof python3 -B tests/extensions.py \
  --engine target/release/engine --client target/client --browser
```

The fixture downloads nothing. It retrieves source bindings through `plugin.inspect`, compiles [an ordinary Rust guest](../tests/fixtures/extensions.rs) and supplies the resulting bytes to `plugin.install`. The [world script](../tests/fixtures/extensions.psy) and [entity behavior](../tests/fixtures/extensions_watch.psy) exercise both immediate and queued calls. See [the public authoring and verification code](../tests/extensions.py) for the complete manifest, setup and refusal checks.

Two dynamic chassis each have four local lift probes. The guest rotates and offsets the probes, samples atmosphere and terrain, casts against a raised mesh, computes point velocities from angular motion and applies damped world-space forces. A second guest pass constrains the distance between chassis through opposing impulses. Their shared render channel contains position and tick followed by velocity and gain for each chassis. The host knows none of these field names or formulas.


## Author a small module

Use the CLI or MCP `plugin.inspect` operation in a project session. Choose `sdk: "rust"` to get `host.simulation.files` containing `mod.rs` and `types.rs`. Save both in a directory named `sdk` beside your guest. `sdk: "c"` returns `psy_v2.h` for C11 or C++11. `sdk: "typescript"` returns `extensions.d.ts` with literal method and component names for the selected revision. Load that file together with the `sdk.types` declarations. Pass optional `id` to restrict discovery to one installed plugin.

This guest accumulates a count and publishes it on every successful post-physics tick.

```rust
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

static mut COUNT: u32 = 0;

#[unsafe(no_mangle)]
pub extern "C" fn state_ptr() -> usize { (&raw mut COUNT) as usize }

#[unsafe(no_mangle)]
pub extern "C" fn step(token: u32) -> i32 {
    if token != psy::POST_PHYSICS { return 1 }
    let next = unsafe { COUNT }.wrapping_add(1);
    unsafe { COUNT = next }
    psy::publish(psy::key("counter"), &[next]);
    0
}
```

```sh
rustc --target wasm32-unknown-unknown --edition 2024 --crate-type=cdylib \
  -C panic=abort -C opt-level=s -C link-arg=-zstack-size=65536 -C strip=symbols \
  guest.rs -o guest.wasm
```

Call `plugin.install` with `id: "meter"`, the project `base` revision, a unique `requestKey`, `grants: ["channel.write"]`, `wasm` containing standard base64 `guest.wasm` and this `manifest`. Use `dryRun: true` to check the proposal first.

```json
{
  "version":"1.0.0",
  "abi":2,
  "profile":"simulation-v2",
  "targets":["headless","web"],
  "imports":["psy_v2.publish"],
  "capabilities":["channel.write"],
  "limits":{"fuel":50000,"memoryPages":4,"hostCalls":16,"outputs":4},
  "simulation":{
    "systems":["postPhysics"],
    "stateBytes":4,
    "channels":{"counter":{"maxBytes":4}}
  }
}
```

Probe it with `plugin.run` and `{ "id": "meter", "case": { "ticks": 5 } }`. The result at `report.channels.counter.preview` is `[5,0,0,0]`. Guest code can also be supplied as `wat` for compilation at authoring time. Omit both code fields only for a schema-only or GPU-only plugin with no hooks or methods. Legacy `plugin.install` accepts a previous `expected` digest for replacement. Package-managed IDs must be changed through the package commands.

A probe accepts `ticks` from 1 to 600, a `seed`, gravity, terrain, environment and up to 256 entities. Each row takes `id`, optional `at`, `rotation`, `scale`, `body` and `components` belonging directly to the guest under test. Supply up to 128 calls as `{tick,method,args}`. Probe ticks start at 1. Calls on a tick run in declaration order before the hooks. Inspect `report.methods`, `entities`, `hooks`, `hookPeaks`, `stateDigest` and `channels`. The `hooks` detail trace records the first four ticks and the final tick only. The separate `hookPeaks` object covers **every tick**. Each of `prePhysics`, `animation` and `postPhysics` reports `fuel`, the earliest `tick` at that maximum, its complete `cost`, invocation count `samples` and `totalFuel`. The `providers` row aggregates usage per tick with at least one query. Absent stages are null. Method calls keep their individual costs in `methods`. Other counters in `cost` describe the peak-fuel invocation and may peak at a different time. The probe runs the real solver with an isolated stage and a 128 million fuel ceiling. It has no gameplay script, GPU or other plugins.

**Fuel and elapsed time measure different things.** Use `hookPeaks` to size a deterministic allowance for the shipped Wasm and the pinned host. A block can be billed in full even when a conditional branch skips its arithmetic. Equivalent code compiled as a structured `if` can be billed differently from a `block` with an early `br_if`. Toolchain or optimization changes can therefore change a peak while leaving every gameplay digest intact. For speed comparisons, collect separate `run.profile` and player timings under matched workloads, including inactive and fully active ticks. Check replay digests and reservations again after changing either code or compiler.

## Compose fields and methods

These keys belong inside `manifest.simulation` alongside `systems` and `channels`. The declarations correspond to fields and methods of a guest that implements the listed operations.

```json
{
  "components":{
    "Mount":{"fields":{
      "rest":{"type":"f32","min":0.25,"max":3,"default":0.85},
      "loads":{"type":"f32","count":4,"min":0,"max":640}
    }},
    "Link":{"fields":{
      "peer":{"type":"entity"},
      "length":{"type":"f32","min":0.5,"max":6}
    }}
  },
  "methods":{
    "sample":{"mode":"query","params":{"point":{"type":"vec3"}},"results":{"height":{"type":"f32"}}},
    "tune":{"mode":"command","params":{"gain":{"type":"f32","min":0.2,"max":3}},"results":{"accepted":{"type":"f32"}}}
  }
}
```

Attach data to root entities. Every plugin ID owns its namespace. Multiple components and multiple plugins may inhabit one entity, with or without a `Driver` or `Body`. For instance a `scene.patch` operation on an existing root could be

```json
{
  "op":"component.set",
  "entity":"west",
  "component":"Extensions",
  "value":{"springs":{"Mount":{"rest":0.9},"Link":{"peer":"east","length":2.4}}}
}
```

Values are checked both when authored and when written. A `count` declares a fixed array, including when the count is one. Types are `i32`, `u32`, `f32`, `bool`, `entity`, `vec2`, `vec3`, `vec4` and unit `quat` in XYZW order. Vectors use consecutive f32 words. Booleans use 0 or 1. `entity` is a resolvable active-stage string ID or null, passed as its key or zero across the ABI. It names a physical slot, independent of SDK handle generations. Defaults are zero, false, null or identity rotation, applied elementwise unless `default` is explicit. A bound that excludes the fallback makes the field required. `min` and `max` apply to each numeric coordinate on the wire.

Enable `play.sdk.version: 1`. Use `f.extension(id)` in the world step or `c.extension(id)` in a behavior that lists the ID in its `plugins` set. The host checks this grant for every immediate and queued call.

```js
return {step(f) {
  const e = f.extension("springs")
  const ids = e.members("Mount")
  const mount = e.read("west", "Mount")
  const reading = e.methods.sample({point:[0,1,0]})
  if (f.tick === 1) {
    e.write("west", "Mount", {rest:0.95})
    e.methods.tune("adjusted", {gain:1.25})
  }
  if (f.results.adjusted) f.state.gain = f.results.adjusted.accepted
  f.state.count = ids.length
  f.state.height = reading.height
  f.state.rest = mount.rest
}}
```

- `members(component)` returns matching string IDs in deterministic order. `read(target, component)` returns a detached object or null. Both reads and writes accept IDs or live SDK handles. A behavior may patch its owner and explicitly controlled actors. Two direct patches to the same field in one tick conflict. Bindings are authored on physical slots and remain there when pooled actors retire. Check body flags and SDK handles when reusing pooled objects.
- `methods.name(args)` or `query(name,args)` invokes a read-only query immediately against the input snapshot. Transient guest writes to private scratch disappear. Attempts to change components, publish channels or submit physics actions from queries abort the tick.
- `methods.name(key,args)` for a command, or `request(key,name,args)` for either mode, queues an invocation during command validation. Its result is private to the calling world or binding in the next tick. Commands can change guest state, attached component fields and channels. Actuation belongs to the physics hooks. A plugin grant delegates its declared methods, including command effects on other members of that plugin.
- `play.inspect.extensions[id]` reports private state size and digest, record and entity counts, and channel metadata. `play.actors` rows include normalized `extensions[id][component]` when attached. Generated TypeScript overloads describe the selected revision. The runtime validates exact array lengths, bounds and required defaults.


## Execution and replay

1. Psychoscript reads the committed input snapshot. The SDK validates queued patches and method requests in command order.
2. The simulation stages actor changes, then calls `prePhysics` on enabled systems in sorted plugin ID order. Each guest observes the same incoming body poses and velocities. A guest sees its own staged component and channel writes during its call. The host submits the combined action list in module and submission order.
3. The engine integrates one fixed 1/60 s step. When animation hooks are present, locomotion finishes first. `animation` systems submit exclusive controls per placed joint and stage. The built-in animation evaluator applies these controls before and after IK.
4. The engine publishes new poses and contacts to `postPhysics`. All systems again read the same body snapshot. Post hooks may apply impulses, including equal and opposite impulses for user-defined constraints. Post hooks cannot directly overwrite poses.
5. A failed method, unauthorized action, trap, exhausted budget or nonzero status discards the staged tick. A successful step commits game state, components, guest memory and channel bytes together. Freezing physics skips the pre and post physics hooks. Freezing animation holds committed controls and skips the animation hook. Locked actors receive no submitted actions.

Export private `memory`, `step(token:i32)->i32` and, when `stateBytes` is positive, `state_ptr()->i32`. State pointer evaluation is metered and cannot use imports. `step` returns zero on success. Each invocation starts with a fresh private store. The first invocation sees the module initializer. Later calls copy back exactly the declared state area from the last successful mutating invocation. Globals and memory outside this region are scratch. Store offsets, counters and numeric values inside the persistent region. Pointers into transient heap storage become meaningless on the next call.

A save or seek reconstructs guest state and channels with the same pinned code. A change to guest code, grants, simulation schema or initial component rows requires restarting the run. During a level transition, `carry.entities` preserves normalized rows for the named shared actors. Private bytes and the last channel packets transfer only for IDs explicitly listed in `carry.extensions`, for example `{entities:["west","east"],extensions:["springs"]}`. A carried typed entity reference must resolve in the destination. The engine cannot rebase opaque bytes. Store local vectors in the guest and read fresh world transforms after an origin shift.


## Wire format for other languages

The [shared record source](../sdk/simulation/types.rs) and [C header](../sdk/simulation/psy_v2.h) specify exact field order, lengths and flags. The [Rust wrappers](../sdk/simulation/mod.rs) use typed slices and accept fixed arrays without padding. Every WebAssembly import belongs to `psy_v2` and takes five i32 arguments, returning one i32. Zero unused arguments. Pointers are guest byte offsets. Records use little-endian, four-byte words. Functions return counts unless specified. Malformed requests trap. Native declarations use `uintptr_t` for the five positions and a `psy_v2_` symbol prefix so a separate trusted adapter can use the same record definitions.

`step` tokens 1, 2 and 3 select `prePhysics`, `postPhysics` and `animation` respectively. The runtime order is 1, 3, 2. Method, field, channel, component and entity keys are unsigned FNV-1a over exact UTF-8 bytes, seeded with 2166136261 and multiplied by 16777619 after each XOR, wrapping to 32 bits. The checked namespaces reject collisions and reserved keys. Zero denotes no entity or an unfiltered enumeration where applicable. The terrain key is `key("@terrain")`. Spelling is case-sensitive.

The `plugin.inspect` report contains the machine-readable import and capability table. Declare exactly the functions used by the final linked binary. Explicit grants must match required capabilities, including GPU grants. A guest cannot import WASI, clocks, randomness or callbacks into arbitrary script code.

| Import and arguments | Capability | Result |
| --- | --- | --- |
| `frame(out)` | `time.tick` | One Frame with tick, dt and gravity |
| `seed()` | `world.seed` | World seed bits |
| `sound_cursor(instance,out)` | `audio.read` | One 48-byte [source sample cursor](sound-cursors.md) for the current tick, or zero for an unknown instance |
| `members(component,out,capacity,start)` | `components.read` | Matching key page, or all bindings for component zero |
| `get(entity,component,field,out,words)` | `components.read` | Exact declared word count or zero for an absent binding |
| `get_range(entity,component,field,out,packed)` | `components.read` | Copy a window of a declared array. One on success, zero if the binding is absent |
| `get_batch(requests,count)` | `components.read` | Gather complete fields and typed array windows. Returns a 32-bit presence mask |
| `set(entity,component,field,in,words)` | `components.write` | Validated words written to an existing binding |
| `set_prefix(entity,component,field,in,packed)` | `components.write` | Replace an array with whole elements followed by zero words. Returns one, including for an empty prefix |
| `config(out,capacity)` | `config.read` | Read the [bound CPU input](plugin-reload.md#guest-contract) or request its byte length with zero capacity |
| `previous_config(out,capacity)` | `config.read` | Old CPU product during the declared `onInputChange` command, zero otherwise |
| `param(field,out,words)` | `method.read` | Exact declared argument words |
| `result(field,in,words)` | `method.write` | Set a declared result once, with exact word count |
| `pose(entity,out)` | `transform.read` | One actor Pose or zero |
| `bone(entity,part,asset,node,inout)` | `animation.read` | Two solved world matrices and status |
| `joint_read(entity,part,asset,node,inout)` | `animation.read` | [Base, core or solved](animation-bindings.md) world and local poses, clocks and ownership |
| `joint_write(entity,part,asset,node,in)` | `animation.write` | One weighted local control on a bound actor in the animation hook |
| `body(entity,out)` | `body.read` | One Body or zero |
| `mass(entity,out)` | `body.read` | Current [mass properties](mass-properties.md) or zero |
| `set_mass(entity,in)` | `body.mass` | Atomic prePhysics replacement, aligned axes |
| `mass_frame(entity,out)` | `body.read` | [48-byte mass frame](mass-frames.md) with principal moments and local basis |
| `set_mass_frame(entity,in)` | `body.mass` | Atomic prePhysics replacement with an independent principal basis. Shares the legacy one-writer limit |
| `navigation(query,out,capacity,start)` | `navigation.read` | Up to 128 profile, cell, directed edge or link rows. Capacity zero returns the table length |
| `move(requests,count)` | `controller.write` | Up to 64 `Move` records in prePhysics, one request per bound solid kinematic body, 256 per stage |
| `movement(keys,out,count,hits,hitCapacity)` | `controller.read` | One `Movement` per key in postPhysics, up to 64 rows and 1,024 `Hit` records |
| `bodies(out,capacity,start,layerMask)` | `body.scan` | Body keys whose layer intersects the mask |
| `mesh(entity,kind,out,capacity,start)` | `body.mesh` | Triples of local vertex f32 values for 0, triangle u32 indices for 1 |
| `contacts(entityOrZero,out,capacity,start)` | `contacts.read` | Contact page from the latest completed integration |
| `apply(entity,action,in)` | `body.actuate` | One staged action on a bound, enabled dynamic body |
| `surface(inXZ,out,count)` | `terrain.sample` | Batched terrain heights, ground flags and normals |
| `weather(inXYZ,out,count)` | `weather.sample` | Batched climate and local atmosphere densities and drift |
| `cast(in,out,capacity)` | `scene.query` | Ray, shape sweep or overlap hits, up to 128 |
| `publish(channel,in,length)` | `channel.write` | Replace a declared packet with exactly this many bytes |
| `channel(channel,out,capacity)` | `channel.read` | Read the last packet, or its byte count when capacity is zero |

Coordinates use metres, Y up. Poses contain world translations and XYZW rotations. Body dimensions are sphere radius, capsule radius and half-height, or box half-extents. Mesh (`MESH = 4`), [filled convex](convex.md) (`CONVEX = 5`) and [compound](compound.md) (`COMPOUND = 6`) geometry use the body's local frame. All three expose ordered vertex and triangle data through `mesh`. A compound also reports its part count in `dimensions[0]`. Use `mesh` kind 2 to read part ranges in the combined arrays. Read body flags for enabled, sensor, sleeping, grounded and continuous detection. `Body.inertia` and `mass` report the tensor diagonal in local body axes. Use `mass_frame` for principal values and the principal-to-body rotation. Read the body's mass, gravity multiplier, linear and angular velocity to build local force models.

A cast uses a displacement vector including distance. Supply a nonzero layer and mask, a unit quaternion for shape queries, the appropriate shape dimensions and optional terrain and sensor flags. To sweep or overlap a bound convex or compound body at a proposed pose, set `Query.shape` to `CONVEX` or `COMPOUND` and `Query.ignore` to the body key. Its validated local shape supplies the geometry. Lift measurements over mesh architecture should combine landscape samples with body casts. The terrain sampler alone ignores raised collision geometry. Weather returns the current scalar wind, precipitation, wetness, snow cover, sun and density-weighted local volume velocity.

Use `FORCE`, `FORCE_AT`, `TORQUE`, `IMPULSE`, `IMPULSE_AT` and `ANGULAR_IMPULSE` with the supplied `Action` record. Vectors and points are world-space. Units are N, N m, N s and N m s respectively. Submit forces only before integration. Off-centre force and impulse application computes angular response using the body's inertia. Bodies need an attachment belonging to the actuating plugin. Merely scanning a body does not confer authority.

The channel writer owns packet layout. Multiple writes in one tick leave the last packet. An unwritten packet survives until replaced, explicitly cleared with zero bytes or reset. The GPU graph can bind the bytes on render frames. Agent inspection reports `tick` of publication, `used` bytes and BLAKE3 `revision`. The host reads the packet through `Run::extension_channel` and its originating tick through `Run::extension_publication_tick`. Render scheduling and GPU results never feed the deterministic guest.

### Read part of a component array

Check that `plugin.inspect` advertises `psy_v2.get_range` before installing a guest that imports it. Sealed SDK 206 and earlier only expose full-field `get`. A package using the new import still requests only `components.read`. A read sees the same staged values as `get`. Writes still replace complete validated fields.

```rust
// Read up to 18 live positions from a 336-element vec3 array.
let mut points = [[0f32; 3]; 18];
let rows = &mut points[..active.min(18)];
if psy::get_range(actor, psy::key("Trail"), psy::key("points"),
                  psy::RANGE_VEC3, 0, rows) {
    // Only these rows are initialized from the guest's component.
}
```

The wire argument is `(kind << 24) | (start << 12) | count`. Both start and count use **elements**. For C use `psy_range` from `psy_v2.h`. The kind must match the schema exactly. In order from 1 through 9 the tags are `RANGE_F32`, `RANGE_I32`, `RANGE_U32`, `RANGE_BOOL`, `RANGE_VEC2`, `RANGE_VEC3`, `RANGE_VEC4`, `RANGE_QUAT` and `RANGE_ENTITY`. C names start with `PSY_`. Use one word for booleans and entity keys. The Rust helper checks the destination element width.

An empty range at or before the end checks presence without touching the pointer. An absent component on a known entity returns zero and leaves the destination untouched. A scalar field, a type mismatch, an out-of-bounds range or invalid nonempty destination aborts the invocation. The host encodes only the requested cells. Reading 18 vec3 rows costs one host call and 216 bytes of transfer in place of 4,032 bytes for all 336 rows. The same memory and fuel limits apply.

### Write active rows and clear the tail

Use this when only a prefix of a fixed-size component array carries data this tick. Check for `psy_v2.set_prefix` in `plugin.inspect` before adding that import to a guest. Earlier SDKs support full `set`. Both operations require `components.write` and own one complete, bound field. This operation always discards the old tail.

```rust
let active = [[1.5_f32, 0., -2.], [3., 0., 4.]];
psy::set_prefix(actor, psy::key("Trail"), psy::key("points"),
                psy::RANGE_VEC3, &active);
// Clear the complete array without sending any data.
psy::set_prefix::<[f32; 3]>(actor, psy::key("Trail"), psy::key("points"),
                            psy::RANGE_VEC3, &[]);
```

For C or C++, use `psy_set_prefix(actor,component,field,PSY_RANGE_VEC3,points,count)`. The wire selection is `psy_range(kind, 0, count)`, with the same element tags and dimensions as `get_range`. The start must be zero. An empty prefix ignores the pointer. A nonempty prefix requires all selected words to be readable. On success, subsequent reads in this invocation see the complete replacement. A later failure rolls it back with the other staged writes.

A zero tail means numeric zero, all-zero vectors, false for booleans and null for entity references, independent of authored defaults. A partial write fails for unit quaternions and for bounds excluding zero. A full prefix must satisfy the normal field checks. Scalars, invalid shapes, absent bindings and writes from queries are rejected.

Each call counts as one host call and one output. `transferBytes` includes the copied prefix. `zeroFillBytes`, present when positive, counts synthesized wire bytes separately. Both have independent 4 MiB caps per invocation. For a 336-row vec3 array with 18 active rows the transfer is 216 bytes and the zero fill is 3,816 bytes. The host still validates, materializes and stores a complete array. Profile CPU cost separately.

### Read multiple fields in one call

Check for `psy_v2.get_batch` via `plugin.inspect` and declare that import with `components.read`. A mixed batch can include different actors, component types and fixed-size fields. The output mask has bit `i` set when zero-based request `i` found a binding. A missing binding on a known entity leaves that destination unchanged. Requesting an unknown entity, component or field aborts the invocation. The same rules apply to passive reads and reads after a staged write.

```rust
let trail = psy::key("Trail");
let mut age = 0u32;
let mut points = [[0.0f32; 3]; 8];
let mut bias = 1.0f32;
let mask = psy::get_batch(&[
    psy::Read::field(actor, trail, psy::key("age"), &mut age),
    psy::Read::range(actor, trail, psy::key("points"), psy::RANGE_VEC3, 2, &mut points),
    psy::Read::field(other, trail, psy::key("bias"), &mut bias),
]);
if mask & 3 == 3 {
    // Both required fields on actor were present. Missing bias keeps the default.
}
```

C callers use `PsyRead` and `psy_get_batch(rows, count)`. The raw ABI takes `(address, count, 0, 0, 0)`. Each consecutive 24-byte record has six little-endian u32 words in order, `entity, component, field, out, words, selection`. Use selection zero for full reads and `psy_range` for complete array elements. The exact output length is in **words**. Two vec3 elements occupy six words. A typed empty selection checks presence without touching its destination.

Up to 32 rows of 1,024 words each are allowed. Empty batches return zero. The host validates the entire batch before copying any output, including each absent binding's nonempty output span. Output spans must be mutually disjoint and clear of the request table. One call charges one import, one visit and 24 transfer bytes per descriptor, plus four bytes per copied word. The usual 4 MiB transfer cap applies across all calls. For one field, `get` or `get_range` avoids the descriptor cost.

## Limits and verification

| Scope | Enforced limit |
| --- | --- |
| Project | 16 plugins, 4 MiB of encoded module data, 4 MiB combined declared channel and state capacity |
| Plugin | 512 KiB module, 64 private 64 KiB memory pages, 512 KiB persistent state, one private funcref table of at most 512 elements |
| Schemas | 64 component types, 64 methods, 32 channels per plugin, 1 MiB per channel |
| Simulation data | 4,096 records and 2 MiB of field words per active stage, 64 fields and 4,096 words per record, 1,024 words per field |
| Invocation | 4 million fuel, 16,384 imports, 4,096 outputs, 4 MiB checked transfer, 16,384 atmosphere and terrain samples, 128 casts |
| Tick | 16 million fuel reserved for system hooks and a separate 16 million for up to 64 method calls. SDK calls also use the shared scene request and transfer budgets |

Keep arithmetic finite and avoid algorithms that depend on the bit payload of a NaN. Component fields and physics actions reject non-finite values. Opaque memory and channel bytes have no host-defined numeric interpretation. For counters, fixed arrays and simulation grids, initialize every byte and use deterministic iteration order. The host validates guest addresses and lengths and forbids start functions. The stack ceiling is 64 KiB with a 128-call recursion limit.

### Budgets for individual calls

An extension can reserve less than `limits.fuel` for a method or hook. The VM enforces the same limit starting with guest initialization, including `state_ptr`. Set a positive integer no greater than the package limit. Leave the field out to inherit that limit. The following `simulation` fragment gives a cheap query, a larger command and different allowances for the two hooks.

```json
{
  "systems":["prePhysics","postPhysics"],
  "systemFuel":{"prePhysics":280000,"postPhysics":40000},
  "methods":{
    "readout":{"mode":"query","fuel":12000},
    "configure":{"mode":"command","fuel":85000}
  }
}
```

The system total includes each declared hook once. A `systemFuel` key without a matching hook fails validation. Script reservations include each method call, including repeated calls, with a separate ceiling of 64 calls. Use `plugin.test` to compare `cost.fuel` and `cost.fuelLimit` for each method, or the same fields under `hooks[t].prePhysics`, `hooks[t].animation` and `hooks[t].postPhysics`. A provider checks remaining capacity against the selected method limit and charges consumed fuel in its separate query budget. Exhaustion aborts the transaction. The memory, transfer, host-call and output bounds still apply.

`cargo test -p world --features compiler --lib plugins` exercises phase order, read isolation, stale and malformed module rejection, effect authority, budget exhaustion, failed post-hook rollback, level transfer and replay. `python3 -B tests/extensions_header.py` checks the generated C layouts for drift. The full public fixture measured matching byte-for-byte ledgers across 181 states, exact seek and restore, rejection of changed grants, module digest and fuel limits in the sealed player, and 64 live output bytes from the two moving chassis. With the example's 2.2 m target their final distance error was below 0.001 m. This verifies the example and its exercised paths. It does not guarantee cross-platform determinism for arbitrary guest arithmetic.
