# Visual and spatial diagnostics

Use `view.diagnose` to inspect one committed tick in a private WebGPU player (defaulting to `backend: "auto"` on the warm native headless `psychoengine-player` worker directly from `revision`, or pass `build` / `backend: "browser"` for browser parity). Select an entity to see it alone and in its scene. The renderer holds one pose, camera, light field, shadow maps, material set and submitted geometry across both observations. The player leaves the authored camera, source run and project revision untouched.

The CLI, authoring scripts and MCP use the same registry. Run `pe describe view.diagnose` for current options, units and an example. Use `pe mcp --tools view` to expose names such as `view_diagnose` and `view_buffer`. The CLI and MCP take a session ID on project operations. In a script the session is filled in. Captures and contact sheets require the execute grant and a stable `requestKey`. Buffer queries, report tables, image comparisons and artifact reads require read access.

For an imported static scene, inspect [cluster selection and streaming](clustered-geometry.md). Set `delayPages` to simulate unloaded detail, then read `pages` and `clusters` in `view.records`. Use `geometry.residency` for the parent, partial and fully loaded comparisons.

## Find an obstruction

Supply `build`, `run` and `entity` in the input of this `script.run` source: a build, an ordinary recorded run and an entity ID. The optional camera is a temporary inspection position in world metres. Choose coordinates that frame the subject.

```venom
@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
  {"op":"view.diagnose","args":{
    "build":"$input.build","run":"$input.run","entity":"$input.entity",
    "camera":{"eye":[0.85,1.61,4.34],"target":[0,1.078,0],"fov":32},
    "passes":["color","ids","depth","normals","material","wireframe","cost"],
    "overlays":["bounds","colliders","skeleton","joints","navigation"],
    "navigation":{"center":[0,0],"size":[5,4],"samples":[33,25],"radius":0.22},
    "requestKey":"$task/paired"}},
  {"op":"view.records","args":{"evidence":"$calls.0.evidence","table":"joints","limit":16}},
  {"op":"view.compare","args":{"left":"$calls.0.captures.context-color","right":"$calls.0.captures.isolated-color","threshold":0}},
  {"op":"view.buffer","when":"$calls.0.visibility.firstHiddenPixel",
    "args":{"artifact":"$calls.0.buffers.context.sight","points":["$calls.0.visibility.firstHiddenPixel"]}}
],"return":{
  "verdict":"$calls.0.verdict","reason":"$calls.0.reason",
  "frame":"$calls.0.frameStamp","coverage":"$calls.0.visibility",
  "blockers":"$calls.0.occluders","blocker":"$calls.3","joints":"$calls.1",
  "gap":"$calls.0.groundGap","matched":"$calls.2.conditionsMatch",
  "presentation":"$calls.0.captures.presented","evidence":"$calls.0.evidence"
}}"#)
}
```

`visibility.projected` counts pixels covered by the subject in isolation. `visible` counts those pixels where the same tag is frontmost in context. Both `visibleFraction` and each occluder's `coveredFraction` use the projected count as denominator. An entirely obscured subject with projected coverage has a measured fraction of zero. A subject without projected coverage returns a null fraction and an unavailable reason. A positive `minimum` optionally turns insufficient visibility into a failed check. The top 16 blockers appear in the summary. Page the full `occluders` table for all tags.

The engine observes submitted geometry after normal visibility and LOD selection. Isolation filters the submitted fragments and preserves environmental shading. It cannot recover a hidden or unsubmitted mesh. Inspect `visuals`, `actors`, `coverage` and `conditions` to distinguish a missing submission from a behind-camera or offscreen subject.

## Pin a frame

