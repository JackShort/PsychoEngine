# GPU extensions for PsychoEngine

A portable simulation-v2 plugin may ship an ABI 1 GPU graph. A GPU-only plugin needs no CPU guest. The graph is a list of named WebGPU passes with explicit resources and permissions. The core owns the device, submission, scheduling, camera, temporal resolve and final display. The project revision pins the manifest, WGSL, grants and guest bytecode. The `digest` returned by `plugin.inspect` hashes the guest bytecode alone. Compare revisions or package locks when checking a GPU-only graph. No renderer source changes or JavaScript hooks are needed.

## Build the example

From the engine directory, use a new output folder on each run.

```sh
python3 scripts/author.py tests/fixtures/extension-grid.psy --out target/grid-example --browser
python3 tests/extension-grid.py target/grid-test
```

The first command assembles and exports a blank project. The second repeats authoring, inspects real GPU storage, draws on Standard and Compact and connects to a playing instance. Use the [Psychoscript author](../tests/fixtures/extension-grid.psy), [complete declaration and shaders](../tests/fixtures/extension-grid.data.json) and [WebGPU test](../tests/extension-grid.mjs) as executable examples. It is a diagnostic grid with 256 moving pieces, suitable for testing visibility, coverage and clock changes.

```js
const edit = await call("plugin.install", {
  id:"resonance", base:ctx.revision, requestKey:ctx.task+"/install",
  manifest:ctx.input.manifest, grants:ctx.input.approved
})
const plan = await call("plugin.inspect", {id:"resonance",revision:edit.revision})
return plan.plugins[0].gpu
```

Use a scripted project with `game.play`. Supply explicit grants independently of the manifest. For a mixed guest, add `wasm` as standard base64 or `wat` as source. A package can supply `gpu.shaderFiles` keyed by alias or a `sourceFile` on an individual pass. Installation resolves declared files to exact shader text. A stale base or rejected graph leaves the prior project revision available.
## Manifest

This complete minimum GPU-only declaration increments a private counter by the number of newly observed fixed ticks. It draws nothing. Read the counter from a live attachment to examine the effect.

```json
{
  "abi":2,"version":"1.0.0","profile":"simulation-v2",
  "targets":["headless","web"],"imports":[],
  "capabilities":["gpu.frame","gpu.storage","gpu.compute"],
  "limits":{"fuel":0,"memoryPages":0,"hostCalls":0,"outputs":0},
  "gpu":{
    "abi":1,
    "budget":{"bytes":404,"invocations":1,"vertices":0},
    "resources":{"elapsed":{"kind":"buffer","format":"u32","bytes":4}},
    "passes":[{
      "id":"advance","stage":"update","groups":[1,1,1],"workgroup":[1,1,1],
      "bindings":[{"resource":"elapsed","name":"count","access":"readWrite"}],
      "source":"@compute @workgroup_size(1) fn cs_main(){count[0]+=oe.ids.y;}"
    }]
  }
}
```

The linked shader prelude declares the uniform, all bindings, helper functions and `const oe_params:vec4u`. Each pass can set `params:[a,b,c,d]`, defaulting to zeros. Supply one inline `source` or `shader` name referring to a string in `gpu.shaders`. Reuse a source with different bindings and parameters for a sequence of kernel dispatches. Resource IDs, pass IDs, shader aliases and local binding names start with an ASCII letter followed by letters, digits or underscores. Limit each to 64 characters. WGSL keywords remain reserved.

### Grants

