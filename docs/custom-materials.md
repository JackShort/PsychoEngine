# Custom programmable materials

PsychoEngine provides first-class **Master Materials** (`Material`), zero-compile **Material Instances** (`MaterialInstance`), and reusable WGSL **Material Functions** (`MaterialFunction`) stored directly in the project (`materials`, `materialInstances`, `materialFunctions`). Authored materials participate natively in PBR shading (opaque and masked Masters via a decoupled 32 B/sample thin G-buffer + unified lighting pass; translucent, `Deep`/`Living`/`Hair`, and specialized surfaces via lazy forward shading), World Position Offset (`vertex`) displacement, clearcoat/sheen slabs, shadows, alpha cutouts, translucency, virtual textures, and deterministic 60 Hz gameplay overrides — and materials that hold still can be stored as texture assets with `material.bake`.

Run `pe guide materials` for a quick interactive summary, or `pe describe material.<op>` for exact JSON schemas. For built-in PBR surface families (`clearcoat`, `glass`, `skin`, `hair`, `fabric`, `foliage`, `eye`), relief maps, and per-actor overrides, see [Surface response](materials.md). For full-screen compute and linear post-processing chains, see [Author a WebGPU pass](graphics.md).

## Core concepts

| Concept | Project table | Compiled WGSL? | Purpose |
| --- | --- | --- | --- |
| **`Material`** (Master Material) | `materials` | Only if `surface`, `mask`, or `vertex` is set (per-Master cached) | Defines blending (`opaque`, `masked`, `translucent`), base PBR properties, optional `shading` slabs, up to 64 typed named `params`, imported `functions`, optional WGSL `surface` / `mask` / `vertex` (WPO) hooks, and `maxDisplacementMeters`. |
| **`MaterialInstance`** (child variant) | `materialInstances` | **No (zero compile)** | Lightweight data-only child inheriting its `parent` Master Material's shader and parameter schema while overriding parameter values, `maxDisplacementMeters`, or PBR/blend properties. |
| **`MaterialFunction`** (WGSL helper) | `materialFunctions` | Linked on import | Pure typed WGSL helper function imported by one or more Master Materials via `functions`. Supports transitive helper calls with cycle detection; helpers free of fragment-only sampling/derivatives are marked `vertexSafe: true` and work in `vertex` hooks too. |

- **Pairwise disjoint IDs:** IDs across `materials`, `materialInstances`, and imported `"surface"` assets in `assets` must be unique and non-colliding.
- **Pure-data PBR materials:** A `Material` without `surface`, `mask`, or `vertex` is a pure-data PBR material. It compiles zero WGSL, adds zero shader cost, and renders through base `main.wgsl` directly.
- **Per-Master compilation & decoupled opaque G-buffer (lifted 64-master cap):** Each unique programmable Master Material compiles its own lean `ShaderModule` and minimal `RenderPipeline` subset cached by BLAKE3 `shaderFingerprint`. Opaque and masked Masters compile only the lighting-free `custom_gbuf.wgsl` thin G-buffer shader and share a single unified `custom_resolve` lighting pass; translucent/`Deep`/`Living`/`Hair` Masters compile forward pipelines lazily on demand. The legacy 64 programmable Master Material cap is lifted; active instances share one parameter table, which grows with what is on screen.
- **Deterministic identifiers:** Function names and material parameter names must be valid non-reserved ASCII WGSL identifiers (`[A-Za-z_][A-Za-z0-9_]*`, up to 64 chars, not `_`, not starting with `__`, not a WGSL keyword/predeclared type, and not colliding with `oe_*` stdlib or internal prefixes).

## Authoring commands

All material authoring operations are available through `pe`, MCP (`material_*`), and the `calls` of a Venom script. Edits accept `base`, `requestKey`, and optional `dryRun` / `stage`, and can be batched atomically in `scene.patch`.

| Operation | Role |
| --- | --- |
| `material.validate` | Preflight a `Material`, `MaterialFunction`, or `MaterialInstance` through structural checks and Naga WGSL compilation without mutating the project. Returns `valid`, `programmable`, `hasVertex`, `blend`, `operationsPerPixel`, `operationsPerVertex`, `maxDisplacementMeters`, `shaderFingerprint`, and packed `paramLayout` (plus `vertexSafe` on functions in project validation). |
| `material.set` | Create or replace a Master `Material` in `materials`. |
| `material.instance` | Create or replace a data-only `MaterialInstance` in `materialInstances` inheriting from `parent` (zero shader compile). |
| `material.function` | Create or replace a reusable WGSL `MaterialFunction` in `materialFunctions`. |
| `material.presets` | List or install the starter library of 4 `MaterialFunction`s and 9 programmable `Material`s (including 3 WPO presets: `wind_flag`, `magma_wave`, `breathing_membrane`). |
| `material.bake` | Store a `Material` or `MaterialInstance` as a project `"surface"` texture asset (`512`, `1024`, `2048`, `4096` or `8192`, optional `virtual: true` and cutout flags). One with `surface` or `mask` code needs the native player and a graphics card. |
| `material.inspect` | Inspect stored `materials`, `materialInstances`, and `materialFunctions`, including resolved parameter values, packed `paramLayout`, references, and static op costs. |
| `material.remove` | Remove a `Material`, `MaterialInstance`, or `MaterialFunction`. Rejects removal if another material, instance, terrain layer, or entity still references it unless updated together in `scene.patch`. |