| Input | Meaning |
|---|---|
| `build`, optional `revision` | Restore the verified web export and pin its project revision. Use a build compiled with `diagnosticFrame`. |
| `run` or `recording` | Restore ordinary inputs up to the chosen tick. An existing run must match the build or its immutable revision. Experiments and recordings with module changes require separate inspection. Omit both for the build's initial simulation and default controls. |
| `tick` | Committed tick at 60 Hz. Defaults to recording end, then a named shot's tick, then zero. Requests past the recording horizon are rejected. An early run end is reported. |
| `shot` | Named scene camera, named harness shot or `$game`. By default use the game camera, first authored camera or fallback overview in that order. |
| `camera` | Temporary `eye`, `target`, vertical `fov` in degrees, `roll` in radians, `focus`, interpolation `alpha` from 0 to 1, `seconds` for presentation. Y up. Supports `sun`, `strength`, `rain`, `wind`, `fog`, `exposure`, `effects`, `gi`, `rays` and up to 64 `lights` with `pos_radius:[x,y,z,radius]` and `color_watts:[r,g,b,power]`. |
| `profile`, `width`, `height`, `warmup` | `profile` is the [level of graphics](graphics-memory.md#the-tier): `mobile`, `compact`, `standard`, `high` or `ultra`. Without it the project's own counts, or Standard when it names none. Defaults to 640×360, scale 1, zero jitter and eight warmup frames. Dimensions 64–2048. Warmup 1–120. From 8 frames on, the picture also waits until its [bounce light](bounce-light.md#stills) has come to rest. The final step gives velocity a one-tick interval except at tick zero and level cuts. On Standard, [virtual tiles](virtual-texturing.md) stream before the warmup in 64 to 256 extra draws. `sampling.virtualTiles` in the `conditions` table records them, with `settled` false if the view still wanted tiles at the limit. |
| `entity`, `part` | Use the stable entity name or a decimal render tag. A compound Visual shares one pick ID. The cast adapter also accepts member, mount and formation IDs. Use `body` or `mount` on an actor. Use `banner`, `vehicle`, `members` or `mounts` on a formation. |
| `isolate` | Enabled by default with a selected subject. Set false for context-only observations. Bounds, skeleton and ground gap can still be measured. |
| `groundY` | Optional horizontal reference in metres. Otherwise sample terrain at each submitted vertex. Worlds without a terrain need a reference plane to measure this gap. |
| `depthRange` | Shared near and far display distance, in axial metres. Defaults to the covered context interval padded by 2%. The raw buffer always retains the original depth. |

The summary includes `frameStamp` with revision, build, source run if supplied, inspection replay ID, recording hash, state digest, committed tick, presented frame, active scene, interpolation, viewport and profile. `unchanged` checks tick, digest, recording, camera, authored camera components, level and renderer report before and after observation. The `conditions` table retains camera matrices, previous sample, adapter, browser, exposure, sun, shader module and stream residency. A warmed inspection replay can have a different temporal history from an interactive session. Use `runtime.capture` to observe the live player's current presentation.

## Read images and numeric data

`captures.presented` is the real WebGPU output captured by the browser without the UI. Names like `context-color` and `isolated-color` are matched nearest-surface PNGs. They use the player's shading and exposure curve with transparent uncovered pixels. Sky, particles, screen reflections, temporal accumulation and final display effects appear in the presented image. Nearest-surface passes use the same geometric coverage test for cutouts and transparent surfaces that survive the shader threshold. A translucent front surface therefore counts as one occluder, regardless of its optical opacity.

`buffers.context` and `buffers.isolated` contain lossless artifacts. Request `passes` by name. The default list is `color`, `ids`, `depth`, `normals`, `albedo`, `material` and `cost`. An empty list still captures the shared numeric sight buffer and presentation.

| Channel | Measurement |
|---|---|
| `sight`, `ids`, `materialIds`, `depth`, `deviceDepth` | Shared 16 bytes per pixel. Unsigned 32-bit object tag and surface kind plus one, then float32 axial distance in metres and WebGPU device depth. A zero kind-plus-one means no geometry. `view.buffer` supplies the decoded material and reconstructs world position from the inverse camera matrix. The two ID previews use stable palettes. Match exact IDs using the integer buffer. |
| `color`, `albedo` | Scene-linear nearest shaded RGB and evaluated base color. Four half floats per pixel. The fourth channel marks coverage. Glass is drawn solid in `color`: the picture on the screen is `beauty`. |
| `normals`, `material` | World XYZ after normal mapping, or roughness, metallic and ambient occlusion. Includes material and weather evaluation. |
| `geomNormals`, `tangents`, `bitangents` | World XYZ, four half floats: the mesh's own smooth normal before any normal map, the direction of +U and the direction up the image (−V) that normal maps are read along. A mesh without stored tangents shows the ones worked out from its coordinates. Terrain has none and shows grey. |
| `tangentSign` | Red is the sign in use, green the sign that the texture coordinates ask for, blue one where the mesh stores its own. The picture: blue as painted, orange mirrored, magenta where the stored sign contradicts the coordinates, grey where they have no area. |
| `uv`, `uvChecker` | U, V and how far they move in a pixel, four full floats. `uvChecker` is a picture of the same buffer: eight by eight squares a texture with an arrow up the image and digits for column and row from its top left. |
| `backfaces` | One on the front of a face by its winding, zero on its back. A mirrored placement counts as intended. Scenery that the engine builds has no winding to check and counts by its normal. |
| `position` | World metres, four full floats. The picture runs from the lowest to the highest value on each axis. |
| `roughness`, `metallic`, `ao` | Pictures of one side of the `material` buffer each. |
| `matcap` | Clay, lit from the camera's upper left, by the mesh's own normals. No light, texture or material of the scene takes part. |
| `airVisibility` | Linear fractions on visible surfaces. Red carries the shadow atlas result, green the primary light's cloud transmission and blue the [clear-path transmission](atmosphere.md) from eye to surface. Finite volumes are composited later. |
| `direct`, `indirect`, `specular`, [`localRadiance`](environment.md#box-projected-local-reflections), `bounce`, `emission`, `fog`, `shadow` | Individual surface shader terms. Shadow carries direct-light visibility. The bounce field precedes diffuse reflectance. The final image also uses other effects, so these previews need not sum to its display values. |
| `reflection`, `lampIrradiance`, `reflectance`, `lobe` | What the [path-traced reference](mesh-tracing.md#path-traced-reference) compares and starts from. Reflected light from the box probes, sky and traced hits before ambient occlusion; irradiance from lamps with their shadows, before diffuse reflectance; the specular reflectance at normal incidence; and the lobe the reference traces, red the spread roughness and green metalness. Not clamped. |
| `modelled` | Red is one where the reference's surface model holds, zero on coats, glass, skin, hair, sheen, foliage, baked light and surfaces whose reflection is scaled down; green is the share of the reflection that traced hits and box probes replace. |
| `skin` | [Skin family](materials.md) surfaces only, zero elsewhere. Red is thinness, `1 − log2(mm / 0.5) / 7` of the body under the surface: 1 at 0.5 mm, 0 at 64 mm or where the import measured nothing. Green is the share of scattering the screen filter takes at this distance. Blue is the mean red scattering radius in pixels over 8. |
| `velocity` | Current minus previous projected pixel location, positive X right and Y down. The preview is gray at rest. Red, green, cyan and violet indicate right, down, left and up. Preview intensity follows `log2(1 + 4 × pixel magnitude) / 5`, clamped to one. |
| `cost` | Four uint32 atomics per pixel. `raster` before alpha rejection, `covered` after rejection, `front` within two depth ULPs of the independently observed front and `mapped` covered samples with a mapped surface kind. Counts measure diagnostic raster work with depth rejection disabled. The heatmap uses log2(1 + raster) / 5. Use performance traces for elapsed GPU time. |
| `wireframe` | Actual triangle indices expanded on the GPU and drawn as hardware lines. The overlay allows a small hidden-line depth tolerance. Raw strokes are RGBA8. |

The readback budget per request is 128 MiB across both scopes. Each scope needs 16 bytes per pixel for sight, plus 8 for each shading term, 16 for cost and 4 for wireframe. Each requested context overlay adds 4 bytes per pixel. Ask for fewer channels or reduce dimensions when needed.

Use `view.buffer` with an `artifact`, optional `region:[x,y,width,height]` and `points:[[x,y],…]`. Coordinates are integer pixels with a top-left origin. `selection` accepts `covered`, `subject` or `all`. The default is covered pixels for surfaces, strokes for overlays and all pixels for cost. Optional `tag` limits statistics to a frontmost object. A subject filter on a cost buffer measures all fragments at that subject's visible pixels. Use the isolated cost buffer for work from that subject alone.

Statistics report selected count, invalid count, min, max, sum, mean and population standard deviation. Empty sets have null aggregates. Explicit point queries keep their input order, duplicates and selection flags. Set `samples:true` to page matching pixels in row-major order. Use the returned `cursor` with identical filters. Request up to 96 pixel rows or 250 report rows per page.

`artifact.read` reads private retained images and reports. For binary artifacts, start with `offset:0,bytes:262144`, decode each base64 page and continue at `next` until null. Numeric payloads use zlib with tightly packed little-endian rows. Metadata records the stride, layout, pixel format, channels and uncompressed size. A sight pixel can be decoded with Python's `struct.unpack_from("<IIff", raw, 16*(y*width+x))` after decompression. Reports over 512 KiB also use binary paging.

## Find the pass by the problem

| What is wrong | Pass | What the fault looks like in it |
|---|---|---|
| Dark seams, a line in the light where parts of a texture meet | `tangentSign`, `tangents` | Magenta: the mesh stores a sign that contradicts its texture. In `tangents` the colour jumps across the seam while the surface is smooth |
| Bumps look like dents, light on them comes from the wrong side | `tangentSign`, `bitangents` | Magenta, or `bitangents` pointing down the image |
| Texture or writing mirrored | `uvChecker`, `tangentSign` | Digits read backwards. Orange, which is no fault by itself: both halves of a symmetric model may share one texture |
| Texture stretched, blurred on one side or too small | `uvChecker` | Squares are long, large or tiny beside those of the neighbours |
| Texture upside down | `uvChecker` | The arrows point down |
| Texture slides, repeats or shows a neighbour's part | `uv` | Blue: the coordinates leave the image |
| Faces missing, black or lit from behind | `backfaces` | Red where you should see the front. The renderer leaves no holes: it lights such a face from the wrong side |
| Dents, pinches, wavy or faceted surfaces | `matcap`, `geomNormals` | A break in the smooth shading. Compare both passes: `matcap` shades the same normals as clay |
| Odd light on a flat face | `geomNormals` against `normals` | A patch of another colour in `geomNormals` is a bent normal of the mesh. In `normals` alone it comes from the normal map |
| Too shiny, too dull, or metal where none should be | `roughness`, `metallic` | Black is 0, white is 1. Metal is either, seldom between |
| Dark corners or stains | `ao`, `albedo` | The stain is in the map, not in the light |
| Part at the wrong place, or two faces that flicker | `position`, `depth`, `ids` | Two parts have one colour of `position` where they should be apart |
| Too bright, too dark or tinted light | `direct`, `indirect`, `emission` | The part of the light that carries the fault |

`render.capture` takes these as `pass` or `passes`, and with `pathTrace` the [path tracer](path-tracer.md#passes) gives the same ones. `model.inspect` and `model.build` take them with `look: "game"` or `look: "traced"`. The shaders of the mesh passes are made when one is asked for. A game never draws or loads them.

In a streamed world, the passes of the real-time renderer leave out the streamed ground and the plain shapes on distant cells: they read as empty there. Ask for the pass with `pathTrace` to see them.

## Overlay and table references

For paired characters and streaming, read `rosterSummary` and use `view.records` with `roster`, `contacts`, `batches` or `regions`. These expose stable identities, submitted palettes, seat and stirrup error, grounded pivots, geometry counts and page ranges. The [geometry and motion sweep](motion-sweep.md) explains how to measure them. On a scripted imported character use `visuals` to inspect the [selected phase and solved feet](locomotion.md).

Choose `overlays` from the table. A selected subject defaults to bounds, skeleton and joints. The context PNG composites strokes over a dimmed presentation. Hidden lines are faint and dashed. Set `xray:true` for full-strength strokes and hidden wireframe edges. Empty layers return an explicit availability reason. Each overlay has a 65,536-stroke limit and reports omissions.

| Overlay | Data to inspect with `view.records` |
|---|---|
| `bounds` | World AABBs, submitted LOD, sampled vertex count and signed minimum gap for each selected tag. The gap uses submitted indexed vertices, current blend shape offsets, matrices and skin weights before shader wind and opacity. Negative means penetration. `rigidSupportRay` separately reports a single nearby rigid surface beneath the lowest vertex when available. |
| `skeleton` and `joints` | `joints` lists named hierarchical pivots with world and projected coordinates, parent links and segment lengths. `front` samples the nearest surface at the projected joint. Internal pivots often sit behind the object's own skin. `constraints` lists physics anchors and separation. |
| `colliders` | Current enabled and disabled rigid shapes, submission flags and navigation discs. Cyan marks fixed shapes, green moving shapes and orange sensors. Mesh outlines cap at 32,768 triangles. |
| `navigation` | Samples the engine's terrain navigation grid and links. Use `navigation:{center:[x,z],size:[w,d],samples:[nx,nz],radius:r,path:[[x,z],[x,z]]}`. The default is 25×25 samples over 12×12 m with 0.35 m clearance. The `navigation` table uses 1 for walkable, 0 blocked and a dash outside. The `path` table lists lifted path points. A void terrain has no navigation surface. |

Pose observations cap at 96 MiB of GPU geometry readback, 2.4 million posed vertex samples and 4,096 joint records. An exceeded geometry budget returns an unavailable reason instead of partial extents. Limits and omitted counts accompany the report. The committed physics state is sampled at the tick. A display `alpha` below one can interpolate the visual between ticks.

Additional tables include `labels`, `coverage`, `materials`, `assets`, `actors`, `visuals`, `conditions`, `draws` and `submissions`. Draw groups count geometry calls, instances and indexed triangles including indirect terrain. The first 8,192 submission rows contain index and instance spans. Isolation changes fragment selection only, so draw calls are shared across scopes. Use the raw cost channels for spatial workloads. A `tag` filter selects rows with that integer object ID. `query` filters row content by substring.

### Deformed meshes

For an imported Visual with an active GPU deformation stream, the diagnostic raster uses the same vertex descriptor as the displayed mesh. Posed bounds read back the selected vertex records from the submitted deformation buffer. The host applies morphs, skinning and the instance transform first, then the offset or world-space position, blend weight and authored travel limit. A fixed-tick stream interpolates the two positions in the current presentation record. Motion vectors also retain an older presentation which is excluded from the current bounds.

Budget accounting includes the merged byte ranges actually read back. If the descriptor or readback is invalid, the diagnostic marks the pose unavailable and gives a reason. Shader-only wind displacement remains outside CPU bounds.

## Compare materials and lighting

`material.measure` gives display RGB, luma, linear light, contrast, color cast and clipping for any region of a retained PNG or of one in the project. `measurements.context.tone` and `measurements.isolated.tone` use visible subject pixels in the color previews. For linear physical references, query `albedo` and `material` buffers.

This `script.run` source shows a subject under two lights. Its input is `build`, `run`, `entity` and the camera's `eye` and `target`. The sheet has a row for each light. The `frames` have to agree in their digest, tick and recording.

```venom
@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
  {"op":"view.diagnose","args":{
    "build":"$input.build","run":"$input.run","entity":"$input.entity",
    "camera":{"eye":"$input.eye","target":"$input.target","sun":[-0.7,1,0.9],"strength":3.5},
    "passes":["color","direct","indirect","specular","material"],"overlays":[],"requestKey":"$task/morning"}},
  {"op":"view.diagnose","args":{
    "build":"$input.build","run":"$input.run","entity":"$input.entity",
    "camera":{"eye":"$input.eye","target":"$input.target","sun":[0.8,0.4,-0.6],"strength":5,
      "lights":[{"pos_radius":[-1.5,1.7,1,5],"color_watts":[1,0.21,0.06,30]}]},
    "passes":["color","direct","indirect","specular","material"],"overlays":[],"requestKey":"$task/rim"}},
  {"op":"view.buffer","args":{"artifact":"$calls.0.buffers.isolated.material","selection":"subject"}},
  {"op":"view.sheet","args":{"columns":4,"tiles":[
    {"label":"Morning color","artifact":"$calls.0.captures.isolated-color"},
    {"label":"Morning direct","artifact":"$calls.0.captures.isolated-direct"},
    {"label":"Morning indirect","artifact":"$calls.0.captures.isolated-indirect"},
    {"label":"Morning specular","artifact":"$calls.0.captures.isolated-specular"},
    {"label":"Rim color","artifact":"$calls.1.captures.isolated-color"},
    {"label":"Rim direct","artifact":"$calls.1.captures.isolated-direct"},
    {"label":"Rim indirect","artifact":"$calls.1.captures.isolated-indirect"},
    {"label":"Rim specular","artifact":"$calls.1.captures.isolated-specular"}],
    "requestKey":"$task/sheet"}}
],"return":{
  "verdict":"$calls.0.verdict","sheet":"$calls.3.image",
  "buffers":{"material":{"artifact":"$calls.0.buffers.isolated.material","stats":"$calls.2.stats"}},
  "frames":["$calls.0.frameStamp","$calls.1.frameStamp"]
}}"#)
}
```

The [diagnostics library](../examples/programs/lib/diagnostics.venom) holds the measured buffers against a reference. Run it with `script.run` as it is. Pass the `verdict` and the `buffers` of the result above, and your own reference values and tolerances:

```json
{
  "op": "checkMaterialReference",
  "verdict": "pass",
  "buffers": {"material": {"artifact": "ARTIFACT", "stats": {}}},
  "rules": [
    {"buffer": "material", "channel": "roughness", "minimum": 0.15, "maximum": 0.5},
    {"buffer": "material", "channel": "metallic", "target": 0.2, "tolerance": 0.08}
  ]
}
```

It answers `pass` and one row in `checks` for each rule. A channel that `stats` lacks is an error.

`view.sheet` accepts up to 256 `{artifact,label}` PNG tiles and preserves source handles, frame keys and rectangles. `view.compare` compares same-sized PNGs, optionally within a region. The default threshold is two display codes per channel. It reports mismatch fields for camera, replay, pose, input, hardware, build, profile and sample conditions. Isolation is an intentional paired scope difference. A paired result can have matched conditions and different pixels. Diagnostic comparisons include alpha in the changed count and report separate RGB and alpha means. Changing the light setup deliberately changes capture conditions.

### Compare the tiles of a sweep

Keep the `image` artifact ID of each `render.sweep` tile. Pass two of them to `view.compare` as `left` and `right`. `threshold` is in display sRGB codes from 0 to 255, and an optional `region` is `[x,y,width,height]` in pixels. The changed fraction and the mean absolute difference describe the change of the image. They do not say by themselves that something broke.

### Read what changed between two pictures

`left` and `right` are each the ID of a retained PNG or the path of a PNG in the project. `analysis.summary` says in one line what differs, for example `Darker by 0.31 stops, yellower by 4, moved 3 px right. SSIM 0.914.` The numbers behind it always describe the left picture against the right one:

| Field | Meaning |
| --- | --- |
| `psnr` | Peak signal to noise ratio in decibels. Above 40 a difference is hard to see. Null for equal pictures. |
| `ssim` | Structural similarity after Wang et al. (2004), 1 for equal pictures. It follows form more than brightness. |
| `exposureStops` | Mean luminance in linear light. One stop is twice the light. |
| `contrastRatio` | Spread of the luma against the other's. |
| `colorCast` | CIELAB `a` (redder above zero, greener below) and `b` (yellower, bluer) of the mean colour. Exposure does not change it. From about 2 on it shows side by side. |
| `shift` | Pixels by which the content lies right of (`x`) and below (`y`) the other, from phase correlation, and how `sure` that is. Null when nothing matches. |

`material.measure` gives the same tone numbers for one picture. `film.compare` adds `summary`, `psnr`, `ssim` and the others to each display frame that is not equal.

Require `conditionsMatch` before you apply a tolerance. For sweep tiles it covers the profile, device, browser, jitter, resolution, exposure, tick, lens, seed, seat and commands. `sweep` in the reply gives the build, candidate, simulation digest and frame of each side, so you can check yourself which inputs were meant to differ. Old tiles without this metadata count as incompatible. Compare the tiles, not only the contact sheet.

## Reproduce the check

Use a matching browser player and CLI build. The browser harness needs Node, Playwright and WebGPU. Run from the engine workspace.

```sh
./scripts/with-env venom test --release packages/engine/src/diagnostics_tests.blood
./scripts/with-env venom test --release targets/author-worker/src/gpu_diagnose_tests.blood
python3 tests/plugins/visual_diagnostics.py --engine ./pe --out target/inspection-check
```

The test authors and animates a skinned character behind a foreground screen in a new blank project. It verifies the occluder and projected denominator with raw depth and ID samples, audits joint positions and navigation, checks an authored ground gap, tests mismatched ticks, and compares the retained state and camera before and after capture. It exercises MCP pixel reads and a scripted light study with passing and deliberately failing material references. Review `proof.json`, `sheet.png` and `lights.png` in the chosen output directory. These are private test outputs and stay outside the exported game.