| Permission | Access |
|---|---|
| `gpu.frame` | Required by every graph. Camera matrices, lighting, weather, time and profile flags |
| `gpu.storage` | The plugin's declared allocations |
| `gpu.compute` | Dispatch a compute kernel |
| `gpu.render` | Record geometry or screen passes |
| `gpu.scene` | Sample color, depth, sky, opaque world normals, object IDs or [scene lighting](#read-scene-lighting) |
| `gpu.materials` | Sample named cooked PBR layers |
| `gpu.terrain` | Read-only terrain samples. Moving windows also need `gpu.channels` |
| `gpu.channels` | Simulation channel uploads. A writing guest also requests `channel.write` |
| `gpu.particles` | Allocate particle records and run a particle stage |

### Vertex deformation

Use [vertex streams](deformation.md) with the `gpu.deform` grant for existing imported geometry. The renderer orders producers before shadows, retains the previous presentation and preserves the surface's material and object ID. A graph with a declared deformation may use only initial data or a simulation channel and an empty pass list.

### Storage

All sizes and alignments are in bytes. Storage uses little-endian 32-bit words including IEEE-754 binary32 for `f32`. Bindings name a `resource`, WGSL `name` and optional `access`. Default access is `read`. Bind a given resource once per pass. Group zero has the frame at slot 0 and pass bindings in list order from slot 1.

| Resource JSON | Generated declaration and rules |
|---|---|
| `{"kind":"buffer","bytes":4096,"format":"vec4f"}` | Storage `array<vec4f>`. Choose `f32`, `u32`, `i32`, `vec2f`, `vec2u`, `vec4f`, `vec4u` or `atomic`. Sizes must fit whole elements. Atomics are `atomic<u32>` and always `readWrite`. Other buffers accept `read` or `readWrite`. Optional `data` is standard base64 initial bytes, word aligned and within the allocation. |
| `{"kind":"buffer","bytes":256,"format":"vec4f","channel":"hull"}` | Read-only. Declare `simulation.channels.hull.maxBytes` at or below capacity. The CPU guest writes with `psy_v2.publish`. On a newly observed tick the renderer copies committed bytes and clears stale trailing bytes. No initial `data` or atomics. An empty channel reads as zeros. |
| `{"kind":"terrain","origin":[-64,-64],"spacingMm":500,"extent":[256,256]}` | Read-only `array<f32>` containing elevation in metres at world X,Z. Index `z * width + x`. Integer origin in metres, spacing in millimetres. Created for the loaded level, 2 to 1024 samples per axis. |
| `{"kind":"texture","format":"rgba16float","extent":[128,128]}` | `texture_2d<f32>` for `read` or a write-only storage texture for `write`. Choose `rgba16float`, `rgba8unorm` or `r32float`. Use `textureLoad` for unfilterable `r32float`. Supply different resources for simultaneous input and output, then swap bindings for the next pass. Dimensions 1 to 4096. |
| `{"kind":"particles","capacity":2048}` | Storage `array<OEParticle>`. Each particle is four consecutive `vec4f` members named `positionAge`, `velocityLife`, `color` and `data`. The plugin defines their meaning. Use 1 to 262144 records. One writable particle buffer is required for a particle stage. |

#### Missing ground

Add `"missingElevationMm":-10000000` to a terrain resource when the algorithm needs a distinct value for empty space. The optional signed 32-bit integer represents millimetres. The example fills a level with `form:"void"` with −10,000 metres. For a flat surface at sea level, zero remains a valid height. Choose a value outside the range your level can use. There is no extra buffer, grant, shader binding or automatic interpretation of the value.

This follows the `ground` flag on the simulation surface query. Currently the flag applies to the entire height field. Other meshes and water bodies do not create a terrain surface. Omitting the option keeps the original numeric height samples, including the authored elevation on a void level. [The verification fixture](../tests/terrain_gpu.py) reads a legacy and an opted-in grid side by side from a live game.

#### Moving terrain windows

A plugin can move a read-only height grid across a larger landscape by publishing two cell indices on its own simulation channel. Use `gpu.storage`, `gpu.terrain` and `gpu.channels` in addition to the usual frame and pass grants. The publishing simulation also needs `channel.write`. Declare at least 620 bytes for `simulation.channels.sea.maxBytes` in this example.

```json
{
  "kind": "terrain",
  "origin": [-64, -64],
  "spacingMm": 500,
  "extent": [256, 256],
  "missingElevationMm": -10000000,
  "originChannel": {"id": "sea", "offsetBytes": 612, "format": "f32"}
}
```

The pair is little-endian X then Z. The default `offsetBytes` is zero and must be word aligned. `format` defaults to `"i32"`. With `"f32"` both words must encode finite whole numbers. The coordinates are absolute offsets from the declared base in **cells**. Values [2, −1] move this window to [−63, −64.5] metres. A tick without a publication retains the last committed pair. Before the first publication and after an empty publication the offsets are zero. A short nonempty payload, fractional or nonfinite number, offset outside ±8,388,608 cells or shifted origin outside ±1,000,000 metres on either axis aborts the entire simulation tick, including in headless execution.

Bind a normal channel buffer separately if the shader needs the same offsets. For a row-major index `z * width + x` reconstruct the world position as `baseMetres + vec2f(offsetCells + vec2i(x,z)) * (f32(spacingMm) * 0.001)`. Add the integers before converting to float. This preserves sample positions across overlapping windows and after seeks. Use a spacing appropriate for f32 precision near your world coordinates.

Moving grids share a limit of 65,536 cells per plugin and 262,144 per project. Each cell costs four GPU bytes in its declared buffer and four bytes of host cache. A new allocation samples every cell. On an offset change the host moves overlapping values, samples only exposed strips and writes one full row-major buffer before the plugin runs. Unchanged offsets need no terrain sampling or terrain upload. A rewind can recreate the buffer. Fixed-tick film checkpoint restoration rebuilds these read-only inputs from committed channels. The plugin owns how its writable history follows the change, for example by reprojection or clearing invalid edges.

Inspect `extensions.packages[].terrainWindows` in the renderer report for resource, channel, `publishedTick`, `syncedTick`, `offsetCells`, `origin` in metres, `empty`, `sampledCells` and `uploadBytes` on the last sync. `cacheBytes`, `totalSamples` and `uploads` describe the current allocation. Static resources keep their original manifest and sampling behavior. Run [the export fixture](../tests/terrain_window.py) followed by [the two-profile GPU comparison](../tests/terrain_window.mjs) to check the actual buffers.

### Engine inputs

All engine inputs use `access:"read"`. The table describes `binding.resource`. Choose the WGSL name via `binding.name`.

| Resource | WGSL type and meaning |
|---|---|
| `@scene` | `texture_2d<f32>`. Scene-linear HDR after atmospheric composition and any earlier plugin draws. RGB is light. Alpha stores radial distance in metres. Load an exact texel to avoid interpolating object edges. |
| `@depth` | `texture_depth_2d`. Device Z, near 0 and far 1. Scene and depth snapshots are copied only when requested and refreshed following a writer. |
| `@normals` | `texture_2d<f32>`. RGBA8-unorm world-space opaque shading normals. Decode an exact texel with `oe_scene_normal`. See [opaque scene inputs](gpu-signals.md). |
| `@ids` | `texture_2d<u32>`. Read `.x` from the R32Uint opaque object-tag attachment. Zero is untagged or sky. |
| `@materialIds` | `texture_2d<u32>`. Read the opaque material kind plus one in the first lane of R32Uint. Zero means no surface. Resolve the value in the [same scene build](gpu-signals.md). |
| `@sky` | `texture_2d<f32>`. Pair with `@repeat` and call `oe_sample_sky(dome, filtering, direction, lod)` for linear incident RGB. This handles procedural scattering (`oe.sky.x=0`), constant tints (`1`) and encoded panoramas (`2`). `lod` counts resident panorama mips. `oe.sky.y` gives the longitude offset in turns. `oe.sky.z` controls ambient gain independently of the displayed sky. It equals `(1 - 0.18 * eye.rain - 0.11 * eye.snow) * eye.ambient` for a procedural sky. Constant and panorama skies also multiply by the authored sky `ambient`. `oe_sample_sky` includes the authored tint and brightness for those skies and leaves out `oe.sky.z`. For local ambient power use `oe_atmosphere(position).radiance.w` once. Do not divide by the gain at the eye, which can be zero. |
| `@albedo:grass` | `texture_2d<f32>`. The named material layer’s base color and opacity. Decode RGB as `texel.rgb * texel.rgb`. |
| `@response:grass` | `texture_2d<f32>`. Tangent normal XY, roughness and metallic. Decode XY as `max(vec2f(-1.),(texel.xy * 255. - 128.) / 127.)`. |
| `@repeat`, `@clamp` | Filtering samplers. Repeat for tiling surfaces and sky longitude. Clamp latitude within the pole pixels. |

For [film shots with variable clipping planes](cinema-clipping.md), reconstruct positions from `oe.inverseClip` each sample. Given a top-left pixel UV and its `@depth` value z, compute `let p=oe.inverseClip*vec4f((uv-.5)*vec2f(2.,-2.),z,1.);`. For this perspective projection, `1./p.w` is axial depth in metres and `p.xyz/p.w` gives a world point. Depth 1 can represent an empty pixel at the far plane. A water surface in `@scene` may be closer than the opaque depth. The directed lens [verification](evidence/film-clipping-199.json) measures both in a public post pass.

Use the exact surface asset ID or cooked model layer such as `stone/0` in place of `grass`. Material views cover a single layer, with mip 0 at its highest resident resolution. The renderer refreshes the binding as fine mips arrive. Missing layers fail the level cook. Plugin readback exposes only the plugin's own resources.

## Pass behavior

The default schedule visits ascending plugin IDs and keeps local declaration order. Use [versioned graph ordering](gpu-order.md) to place passes before or after required or optional peers across packages. Resource names are private to the owning package. There is no implicit cross-package storage. Use simulation channels to bring deterministic committed data into the presentation.

| Stage | Entry point and cadence |
|---|---|
| `init` | Compute once on a newly allocated graph. Put these passes first. |
| `update` | Compute at initialization and once when the observed committed tick increases. |
| `particle` | Same cadence as update. A particle storage extension is required. |
| `compute` | Compute at each rendered color sample, including multiple views of one tick. |
| `draw` | Submit instanced triangles in the HDR scene. Write color and motion. |
| `post` | Draw one full-screen triangle, writing scene color and distance at location zero. |

All compute commands precede rendering within a package. Specify `groups:[x,y,z]` and `workgroup:[x,y,z]` and a matching `@compute @workgroup_size(...) fn cs_main`. Initialization, updates, particle simulation and compute use identical pipeline rules. Sync within a workgroup with `workgroupBarrier()`. Split dependent global dispatches into separate passes. Hardware limits apply even to validated code.

For raster passes, provide `@vertex fn vs_main` and `@fragment fn fs_main`. Generate vertex attributes from `@builtin(vertex_index)`, `@builtin(instance_index)` and storage. The renderer uses a triangle list without culling. `vertices` is a positive multiple of three. `instances` defaults to one. No fragment depth or mask writes. No raster storage writes.

- Draw returns `OESurface`. `@location(0) color:vec4f` contains HDR color plus radial distance. `@location(1) motion:vec4f` stores current minus previous UV, reactivity and a reserved fourth lane. Call `oe_surface(rgb,pos,priorPos,reactivity)` to compute these from world-space positions and reactivity from 0 to 1.
- Depth can be `none`, `test` or `write`. The latter two compare less or equal. Only `write` changes depth. `blend` can be `replace`, `alpha` or `add`. With alpha or additive blending, return source opacity in the color alpha lane. The render pass preserves existing distance and motion.
- Post requires `vertices:3`, one instance, no depth and replace blending. Return `@location(0) vec4f`. Preserve the sampled scene alpha when only modifying light.

### Drawing a variable number of records

A `draw` pass can set `"instances":6144,"instanceRows":{"resource":"rows","stride":64,"layers":3}` when `rows` is this package's read-only simulation channel buffer. The engine uses the number of complete 64-byte records in the committed channel. With 25 records the three draws address indices 0–24, 2048–2072 and 4096–4120. This preserves a fixed per-layer offset without drawing unused rows. No additional readback or shader bindings are required.

Use 1–8 equal layers, defaulting to one, and a positive byte stride divisible by four. Each layer must fit in the buffer. The original instance and vertex budgets still apply. Incomplete trailing bytes are ignored. If there are no full rows the pass is skipped. Inspect `submittedInstances`, `instanceRows`, `executed` and `ignoredTailBytes` on the actual frame. A layer whose records are sparse still pays up to its last published record.

### Project buffers

A GPU ABI 1 storage buffer with a named `product` accepts an immutable initializer from a project cook. This requires `gpu.storage` and `config.read`. Use a non-atomic format, read access and a unique output name distinct from `source` and `config`. A buffer cannot consume a simulation channel and a product together. Use `data` for an optional fallback. The graph's memory and draw budgets always cover the declared maximum.

```json
{
  "forms":{"kind":"buffer","format":"vec4f","bytes":24608,"product":"geometry"}
}
```

A draw with a read binding to `forms` can set `"vertices":768,"vertexRows":{"resource":"forms","offset":32,"stride":32}`. A 1,952-byte project payload draws 60 vertices per instance. The caller chooses the WGSL representation. For example a 32-byte header followed by a fine and a coarse stream of padded `vec4f` positions uses 32 bytes per logical vertex. The header can hold both stream lengths. An interleaved layout works too.

The host subtracts the byte offset (default zero) from the initialized bytes and divides by a positive stride. Both fields must be multiples of four. The host checks for a whole number of triangles, matching element size and capacity before it accepts a project. An empty initializer means zero vertices. Use `instanceRows` as well to scale both dimensions independently. A frame's `verticesPerInstance` and `submittedVertices` show what the host submitted before clipping and shader-level visibility. The resource's `initial` record reports `origin`, `bytes` and its BLAKE3 digest. Follow [project graphics](authoring-tools.md#project-graphics) to commit an output.

### Selecting a cheaper draw from a fixed project input

Inspect `plugin.inspect` → `host.simulation.productVariant`. Require `feature: "gpu.productVariant.v1"` and `version: 1` before installing a GPU ABI 1 graph with the optional `productVariant` field. Hosts without this feature reject the extra field. Existing graphs keep their declared bindings. This feature grants no new privileges.

One graph may select one named project product. Use its `product` label here, even when the storage key differs. In this example the `palette` buffer declares `"product":"selectors"`. In the ordinary draw pass `mark`, `table` reads `palette` and `kinds` reads `@materialIds`. When neither read is needed the shader `plain` replaces the original program.

```json
{
  "productVariant": {
    "version": 1,
    "product": "selectors",
    "absent": {
      "mark": {"shader":"plain","omitBindings":["table","kinds"]}
    }
  }
}
```

Use a read-only product buffer with no package initializer. Keep `config.read`, `gpu.storage` and all grants for the full graph, including `gpu.scene`. This also works for GPU-only plugins. Supply the alternate shader in `shaders` or in the package's `shaderFiles`. Cover every pass that consumes the selected product. Only `draw` and `post` can switch. Remove every read of that product. Further omissions can only be read bindings to `@ids`, `@materialIds` or `@normals`. Retained bindings use their original relative order. Stages, resources, outputs, lighting, work and draw counts remain fixed. Row counts cannot depend on the selected buffer. Validation checks both graphs and compiles both sets of shaders within the package limits. Inspect the complete example in `tests/gpu-products.py`.

A standalone single-level worker opts into fixed products at connection. The renderer checks the validated input's storage keys. A supplied override selects `bound`. A missing override selects `absent`. A product on a different buffer does not count. The development observer, level switching, existing input timelines and callers without this opt-in use `conservative`, keeping the ordinary graph ready for live updates and seeks. A change that would switch a fixed selection fails before publication. Connect a mutable renderer for that workflow.

Check `renderer.report().extensions.packages[].productVariant` for the product label, storage resource and active mode. Inspect `passes[].bindings` and actual `allocations` for draw inputs and shared cost. The engine still budgets and allocates the product buffer. Eliminating the last reader of a single surface attachment removes four bytes per internal pixel and its opaque write. Other packages can keep the attachment alive. Measure time separately.

### Frame

The uniform is named `oe`. The layout order below is part of GPU ABI 1. Matrices are column-major `mat4x4f`. Other fields are `vec4f` except `ids`.
| Member | Semantics |
|---|---|
| `clip`, `previous`, `inverseClip` | Current and previous world-to-clip matrices and inverse of current. `oe_uv(clip)` gives normalized top-left UV. `oe_ray(uv)` gives a normalized world direction. |
| `eye` | World camera position in metres, sample seconds |
| `sun` | Unit direction toward the primary directional light, strength |
| `weather` | Signed wind, cloud coverage, rain, water datum in metres |
| `storm` | Snow rate, lightning, wetness, accumulated snow fraction |
| `screen` | Internal width, height and reciprocals |
| `clock` | Presentation time in seconds, elapsed committed seconds, committed tick divided by 60, interpolation in [0,1] |
| `ids:vec4u` | Committed tick, elapsed ticks, submitted GPU frame, flags |
| `sky` | Mode, yaw in turns, ambient multiplier, prefiltered flag |
| `tint` | Linear RGB multiplier on an authored image, constant sky colour, or hemispheric mean in procedural mode. Alpha is reserved. |
| `solar` | Direction towards the sun in XYZ. W gives the fraction of its disk above the planet horizon. |
| `lunar` | Direction towards the moon in XYZ. W gives its illuminated fraction. |
| `direct` | Atmosphere-attenuated primary irradiance in RGB. W gives the ambient sky intensity scale. |
| `aerial` | Height-fog extinction per metre, scale height in metres, sea-level Y in metres and uniform extinction per metre. `oe_aerial_transmittance(origin, point)` gives the baseline clear-path attenuation. |

`oe.ids.w & 1u` means initialization or reset. Bit 1 indicates offline rendering. Bit 2 indicates Compact. Bit 3 means a camera or temporal reset. A camera cut leaves storage intact. Explicit reset, restored save, time reversal, committed level change and recreated device reinitialize private resources. Fixed-size history survives a resolution change. A new buffer or texture starts at zero unless supplied with data. A new instance starts with elapsed ticks and seconds equal to zero. If rendering skips four ticks, one update sees `oe.ids.y == 4u`. Use CPU systems for deterministic behavior or contacts on every tick. Restore gameplay values through the simulation even when visual history restarts.

The graph runs between built-in composition and the ordinary post graph’s image passes. Temporal reconstruction and grading operate afterward. Offline beauty frames also run the graph. Diagnostics of built-in IDs and normals omit plugin-only geometry. Headless simulation executes no GPU commands.
Offline plans can opt into [fixed-tick GPU history](cinema-plugin-history.md). Canonical updates then run at every source tick. Sample-specific compute writes are isolated from later views.

## Limits and observation

The budget counts declared fixed memory including the 400-byte uniform, invocations summed over all dispatches and vertex count including instances. It is a worst-case per-frame cap. Screen-dependent shared color and depth snapshots are charged separately by the renderer. Use `plugin.inspect` to see estimates and linked pass hashes before launch. Use `runtime.query` while playing to read actual residency, submitted passes and delayed timestamps. Example from a read-only attachment:

```js
const q=await call("runtime.query",{
  attachment:ctx.input.attachment,
  parts:["renderer","passes","memory"],
  gpuRanges:[
    {plugin:"resonance",resource:"levels",x:0,y:0,width:16,height:1},
    {plugin:"resonance",resource:"field",x:3,y:4,width:2,height:3}
  ]
})
return {stamp:q.stamp,extensions:q.renderer.extensions,readback:q.gpuRanges}
```

The same ranges work in `runtime.capture` alongside a PNG and optional `hdrPoints`. Select up to eight rectangular ranges with at most 8192 total buffer bytes or texels. For buffers, `x` and `width` are multiples of four in bytes, `y` is zero and `height` is one. Textures use pixels from the upper left. Results give the guest bytecode digest, resource description, exact GPU frame, tick and little-endian tightly packed bytes in base64. Individual unavailable ranges carry reasons. A channel revision is the BLAKE3 hex digest of its used bytes. Missing timing data may indicate an unavailable feature, interval below timer precision, skipped pass or pending result. Per-pass timestamps include their sample frame and exclude snapshot copies. The development host performs all copies on an explicit request. A standalone export supplies no privileged attachment endpoint.

| Limit | Maximum |
|---|---|
| Resources and passes per package | 64 resources, 80 passes |
| Per fixed allocation | 32 MiB |
| Per package | 96 MiB, 67,108,864 compute invocations, 8,388,608 vertices |
| Project | 192 MiB, 134,217,728 invocations, 16,777,216 vertices, 128 passes |
| Dispatch | 65535 groups per axis, 256 invocations per workgroup, 64 along Z, 16 KiB shared memory |
| Per pass | 24 explicit bindings including at most 8 storage buffers, 16 sampled textures, 4 storage textures |
| WGSL | 96 KiB source and 256 KiB expanded per pass. 2 MiB source across uses and 4 MiB expanded per graph. |

Authoring parses and validates complete linked WGSL with Naga. The player also validates layouts and builds pipelines on the actual WebGPU device. Exclude ambient bindings, pipeline overrides, undeclared capabilities, dynamic loops and recursion. Use fixed-count expansion for up to 64 straight-line iterations, no nested repeats:

```wgsl
var x=0.;
// oe:repeat 8 i
x+=values[i];
// oe:end
```

Each iteration has a local `const i:u32`. Repeats may contain barriers if control flow remains uniform. Compute workgroups have a shared-memory ceiling, and the inlined call graph has a statement and expression budget. These checks bound interface usage. They cannot predict the execution time of a valid draw with heavy overdraw. Profile on the actual device and record the profile, resolution and camera with any result.
## Read scene lighting

To **add** world light sources from a simulation guest, use [fixed-tick point emitters](plugin-lights.md). Both authored and admitted guest sources are visible to the queries below.

Use `gpu.scene` with `gpu.frame` and `gpu.render`. On a `draw` or `post` pass add `lighting: {version:1,directional:true,local:true}`. Enable any combination of `local`, `directional` and [`atmosphere`](#read-local-weather). At least one must be true. This opt-in leaves existing bindings and the 400-byte `OEFrame` unchanged. Reserve **1,200 more bytes once per graph** for lighting metadata. All enabled graphs on a renderer share one upload. No new shadow pass, additional light list or scene copy is required. Configure each pass separately.

```wgsl
fn diffuse(p:vec3f,n:vec3f,albedo:vec3f)->vec3f {
    var incoming=oe.direct.rgb*max(0.,dot(n,oe.sun.xyz))*oe_shadow_visibility(p,n);
    // oe:repeat 8 i
    let sample=oe_local_light(p,n,i);
    incoming+=sample.radiance*sample.cosine;
    // oe:end
    return albedo*incoming*.318309886;
}
```

Supply a world position in metres and a unit normal. The result is direct diffuse lighting. Apply the material, ambient and emissive terms in the plugin. The host calls the same [sun](../crates/world/src/extension_gpu/illumination/sun.wgsl) and [local light](../crates/world/src/extension_gpu/illumination/local.wgsl) equations as the opaque renderer.

* `oe_shadow_visibility(p:vec3f,n:vec3f) -> f32` returns geometric visibility in [0,1]. It reads the two current cascades using the same slope bias, world texel pitch and comparison filter as an opaque surface. Standard takes four taps, Compact one. Outside the maps the value is one. This function omits cloud extinction and the sun's irradiance. It takes two of the sixteen sampled texture slots.
* `oe_local_light(p:vec3f,n:vec3f,slot:u32) -> OELightSample` samples one of eight candidates in the same horizontal 8 m tile. The 16 × 16 tile grid clamps to its outermost row or column beyond ±64 m and holds the first 64 lights of the frame. Core shading reads [light clusters](lighting-depth.md#light-clusters) instead, which reach further and hold more lights, so a plugin sample can miss a source that core shading includes. This option takes one sampled texture and one of the eight storage buffers. Mapped spots and point faces use the [plugin layers](local-shadows.md#plugin-layers): copies of the most important faces of the local shadow atlas, at most 256 texels per face (128 in the compact profile). Unshadowed sources stay unshadowed. Proxy mode and faces without a layer use the shared occluder hierarchy. Rectangle and tube sources light a plugin sample as points at their centres, and a spot's [light profile](light-profiles.md) does not apply to it. A fixed 128-node visit limit applies per plugin sample. Each call counts toward the shader work limit. Prefer a vertex query or a smaller subset of slots on dense transparent surfaces.
* `source:u32` is the one-based index into the current frame's packed list. It is zero for an empty or out-of-bounds slot. Never persist it across frames. `position:vec3f` and `range:f32` are in world metres. `wi:vec3f` points toward the light. `radiance:vec3f` is scene-linear RGB including power, radial attenuation, cone and visibility. `cosine:f32` is the nonnegative normal dot product and is applied separately. `visibility:f32` is already included in radiance. Unused, out-of-range, back-facing or rejected samples contribute zero. `complete:bool` is false if the proxy walk ran out of visits. In this case visibility is an upper bound. The flag describes the selected source alone. Lights omitted by the eight-slot tile cap remain visible in the renderer's light assignment statistics.
* The call is read-only. Engine geometry casts onto the sampled points. To deform an existing shadow caster, use [vertex streams](deformation.md). A late draw does not become a caster just by reading the maps.

The frame graph names the sampled shadow images and buffer groups. `extensions.lighting` reports the tick's packed counts, tap count, upload bytes, atlas availability and visit limit on the corresponding presentation. See the [reference draw](../tests/fixtures/illumination.wgsl) and [photometry check](../tests/illumination.mjs). To run the test, use an empty output path.

```sh
python3 -B tests/illumination.py target/lamp-test
node tests/illumination.mjs target/lamp-test
node tests/illumination-film.mjs target/lamp-test
```

[Captured frames and linear measurements](evidence/lighting203/README.md) show how the sampled lighting changes with the caster and light.

## Read local weather

An effect can sit in sunlight while the camera is inside a storm. On a `draw` or `post` pass set `lighting: {version:1,atmosphere:true}` and grant `gpu.frame`, `gpu.render` and `gpu.scene`. Vertex and fragment shaders can call `oe_atmosphere(p:vec3f) -> OEAtmosphere` in world metres. Compute passes cannot use this binding.

```wgsl
fn incident(p:vec3f,n:vec3f)->vec3f {
    let air=oe_atmosphere(p);
    return air.radiance.rgb*max(0.,dot(n,oe.sun.xyz));
}
```

| Value | Meaning |
|---|---|
| `density`, `extinction` | Local density scale and additional inverse metres of extinction |
| `wind`, `clouds`, `rain`, `snow` | Signed wind and three coverage fractions |
| `direct`, `ambient` | Filtered scalar gains from the field |
| `weight` | Interior fade from zero to one |
| `radiance.rgb` | Local direct light. Use in place of `oe.direct.rgb` |
| `radiance.w` | Local ambient power. Use in place of `oe.direct.w` |

All members other than `radiance:vec4f` are `f32`. The eye and surface use the same primary light and sky at camera altitude. Local values already account for precipitation and the two field gains. They are computed from the physical source, so a zero eye gain can coexist with illuminated points. Multiply geometric shadow visibility separately if `directional` is also enabled. Lightning, cloud shadows, local lamps and view-path attenuation have separate controls. `oe_sample_sky` still returns source radiance.

The engine filters the committed [weather field](atmosphere.md#a-portable-field-provider) in X, Y and Z, then fades it into the scripted weather near the inside edges. Outside, after a clear or with no provider, `weight` is zero, density and both gains are one, extinction is zero and scripted weather applies. Unselected lanes always contain their fallback values. Unused rows are zero. The receiver never binds another package's channel.

Reserve 8,272 additional bytes once per graph using the feature, on top of 1,200 lighting bytes and 400 frame bytes. The renderer shares one uniform across consumers. `extensions.lighting.atmosphere` reports the grid dimensions, mask, current activity and bytes. [The example](../tests/field_sampler.py) exports an independent publisher and receiver, including a zero-gain eye. [The browser check](../tests/field-sampler.mjs) compares both shader stages to native gameplay queries.

## Measure overdraw

Set `measureDraw: {plugin:"vfx",pass:"sprite"}` on `render.sweep`. Each tile returns a `coverage` record for one executed `draw` pass whose `fs_main` returns `OESurface` directly. The host instruments that draw in the actual render, adding a four-byte RG16F attachment at internal resolution. It removes the target on the next unmeasured sweep. Timing includes diagnostic overhead. A post pass, an absent draw, a custom output type or a missing presentation produces an error.

`depthPassed` counts fragments surviving discard and depth tests. `positiveWeight` counts those with positive source alpha for `alpha` or `add`, and all writes for `replace`. A color identical to the previous contents can still have positive weight. These counters exclude helper lanes and fragments rejected before a write. They do not reveal exactly how many shader invocations the GPU issued.

Both channels report covered pixels, total fragments, pixels hit more than once, mean per covered pixel, peak, fraction of the image, exclusive maximum bounds and histogram bins starting at 0, 1, 2, 3, 4, 8, 16 and 32 hits. Empty coverage has no bounds or mean. A pixel reaching 2,048 hits sets `lowerBound` on that channel and increments `saturated`. Treat total, peak and mean as lower bounds. The heat map is a separate PNG retrievable through `artifact.read`. Black means empty, blue a single positive hit, gold through red increasing overlap, and purple writes with zero source weight only.

To inspect a running development instance, place the same `measureDraw` selection on `runtime.query` or `runtime.capture` and ask for `parts:["renderer"]`. The result is `renderer.extensions.coverage`. Check its `frame` against `stamp.gpuFrame` and its `tick` against `stamp.tick`. A selection applies to one instrumented frame. A later ordinary query omits coverage. Read-only attachment is sufficient. A missing pass, unsupported pass or unknown plugin fails the request. The selection also works beyond the first 16 entries in the abbreviated renderer summary.

[Live verification](../tests/live_coverage.py) pairs masks with color, checks those stamps and reattaches during a running session. The counters add work, so measure frame time separately with the counters disabled.

Use [the public fixture](../tests/coverage.py) for depth, discard, overlap and saturation, and [the Psychoscript waterfall](../plugins/vfx/tests/coverage.psy) for candidate sweeps with paired unmeasured images. The test checks frame identity, simulation digest and bytewise color equality on Standard and Compact.