### End-to-end authoring example

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    let surface = std.json.encode(r#"
        var o = oe_surface(p);
        let mask = patina_band(p.position, params.noise_scale) * params.patina_amount;
        o.base = mix(params.metal_color, params.patina_color, mask);
        o.roughness = mix(0.28, 0.86, mask);
        o.metallic = mix(0.92, 0.05, mask);
        o.normal_tangent = oe_bump_height(mask, p.uv, 0.18);
        return o;
    "#)
    let bronze = r##"{
        "blend":"opaque", "roughness":0.34, "metallic":0.9, "functions":["patina_band"],
        "params":{
          "metal_color":{"kind":"color","default":"#b87a3d"},
          "patina_color":{"kind":"color","default":"#3d7a68"},
          "patina_amount":{"kind":"scalar","default":0.35,"min":0,"max":1},
          "noise_scale":{"kind":"scalar","default":1.8,"min":0.1,"max":32}
        },
        "surface":SURFACE
    }"##.replace("SURFACE", surface)

    .Ok(r##"{"calls":[
      {"op":"material.function","args":{"id":"patina_band","function":{
        "params":[{"name":"p","type":"vec3f"},{"name":"scale","type":"f32"}], "returns":"f32",
        "body":"return smoothstep(0.35, 0.72, oe_fbm3(p * scale, 4u));",
        "description":"World-space patina mask in [0, 1]."}}},
      {"op":"material.validate","args":{"id":"weathered_bronze","material":BRONZE}},
      {"op":"scene.patch","when":"$calls.1.valid","args":{"ops":[
        {"op":"material.set","id":"weathered_bronze","material":BRONZE},
        {"op":"material.instance","id":"aged_statue_bronze","instance":{
          "parent":"weathered_bronze","params":{"patina_amount":0.82,"patina_color":"#2f6b5c"}}},
        {"op":"create","id":"statue_plinth","at":[0,0.5,0],"components":{
          "Visual":{"kind":"box","size":[1.5,1,1.5],"material":"aged_statue_bronze"}}}
      ]}}
    ],"return":{"revision":"$revision","valid":"$calls.1.valid",
      "opsPerPixel":"$calls.1.operationsPerPixel","layout":"$calls.1.paramLayout"}}"##.replace("BRONZE", bronze))
}
```

Save it as `bronze.venom` and run it with `pe --session "$SID" script.run bronze.venom --key bronze-1`. The first call defines a reusable WGSL helper. The second checks the Master Material. If it is valid, the third commits the Master, a zero-compile child instance and an entity that uses it in one edit.

### Schema reference

**`Material` fields** (`materials.<id>`):

| Field | Type / Range | Default | Meaning |
| --- | --- | --- | --- |
| `blend` | `"opaque" \| "masked" \| "translucent"` | `"opaque"` | Pipeline routing and alpha-cutout mode. |
| `cutoff` | `f32` in `[0, 1]` | `0.5` (`masked`), `0.0` (else) | Alpha test threshold used in coverage and shadow cutout passes. |
| `twoSided` | `bool` | `false` | Flips shading normals on back faces. Back faces draw with either value, except those of a surface that [bends the scene](#bending-the-scene): they draw only with `true`. |
| `noFog` | `bool` | `false` | The fog of the air leaves the surface as it is. For dark smoke, a painted sky or a sign that has to read from far away. Mist and smoke volumes in front of it still show. Needs `blend: "translucent"` without `onSurface`, also in its instances. |
| `solidFade` | `bool` | `false` | While the opacity of its actor is below one, the surface thins out in a fine grain, which the filter over time turns into an even fade. It keeps its depth, its decals and its full light, nothing shows its inside, and it costs no more than before. For vehicles, people and props that appear or leave. Without it a solid surface is drawn like glass for as long as it fades. Needs `blend: "opaque"` or `"masked"`. |
| `unlit` | `bool` | `false` | True unlit short-circuit (`CGBUF_UNLIT` / `custom_unlit`): routes `o.base` into additive emission, skips snow, projected decals, wetness darkening, and all sun/lamp/DDGI/IBL/coat/sheen lighting (zero dielectric Fresnel leak), outputting pure emission + aerial fog. |
| `shading` | `Shading` object | none | Optional surface family (`standard`, `clearcoat`, `glass`, `skin`, `hair`, `fabric`, `foliage`, `eye`) and composable `coat`/`sheen`/`blendMask` slabs. |
| `baseSurface` | `"surface"` asset ID | none | Optional imported `"surface"` asset sampled as incoming `p.base`, `p.normal`, `p.roughness`, `p.metallic`, `p.opacity`. |
| `color` | `#RRGGBB` | none | Base albedo color multiplier. |
| `bounceColor` | `#RRGGBB` | none | The colour that bounced light and traced reflections take from the surface. They can't run `surface` code, and otherwise take the mean of its pictures times the vertex colours. Give it when the code makes a colour of its own, and always when it reads vertex colours as data: a wall of veins whose green channel holds their thickness lights the floor green without it. The tint of the actor still counts. |
| `roughness` | `f32` in `[0, 1]` | none | Base roughness factor. |
| `metallic` | `f32` in `[0, 1]` | none | Base metallic factor. |
| `opacity` | `f32` in `[0, 1]` | none | Base opacity / coverage factor. |
| `emission` | `f32` in `[0, 100000]` | none | Base emissive strength multiplier. |
| `wetness` | `f32` in `[0, 1]` | none | Rain wetness response multiplier (`0` stays dry in rain). |
| `repeat` | `f32` in `[0.001, 1024]` | none | UV tiling multiplier. |
| `params` | map of `ParamSpec` (up to 64, in 16 rows) | `{}` | Declared typed parameters exposed as `params.<name>` in WGSL and overridable on instances or at 60 Hz. |
| `functions` | `string[]` | `[]` | `MaterialFunction` IDs imported into this material's WGSL scope (transitive dependencies resolve automatically). |
| `surface` | ASCII WGSL (`<= 262,144` B) | none | Fragment surface body `(p: MaterialInput, params: OEParams) -> MaterialOutput`. |
| `maskSpace` | `"world"` &#124; `"bind"` &#124; `"fitted"` | `"world"` | Coordinate space of `p.position` in both `mask` and `surface`. Local spaces require a masked master with an explicit mask. Bind uses the original model vertex. Fitted includes shape changes before skinning. Both keep the texture's own alpha test and the master's cutoff. Instances inherit the master's blend and cutoff. |
| `maskOnOverride` | boolean | `false` | A local master can leave the original appearance intact until the actor overrides a parameter. Both fragment hooks activate together. Requires parameters and excludes vertex, unlit and two-sided overrides. |
| `mask` | ASCII WGSL (`<= 262,144` B) | none | Lightweight cutout mask body `(p: MaterialInput, params: OEParams) -> f32` for coverage and shadow passes when `blend: "masked"`. |
| `vertex` | ASCII WGSL (`<= 262,144` B) | none | World Position Offset (WPO) vertex body `(v: VertexInput, params: OEParams) -> VertexOutput`. |
| `maxDisplacementMeters` | `f32` in `[0, 1000]` | none | Maximum WPO displacement radius in metres. Clamps `length(o.offset)` on the GPU and inflates CPU frustum/shadow culling bounds. Overridable on `MaterialInstance` and preview candidates. |
| `description` | `string` | none | Human-readable summary. |

**`MaterialInstance` fields** (`materialInstances.<id>`): requires `parent` (a Master `Material` ID) plus any optional subset of `blend`, `cutoff`, `twoSided`, `unlit`, `shading`, `baseSurface`, `color`, `bounceColor`, `roughness`, `metallic`, `opacity`, `emission`, `wetness`, `repeat`, `maxDisplacementMeters` (`f32` in `[0, 1000]`), `params` (map of `<name>: value` validated against the parent's `ParamSpec`), and `description`.

**`MaterialFunction` fields** (`materialFunctions.<id>`): `params` (array of up to 16 `{ name, type }` entries where `type` is `"f32" | "vec2f" | "vec3f" | "vec4f" | "u32" | "bool"`), `returns` (same WGSL type set), `body` (ASCII WGSL up to `262,144` bytes), and optional `description`. Project validation reports `vertexSafe: true` when the function (and its transitive callees) uses only pure vertex-safe helpers and zero screen-space derivatives.

## Saving a material as textures (`material.bake`)

`material.bake` stores a `Material` or `MaterialInstance` as a `"surface"` texture asset in `assets`, in one revision with its file:

- **What it takes:** `color`, `roughness`, `metallic`, `opacity`, and the pictures of `baseSurface` with their normals. Without a `roughness` or `metallic` of its own, the material keeps those of the pictures. `tileScale` repeats those pictures. `wetness` says how wet the scene is, 0 if left out, and the material's own `wetness` scales it as it does in rain.
- **Shader code:** the native player (`./scripts/native.sh`) paints a material with `surface` or `mask` code on the graphics card. It compiles this one shader and draws no scene. Params, `MaterialFunction`s, `surface` params, `oe_*` helpers and derivatives (`dpdx`, `dpdy`, `fwidth`) work as in a scene, and `o.opacity` becomes the alpha. `p.seconds` is 0, `p.position` is `(u, 0, v)` and `p.vertex_color` is white. `o.ao` darkens the color, as it does for an imported surface.
- **Without a player or a card:** a material with code is refused with `missing_player` or `no_graphics_card`, and nothing is stored. The other materials need neither.
- **Directions:** `p.uv` is `(0, 0)` in the upper left corner of the texture, `u` grows to the right and `v` downwards. On a [decal](lighting-depth.md#decals) `u` grows along the box's +X and `v` along its +Z, so on a wall that the box's −Z points up, `v = 0` is at the top.
- **What it leaves out:** emission, and the shape from `vertex` code. The answer says `unavailable` if the material glows. Set `emission` on the material that uses the baked surface.
- **Resolution and virtual streaming:** `edge` is `512` (default), `1024`, `2048`, `4096` or `8192`. Pass `virtual: true` with `1024` or `2048` to stream bordered tiles through the [virtual texture cache](virtual-texturing.md). `4096` and `8192` always stream as virtual tiles.
- **Cutouts:** a `blend: "masked"` material gets the cutout flag with its `cutoff`, and smaller levels that keep its coverage. The baked surface then works on foliage cards and terrain `cover`.

Bake when a look has to serve as a `"surface"` asset, such as for terrain layers and decals, when its code costs too much in each frame, or when you want 4K tile streaming. Keep a material live when it moves, changes from gameplay, or depends on the view or on its place in the world.

```sh
# Store a darker, wet version of an imported brick surface as a 2K virtual surface
pe --session "$SID" material.set --base "$REV" --id wet_brick \
  --material '{"baseSurface":"brick","color":"#8a8a8a","roughness":0.7,"wetness":0.6}' --key wet-brick-1
pe --session "$SID" material.bake --base "$REV2" --id wet_brick_tex --material wet_brick \
  --edge 2048 --virtual true --wetness 1 --key bake-wet-brick-1
```

Once baked, assign `"wet_brick_tex"` anywhere a `"surface"` asset is accepted — `Visual.material`, `Terrain.surfaces`, decals, or another material's `baseSurface` / `surface` parameter.

## Binding materials everywhere

Any surface-accepting slot in the engine resolves IDs uniformly across imported `"surface"` assets, Master `Material`s, and `MaterialInstance`s.

### `Visual.material` and per-slot `Visual.materials`

Set `material` on any non-group `Visual` (`box`, `plane`, `sphere`, `cylinder`, `cone`, `capsule`, `tube`, `torus`, `mesh`, or `model`) to apply one material to the whole piece. For multi-material models, set per-slot overrides in `Visual.materials` (up to 32 slots; forbidden on `kind: "group"`):

```json
{
  "kind": "model",
  "asset": "ruin_arch",
  "materials": {
    "*": "mossy_rock",
    "0": "dark_brick_inst",
    "BronzeTrim": "aged_statue_bronze"
  }
}
```

Slot keys resolve in priority order: `"*"` (wildcard) < zero-based piece index (`"0"`..`"31"`) < exact authored `material_name` (preserved from glTF `material.name`, OBJ `usemtl`, FBX material name, and USD material prim name).

### Procedural geometry & modeler

All procedural geometry tools bind `Material` and `MaterialInstance` IDs directly:

- **`geometry.generate`:** Set `recipe.appearance.material` (and optional `appearance.materials`, `repeat`, `shading`, `roughness`, `metallic`, `opacity`, `emission`, `wetness`) on swept, repeated, junction, polygon, or indexed meshes:
  ```json
  {
    "sweep": { "curve": { "kind": "linear", "points": [[0, 0, 0], [0, 0, -12]] }, "profile": [[-1.5, 0], [1.5, 0]], "segments": 12 },
    "appearance": { "material": "animated_puddles", "repeat": 2.0 },
    "collision": true
  }
  ```
- **`geometry.interior`:** Set `material` (plus optional `color`, `roughness`, `metallic`, `uvMeters`, `shading`, `opacity`, `emission`) inside any named `SurfaceStyle` under `blueprint.materials` (`floor`, `wall`, `ceiling`, `stairs`, or custom room/wall style keys):
  ```json
  {
    "materials": {
      "floor": { "material": "dark_brick_inst", "uvMeters": [2, 2] },
      "wall": { "material": "triplanar_weathered", "roughness": 0.8 },
      "glass_panel": { "material": "hologram_energy", "opacity": 0.45 }
    }
  }
  ```
- **`geometry.instance`:** Supply a `Material` or `MaterialInstance` on `recipe.visual` (via `material` / `materials`) or inside the referenced `recipe.prefab`.
- **`geometry.pcg`:** Assign materials on the source prefabs spawned by `spawnPrefab`, or specialize individual nodes with `overrides` targeting `Visual.material` / `Visual.materials`. See [Procedural geometry](geometry.md).

### Imported models (`settings.materials.<slot>.material`)

Assign a `Material` or `MaterialInstance` directly to named slots of an imported glTF/GLB, FBX, OBJ, or USD model via `settings.materials.<slot>.material` during `asset.import` or `fab.import` (stored on the cooked piece as `materialRef`):

```json
{
  "kind": "model",
  "id": "shrine",
  "path": "assets/shrine.glb",
  "settings": {
    "visual": true,
    "materials": {
      "StoneBase": { "material": "mossy_rock" },
      "EnergyCore": { "material": "hologram_energy" }
    }
  }
}
```

**Authored slot names are preserved across rebuilds and reimports** (from glTF `material.name`, OBJ `usemtl`, FBX material name, and USD material prim name), so `settings.materials.<slot>.material`, `Visual.materials.<slot>`, and runtime `actors.<id>.materials.<slot>` continue targeting the exact same slot when the source mesh is updated.

### Terrain (`Terrain.surfaces`)

Terrain tile roles (`ground`, `trail`, `variation`, `rock`, `shore`) accept any `"surface"` asset, `Material`, or `MaterialInstance` in `material`. Terrain `cover` entries require either an alpha-cutout `"surface"` asset or a resolved `Material` / `MaterialInstance` with `blend: "masked"` (such as `foliage_cutout`):

```json
{
  "surfaces": {
    "ground": { "material": "animated_puddles", "meters": 4.0 },
    "rock": { "material": "mossy_rock", "meters": 6.0 },
    "cover": [
      { "material": "foliage_cutout", "density": 3.0, "height": [0.18, 0.42] }
    ]
  }
}
```

### 60 Hz gameplay overrides

Gameplay scripts can animate custom material parameters deterministically at 60 Hz in two ways:

1. **Shared material/instance overrides (`f.material_params`):** Updates declared named parameters on any `Material` or `MaterialInstance` across all surfaces using it.
2. **Per-actor / per-slot overrides (the actor's `materials` field):** Specializes named parameters on a single actor or material slot alongside standard PBR/slab overrides (`tint`, `roughness`, `coatWeight`, `uvOffset`, etc.).

```venom
@derive(std.Json)
struct Shared { shield_holo_inst: Holo }
@derive(std.Json)
struct Holo { intensity: f32, glow_color: str }

@derive(std.Json)
struct Slots { GlassShield: Slot }
@derive(std.Json)
struct Slot { params: Glass }
@derive(std.Json)
struct Glass { intensity: f32, pulse_speed: Option<f32> }

fn show_charge(mut f: pe.Frame, charge: f32, alarm: bool, core_heat: f32) {
    // Update named parameters on a Material or MaterialInstance globally
    f.material_params(Shared { shield_holo_inst: Holo {
        intensity: 1.5f32 + 2.0f32 * charge
        glow_color: if alarm { "#ff3b30" } else { "#22d3ee" }
    } })
    // Specialize one actor's material slot independently (.None resets a single param)
    f.set_field("reactor_core", "materials", Slots { GlassShield: Slot { params: Glass {
        intensity: core_heat * 6.0f32, pulse_speed: .None
    } } })
}
```

For one number, `f.set_material_param("reactor_core", "GlassShield", "intensity", value)` does the same without text.

- **Validation & determinism:** `materialParams` validates every key and value atomically against the target material's declared `ParamSpec` (type, `min`/`max` bounds, and surface asset existence); an invalid edit aborts the tick cleanly without mutating state. Both paths canonicalize `-0.0` to `+0.0` and round-trip deterministically through snapshots, recordings, seek, replay, and hot-reload pruning.
- **Interpolation:** Numeric (`scalar`, `vec2`, `vec3`, `vec4`) and `color` overrides interpolate smoothly between 60 Hz simulation ticks (`color` interpolates in linear RGB); `surface` bindings snap cleanly on tick boundaries.
- **Clearing:** Pass `null` for an individual parameter name to revert it to its authored default; pass `null` for an entire slot of the actor's `materials` to clear that slot's override.

### Zero-commit preview sweeps (`candidate.materialParams` & `candidate.materialInstances`)

Iterate on material look-dev in `render.capture` or `render.sweep` without committing project revisions, re-cooking meshes/textures, or recompiling WGSL shaders by passing `candidate.materialParams` and/or `candidate.materialInstances`:

- **`candidate.materialParams`** overrides declared parameter values on existing `MaterialInstance`s or Master `Material` defaults temporarily in the private preview worker. Every override is validated against the master's `ParamSpec` (type and `min`/`max`).
- **`candidate.materialInstances`** overlays data fields on an existing `MaterialInstance` (`color`, `roughness`, `metallic`, `opacity`, `emission`, `wetness`, `repeat`, `maxDisplacementMeters`, `shading`, `baseSurface`, `blend`, `cutoff`, `twoSided`, `unlit`, and key-by-key `params` where `null` clears an override back to the parent default; `parent` cannot change), or defines a temporary preview instance by supplying `parent` referencing an existing Master `Material`. WGSL fields (`surface`, `mask`, `vertex`, `functions`) are not accepted in preview candidates so every trial stays on the zero-compile `ReloadTier::Materials` uniform-only fast path.

```sh
# Try a patina intensity and instance properties with zero commits and zero shader recompiles.
# "patina_color": null reverts it to the parent default.
pe --session "$SID" render.capture --camera hero_cam --resolution '[640,360]' --key patina-15 --candidate '{
  "materialParams": {
    "weathered_bronze": {"noise_scale": 2.4},
    "aged_statue_bronze": {"patina_amount": 0.15}
  },
  "materialInstances": {
    "aged_statue_bronze": {"roughness": 0.42, "params": {"patina_color": null}}
  }
}'
```

Repeat it with other values and keys, for example 0.5 and 0.9. `image.id` in the answer names the picture and `candidate` what it tried. A candidate can also hold `scripts`, `state` and `exposure`. The native player draws it, and nothing of it is saved.

## WGSL authoring contract

### Input, output, and `oe_surface(p)`

Each programmable Master Material compiles its own lean shader with unnumbered entry helpers:

- `surface`: `fn oe_custom_surface(p: MaterialInput, params: OEParams) -> MaterialOutput`
- `mask`: `fn oe_custom_mask(p: MaterialInput, params: OEParams) -> f32` (returns coverage in `[0, 1]`; if a `masked` programmable material omits `mask`, coverage and shadow passes fall back to `oe_custom_surface(p, params).opacity`)
- `vertex`: `fn oe_custom_vertex(v: VertexInput, params: OEParams) -> VertexOutput` (World Position Offset; see below)

Start every `surface` body with `var o = oe_surface(p);` to initialize all output channels from the incoming PBR state and leave slab overrides untouched (`-1.0` sentinels).

```wgsl
struct MaterialInput {
    base: vec3f,         // linear base albedo (baseSurface * tint/color)
    normal: vec3f,       // world-space shading normal
    geo_normal: vec3f,   // world-space geometric normal
    position: vec3f,     // world space in metres unless maskSpace selects model coordinates
    uv: vec2f,           // scaled texture coordinates
    view_dir: vec3f,     // unit vector from surface toward camera
    roughness: f32,      // incoming roughness
    metallic: f32,       // incoming metallic
    ao: f32,             // incoming ambient occlusion
    opacity: f32,        // incoming opacity / coverage
    seconds: f32,        // presentation clock in seconds
    wetness: f32,        // effective surface wetness in [0, 1]
    vertex_color: vec4f, // interpolated vertex color / tint RGBA
}

struct MaterialOutput {
    base: vec3f,            // linear RGB albedo, clamped to [0, 1]
    normal_tangent: vec3f,  // tangent-space normal perturbation; default (0, 0, 1)
    normal_world: vec3f,    // non-zero replaces shading normal directly in world space
    roughness: f32,         // clamped to [0.04, 1.0]
    metallic: f32,          // saturated to [0, 1]
    ao: f32,                // saturated to [0, 1]
    emission: vec3f,        // additive linear HDR emission, clamped to [0, 64]
    opacity: f32,           // saturated to [0, 1] (translucency or fallback mask coverage)
    coat_weight: f32,       // < 0 leaves authored coat unchanged; >= 0 overrides in [0, 1]
    coat_roughness: f32,    // < 0 leaves authored coat unchanged; >= 0 overrides in [0, 1]
    sheen_weight: f32,      // < 0 leaves authored sheen unchanged; >= 0 overrides in [0, 1]
    sheen_roughness: f32,   // < 0 leaves authored sheen unchanged; >= 0 overrides in [0, 1]
    transmission: vec3f,    // light that passes, per colour; < 0 leaves it to the surface
}

struct OETexSample {
    base: vec3f,           // linear RGB albedo
    alpha: f32,            // coverage / alpha
    normal_tangent: vec3f, // tangent-space unit normal
    roughness: f32,        // roughness in [0, 1]
    metallic: f32,         // metallic in [0, 1]
}
```

`p` holds the surface as the engine would shade it. Where the model or `baseSurface` has maps of its own, their colour, roughness and normal map are in `p` already, and `normal_tangent` is laid on top of `p.normal`. A program that samples the same normal map and returns it there counts it twice, and the relief looks too strong. Leave `normal_tangent` alone in that case, or give the model no surface if the program must sample the maps itself, such as at a place that it has moved.

A [streamed world](streaming.md) moves its origin with the player. `position` and `object_origin` leave that out, so a pattern made from them stays on its wall: they count from where the level opened. To keep their millimetres they start over every 16,384 m, so choose a period that divides it if a pattern must continue there. Don't compare them with a place that a script passes in a parameter, which is in the frame of its tick.

### Light that passes

Set `o.transmission` to let light of the sun and of lamps with a [shadow map](local-shadows.md) through a surface, each of red, green and blue by its own share from 0 to 1. What is behind the surface is lit in that colour, and so is the mist. A surface whose code never names it blocks the light as its opacity says, and [glass](lighting-depth.md#coloured-light-behind-glass) colours it by its own tint.

```wgsl
var o = oe_surface(p);
let lead = step(0.94, max(fract(p.uv.x * 4.0), fract(p.uv.y * 4.0)));
o.base = mix(params.glass, vec3f(0.02), lead);
o.transmission = params.glass * (1.0 - lead);
return o;
```

It counts for the whole piece: of a closed pane, only the side towards the lamp is asked. It works for any `blend` and family, and only for pieces that cast shadows. It has no effect on the view through the surface, which `opacity` and the family decide. Beyond the near [cascade](lighting-depth.md#sun-shadow-cascades) of the sun the surface casts the shadow that it has without it. The code runs in the view of the light, to which `p.view_dir` points.

### World Position Offset (`vertex` & `maxDisplacementMeters`)

Set `vertex` on a Master `Material` to displace mesh vertices in world space across thin G-buffer and forward rendering, depth prepass, and shadow passes. Every `vertex` body runs inside `fn oe_custom_vertex(v: VertexInput, params: OEParams) -> VertexOutput`. Start every `vertex` body with `var o = oe_vertex(v);` (which initializes `offset = vec3f(0.0)` and `normal_world = vec3f(0.0)`). A Master Material can define `vertex` alone (keeping standard PBR fragment shading) or combine `vertex` with `surface` / `mask`.

```wgsl
struct VertexInput {
    position: vec3f,       // world-space position after skinning/morph/foliage sway (metres, as in `MaterialInput`)
    local_position: vec3f, // model-space position after morph targets (metres)
    normal: vec3f,         // world-space vertex normal
    uv: vec2f,             // scaled/transformed texture coordinates
    vertex_color: vec4f,   // raw vertex color RGBA
    object_origin: vec3f,  // world-space instance origin
    seconds: f32,          // presentation clock in seconds (current or previous frame)
    wind: f32,             // active weather wind intensity
    vertex_index: u32,     // @builtin(vertex_index)
}

struct VertexOutput {
    offset: vec3f,         // world-space displacement added to position (clamped to maxDisplacementMeters when > 0)
    normal_world: vec3f,   // non-zero replaces world-space shading normal (normalized); (0, 0, 0) keeps mesh normal
}
```

- **Bounds & GPU clamping (`maxDisplacementMeters`):** Valid in `[0.0, 1000.0]` on `Material` and overridable on `MaterialInstance` and on preview `candidate.materialInstances`. When `> 0.0`, the vertex shader clamps `length(o.offset)` to `maxDisplacementMeters` (preserving direction) and the CPU inflates frustum and shadow culling bounds by the same margin so displaced vertices never pop out of view or clip shadows. Always set `maxDisplacementMeters` to at least your maximum expected displacement when authoring `vertex` WPO.
- **Exact TAA velocity vectors:** The `visual` vertex pass (both thin G-buffer and forward) automatically evaluates `oe_custom_vertex` twice — once for the current frame and once for the previous frame (using previous transform/morph state and previous-frame `seconds`, with identical `maxDisplacementMeters` clamping) — producing exact per-vertex motion vectors (packed into `gbuf1.x` as FP16 velocity for deferred opaque Masters) for TAA and motion blur without ghosting.
- **Depth prepass parity:** `visual_depth` applies the exact same `oe_custom_vertex` displacement algebra so the main forward pass matches the depth prepass under `Equal` depth testing cleanly.
- **Shadows & dynamic cache invalidation:** Shadow caster vertex passes (`visual_near`, `visual_far`, and local shadow atlas passes) run the same WPO offset so displaced silhouettes cast accurate animated shadows, and active WPO objects automatically invalidate dynamic shadow caches so stale shadows never linger.
- **Vertex-stage constraints:** `vertex` hooks may call only `Both`-stage `oe_*` helpers and `vertexSafe` `MaterialFunction`s. Fragment-only helpers (`oe_sample`, `oe_triplanar`, `oe_bump_height`, `oe_depth_fade`, `oe_near_fade`, `oe_bend_scene`), screen-space derivatives (`dpdx`, `dpdy`, `fwidth`), `discard`, and texture sampling are rejected at validation time. A Master Material can still list both fragment-only helpers (used in `surface`/`mask`) and pure helpers (used in `vertex`) in `functions` — vertex validation only pulls functions transitively referenced by `vertex`.

```venom
// Author a swaying cloth banner with WPO + zero-compile instance override
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    let vertex = std.json.encode(r#"
        var o = oe_vertex(v);
        let pin = clamp(v.uv.x, 0.0, 1.0);
        let phase = v.uv.x * 16.0 - v.seconds * params.speed * max(0.35, v.wind);
        let ripple = sin(phase) * params.amplitude * pin * pin;
        o.offset = normalize(v.normal + vec3f(0.0, 0.0, 1e-6)) * ripple;
        return o;
    "#)
    let surface = std.json.encode(r#"
        var o = oe_surface(p);
        o.base = params.cloth_color * (0.9 + 0.1 * oe_fbm2(p.uv * 8.0, 3u));
        o.sheen_weight = 0.35;
        o.sheen_roughness = 0.65;
        return o;
    "#)
    let banner = r##"{
        "blend":"opaque", "twoSided":true, "roughness":0.82, "maxDisplacementMeters":0.45,
        "params":{
          "cloth_color":{"kind":"color","default":"#b8292f"},
          "amplitude":{"kind":"scalar","default":0.22,"min":0,"max":1},
          "speed":{"kind":"scalar","default":4,"min":0,"max":20}
        },
        "vertex":VERTEX, "surface":SURFACE
    }"##.replace("VERTEX", vertex).replace("SURFACE", surface)

    .Ok(r##"{"calls":[
      {"op":"material.validate","args":{"id":"storm_banner","material":BANNER}},
      {"op":"scene.patch","when":"$calls.0.hasVertex","args":{"ops":[
        {"op":"material.set","id":"storm_banner","material":BANNER},
        {"op":"material.instance","id":"gale_banner","instance":{
          "parent":"storm_banner","maxDisplacementMeters":0.8,
          "params":{"amplitude":0.55,"speed":7.5,"cloth_color":"#1e4d8c"}}}
      ]}}
    ],"return":{"revision":"$revision","vertexOps":"$calls.0.operationsPerVertex",
      "pixelOps":"$calls.0.operationsPerPixel","fingerprint":"$calls.0.shaderFingerprint"}}"##.replace("BANNER", banner))
}
```

### Named typed `params.<name>`

Parameters declared in `Material.params` are packed deterministically (sorted by key name) into `vec4f` rows in the uniform parameter table and unpacked automatically into the strongly typed `params` struct:

| `kind` | JSON value form | WGSL type in `params.<name>` | Packed lanes | Validation / Notes |
| --- | --- | --- | --- | --- |
| `"scalar"` | `number` | `f32` | 1 | Finite within `±1e6`; checked against optional `min`/`max`. |
| `"vec2"` | `[x, y]` | `vec2f` | 2 | Each component finite within `±1e6` and optional `min`/`max`. |
| `"vec3"` | `[x, y, z]` | `vec3f` | 3 | Each component finite within `±1e6` and optional `min`/`max`. |
| `"vec4"` | `[x, y, z, w]` | `vec4f` | 4 | Each component finite within `±1e6` and optional `min`/`max`. |
| `"color"` | `"#RRGGBB"` or linear `[r, g, b]` | `vec3f` | 3 | `#RRGGBB` converts via gamma-2 linear; linear `[r, g, b]` allows HDR values in `[0, 64]`. |
| `"surface"` | `""` or imported `"surface"` asset ID | `u32` | 1 | Pass to `oe_sample` or `oe_triplanar`. Empty `""` packs sentinel `2016u` (samples as neutral white, roughness `0.5`, metallic `0.0`). |

### Built-in `oe_*` standard library reference

All 28 helpers are predeclared: 22 pure helpers (`Both`) are available in `vertex`, `surface`, `mask`, and `MaterialFunction` bodies, while 6 helpers (`Fragment only`) require screen-space derivatives, texture sampling or the scene behind a pixel and are available only in fragment hooks (`surface`, `mask`, and fragment-only `MaterialFunction`s).

| Category | Signature | Stage | Behavior |
| --- | --- | --- | --- |
| **Init** | `oe_surface(p: MaterialInput) -> MaterialOutput` | `Both` | Initializes `MaterialOutput` from `p` with `normal_tangent = (0, 0, 1)`, `normal_world = (0, 0, 0)`, `emission = (0, 0, 0)`, and `-1.0` coat/sheen sentinels (for `surface`). |
| | `oe_vertex(v: VertexInput) -> VertexOutput` | `Both` | Initializes `VertexOutput` with `offset = (0, 0, 0)` and `normal_world = (0, 0, 0)` (for `vertex` WPO). |
| **Hashes** | `oe_hash1(x: f32) -> f32` | `Both` | Deterministic 1D hash in `[0, 1)`. |
| | `oe_hash2(p: vec2f) -> f32` | `Both` | Deterministic 2D-to-1D hash in `[0, 1)`. |
| | `oe_hash22(p: vec2f) -> vec2f` | `Both` | Deterministic 2D-to-2D hash in `[0, 1)^2`. |
| | `oe_hash3(p: vec3f) -> f32` | `Both` | Deterministic 3D-to-1D hash in `[0, 1)`. |
| | `oe_hash33(p: vec3f) -> vec3f` | `Both` | Deterministic 3D-to-3D hash in `[0, 1)^3`. |
| **Noise & FBM** | `oe_noise2(p: vec2f) -> f32` | `Both` | Smooth 2D value noise in `[0, 1]`. |
| | `oe_noise3(p: vec3f) -> f32` | `Both` | Smooth 3D value noise in `[0, 1]`. |
| | `oe_fbm2(p: vec2f, octaves: u32) -> f32` | `Both` | Rotated 2D fractal Brownian motion in `[0, 1]` (`octaves` clamped to `1u..=8u`). |
| | `oe_fbm3(p: vec3f, octaves: u32) -> f32` | `Both` | 3D fractal Brownian motion in `[0, 1]` (`octaves` clamped to `1u..=8u`). |
| | `oe_ridged_fbm2(p: vec2f, octaves: u32) -> f32` | `Both` | 2D ridged multifractal FBM in `[0, 1]` (`octaves` clamped to `1u..=8u`). |
| **Patterns** | `oe_voronoi2(p: vec2f) -> vec3f` | `Both` | 2D Voronoi returning `vec3f(dist_to_center, dist_to_edge, cell_id)`. |
| | `oe_voronoi3(p: vec3f) -> vec2f` | `Both` | 3D Voronoi returning `vec2f(dist_to_center, cell_id)`. |
| | `oe_checker(uv: vec2f, scale: f32) -> f32` | `Both` | 2D checkerboard pattern (`0.0` or `1.0`). |
| | `oe_brick(uv: vec2f, ratio: vec2f, mortar: f32) -> vec3f` | `Both` | Staggered running-bond bricks returning `vec3f(brick_mask, row, brick_hash)`. |
| | `oe_stripes(x: f32, duty: f32, softness: f32) -> f32` | `Both` | Smooth periodic stripes in `[0, 1]` with `duty` in `[0, 1]` and edge `softness`. |
| **Normals & Bump** | `oe_blend_normals(a: vec3f, b: vec3f) -> vec3f` | `Both` | Reoriented Normal Mapping (RNM) blend of two tangent-space normals. |
| | `oe_bump_height(height: f32, uv: vec2f, strength: f32) -> vec3f` | `Fragment only` | Fragment screen-space derivative bump mapping (`dpdx`/`dpdy`) turning scalar `height` into a tangent-space normal (`strength` clamped to `[-8, 8]`). |
| | `oe_bump_from_grad(dh_du: f32, dh_dv: f32, strength: f32) -> vec3f` | `Both` | Analytic tangent-space normal from explicit height gradients `dh_du`, `dh_dv` (`strength` clamped to `[-8, 8]`). |
| **Utility** | `oe_fresnel(n: vec3f, v: vec3f, power: f32) -> f32` | `Both` | Grazing rim factor `pow(1 - clamp(dot(n, v), 0, 1), max(power, 0.01))`. |
| | `oe_rotate_uv(uv: vec2f, angle: f32) -> vec2f` | `Both` | Rotates `uv` counter-clockwise by `angle` radians. |
| | `oe_remap(x: f32, in_lo: f32, in_hi: f32, out_lo: f32, out_hi: f32) -> f32` | `Both` | Clamped linear remap from `[in_lo, in_hi]` to `[out_lo, out_hi]`. |
| **Scene** | `oe_depth_fade(metres: f32) -> f32` | `Fragment only` | `0` where a translucent surface touches the opaque scene behind it, rising to `1` once the scene lies `metres` farther away along the view axis. Always `1` in an opaque or masked material, in the first-person layer and in a bake. See [Soft edges](#soft-edges-near-the-scene). |
| | `oe_near_fade(metres: f32) -> f32` | `Fragment only` | `0` at the lens, rising smoothly to `1` once a translucent surface lies `metres` in front of it along the view axis. Always `1` in an opaque or masked material, in the shadow of a surface and in a bake. See [Flying through smoke](#flying-through-smoke). |
| | `oe_bend_scene(metres: vec2f)` | `Fragment only` | Shows what lies behind a translucent surface, smoke and glass included, shifted by `metres`, measured at the surface to the right and up in the view. Does nothing in an opaque or masked material, in the first-person layer, in a bake or with `refraction: false`. See [Bending the scene](#bending-the-scene). |
| **Sampling** | `oe_sample(slot: u32, uv: vec2f) -> OETexSample` | `Fragment only` | Samples a `surface` parameter (`params.<surf>`) at `uv` with gradient-filtered mip selection. |
| | `oe_triplanar(slot: u32, p: vec3f, n: vec3f, scale: f32, sharpness: f32) -> OETexSample` | `Fragment only` | World-space triplanar projection of a `surface` parameter blended by `|n|^sharpness`. |

> **Forbidden in `vertex` hooks:** Screen-space derivatives (`dpdx`, `dpdy`, `fwidth`), `discard`, texture sampling (`oe_sample`, `oe_triplanar`, or direct texture intrinsics), `oe_bump_height`, and any `MaterialFunction` with `vertexSafe: false`.

### Soft edges near the scene

A card of smoke, dust or fire that cuts through the ground shows a hard line where they meet. Multiply its opacity by `oe_depth_fade` and it thins out over the last metres instead:

```wgsl
var o = oe_surface(p);
let s = oe_sample(params.sheet, p.uv);
o.emission = s.base * params.light;
o.opacity = s.alpha * oe_depth_fade(1.5);
return o;
```

The other way round, `1.0 - oe_depth_fade(0.3)` lights a shield or the shore of a pool where it meets the scene.

Only opaque surfaces count as the scene: two translucent surfaces do not fade against each other. The setting `refraction: false` leaves the fade alone.

Fog, clouds and the ambient occlusion of the scene stop at a translucent surface. It gets the air between itself and the lens, by its opacity, so a cloud of smoke keeps its colour when a distant field and a wall close by stand behind it. Where several such surfaces lie over one another, the pixel gets the air before their mean distance.

### Flying through smoke

A flat card right in front of the camera fills the whole picture, and it is gone in the next one, once the camera has passed it. `oe_near_fade` takes it away over the last metres. Give a card a length of about a third of its width, but no less than the camera covers in ten pictures. What has faded away needs no work, so leave before the expensive part:

```wgsl
var o = oe_surface(p);
let near = oe_near_fade(4.0);
if near <= 0.0 { o.opacity = 0.0; return o; }
let s = oe_sample(params.sheet, p.uv);
o.emission = s.base * params.light;
o.opacity = s.alpha * near * oe_depth_fade(1.5);
return o;
```

The engine's own particles do this by themselves.

### Bending the scene

The pressure wave of an explosion and the air above a fire are seen only by how they distort what lies behind them. `oe_bend_scene` shifts that picture, and needs no opacity of its own:

```wgsl
var o = oe_surface(p);
let d = p.uv - vec2f(0.5);
let r = length(d);
let rim = exp(-pow((r - params.radius) / 0.03, 2.0));
oe_bend_scene(vec2f(d.x, -d.y) / max(r, 1e-3) * rim * params.strength);
o.opacity = 0.0;
return o;
```

The value is what the last call in the hook passed. A shift that would leave the frame fades out over the last 3% of it, and one that lands on something in front of the surface keeps the straight view. The frame stops before each such surface and copies the picture so far, so transparent surfaces behind it shift along with the scene and those in front of it stay where they are. Particles draw later and are not shifted. Both sides of a closed shape would read the same copy, so without `twoSided` the far side does not draw. With it, the side that draws last shows. Each bending surface in view costs one copy of the picture and one more render pass. `family: "glass"` bends the view by its own index of refraction and ignores the call.

### Bounded loops and `// oe:repeat`

Two deterministic iteration mechanisms are permitted:

1. **Constant-bound `for` loops:** Allowed when the loop variable is `u32` or `i32` with a constant initializer, constant upper bound, constant positive increment (`>= 1`), no counter mutation inside the body, no integer overflow, trip count `<= 1,024`, and nested loop iteration product `<= 65,536`:
   ```wgsl
   var acc = 0.0;
   for (var i = 0u; i < 6u; i += 1u) {
       acc += oe_noise2(p.uv * f32(i + 1u));
   }
   ```
2. **Compile-time unrolling (`// oe:repeat N i`):** Expands into `N` scoped blocks `{ const i: u32 = 0u; ... }` for `1 <= N <= 1,024`, up to nesting depth `2` (no shadowing of outer repeat variables, expanded shader `<= 2 MiB`):
   ```wgsl
   var acc = 0.0;
   // oe:repeat 4 i
   acc += oe_noise2(p.uv * f32(i + 1u));
   // oe:end
   ```

### Validator safety rules & validation output

Every `MaterialFunction` and programmable `Material` is validated standalone (including a synthetic `@vertex` entry-point check for `vertex` hooks) and linked individually per Master Material into `main.wgsl` through Naga (deduplicated by `shaderFingerprint`) before commit:

- **Validation report fields:**
  - On `Material`: `valid`, `programmable`, `hasVertex`, `blend`, `operationsPerPixel`, `operationsPerVertex`, `paramLayout`, optional `maxDisplacementMeters`, and a 64-hex-char BLAKE3 `shaderFingerprint` (for programmable masters).
  - On `MaterialFunction` (project validation): `valid`, `operationsPerPixel`, and `vertexSafe` (`true` when the function and all transitive callees pass pure vertex-stage validation).
- **Warnings:** `warnings` in the reports of `material.validate`, `material.set`, `material.function`, `gpu.validate` and `project.validate` lists what compiles and may still go wrong on some computers, with a `rule`, a `path` and what to do instead.
  - `shader.cost`: The material counts more than 250,000 operations for each pixel, given in `operationsPerPixel`. That is about 40 ms a frame on an RTX 4090 Laptop GPU where the material fills a 2560 × 1440 picture. The loop limits allow several hundred times as much, and a driver resets the card when one draw runs for about two seconds. Use fewer turns, or `material.bake`.
  - `shader.lost_store`, with `line` and `column`: With Vulkan, a value stored in a component that the shader picks while it runs (`v[k] = x`) can get lost without an error. Write `v.x` or `v.y` by name, use an array, or pick the whole vector: `v = select(v, vec3f(x), vec3u(0u, 1u, 2u) == vec3u(k));`. The counter of a loop up to a number is fine as an index.
- **Source bounds:** Non-empty ASCII WGSL up to `262,144` bytes (`256 KiB`) per body, with no `@` attributes.
- **Names:** Words that WGSL reserves, such as `from`, `filter` or `target`, can't name a variable. The answer names the word.
- **No `discard`:** Calling `discard` inside `surface`, `mask`, or `vertex` is rejected. For alpha cutouts, set `blend: "masked"` (with `cutoff`, default `0.5`) and return coverage in `[0, 1]` from `mask` (or `o.opacity` from `surface`) so the engine tests coverage consistently across forward, ID, and shadow passes.
- **Vertex-stage purity:** `vertex` hooks reject `dpdx`/`dpdy`/`fwidth`, `discard`, texture sampling (`oe_sample`, `oe_triplanar`), `oe_bump_height`, and non-`vertexSafe` functions.
- **No recursion:** Direct and mutual call cycles across `MaterialFunction`s are rejected.
- **No unbounded loops:** `while`, `loop`, dynamic upper-bound `for`, mutating loop counters, or trip counts above `1,024` are rejected.
- **Pure shader scope:** No extra function declarations, module-scope constants, global variables, bindings, overrides, or entry points. No barriers, atomics, storage texture writes, workgroup operations, direct texture ops (use `oe_sample` / `oe_triplanar` in fragment hooks), ray queries, or subgroup ops.
- **Complexity caps:** At most `512` mutable local variables and control-flow nesting depth `<= 64`.

## Starter presets (`material.presets`)

Install ready-to-use building blocks and reference materials via `material.presets`. All presets pass structural validation and full Naga compilation with zero external asset dependencies.

### Starter functions (4)

All 4 starter functions are pure (`vertexSafe: true`) and usable in both fragment (`surface`/`mask`) and `vertex` WPO hooks.

| Name | Signature | Description |
| --- | --- | --- |
| `slope_mask` | `(n: vec3f, bias: f32, sharpness: f32) -> f32` | World-up slope mask in `[0, 1]` controlled by bias and edge sharpness. |
| `height_blend` | `(mask: f32, height: f32, contrast: f32) -> f32` | Height-contrast blend mask letting secondary layers fill crevices before ridges. |
| `rain_ripples` | `(uv: vec2f, seconds: f32, scale: f32) -> f32` | Tileable animated concentric raindrop ripple height in `[0, 1]`. |
| `edge_pulse` | `(n: vec3f, v: vec3f, seconds: f32, speed: f32) -> f32` | Animated Fresnel grazing-angle pulse factor in `[0, 1]`. |

### Starter materials (9)

| Name | Blend / Flags | Imported functions | Key parameters | Best used as |
| --- | --- | --- | --- | --- |
| `procedural_brick` | `opaque` | — | `brick_color`, `mortar_color`, `tiling`, `mortar_width`, `bump_strength`, `color_variation` | Static tileable clay brick with mortar recess bump & AO. |
| `mossy_rock` | `opaque` | `slope_mask`, `height_blend` | `rock_color`, `moss_color`, `moss_amount`, `slope_bias`, `noise_scale`, `bump_strength` | Live world-space stone with slope/crevice moss and velvety sheen (`sheen_weight`). |
| `triplanar_weathered` | `opaque` | `slope_mask`, `height_blend` | `albedo_surface`, `grime_color`, `scale`, `sharpness`, `grime_amount`, `bump_strength` | Live triplanar-projected surface with world-space grime streaks and RNM detail bump. |
| `animated_puddles` | `opaque` | `slope_mask`, `rain_ripples` | `puddle_level`, `ripple_scale`, `ripple_strength`, `puddle_tint` | Live dynamic puddles with animated raindrop ripples and glossy clearcoat (`coat_weight`). |
| `hologram_energy` | `translucent`, `twoSided`, `unlit` | `edge_pulse` | `glow_color`, `core_color`, `intensity`, `scan_density`, `pulse_speed`, `base_opacity` | Live translucent unlit hologram with pulsing Fresnel edges and scrolling scanlines. |
| `foliage_cutout` | `masked` (`cutoff: 0.5`), `twoSided`, `shading: { family: "foliage" }` | — | `leaf_color`, `tip_color`, `vein_color`, `leaf_scale`, `bump_strength` | Two-sided masked foliage blade with fast `mask` cutout, veins, and relief (live or baked). |
| `wind_flag` | `opaque`, `twoSided`, `vertex` WPO (`maxDisplacementMeters: 0.5`) | — | `color`, `stripe_color`, `amplitude`, `frequency`, `speed` | Two-sided wind-rippled cloth banner pinned along `uv.x == 0` with woven fabric sheen. |
| `magma_wave` | `opaque`, `vertex` WPO (`maxDisplacementMeters: 0.35`) | — | `crust_color`, `lava_color`, `amplitude`, `scale`, `speed`, `glow_intensity` | Slow volcanic magma crust heave along world normals with glowing molten Voronoi fissures. |
| `breathing_membrane` | `translucent`, `twoSided`, `vertex` WPO (`maxDisplacementMeters: 0.25`) | — | `base_color`, `iridescent_color`, `amplitude`, `rate`, `vein_scale`, `base_opacity` | Organic translucent pulsing membrane with radial normal displacement and iridescent Fresnel coat. |

## Pipeline architecture, thin G-buffer & compile telemetry

Programmable materials compile through a decoupled material/lighting pipeline and per-Master BLAKE3 cache designed for fast live iteration, zero forward/deferred visual drift, and zero overhead on standard scenes:

### Decoupled opaque thin G-buffer + unified lighting pass

- **Lean lighting-free opaque Master shaders (`custom_gbuf.wgsl`):** Standard opaque and masked programmable Master Materials (`blend: "opaque" | "masked"`, `Program::Plain` — including `Standard`, `Clearcoat`, `Foliage`, `Fabric`, `unlit`, clearcoat/sheen slabs, bump/triplanar, decals, snow, and WPO `vertex` displacement) compile ONLY the lean lighting-free material shader `custom_gbuf.wgsl` (~758 lines vs ~2,793 lines plus lighting, shadow, GI, and ray-query includes in `main.wgsl` — **~2.5× fewer WGSL lines and ~4–6× faster shader compilation** per Master Material).
- **Lighting-environment invariance:** Per-Master opaque G-buffer pipelines are completely invariant to lighting and environment toggles (`ForwardFeatures`, `ray_queries`, `rtt`, `signals.{normals, scatter, indirect}`), so enabling ray-traced reflections, live RTT cameras, or scene signal buffers never recompiles opaque custom Masters.
- **Thin G-buffer layout (100% core WebGPU, 0 extra features, lazy 0 B VRAM when unused):** Allocated lazily only when opaque/masked custom Masters are drawn, packing all material channels into **2 × `Rgba32Uint` = 32 B/sample** (256 bits/sample, strictly within WebGPU's baseline `max_color_attachment_bytes_per_sample = 32` limit):

  | Target | Channel | Packing & contents |
  | --- | --- | --- |
  | `gbuf0` (`@location(0)`) | `.x` | Reverse-Z depth bits (`0u` = empty pixel sentinel, eliminating depth read/write hazards so resolve runs directly inside `Pass::Forward`). |
  | | `.y` | 2×16-bit signed octahedral world shading normal `n`. |
  | | `.z` | Perceptual linear `sqrt(base)` RGB8 + `ao`8. |
  | | `.w` | `rough`8 / `metal`8 / Tokuyoshi-Kaplanyan `spec_var`8 / `wetness`8. |
  | `gbuf1` (`@location(1)`) | `.x` | FP16 screen-space velocity (exact WPO, skinned, and camera motion). |
  | | `.y` | IEEE shared-exponent RGB9E5 HDR emission (`[0, 65408]`). |
  | | `.z` | `coat_weight`8 / `coat_roughness`8 / `sheen_weight`8 / `sheen_roughness`8. |
  | | `.w` | 2×8-bit signed octahedral geometric normal `gn` (bits `0..15`) \| `reactive`8 (bits `16..23`) \| 8 material flags (bits `24..31`: `CGBUF_UNLIT`, `CGBUF_CANOPY`, `CGBUF_ORGANIC`, `CGBUF_ALLOW_LIGHT`, `CGBUF_HAS_COAT`, `CGBUF_HAS_SHEEN`, `CGBUF_FABRIC`, `CGBUF_CLOTH`). |

- **Unified lighting pass (`@fragment fn custom_resolve` in `main.wgsl`):** Compiled **once** per lighting environment and shared across every opaque/masked custom Master Material. Runs inside `Pass::Forward` immediately before `vis_resolve`, reusing `@binding(50)` / `@binding(51)` (`vis_gbuf0` / `vis_gbuf1`, 0 new binding slots, keeping `vis_resolve + rays` strictly at `<= 7/8` storage buffers) and calling the exact shared `shade_lit_surface(...)` PBR lighting math (sun and local shadows, DDGI, IBL, native ray-traced reflections, clearcoat, Charlie sheen, aerial fog, indirect G-buffer output for SSGI/SSR, and diagnostic debug views — **zero forward/deferred visual drift**).
  - Verified bindings: `custom_resolve` binds **4 storage buffers (5 with `+rays`)**, **9 sampled textures**, **3 samplers**, and **3 uniforms**; `custom_gbuf_surface` binds **1 storage (2 with virtual tiles)**, **3 sampled (6 with detail+virtual)**, **1 sampler (2 with virtual)**, and **2–4 uniforms**. See [Binding budget](binding-budget.md).
- **True `unlit: true` parity:** Both deferred (`CGBUF_UNLIT`) and forward (`custom_unlit`) paths short-circuit before snow accumulation, projected decals, wetness darkening, and all sun/lamp/DDGI/IBL/coat/sheen evaluation — eliminating dielectric Fresnel specular leak and outputting pure emission + aerial fog.
- **Deferred thin G-buffer for custom opaque first-person viewmodels (0 extra VRAM):** Opaque and masked `Program::Plain` custom first-person viewmodels also route through `custom_gbuf.wgsl` + unified `custom_resolve` rather than compiling forward `main.wgsl` pipelines (`forwardPipelines == 0`). After `Pass::Compose` finishes reading the world frame, the viewmodel pass reuses `Targets.custom_gbuf` (cleared and rasterized against the isolated `viewmodel_depth` buffer) and resolves directly into the viewmodel color target with **0 B extra VRAM**.
- **Lazy forward fallback only when needed:** Forward `main.wgsl` pipelines are compiled lazily on demand only for custom surfaces that require forward evaluation: translucent Masters (`blend: "translucent"`, world and viewmodel), `Deep` / `Living` / `Hair` families (`skin`, `hair`, `eye`, relief POM — world and viewmodel), terrain ground custom masters, and rare tinted-slab, UV2 lightmapped, or live RTT pieces.

### Per-Master caching, hot-reload & compile telemetry

- **Zero overhead on base `main.wgsl`:** Base `main.wgsl` contains zero custom shader code and never rebuilds when custom materials are added, edited, or removed.
- **Minimal per-Master pipelines:** Each unique programmable Master Material compiles its own switch-free `ShaderModule` and only the minimal `RenderPipeline` subset it actually uses (e.g., thin G-buffer, depth/shadow/cutout, or lazy forward/translucent variants matching its hooks and exact auto-layout bindings).
- **BLAKE3 `shaderFingerprint` caching & selective hot-reload:** Compiled Master modules and pipelines are keyed by their 64-hex-char BLAKE3 `shaderFingerprint` (computed over the transitive `MaterialFunction` closure, parameter packing layout, and `surface`/`mask`/`vertex` bodies — excluding default values, `MaterialInstance`s, blend/cull flags, `maxDisplacementMeters`, and unrelated materials):
  - Editing Master B never recompiles Master A or base `main.wgsl`.
  - Undoing a WGSL edit hits the in-memory LRU cache in **0 ms**.
  - Editing `MaterialInstance` fields, named parameters, or `maxDisplacementMeters` (including preview `candidate` sweeps) performs a zero-compile uniform upload only.
- **Compile & path telemetry for performance budgeting:** Inspect `renderer.report()["customMaterials"]` (or live swap / headless `load_scene` status replies) to budget shader compilation, inspect deferred vs forward routing, and verify cache hits:

| Telemetry field | Scope | Meaning |
| --- | --- | --- |
| `pipelinesRebuilt` | top-level | `true` if any GPU render pipeline (base or custom) was compiled during the load or swap. |
| `basePipelinesRebuilt` | top-level | `true` only if base `main.wgsl` pipelines rebuilt (`false` on custom-material-only edits). |
| `customMastersCompiled` | top-level | Number of unique programmable Master Materials freshly compiled (cache misses). |
| `customMastersCached` | top-level | Number of programmable Master Materials reused directly from the BLAKE3 fingerprint cache (0 ms hits). |
| `customCompileMs` | top-level | Wall-clock milliseconds spent compiling custom Master shader modules and pipelines. |
| `deferredOpaqueMasters` | top-level | Number of active programmable Master Materials compiled onto the decoupled thin G-buffer path. |
| `deferredResolveReady` | top-level | `true` when the shared unified `custom_resolve` lighting pipeline is compiled and ready for the active environment. |
| `dxilCache` | top-level | Windows Direct3D 12 first-launch DXIL disk-cache telemetry (hits, misses, unsigned skipped blobs, compile/read timings; folder controlled by `PSYCHOENGINE_SHADER_CACHE`). |
| `path` | per-master | Routing mode for this Master: `"deferred"` (thin G-buffer only), `"forward"` (forward `main.wgsl` only), or `"hybrid"` (both, e.g., an opaque Master also used on a `Deep`/`Living`/`Hair` surface, terrain ground, lightmapped/RTT piece, or translucent instance). |
| `gbufPipelines` | per-master | Number of lean `custom_gbuf.wgsl` thin G-buffer pipelines compiled for this Master. |
| `forwardPipelines` | per-master | Number of forward `main.wgsl` pipelines compiled lazily for this Master (`0` for pure deferred opaque/masked Masters, including `Program::Plain` first-person viewmodels). |

## Budgets and WebGPU portability

| Budget | Limit | Notes |
| --- | --- | --- |
| Programmable Master Materials | **No hard 64-master cap** | Each programmable Master (`surface`, `mask`, or `vertex`) compiles independently into the BLAKE3 pipeline cache; active instances share one parameter table. Pure-data PBR `Material`s compile zero WGSL. |
| `MaterialInstance`s | Zero compile cost | The materials and instances of a project may take `2,048` rows (`vec4f`) of the parameter table together. Values that actors change at run time come on top. |
| `MaterialFunction`s | **1,024** per project | Up to `16` params per function; topologically ordered at link time; pure helpers automatically marked `vertexSafe: true`. |
| Parameters per `Material` | **64**, in **16** rows of four numbers | They fill the rows in the order of their names and none spans two rows: 64 scalars fit, or 16 colors with a scalar each. An actor's slot (`actors.<id>.materials.<slot>.params`) takes 64 as well. |
| `maxDisplacementMeters` | `0.0..=1000.0` m | Optional on `Material` and `MaterialInstance`; clamps GPU WPO displacement length and inflates CPU frustum/shadow culling bounds. |
| Parameter table | **None in practice** (a storage buffer of `vec4f` rows, 128 MiB in a browser) | Bound at `@group(0) @binding(16)` (`OEMaterialParamTable`), shared across masters, instances and 60 Hz updates. It starts at 32 KiB and doubles when a frame needs more, so any number of actors can have `materials.<slot>.params` of their own. Only the rows in use are uploaded. |
| Thin G-buffer (opaque custom) | **32 B/sample** (`2 × Rgba32Uint`) | Lazy 0 B VRAM when unused; reused by `Program::Plain` opaque/masked first-person viewmodels after `Pass::Compose` (0 extra VRAM); fits core WebGPU `max_color_attachment_bytes_per_sample = 32`; `custom_resolve` reuses `@binding(50)` / `@binding(51)` with 0 new binding slots. |
| Extra storage buffers | **1**, for the shaders of programmable Masters that have parameters | Keeps `vis_resolve+rays` at **7/8** storage buffers (`custom_resolve+rays` at **5/8**) and stays inside baseline WebGPU limits (16 sampled textures, 16 samplers, 8 storage buffers, 4 storage textures, 12 uniform buffers) with zero optional device features. See [Binding budget](binding-budget.md). |
| Per-body WGSL source size | **256 KiB** (`262,144` bytes) | Expanded `// oe:repeat` limit: `2 MiB`. |
| Baseline overhead when unused | **0** | Base `main.wgsl` is always unmodified with zero custom shader, binding, or digest overhead. |

## Verification & compile benchmarks

### Chromium WebGPU browser E2E (`wasm32`)

The browser smoke test (`tests/fixtures/custom-materials.venom` + `tests/e2e/custom-materials.mjs`) authors a scene covering deferred opaque PBR, masked alpha cutouts (`blend: "masked"`), animated World Position Offset (`vertex` WPO), true `unlit: true` (zero dielectric Fresnel leak), and translucent (`blend: "translucent"`) custom materials, then verifies rendering, animation, zero WebGPU validation errors, and deferred/forward telemetry in Chromium's `wasm32` WebGPU runtime across both `standard` and `compact` profiles:

```sh
python3 scripts/author.py tests/fixtures/custom-materials.venom --out target/custom-materials --browser
node tests/e2e/custom-materials.mjs target/custom-materials
```

### Per-Master compile benchmark & Windows D3D12 DXIL cache

`packages/render/src/game_material_programs_tests.blood` checks that an edit compiles one Master and that taking it back compiles none:

```sh
./scripts/with-env venom test --release packages/render/src/game_material_programs_tests.blood
```

[Windows Direct3D 12 DXIL cold-vs-warm benchmark](platform-checks.md#windows-direct3d-12-dxil-cold-vs-warm-benchmark) has compile times that were measured on a Windows PC with and without a DXIL disk cache.
