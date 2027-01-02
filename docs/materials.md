# Surface response

The renderer shares a material table across browser play and offline frames. Slots run from 0 to 2015, and a browser takes those below 256. The base arrays allocate through the highest occupied slot. Optional 1024 and 2048 maps take two slices each in separate arrays per resolution. A device supporting 256 slices can hold 128 such pairs at each resolution. One texture stores base colour and coverage, another stores tangent-space normal XY, roughness and metal. Emissive maps are independent. Smooth opacity, coverage and instance fades have separate meanings.

## Custom programmable materials & baking

For authored procedural shaders, reusable PBR presets, and texture baking, PsychoEngine provides first-class **`Material`** (Master Material), zero-compile **`MaterialInstance`** (data-only child variant), and reusable WGSL **`MaterialFunction`** assets. The [code of the scene](scene-recipes.md) makes them with `material`, `material_instance` and `material_function`. `material.presets` has plain looks to start from, `material.validate` checks one, and `material.inspect` shows what a project has.

```venom
material("patina", color: "#3d7a68", roughness: 0.8, metallic: 0.1)
material_instance("patina-wet", "patina", roughness: 0.3, wetness: 1.0)
place("plinth", shape(box([1.5, 1.0, 1.5]), material: "patina-wet"), [0.0, 0.5, 0.0])
place("gate", model("gate").painted("patina", slot: "Trim"), [4.0, 0.0, 0.0])
```


- Bind any `"surface"`, `Material`, or `MaterialInstance` ID via `Visual.material`, per-slot `Visual.materials` (`"*"`, piece index, or authored `material_name`), [shapes, copies and buildings](geometry.md) in the code of a scene, terrain (`Terrain.surfaces`), or at model import time via `settings.materials.<slot>.material` (authored slot names stay stable across rebuilds).
- Store a material or instance as a `"surface"` texture asset (512–8192, optional `virtual: true` tile streaming and cutout flags) with `material.bake`. The native player paints those with `surface` or `mask` code on the graphics card.
- Animate named custom material parameters at 60 Hz globally via `materialParams` or per actor/slot via `actors.<id>.materials.<slot>.params`.

See [Custom programmable materials](custom-materials.md) (or run `pe guide materials`) for the complete WGSL contract, built-in `oe_*` stdlib, starting points, and budgets.

## Setting a layer

Attach `shading` to a non-group `Visual`, or give it to a `material` with `shading:`. Set `settings.shading` on an import for all materials or `settings.materials.<name>.shading` for one region. The instance takes precedence. An explicit `{"family":"standard"}` resets a previously layered surface.

To control how much a surface reacts to global rain wetness (`weather.wetness`), set `wetness` in `[0, 1]` (default `1`) on a `Visual`, at top level in `settings.wetness`, per imported material in `settings.materials.<name>.wetness`, or carried in `extras.psychoengine.wetness`. `0` keeps porous materials such as bark matte in heavy rain; intermediate values moderate darkening, roughness reduction, Fresnel reflectance and organic sheen independently across bark, needles, cloth, skin and metal. Pass `null` in import settings to reset a carried value to `1`.

## Dynamic per-instance material overrides

Gameplay scripts and SDK behaviors can adjust individual material slots on any actor instance at 60 Hz via `f.set_field(id, "materials", ...)` without splitting actors or duplicating assets. This works identically across world actors, first-person viewmodels, shadows, GI proxies and the visibility buffer.

```venom
@derive(std.Json)
pub struct State { pub scroll: f32 = 0.0f32 }

@derive(std.Json)
struct Skin { tint: str, wetness: f32, roughness: f32 }
@derive(std.Json)
struct Screen { emissionColor: str, emission: f32, uvOffset: [f32; 2] }
@derive(std.Json)
struct Slots { hands: Skin, screen: Screen }
@derive(std.Json)
struct Metal { metallic: f32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    s.scroll = std.f32.fract(s.scroll + 0.25f32 * f.dt)
    f.set_field("playerHands", "materials", Slots {
        hands: Skin { tint: "#aa1818", wetness: 0.9f32, roughness: 0.25f32 }
        screen: Screen { emissionColor: "#22ff66", emission: 3.5f32, uvOffset: [0.0f32, s.scroll] }
    })

    // A name such as "*" can't be a field. A map takes it.
    let all = std.Map.new<str, Metal>()
    let _ = all.insert("*", Metal { metallic: 0.1f32 })
    f.set_field("tray", "materials", all)
}
```

Slot keys resolve in priority order: `"*"` (wildcard) < piece index (`"0"`..`"31"`) < exact authored material name (preserved from glTF `material.name`, OBJ `usemtl`, FBX material name and USD material prim name). Up to 32 active slots are allowed per actor. Setting a slot to `null` removes that slot's override; setting an individual field to `null` clears just that field back to its authored default; omitted fields stay unchanged.

| Field | Range / Form | Effect |
|---|---|---|
| `tint` | `#RRGGBB` or linear `[r, g, b]` in `[0, 64]` | Multiplies base colour × actor `tint` × override `tint` |
| `emission` | `[0, 10000]` | Multiplies emissive radiance (`emissionColor` if set, otherwise base glow) |
| `emissionColor` | `#RRGGBB` or linear `[r, g, b]` in `[0, 16]` | Overrides linear emissive RGB so even non-emissive surfaces can glow at runtime |
| `opacity` | `[0, 1]` | Multiplies piece opacity; values `< 1` route the piece to the transparent pass |
| `roughness` | `[0, 1]` | Overrides the piece's roughness factor |
| `metallic` | `[0, 1]` | Overrides the piece's metallic factor |
| `wetness` | `[0, 1]` | Explicitly overrides surface wetness independent of global rain (`0` dries in rain, `1` makes surfaces glossy wet indoors) |
| `coatWeight` | `[0, 1]` | Overrides the top clearcoat slab weight dynamically |
| `coatRoughness` | `[0, 1]` | Overrides the top clearcoat slab roughness dynamically |
| `sheenWeight` | `[0, 1]` | Overrides the fuzz / sheen slab weight dynamically |
| `sheenRoughness` | `[0, 1]` | Overrides the fuzz / sheen slab roughness dynamically |
| `uvOffset` | `[u, v]` in `[-1000, 1000]` | Adds a UV translation in tiled texture space (`v.uv * repeat * uvScale + uvOffset`) |
| `uvScale` | `[su, sv]` in `[-1000, 1000]`, `\|s\| >= 1e-4` | Scales piece UVs on top of authored `repeat` |
| `params` | `{ <name>: value \| null }` (up to 16) | Overrides declared named parameters on a bound custom `Material` / `MaterialInstance` for this actor slot (see [Custom programmable materials](custom-materials.md#60-hz-gameplay-overrides)) |

All numeric override fields interpolate smoothly between simulation ticks and round-trip deterministically through snapshots, recordings, seek and replay.

```venom
place("stage", model("facade").shaded(shading("clearcoat", weight: 0.64, roughness: 0.19, ior: 1.49)), [0.0, 0.0, 0.0])
```

| Family | Response |
|---|---|
| `standard` | Base PBR surface, direct and indirect lighting and reflections |
| `clearcoat` | Dielectric reflection, local light and sky with attenuation below the coat |
| `glass` | Transparent pane or solid with angle-dependent opacity, refraction, highlights, fractional GI and [shadows and light that follow the tint](lighting-depth.md#shadows-of-glass) |
| `skin` | [Diffuse light spread under the surface](#skin), two highlight lobes, pore relief and light through thin parts |
| `hair` | [Fibre reflection, transmission and coloured glints](#hair) along a root-to-tip direction, for every light |
| `fabric` | Pigment-tinted grazing sheen and a softer diffuse edge |
| `foliage` | Two-sided light transmission and damped metallic response |
| `eye` | [Cornea refraction onto a deeper iris](#eyes), a darkened limbus and a sharp cornea highlight apart from the sclera |

Each piece uses one family. Weight and layer roughness range from 0 to 1. Defaults are 1 and 0.18. The index of refraction `ior` ranges from 1 to 2.5, default 1.5. The shader uses this value for dielectric reflectance and, on glass, to [bend the view](lighting-depth.md#refraction) of the opaque scene behind it. Layer roughness blurs that view, and the glass colour tints it more along longer paths through the piece. Smooth glass also reflects the opaque scene around it. Retain PBR maps for variation within a surface. All families share one shader.
glTF scalar `KHR_materials_clearcoat`, `KHR_materials_transmission` and `KHR_materials_ior` are read on import. Transmission takes precedence when both optical layers are active. The report warns about separate coat or transmission maps the importer cannot represent. Override or clear the layer using `settings.materials.<name>.shading` with the desired values or `null`.

`conductor: true`, for the `standard` family, lets metal reflect only. Without it a full metal keeps 30 percent of a matte surface's light, which reads well where there is little to reflect but looks painted beside real reflections. `castsShadow: false` keeps the pieces of a material out of every shadow map, whatever their object does. Models from [the modeler](modeler.md) set the first for metal and the second for faint materials other than glass, whose shadow the engine works out from its colour.

## Composable material slabs

Beyond choosing one base `family`, `shading` accepts optional vertically stacked slabs that compose with energy conservation (`base -> sheen -> coat`), packed into the existing dynamic model delta table with zero extra texture or storage buffer bindings:

```venom
let velvet = shading("fabric", weight: 0.7, roughness: 0.55)
    .sheen(0.65, 0.4, [0.9, 0.85, 0.7])
    .coat(0.85, 0.08, ior: 1.55, tint: [1.0, 0.25, 0.2], bumps: 0.15)
    .with(r#"{"blendMask":{"mode":"heightSlope","contrast":0.8,"slopeBias":0.5,"slopeSharpness":0.8,"heightBias":-0.1},
        "displacementScale":0.04,"displacementFrequency":6.0}"#)
place("velvet-car", model("seat").shaded(velvet), [0.0, 0.0, 0.0])
```

- **Top coat (`coat`)**: `{ weight, roughness, ior, tint?, normalScale? }`, in code `.coat(weight, roughness, ior:, tint:, bumps:)`, sits over any base family (`standard`, `fabric`, `skin`, `foliage`, `hair`). Underlying direct, indirect GI, diffuse tint, and specular lobes are attenuated by energy-conserving Fresnel transmittance `(1 - weight * F_coat) * mix(1, tint, weight)` before adding coat specular, reflections, and indirect G-buffer weights for separated SSR & SSGI. `normalScale` blends the coat normal from the smooth geometric normal (`0`) to the mapped base normal (`1`, default).
- **Fuzz / sheen (`sheen`)**: `{ weight, roughness, color }`, in code `.sheen(weight, roughness, color)`, evaluates an Estevez & Kulla Charlie micro-fibre lobe over the base slab and beneath any top coat, attenuating underlying lobes by `1 - weight * max(color) * E_sheen(nv, roughness)` so total reflectance stays `<= 1.0`.
- **Procedural & height-aware blend masks (`blendMask`)**: `{ mode, contrast, slopeBias, slopeSharpness, heightBias }` controls how a secondary material layer (`layerMap`) blends over the primary layer and composes cleanly with runtime `layerBlend` / `layerBlendOffset` overrides. Modes: `"scalar"`, `"height"` (hollows fill before ridges), `"slope"` (world-up normal `n.y` accumulation for snow/moss/dust), `"heightSlope"`, `"vertexR"` (vertex colour red channel without tinting primary albedo), and `"noise"` (world-space macro variation). Secondary layers with 4K virtual tiles stream and sample from the shared virtual tile cache alongside the primary layer with zero extra bindings.
- **Self-shadowed steep POM & micro-displacement**: Standard-profile relief parallax refines the steep linear march with 4 binary bisection steps, fades height smoothly at grazing angles (`nv` horizon fade) and near the sub-pixel reach cutoff to prevent silhouette swimming, and evaluates soft horizon occlusion along the sun tangent vector. Opt-in normal-aligned vertex micro-displacement (`displacementScale` in `[0, 0.25]` m, optional `displacementFrequency` in `[0.5, 32]` cycles/m) offsets vertices identically across forward shading, `Equal` depth prepass, and shadow cascades without UV-seam cracks.

## Tiling and cutouts

`uvMeters:[2,1]` gives a two-by-one-metre tile in local primitive space. Boxes use separate face dimensions. A plane uses X and Z. Cylinders, tubes and cones unwrap their measured perimeter and height and use planar dimensions for the caps. The cone's texture narrows with its surface. `size` contributes to physical tiling. Subsequent instance transforms can stretch the final result. `repeat` multiplies the UVs and defaults to 1. Imported geometry retains its own UV islands. Use the [geometry tools](geometry.md) for splines or arbitrary meshes.

Legacy FBX materials can link an opacity image through `TransparentColor` and roughness through `ShininessExponent`. These auxiliary paths require a matching image name. A named override can supply a file or disable the link with `alpha:null`. The cutout test is distinct from blended transparency. All alpha layers weight colour and response by opacity when downsampling. No separate shadow texture is required.

A cutout keeps its covered area at every mip, at the cutoff its material names. The cooker measures the share of the first level that passes the cutoff, as a bilinear sample would see it, and shifts each smaller level's alpha until the same share passes. The tile records the cutoff as a test level, and the colour, depth, motion, shadow and ID passes all test against that one level. A cutoff of 0.5 cooks as it always did, and tiles cooked earlier read as 0.5. Two more steps keep thin cards whole. Texels outside the triangles of a card are filled from its border for 1/32 of the map's edge before the mips are made, so clear ground does not thin the border. A card seen edge on takes up to four alpha samples along the stretched axis instead of one blurred sample. The alpha test is fixed, so a strand thinner than a pixel is either drawn or not: lashes at 0.055 lose about a quarter of their covered pixels between 1× and 8× reduction, where hair at 0.27 stays within 1%.

A test against a level that differs at every pixel would keep such a strand as a share of its pixels. It was weighed for cards and left out. It needs each mip to hold the share of texels that pass, which the fixed test cannot read, and a tile has one alpha plane. Its noise is about ±50% of a pixel at half coverage in any one frame and only settles across frames, in the colour, depth, shadow and ID passes alike, and a shadow map keeps no history to settle it in. Cards keep the fixed test. [Strands](#strands) use the changing test up close, where the temporal resolve settles it.

The importer recognises masked materials named for leaves, fronds, foliage and grass. `settings.materials.<name>.foliage` can force or suppress that texture flag. Set `cutoff` for a region to a value from 0 to 1. Zero requests opaque treatment.

## Relief maps

A model material can carry three channels besides colour, normal, roughness and metalness: ambient occlusion, height and an anisotropy direction. The importer moves them into a relief map, a second material slot that only the forward program for detailed surfaces reads. A surface without one draws with the plain program and pays nothing for it.

| Channel | From | Used for |
| --- | --- | --- |
| Occlusion | glTF `occlusionTexture` (red), an `_ao` member of a map archive, or `maps.occlusion` | Indirect diffuse light and environment reflections. The sun and lamps are not occluded by it. |
| Height | `extras.psychoengine.height` as `{"index":N}` on the glTF material, or `maps.height` / `materials.<name>.height` naming an image. Red is read, white is the top. | Parallax, or [displacement](#displacement) |
| Anisotropy | `KHR_materials_anisotropy`, or an `anisotropy` setting | [Anisotropy](#anisotropy) |
| Blend mask | The `mask` of a `layer` setting | [Two-layer blend](#two-layer-blend) |
| Scattering and cavity | `scattering` and `cavity` maps on skin | [Skin](#skin) |

Height spans `heightMm` millimetres, 0 to 63.75, default 10, in quarter millimetres. Set it in the import settings for the whole model or for one material, or carry it in `extras.psychoengine`. The height map itself comes from the file, as `extras.psychoengine.height`. `relief: false` keeps occlusion folded into the colour map as it was before and drops height and anisotropy. Skin and hair draw with their own program, which reads no relief map, so their occlusion stays in colour, and a lightmapped material keeps its occlusion in the lightmap; both are warned about when they carry height or anisotropy.

```json
{"visual":true,"materials":{"Wall":{"heightMm":24}}}
```

The relief map takes one more slot (see [what uses them](delivery.md#check-the-asset-and-texture-budget-before-a-build)). Occlusion and the blend mask sit in its colour, height in the lossless fourth channel, and the anisotropy direction and strength in its response. Skin uses the colour's third channel for its scattering and the response's fourth for its cavity, and nothing else. The import report lists `relief.materials` with, per material, `occlusion`, `heightMm` (null without a height map) and `anisotropy` (`strength`, `rotation` and whether it has a `map`), plus `layer` on a material with a second layer and `scattering` and `cavity` on skin.

**Parallax.** The standard profile marches the view through the height field: 8 steps seen head on, up to 32 at a grazing angle, and never more steps than the relief spans pixels. It then traces 8 steps toward the sun and darkens the point by the relief that rises over that ray, softly, so a low sun leaves the shadow of each brick in the joint beside it. The compact profile moves the texture once, by the height under the pixel, and casts no shadow. Neither runs where the whole relief spans less than half a pixel on screen. A view more grazing than 78° moves the texture no further than at 78°. Colour, normal, roughness and metalness are all read at the moved point.

`renderer.report().shading` reports `occlusionMaps` and `parallax` with its `method` (`occlusion`, `offset` or `off`), `steps`, `shadowSteps` and `minimumPx`, and `displacement` with the `pieces` that got finer triangles. A draw switches each off with `shading: {occlusionMaps: false}`, `{parallax: false}` or `{displacement: false}`. `graphics.forwardPrograms` in the report, and `metrics.graphics.forwardPrograms` on the presented player, counts opaque pieces by program, `plain`, `deep`, `living`, `hair` and `coat`, and lists in `clusters` the programs that draw clustered placements. Each program draws only its own placements from the shared cut.

### Displacement

Parallax only moves what is painted on a surface. With `displacement` the heights move the surface itself: stones stand out of the outline of a wall, cover what is behind them and throw shadows. The plugin `pe-displacement` cuts the triangles that a picture draws into finer ones on the graphics card, only as fine as they show on the screen, and moves their corners. Nothing is stored in the asset for it, and the detail follows the camera.

```json
{"visual":true,"materials":{"Wall":{"height":"wall_height.png","heightMm":24,"displacement":true},
  "Rubble":{"height":"rubble_height.png","displacement":{"heightMm":180,"centre":0.5}}}}
```

- `true` moves the surface by the material's `heightMm`. An object can name its own `heightMm`, from 0 to 1,000, and `centre`, the height from 0 to 1 that stays where the model has its surface. It defaults to 0, so everything goes outward. With 0.5, dark goes inward as far as white goes outward.
- `displacement` beside `materials` holds for every material of the model that has a height map. A glTF material can carry it in `extras.psychoengine`.
- The material needs a height map. A normal map should hold the same shape, since light goes by it. Without one, light goes by the slopes of the heights.
- The importer turns such a model into [clusters](clustered-geometry.md), whatever its size, and cuts triangles longer than a metre. The import report lists `relief.materials.<name>.displacement`.
- Corners lie 4 pixels apart at the Standard tier, 3 at High and 2 at Ultra, and never closer than the texels of the heights. A picture that asks for more triangles than there is room for gets coarser everywhere and loses nothing.
- `shading: {displacement: false}` switches it off for one draw, the setting `surfaceDetail` below `high` for a player, and `setting("pluginConfigs.displacement", r#"{"enabled":false}"#)` in the code of a game. The material then draws with parallax.

The graphics card holds about 64 MB for it, half of that in a browser, and only in a level that has such a material. A picture without a displaced piece in view does no work for it. On a laptop RTX 4090 that ran at 780 MHz, a picture of 1600×900 that displaced stone fills took 10.5 ms at Standard, 12.8 ms at High and 13.6 ms at Ultra, where parallax took 5.8 ms. Most of that is the shading of small triangles, so use it where outlines and depth show, and leave parallax on what lies far away or is nearly flat.

What keeps its parallax: the Compact and Mobile profiles, scattered scenery, transparent and cutout materials, skin and hair, material programs, wind, and pieces with a skin or blend shapes. Physics, traced rays and bounced light use the surface without its heights, so give a tall relief a collision shape of its own. Where the two sides of an edge read different places of the texture, as at the corner of a box, the heights fade out to keep the surface closed. A texture that runs on around the corner keeps them.

### Limits

Parallax moves the texture, not the surface: silhouettes stay flat, the depth buffer and shadows cast on other surfaces keep the flat surface, and a cutout's edge is tested where the surface is, not where its texture moved. [Displacement](#displacement) has none of these limits. A cluster cut draws all its pieces with the most detailed program any of them needs. Surface assets imported on their own keep occlusion in their colour; only model materials get a relief map. The anisotropy direction travels in the lossy response channel and can turn by a few degrees. A bundle keeps one relief map per colour map, so two materials that share a colour map must share their relief map, second layer and heights too; the build names the asset that breaks this.

### With other features

- **Virtual tiles.** On a material whose colour streams as [virtual tiles](virtual-texturing.md), parallax marches the relief map, which keeps the conventional array, and reads colour, normal, roughness and metalness from the tiles at the moved point. The shading fixture checks that the moved texture is as sharp as the tiles hold and as far moved as with the array.
- **Area lights.** A [rectangle or tube light](local-shadows.md#area-lights) widens a highlight by its size. A stretched highlight is widened by its own width along the stretch, so it keeps 88% of the energy of the round highlight under the same panel (87% compact), where it kept 44% before. The fixture checks it stays within 0.8 to 1.25 of the round one.
- **Traced reflections.** [Mesh tracing](mesh-tracing.md) skips reflections whose Fresnel weight is under 0.04. A cornea is always traced, whatever its weight, so an eye shows a sharp catchlight of the room. Clearcoats still fall under the cutoff: a coat of weight 1 reflects about 0.04 head on, so it traces only toward grazing angles.

## Two-layer blend

> This engine does not import a second layer. `asset.import` refuses `layer`.

A model material can carry a second layer, such as moss, dust, rust or paint, that covers it where a mask says. The layer has its own colour, normal, roughness and metalness. Set it in the import settings for the whole model (`maps.layer`) or for one material (`materials.<name>.layer`):

```json
{"visual":true,"materials":{"Wall":{"heightMm":24,"height":"wall_height.png",
  "layer":{"color":"moss.png","normal":"moss_normal.png","roughness":0.9,"mask":"moss_mask.png","height":0.6,"sharpness":0.75}}}}
```

| Key | Value |
| --- | --- |
| `color`, `mask` | Images, required. Red of the mask is read: 0 bare, 1 covered. |
| `normal` | An image, optional. |
| `roughness`, `metallic` | An image, or a number 0 to 1. Default 1 and 0. |
| `height` | 0 to 1: how far the material's height draws the layer into hollows before it covers what stands above them. Default 0.5 with a height map, and 0 without one. |
| `sharpness` | 0 to 1: how quickly the edge goes from bare to covered. Default 0.5. |

A glTF file can carry the same object as `extras.psychoengine.layer` on the material, with each image as `{"index":N}`, a texture of the file. The importer cooks the layer as a colour map of its own, one more slot, and puts the mask in the relief map, so a material with a second layer always has a relief map. The import report lists `relief.materials.<name>.layer` with the `maps` it got, `roughness`, `metallic`, `height` and `sharpness`.

Where the mask is 0 the material draws as it would without the layer, and where it is 1 the layer replaces it. Between the two, a point is covered once `mask + height × (mask − material height)` passes one half, softened by the sharpness: mortar joints fill before brick tops. The blend reads the layer at the point parallax moved to, so the layer lies in the hollows the march found. Anisotropy fades under the layer.

`shading.layerBlend` in the report says whether the draw used it, and `shading: {layerBlend: false}` draws the material bare. It is on in every profile.

### Limits

The mask comes from the relief map only. Vertex colour cannot drive the blend: its RGB tints the albedo and its alpha is coverage, cutouts and shadow opacity, and the one spare vertex byte belongs to skin and hair. A vertex mask needs a vertex channel neither uses, and the vertex format is not changed here. The material's colour factor and the piece's tint stay with the first layer. The layer is drawn only by the detailed program, so skin, hair, lightmapped materials and `relief: false` drop it with a warning. The layer keeps the conventional texture sizes and does not stream as virtual tiles. There are two layers, not more, and one mask.

## Anisotropy

Brushed metal and similar finishes reflect light in a highlight stretched across the brushing. `KHR_materials_anisotropy` on a glTF material is read on import: `anisotropyStrength`, `anisotropyRotation` in radians counter-clockwise from the texture's U direction, and `anisotropyTexture`, whose red and green hold a direction and blue a strength. An import can set it, or replace a file's, with `anisotropy` in `maps` or `materials.<name>`: `{"strength":0.8,"rotation":0,"map":"brushed_direction.png"}`, or `null` to clear it.

The standard and clearcoat families take it. Following the extension, roughness along the direction grows toward 1 by the square of the strength, and roughness across it stays. The sun and every lamp use the anisotropic GGX lobe with the same shadowing and Fresnel as the round one, and the environment is read along a normal bent toward the stretched lobe, as in the extension's sample renderer. A clearcoat's own coat stays round over an anisotropic base. `shading.anisotropy` in the report lists the `lights` it applies to, and `shading: {anisotropy: false}` draws the round lobe.

### Limits

One traced ray stands for a narrow lobe. Traced reflections ([mesh tracing](mesh-tracing.md)) therefore fade out for an anisotropic lobe as they do for a round one as wide as it is along its stretch, and the probes give its reflection. One ray there, nearly the same down a whole column of the surface, caught a small bright source in scattered pixels at full strength. On the shading fixture's lamp-lit brushed sphere, pixels more than four times as bright as their neighbours went from 38 to 0 under the lamp and from 4 to 0 under the sun. The reflection of the surroundings changes by 0.180 of its mean with anisotropy, against 0.202 before.

A model draws the direction in its vertex tangent frame (see [Vertex tangents](#vertex-tangents)), so it turns smoothly across triangles. A model without tangents, such as a package written before them, takes the direction from how U and V change across each triangle, and on a coarse curved mesh a strongly anisotropic highlight steps at triangle edges. Skin, hair, glass, fabric and foliage ignore anisotropy.

## Vertex tangents

Normal maps and anisotropy turn in a tangent frame: the unit tangent along the texture's +U and the bitangent up the image, toward −V, as glTF has them. A map's red tilts the normal along the tangent and its green along the bitangent, and an anisotropy direction or `anisotropyRotation` is read in the same frame, counter-clockwise from the tangent. Every model vertex carries the tangent and a handedness that turns `cross(normal, tangent)` into that bitangent, so the frame turns smoothly from triangle to triangle.

Where the tangent comes from:

- glTF `TANGENT` is kept as authored. A primitive drawn with a lightmap layout or a `KHR_texture_transform` has its tangents generated instead, because the authored ones describe other coordinates.
- Everything else is generated when the model is stored, from its final texture coordinates: after any atlas or topology rebuild, before levels are reduced. As in MikkTSpace, each triangle's +U, laid into the plane of the vertex normal, is summed over the triangles around a corner, weighted by the angle each makes there. Corners with the same position, normal and coordinates share one sum, so a seam in colour or joints does not show. Triangles that mirror the texture sum apart, and the side with more angle sets the handedness. A vertex whose triangles have no extent in the texture gets no tangent.
- Procedural `shape` primitives generate theirs when built.
- Static merges and skinned rest-pose bakes turn tangents with the node, and a mirroring node turns the handedness over. Coarse levels and clustered pages keep whole vertices, so they keep the tangent; clustering needed no change.

The vertex stage turns the tangent with the instance or its skin and passes it on, and the surface keeps it in the plane of the final normal, which morphs and deformation may have moved. Parallax still steps along screen gradients. Where a vertex has no tangent, a model falls back to a frame built from screen gradients, which is constant across each triangle and stretches with the texture. Scenery and terrain always use that frame. `shading.vertexTangents` in the report gives `enabled` and `bytesPerVertex`, and `shading: {vertexTangents: false}` draws models with the gradient frame.

Before vertex tangents, a model's normal maps turned in a gradient frame that ran along −U and −V, because WebGPU's `dpdy` points down the screen, so a map's red tilted the normal the wrong way. Anisotropy read its direction along +U and +V, so a non-zero `anisotropyRotation` turned clockwise on the image. Models now read both as glTF defines, in either frame, and so do scenery, terrain and decals: see [Scenery and terrain](#scenery-and-terrain).

### Scenery and terrain

Scenery, terrain and decals read a normal map as models do: red along the texture's +U and green up its image. They have no vertex tangents. Tiled scenery takes its frame from screen gradients, turned over to run along +U; terrain, cliffs and decals lay their maps along the world axes their texture runs along. Before, scenery's gradient frame mirrored red, and terrain, cliffs, the legacy meadow and decals applied green down the image instead of up it. The stone that built-in props of slots 10 and 11 lay over themselves read its map along the screen's axes, so its light turned with the camera; it now uses its texture's frame.

`tests/e2e/normal-frames.mjs` lays one constant normal map, 0.3 along +U and 0.15 up the image, on flat ground with a quarter-turned variation blended over it in patches, under a decal and on a built-in wall's stone. It reads where the shading normal leans at 81 points of each, in both profiles at 960 by 540, and checks the mean angle from where glTF says it should lean:

| Place | Before | After |
| --- | --- | --- |
| Ground and its variation | 96.5° | 0.5° |
| Decal | 54.3° | 1.3° |
| Built-in wall's stone, slot 2 | 125.7° | 1.2° |

The after column reads the same in both profiles. The before column, read in the standard profile, is the same export with the client built from the shader as it was before this change.

What looks different: a normal map with relief that leans one way, such as bricks, planks or ridges, now catches light from the other side; a symmetric or noisy one looks as it did. Models and imported `visual` assets are unchanged. Changed:

- Named surfaces in the slots built-in props use: 2 stone, 3 wood, 4 slate, 5 shingle, 6 plaster, 8 textile and 9 leather and grain, on houses, towers, ruins, walls, tents, fences, bridges and carts. Red turns over.
- Prototype props and actors, which draw their surfaces in slots of their own. Red turns over.
- Terrain's ground, trail, variation, rock, shore and cover tiles, cliffs and the legacy meadow slots 0, 1 and 7. Green turns over.
- Decals that name a surface. Green turns over.
- The stone over prototype parts in slots 10 and 11, whose light no longer turns with the view.

Of the examples, four-banners draws all of these: prototype props such as its arcade, cloister, beech, pavilion, granite and walls, its actor's plate, built-in houses, towers, ruins, walls, tents, fences and the bridge, and meadow terrain. Witchlight's terrain grass and path, and its cover cards, change. After-hours, low-signal and periastron draw surfaces in the fixed slots 0 to 10. Which of their surfaces carry a normal map is in their cooked data, outside the repository.

### Measured

The shading fixture's tangent row holds spheres of 8 rings and 16 segments. `tests/e2e/material-depth.mjs` draws each with the vertex frame and with the gradient frame, in both profiles at 960 by 540:

| Reading | Vertex frame | Gradient frame |
| --- | --- | --- |
| Normal map tilting every normal 20° along +U: mean angle from the true sphere's tilted normal | 1.38° (95th percentile 2.99°) | 8.73° (10.96°) |
| The same tilt along green: mean angle from a tilt up the image | 1.49° | 1.47° |
| Brushed metal (strength 0.9, roughness 0.3): mean difference from the dense sphere's highlight in the same view, over its mean, standard | 0.063 | 0.128 |
| The same, compact | 0.046 | 0.114 |
| Pixel-to-pixel change across the brushed sphere, standard (dense sphere 0.029) | 0.036 | 0.044 |
| The same, compact (dense sphere 0.023) | 0.024 | 0.031 |

The vertex frame follows a coarse sphere within the 8-bit tangent's precision. The gradient frame's error is its constant frame per face and its stretch with the texture: this sphere's U spans twice the distance its V does.

### Cost

A vertex grows from 40 to 44 bytes: four signed bytes, the tangent's direction and its handedness. Weights and tangent share one vertex attribute as two words, because the instance takes locations 6 to 15 and a pipeline reads at most 16. (Vertices have since been [packed](packed-geometry.md), and a tangent takes 0 to 10 bits.) The forward programs pass one more four-component varying.

Measured before and after on two fixtures. Before is `main` at 1c7a6b6, its engine and client; after is this build. The shading rows author the scene as it was before its tangent row, so both builds hold the same models:

| Fixture | Reading | Before | After |
| --- | --- | --- | --- |
| Shading | Brushed sphere package, 5,994 vertices over its two levels | 425,032 bytes | 449,008 bytes (+5.6%) |
| Shading | Eye package | 246,930 bytes | 260,494 bytes (+5.5%) |
| Shading | Exported model pages, raw and gzip | 766,960 and 233,985 bytes | 822,200 and 262,060 bytes |
| Shading | GPU geometry: vertices, indices, instances, joints, morphs and cluster pool | 1,183,268 bytes | 1,238,516 bytes (+4.7%) |
| Clustered relief | Cooked pages, raw and gzip | 3,632,368 and 1,124,910 bytes in 59 pages | 3,882,012 and 1,231,310 bytes in 61 pages |
| Clustered relief | Resident before the eviction phase, Standard | 3,260,376 bytes in 58 pages | 3,490,216 bytes in 60 pages (+7.0%) |
| Clustered relief | Peak geometry buffers, Standard | 14,372,336 bytes | 14,621,988 bytes (+1.7%) |

A package grows by 4 bytes a vertex and keeps its indices, textures and manifest. Clustered pages fill their byte budget sooner, so the relief splits into two more pages and repeats the vertices they share, which is why it grows by a little more than its vertices do. A textured quad grows by 16 bytes.

Forward pass time in milliseconds, median of the frames in each run, Apple M3 Max, Chrome 147 on Metal, 1280 by 720, the same two builds drawing the shading fixture's stages, whose spheres are models without maps. Runs alternate between the builds:

| Stage | Profile | Before | After |
| --- | --- | --- | --- |
| Seven families | standard | 2.228 in all three runs | 2.294 to 2.359 |
| Standard surfaces | standard | 1.638 to 1.704 | 1.704 to 1.769 |
| Seven families | compact | 1.049 to 1.442 | 1.245 to 1.376 |
| Standard surfaces | compact | 1.245 to 1.638 | 1.245 to 1.835 |

In the standard profile every model pays 0.07 to 0.13 ms on this frame for the larger vertex and the extra varying: each run measured the after build one or two of the timer's 0.066 ms steps slower. The compact rows come from four alternating pairs; three earlier pairs changed GPU clock between runs and are left out. Their differences scatter from −0.13 to +0.33 ms, medians +0.10 and +0.03, so no compact cost stands out from the scatter. The frame itself costs nothing: the coarse brushed sphere drew 0.24 ms faster with the vertex frame than with the gradient frame in the standard profile, and 0.02 ms slower in the compact one (see [Profiles and cost](#profiles-and-cost)).

### Limits

- The tangent is stored in signed bytes, steps of about half a degree.
- The atlas bake turns normal maps between flat per-triangle frames, and a model draws with the smooth vertex frame. On a strongly curved chart a baked normal map leans by the difference, at most half the angle between neighbouring faces.
- Morph targets carry no tangent. The tangent is kept in the plane of the morphed normal, which holds where a morph bends the surface and not where it shears the texture across it.
- Hair strands and fibres follow their flow direction, not the tangent.
- Scenery and terrain have no vertex tangents. Their frame is constant across each triangle, from screen gradients or from the axes a tile is laid along, so on a coarse curved surface a normal map steps at triangle edges.

## Eyes

The `eye` family draws an eyeball whose base colour holds the sclera and, centred on the texture, the iris. `iris` is the iris's radius in texture units from the centre, 0.05 to 0.5, default 0.16. `depth` is how far the iris lies under the cornea's apex, as a share of that radius, 0 to 1, default 0.45. `ior` sets the cornea's index of refraction, 1.376 for a human eye; like every family it defaults to 1.5.

```json
{"materials":{"Eye":{"shading":{"family":"eye","iris":0.16,"depth":0.45,"ior":1.376}}}}
```

Over the iris the view refracts at the cornea and travels down to an iris that lies deepest at its centre, so the iris shifts away from the viewer at an angle and the cornea magnifies it a little head on. The rim of the iris darkens into the limbus. The iris is lit on a normal turned toward the eye's axis, which is found from how the surface normal turns across the texture, so it needs no extra data. The cornea is a clear coat of roughness 0.02 on the eyeball's own smooth normal over the iris and limbus: it gives a sharp highlight of the sun and lamps and a sharp reflection, while the iris beneath repeats neither. The sclera keeps the material's own roughness and highlight. MetaHuman eye parts import as this family.

`shading.eyes` in the report says whether the draw used it, and `shading: {eyes: false}` draws an eye as a standard surface.

### Limits

The texture must be centred on the iris and laid out so that U and V turn the normal evenly, as a planar projection along the eye's axis does. There is no caustic on the iris and no light scattered inside the sclera. The cornea's bulge is not modelled in the silhouette.

## Profiles and cost

Relief maps, anisotropy, eyes, the two-layer blend, skin's own maps, wrinkle maps and vertex tangents are on in every profile. The standard profile marches parallax and traces its shadow; the compact profile takes the single offset and no shadow. The Mobile profile renders with the compact settings at a lower resolution. Each can be switched off for one draw, as above.

A piece draws with one of five forward programs: `plain`, `deep` for a piece whose colour map has a relief map and for eyes, `living` for skin, `hair` for hair and `coat` for any other piece under a clear coat. A coat reflects the lamps and the surroundings a second time. The mere code for it slowed every surface down: a room without a coat takes 14.4 ms a frame at 1080p on an M2 Max without that code, and took 17.4 ms with it. A game compiles `coat` when a level has a coated piece, and ahead of time when a script contains the word `coat`, as it can set `coatWeight` on any model. A material program holds the code for its own coat. Only `deep` runs the relief, anisotropy, eye and second-layer code; `living` reads skin's relief map and wrinkle maps. Every program keeps one more branch in each lamp's highlight and in each decal a pixel tests, for anisotropy and decal textures. No texture binding was added: a relief map is a slot in the existing material banks, and each forward program still samples the same number of textures.

See-through pieces have two programs: `transparent_plain` for glass and for faded pieces that `plain` would draw if they were opaque, and `transparent` for the rest. Both show the same picture. With a clear pane that fills a 1080p picture at a slant, a frame takes 30 ms on an M2 Max, and took 39 ms when one program drew everything. On the compact profile it takes 22 instead of 32 ms. A piece of glass without the lean program at hand draws with the other one.

Forward pass time in milliseconds, Apple M3 Max, Chrome 147 on Metal, 1280 by 720, mean of the frames in each run, three runs of each build in alternating order. Both builds draw the shading fixture's two stages as they were before this work, so the frames are the same:

| Stage | Profile | Before | After |
| --- | --- | --- | --- |
| Seven families | standard | 1.81 to 2.07 | 1.77 to 2.07 |
| Standard surfaces | standard | 2.39 to 2.65 | 2.29 to 2.72 |
| Seven families | compact | 1.84 to 1.88 | 1.87 to 2.04 |
| Standard surfaces | compact | 2.05 to 2.43 | 2.16 to 2.38 |

The ranges overlap and a run varies by about 0.3 ms, so no change in the cost of plain surfaces can be measured. The stages of the current fixture, which adds the detail row out of their view, measure 0.2 to 0.5 ms faster on the same build; that comes from the scene, not from a feature, and is left out of the comparison.

Measured again on the combined build, with virtual tiles, traced reflections, area lights and local shadow maps merged in. One engine authored one fixture, the stages as they were before the two-layer blend and skin maps, and only the client differs: the merged build before this work's second round, and after it. Each session ran six to eight runs per client in rotating order, and each cell spans the medians of two or three sessions:

| Stage | Profile | Before | After |
| --- | --- | --- | --- |
| Seven families | standard | 1.17 to 1.19 | 1.31 to 1.37 |
| Standard surfaces | standard | 1.47 to 1.53 | 1.45 to 1.49 |
| Seven families | compact | 1.51 to 1.60 | 1.63 to 1.67 |
| Standard surfaces | compact | 1.71 to 1.92 | 1.74 to 1.76 |

Plain surfaces cost what they did. The seven families stage gained about 0.1 ms in the standard profile, and clients built at each commit place it at the stretched highlight under area lights, 0.08 ms; a client without the skin-map read measures the same as the final one. The compact differences are inside the spread between runs.

What each feature adds to the forward pass, as the median of twelve differences between alternating blocks of 48 frames with it on and off in one session:

| Feature | View | Standard | Compact |
| --- | --- | --- | --- |
| Relief map, everything | Brick tile over about half the frame | +0.12 | −0.09 |
| Parallax alone | The same | +0.14 | +0.07 |
| Occlusion map alone | The same | −0.02 | −0.06 |
| Anisotropy | Brushed sphere over about a quarter of the frame | +0.02 | 0.00 |
| Eye | One eye over about half the frame | +0.09 | +0.10 |
| Eye, combined build | The same, its cornea now traced | +0.30 | 0.00 |
| Two-layer blend | Layered brick tile over about half the frame | +0.11 | −0.03 |
| Skin maps | Skin tile over about a third of the frame | +0.09 | +0.09 |
| Vertex tangent frame, against the gradient frame | Coarse brushed sphere over about a quarter of the frame | −0.24 | +0.02 |
| Wrinkle maps | Wrinkle tile over about a third of the frame | +0.24, +0.05 | −0.03 |

Single blocks scatter by up to 0.4 ms either way on this GPU, so read a figure under about 0.1 ms, or below zero, as no measurable cost. The combined build's rows come from a later session on the same machine, so set them against each other rather than against the first five; the vertex tangent row comes from a third. The same session measured the other features again at +0.11 standard and +0.04 compact for anisotropy, +0.21 and +0.06 for the eye, +0.12 and +0.03 for the blend and +0.03 and +0.02 for skin maps, inside the scatter of the earlier figures. The eye's traced cornea costs most because the eye fills half of the frame; at a normal distance an eye covers a few hundred pixels. `tests/e2e/material-depth-timing.mjs` repeats these measurements on any export.

## Skin

Skin is the `skin` family on a material: `settings.materials.<name>.shading = {"family":"skin"}`. The surface keeps its own base colour, normal and roughness maps.

**Light under the surface.** One profile, the normalized diffusion of Christensen and Burley (2015), describes how far diffuse light travels before it leaves. Its shape `d` is 0.45, 0.09 and 0.072 mm for red, green and blue at full scale, and the mean distance is 2.5 `d`. `weight` scales these distances in sevenths, `round(7 × weight)` from 1 to 7, so the default of 1 is full scale and 0.57 gives four sevenths. The same profile is used in three ways.

- Near the camera a screen pass spreads the light. The forward pass writes diffuse light on skin to its own `Rgba16Float` target, and the pass filters that target alone with 16 taps placed where the red profile holds equal energy. Each tap is weighed per colour by its distance on the surface, taken from its radius on screen and its step in depth, so light does not cross a silhouette. Two bodies in contact do not share light. The brightness of the base colour is divided out before filtering and restored after, so freckles and paint stay where they are. The result is added before any transparent surface draws. Highlights, eyes, hair, cloth and armour are not in that target and stay sharp.
- At a distance the surface shader holds the profile integrated over the local curvature: Lambert with the terminator softened per colour, same total. Red sees the smoothest normal.
- Between the two the blend follows the mean red distance in pixels, from 0.75, where the pass starts, to 2, where it carries all of it. Both sides compute the same number, so a face keeps its complexion as the camera moves.

The pass does not run when no visible skin could reach 0.75 pixels, on the compact profile, in a diagnostic view, or on a draw that sets `shading.subsurface` to `false`. A world with no skin does not allocate the target, and nor does the compact profile. A project whose plugins request normals together with object IDs or material IDs leaves no room for it, and skin then uses the distant form at every range.

**Highlights.** The two GGX lobes use 0.75 and 1.3 times the surface roughness, mixed 85 to 15. The normal-variance filter keeps highlights stable at a distance. At import, an explicit `roughness` on an active skin layer sets the surface roughness factor. Omit it to keep the model's factor. In both cases the roughness texture still multiplies that factor. An instance layer uses the existing surface roughness.

`ior` sets the Fresnel curve. `skinSpecular` scales the reflected light from 0 to 1 without changing diffuse light, pore relief or scattering distance. Its default is 1. For example, `{"family":"skin","roughness":0.58,"skinSpecular":0.6}` on an imported material broadens the highlights of a smoother surface and keeps 60% of its reflection strength.

On glTF skin, the importer reads `KHR_materials_ior.ior` and `KHR_materials_specular.specularFactor` unless the selected layer supplies the corresponding field. A zero factor turns reflections off. The import report warns about unsupported specular textures and tint. Reimport the model and rebuild the game to pick up these values from an existing file.

**Pores.** The shader adds fine relief from tiling noise, about 21 mm to a tile whatever the unwrap. It bends the highlight normal, never the diffuse one, and dims the highlight in pores. Once the relief is smaller than a pixel it widens the highlight instead.

**Scattering and cavity maps.** This engine does not import these maps, and `asset.import` refuses the two settings. Skin can carry two maps of its own: `scattering`, how far light travels under each texel as a share of the distance `weight` sets, and `cavity`, how much of the highlight its pores and creases keep. Red is read from each, white is all. Name them in `maps` or `materials.<name>` as images, or carry them in `extras.psychoengine` as `{"index":N}`:

```json
{"materials":{"Head":{"shading":{"family":"skin"},"scattering":"head_scatter.png","cavity":"head_cavity.png"}}}
```

They go in a relief map of their own, which the program for skin reads; skin's occlusion stays in its colour. The scattering share scales the profile in sevenths like `weight`, `round(7 × weight × share)` from 1 to 7, for the screen pass, the distant form and the light through thin parts alike. The cavity multiplies the dimming of the pore noise, on the sun's, the lamps' and the environment's highlights. `shading.skinMaps` in the report says whether a draw used them, and `shading: {skinMaps: false}` leaves them out. Other families warn that the maps are not used.

Both maps stop at 512 pixels by default, whatever the material's `textureEdge`. For close-ups, [`skinMapEdge`](material-detail.md#sharper-scattering-and-cavity-on-skin) raises them to 1024 or 2048.

The screen pass takes each pixel's spread from the pixel it filters, so where the scattering share changes sharply, light from a neighbour that scatters farther is spread as far as the pixel's own share allows.

**Light through thin parts.** Each skin vertex stores how much body lies under it. The share of light that crosses is `¼e^(−s/d) + ¾e^(−s/3d)` per colour, so red passes first. The sun is tested for shadow on the far side. A lamp is looked up a second time only where the skin is thin enough to matter.

The importer measures that depth at the rest pose: 12 rays into the body from each vertex, combined so that a sheet reads its own thickness and one long path cannot hide a short one. It stores 0.5 to 64 mm in the fourth normal byte, 18 steps to a doubling. A glTF primitive can supply it instead as `_THICKNESS`, one float per vertex in metres whatever the node's scale. A vertex left at zero is measured. The import report lists `skinThickness` with `vertices`, `authored`, `thinVertices` and `thinnestMm`.

The fourth normal byte belongs to the family the import names. Set skin and hair there. A `shading` on an instance that turns another family's piece into skin finds no depth in it.

Check it with the `skin` pass of `render.capture` or `view.diagnose`: red is thinness, green the share of scattering left to the screen pass and blue its reach in pixels. `shading.subsurface` in the renderer's report says whether the pass was `available`, whether the last frame `drawn` it and the `reachPx` that decided.

## Wrinkle maps

> This engine does not import wrinkle maps. `asset.import` refuses `wrinkles`.

Skin can lay two more normal maps over its own as the face moves: `stretched`, its normal map with the face stretched, and `compressed`, with the face compressed. Up to four regions say where they apply, one in each channel of a `regions` image, and each blend shape gives, at full weight, how far it stretches (above zero) or compresses (below) each region:

```json
{"materials":{"Head":{"shading":{"family":"skin"},
  "wrinkles":{"stretched":"head_stretched_normal.png","compressed":"head_compressed_normal.png",
    "regions":"head_wrinkle_regions.png",
    "shapes":{"browInnerUp":[1,1],"browDownLeft":[-1],"browDownRight":[0,-1],"mouthSmileLeft":[0,0,-1],"mouthSmileRight":[0,0,0,-1]}}}}}
```

Either map may be left out. Without `regions` the first region covers the whole surface. A file carries the same object in `extras.psychoengine.wrinkles`, naming its maps as `{"index":N}`, and an import setting replaces it. `shapes` lists one to four weights from −1 to 1 for each blend shape it names. A name that no blend shape of the model has is refused, and so are two materials that give one shape different weights. Other families, `relief:false` and lightmapped materials warn that the maps are not used. The import report lists them under `relief.materials.<name>.wrinkles`.

Each frame a region's weight is the sum, over the piece's blend shapes, of each shape's weight times what it gives that region, clamped to −1..1. Above zero the region's normal map mixes toward the stretched map by that weight; below zero, toward the compressed one. The two maps are whole normal maps of the face, read in the same glTF frame as its own, so where a region is fully on they replace it. Pores, scattering and the highlights then use the wrinkled normal as they would the skin's own. `shading.wrinkles` in the report says whether a draw used them, and `shading: {wrinkles: false}` draws skin with its own normal map alone.

No texture or buffer binding was added:

- The two maps are normal maps at slots of their own in the material banks, like a second layer's.
- The regions take the four channels of skin's relief map that skin does not otherwise read: colour red and green as square roots, colour alpha, and the response's blue. See `art::material::relief`.
- The relief link word names the two maps in the bytes that skin's missing height and second layer leave free.
- Blend shapes carry their region weights, `wrinkle` on each morph target of the rig, so the weights follow a face into an assembled character. Each frame the player packs a piece's four region weights into four signed bytes in the last word of its morph row's header, which held zero. The vertex stage passes them to the surface in two components of the flow varying that skin leaves unused, two bytes to a whole number.

### Measured

The shading fixture's wrinkle tile, `wrinkle-tile` in `shading.assets`, is skin with a flat normal map, a stretched map that leans 0.57 along +U and a compressed one that leans 0.57 up the image. Its left half is one region and its right half another. `raise` at full weight stretches the left, and `frown` at half weight compresses the right. `tests/e2e/material-depth.mjs` reads the mean lean of the shading normal over each half at 960 by 540:

| Reading | Wanted | Standard | Compact |
| --- | --- | --- | --- |
| Left half, stretched in full: lean along +X | 0.57 | 0.560 | 0.560 |
| Right half, compressed by half: lean toward −Z | −0.28 | −0.285 | −0.285 |
| Either half with `shading: {wrinkles: false}` | 0 | under 0.003 | under 0.003 |

The check allows 0.1 on the stretched half and 0.07 on the compressed one, and 0.05 off.

### Cost

Other surfaces pay nothing, apart from one more word read for each vertex of a piece with blend shapes. Each skin pixel reads its material's link word once more. A skin pixel whose piece has a non-zero region weight then samples its relief map once more, and each wrinkle map with a region in use: at most three samples.

With the wrinkle tile over about a third of the frame, the median of twelve differences between alternating blocks of 48 frames with wrinkle maps on and off was +0.24 and +0.05 ms in two standard sessions and −0.03 ms in a compact one, on the machine and browser of [Profiles and cost](#profiles-and-cost). Blocks scattered from −1.2 to +0.8 ms, so the cost is too small to measure there. In the same sessions anisotropy measured −0.52 ms standard in both runs, since the brushed sphere's pixels no longer trace their reflection (see [Anisotropy](#anisotropy)).

### Limits

- Four regions, with one signed weight each, so a region is stretched or compressed, not both. Shapes that pull one region both ways cancel.
- A weight belongs to a whole piece, not to each vertex. The regions give it a place on the face.
- Weights come from blend shapes. A face driven by joints alone gives none. The [MetaHuman importer](metahuman.md) bakes blend shapes but still leaves Epic's animated wrinkle maps and their rig-driven weights out.
- The maps keep the 512 array. Under a streamed colour map they do not stream as tiles.
- Skin has no mask for a second layer, since its regions hold the relief map's green.

## Hair

Hair, beards, brows and lashes are the `hair` family on cards or a cap. `weight` is the share of the fibre response over the plain surface, `roughness` the width of the highlight along the fibre and `ior` the fibre's reflectance.

**Direction.** A fibre needs a root-to-tip direction at every point. In order:

1. `_FLOW` on a glTF primitive, three floats per vertex in the mesh's own space. It is stored as an angle around the vertex normal in the fourth normal byte and follows skinning.
2. Otherwise the importer derives it from the texture: the direction in which V increases on each triangle, averaged at the vertex. Mirrored islands keep root to tip.
3. Where a triangle's UVs collapse, the shader takes the direction of V from screen derivatives, checks it against the size of its own inputs, projects it onto the surface and falls back to a fixed tangent of the normal if nothing is left.

The import report lists `fibreFlow` with `authored`, `fromUv`, `perPixel`, `collapsedTriangles` and `mirroredTriangles`.

**Light.** Three paths after Marschner and others (2003): a narrow white highlight shifted towards the root, light passed through the fibre and a broader pigment-tinted glint shifted towards the tip. The sun and every lamp in the cluster each get their own highlight, shadow and falloff. Thin wisps and rims pass more light than a dense card facing the camera. The environment contributes one wide lobe.

Hair shades itself by its thickness, in the sun and, on the standard profile and in films, under lamps with `shadow: "map"`. The shadow map tells how far behind the first surface a point lies, and the light fades over that distance, as a mean over two centimetres to each side. Black hair holds two thirds of the light within 3.5 mm, pale hair within 5 to 10 mm, and each colour channel fades on its own, so light that comes through pale hair turns warmer. Another object in the way shades hair like anything else. The fade needs a shadow map with texels under 12 mm. It gives way to the ordinary shadow between 12 and 30 mm, so hair far from the camera looks as before. Under a lamp with a source the disk is as wide as the lamp's soft shadow where that is wider. Lamps with `shadow: "proxy"` or `"none"` have no map to measure in.

**Coverage.** Hair cards are cutouts and follow [the rules above](#tiling-and-cutouts).

### Strands

`groom` on a hair material grows strands on its cards at import. The cards are the guides: a strand runs from root to tip along one line of a card's texture, so V must run from root to tip, as it does for the direction above. Every strand point is tied to a card triangle and follows its bones and morph targets, so strands move with whatever moves the cards. Set it under `settings.materials[name]` for one material or at the top of the settings for every hair material.

```json
{"materials":{"Hair.long":{"shading":{"family":"hair","weight":0.66,"roughness":0.47},"groom":true}}}
```

`true` takes every default. An object changes some:

| Key | Default | Meaning |
| --- | --- | --- |
| `strands` | by width | Strands to grow on this material. Without it a material grows 18 to a millimetre of card width, and all of a model's hair shares 12,000. |
| `segments` | 6 | Straight pieces to a full-length strand. A strand takes up to four times as many where its card curves. |
| `sagMm` | 1.5 | How far a straight piece may sink under a curved card before it is split. |
| `widthMm` | 0.1 | Least width at the root. |
| `cover` | 3.5 | Layers of strand over the cards. The width grows from `widthMm` until the strands cover the cards this many times. |
| `widestMm` | 0.3 | Most the width grows to. |
| `depthMm` | 2.5 | Strands sit up to this far above their card. |
| `taper` | 0.4 | Share of the length over which a strand narrows to its tip. |
| `clump` | 0.5 | How far strands lean into locks and sway, 0 to 1. |
| `spread` | auto | Share of strands rooted part of the way down a card and that much shorter, 0 to 1. Cards wider than long take 0.65 and others 0. |
| `pixels` | 280 | Width of the hair on screen at which the player draws its strands. |
| `seed` | 1 | Changes the pattern. |

Strands take their colour from the card's texture and stop where its paint does. Brows and lashes are too small to gain from them.

The import report lists `groom` with `strands`, `cards` that grew some, `bare` strands dropped for lack of paint, `vertices`, `triangles`, `meanLengthMm`, `widthMm` after `cover` and `pixels`. Strands live in the detailed level and are not in the reduced one. At about a kilobyte a strand they are the larger part of a character's detailed level, so grow them on characters seen in close-up.

The cards always draw and always cast the hair's shadow. Once the hair is `pixels` wide and its detailed level has loaded, strands fade in over the cards across eight frames. Strands first have to find the [guides that carry them](cloth.md#hair-strands-and-their-guides), and the cards draw alone until then. They go again below 0.82 of that width. Each strand is a ribbon turned to face the camera, never drawn thinner than a pixel. It is lit as part of its lock: its card's normal says which side the light is on, from any view. A thinner strand covers that share of its pixels by a pattern that changes every frame and settles in the temporal resolve. Nothing of hair changes at play distance.

`shading.strands:false` on a draw leaves strands out. The compact profile never draws them. `shading.strands` in the renderer's report gives `enabled`, `drawn`, `parts`, `triangles` and `widestPx`.

The figures below come from a stage that lit a character with fixed cameras under snow daylight, firelight, a low sun from behind and a torch carried round the head. Its scripts have since been removed.

They were timed from a portrait of each character, the dialogue view, three play distances and an empty view. The desktop player reports the same two close-up states under `metrics.graphics.closeUps`.

**Cost.** Opaque skin and hair draw with a forward program of their own. Their lighting is a large share of the surface shader, and one program holding all of it shaded every other surface more slowly, 0.7 ms a frame at 2560 by 1440 on the adapter measured. The program for everything else is compiled without it.

Whole-frame GPU time in milliseconds, median of each view, for four characters on one adapter (Apple M3 Max, Chrome on Metal, 2560 by 1440, standard profile). "Close-ups off" is the same build with `shading.subsurface` and `shading.strands` false.

| View | Before | After, close-ups off | After |
| --- | --- | --- | --- |
| Portrait, one face fills the frame | 4.9 to 5.2 | 5.2 to 5.7 | 6.7 to 7.1 |
| Dialogue, from 2 m | 5.2 | 5.5 | 6.1 |
| Play, the party from 16 to 26 m | 4.9 | 4.9 to 5.0 | 4.8 to 4.9 |
| No character in view | 4.1 | 4.5 | 4.1 |

The 95th percentile sits 0.1 to 0.9 ms above the median with a character in view, on every build. After, the 99th percentile of a portrait is 7.3 to 7.8 ms. At 1280 by 720 every view on every build reads 3 to 5 ms and the builds cannot be told apart. Neither close-up feature draws at play distance, and play reads within 0.2 ms of what it did across two sessions.

Memory for the same four characters goes from 307 to 368 MiB at 2560 by 1440, from 140 to 180 MiB at 1280 by 720, and from 88 to 121 MiB on the compact profile. Strand geometry is 33 MiB of that on every profile, because it is part of the detailed level, whose buffers are sized when the world loads. The skin target is the rest: 28 MiB at 2560 by 1440, 7 MiB at 1280 by 720 and none on compact.

The desktop player held the same views. It presents with the display and chooses 120 or 60 Hz from the GPU time it measures, and the GPU clocks to the load, so a reading there says which rate a run held and little about cost: 4 to 6.6 ms at 120 Hz and 10 to 12 ms at 60 Hz for the same work. On the same machine at 1920 by 1080 with the resolution held, twelve runs of each view on each build:

| View | Before | After |
| --- | --- | --- |
| Portrait, runs held at 120 Hz | 9 of 12 | 6 of 12 |
| Portrait, median reading at 120 Hz | 6.0 | 6.0 |
| Play from 21 m, runs held at 120 Hz | 9 of 12 | 10 of 12 |
| Play from 21 m, median reading at 120 Hz | 5.6 | 6.3 |

Twelve runs do not separate nine from six, and the portrait is the view to watch. The player also sizes its frame to the time it measures, and that was held here so the builds drew the same pixels. Memory there goes from 228 to 276 MiB.

Time such a stage again before and after a change to these shaders to see whether the figures still hold.

## Local cut surfaces

Enable the [`pe-sdf` plugin](../plugins/sdf/) for a game that edits an object's surface. Select `sdf` when [building a custom player](../PLUGINS.md#choosing-plugins-for-a-custom-player-pe-build---custom). It can run independently of rigid fracture. These lines in the code of the game turn it on and give the renderer 16 MiB each for patch vertices and indices. The default is zero. Budget for the largest simultaneous set of visible edits.

```venom
setting("pluginConfigs.sdf", "{}")
setting("budgets.geometry", r#"{"patchMiB":16}"#)
```

`Frame.set_model_patch(actor, recipe)` supplies an interior surface to a model piece. Keep the outside on its original skin, with a [bind-space mask](custom-materials.md) at the mouth of each cut. Use a dedicated skinned carrier for the interior, with one authored piece for each material or atlas. Specify the carrier's piece indices in `pe_sdf.SculptRecipe.pieces`. A registered piece with zero cuts hides its authored marker. Use `Frame.clear_model_patch(actor)` to release all retained edits and restore the model. A hot-reloaded script can use its own serializable types matching the [recipe schema](../plugins/sdf/src/sculpt_wire.blood). Publish the complete object only when it changes.

* Work in bind metres. A `pe_sdf.SculptStamp` sweeps from `a` to `b`, interpolating the primary radius from `ra` to `rb`. The projected `across` vector sets the wide direction. `aspect` scales the narrow radius. Equal endpoints make an impression.
* Entry and exit planes keep points on the nonpositive side of their normals. A zero normal disables a plane. Keep the entry open where it meets the exterior. Leave the exit normal zero for a rounded floor, or set a plane with `exit_open` false to close a flat floor. Open both planes only for a passage.
* Choose `step` for the smallest visible detail. The default is 2.5 mm. A piece can use a single joint or blend across two disjoint height ranges. Match those indices and ranges to the outside mesh. `lo..hi` blends `joint` into `other`, and `third_lo..third_hi` blends `other` into `third`. A non-increasing interval disables that blend. Supply up to 16 layers in increasing depth order. With `atlas` enabled, material indices 0 through 3 select texture quadrants.
* Appending sweeps takes the union of the removed volume. The retained field has eight samples per brick edge. Only changed bricks and their borders need new geometry. Pose changes use the ordinary skin palette.
* To close a cut, reduce its radii over successive edits and omit it when it closes. Send the complete ordered recipe each time. A smaller sweep appended to the original cannot restore material. Keep the other cuts in their original order, including any currently hidden by a larger cut. The provider reevaluates samples owned by a removed sweep against its remaining neighbors. A previously hidden cut can become visible again. Changing the grid spacing, skin binding or material layers rebuilds the piece.
* Update the outer mask and the collider with each change in aperture. When the last cut closes, retain the piece with an empty cut list to keep its marker hidden.

Use one permanent, single-level skinned visual for the carrier. The patch path rejects baked or detached parts, traced geometry, and any piece that already uses clusters, morphs, wind, strands or another vertex stream. The outer character can still use those features on a separate visual. For separated skins, [assign independent joint drivers](physics.md#switch-an-animated-character-into-its-ragdoll).

The sculpt command controls the visual. In a package that links `pe-sdf`, use `pe_sdf.SculptField.carve` and `extract` to publish edits, then `trace` to query the extracted triangles in the same local frame. `sample` reads the signed distance to removed material. Rigid bodies keep their current shape until gameplay changes it. For an open passage, [replace the collider](physics.md#change-a-collider-while-retaining-its-joints) and update any secondary contact models in the same tick.

### Slice an indexed skin

To clip a solid at a plane, select the source model and its piece numbers in the level's configuration. Use the asset ID in the scene catalogue. An empty `sdf` configuration continues to support only sculpted interiors.

```json
"pluginConfigs": { "sdf": { "sources": [{ "asset": "bough", "pieces": [2] }] } }
```

At load, the plugin retains each selected piece's original indexed vertices and compact morph blocks once per scene. Select a single resident skinned level without clusters, strands or wind. Cloth simulation offsets and live vertex deformations are outside this bind-space operation. A carrier requires a permanent, single-level skin as above. Its palette, inverse binds and exterior material must match the source. Provide a second piece for the inside material. Keep the original actor visible until the cut, then hide the edited part and show the carrier in the same step.

For example, pass this recipe to `Frame.set_model_patch` on a four-piece carrier. Both sides share a point in fitted bind metres. Each keeps the non-positive side of its outward normal. Here each side is rigidly bound to a separate carrier joint.

```json
{"slices":[
  {"asset":"bough","sourcePiece":2,"piece":0,"cap":1,"point":[0,0.31,0],"normal":[0.2,1,0.1],"joints":[0]},
  {"asset":"bough","sourcePiece":2,"piece":2,"cap":3,"point":[0,0.31,0],"normal":[-0.2,-1,-0.1],"joints":[1]}
]}
```

* Omit `joints` to retain the cooked skin. One index binds that side rigidly. Otherwise specify one carrier joint per source joint. New vertices interpolate by joint identity. A cut edge requiring more than four influences is rejected. The cap inherits the same joints and weights as the rim, with its own normal, tangent and white colour. Its UV origin is (0.5, 0.5) at `point`. The optional positive `scale` defaults to 2 UV units per metre. Both sides share a projection.
* Send current named weights in `morphs`, for example `[{"name":"full","weight":0.6}]`. They are applied before clipping. A shape change requires a new recipe. Joint motion uses the normal palette without resending geometry.
* Use a plane crossing a solid with closed, non-branching contours. Hollow interiors stay hollow. Set `fillHoles` to cover nested cavities. Set `openSheets` when a solid also carries thin trim. Open contours stay uncapped and at least one closed loop is required. Keep each output piece unique across `pieces` and `slices` in the same recipe.
* Update the physical split, joint ownership and contact shapes in the same simulation step. The two surfaces remain in source coordinates. Native packages using `pe-sdf` can call `SliceSource.capture` on a validated model and visual stream, then `cut` for the actual shell and cap triangle lists. The presentation path does not change collision automatically. Restore the source with the original section visibility, hide the carrier and release its edits with `Frame.clear_model_patch`.

### Cut the surface in its current pose

Use `jointPose` for a one-time cut on a bent skin. Supply one rigid skin transform per source joint, including its inverse bind. Each entry has a unit XYZW `rotation` and a three-component `translation`. The transformed vertices and the plane must share a coordinate system. With one rigid output joint the slice freezes the pose. With a moving palette it maps the cut back into bind space. When rebinding to a different rig, also provide `targetPose` in that same space at that instant so the new weights preserve the join.

* Limit clipping to a skin region with `"skinRegion":{"firstJoint":3,"lastJoint":6,"minWeight":128,"keepOutside":true}`. Each corner must have at least the requested sum of packed weights (out of 255) for the inclusive source joint range. Reverse `keepOutside` on the other side to assign the rest of the mesh once. The cut must clear the region boundary.
* Omit `cap` for a sheet. Use `chartU:[0,1]` on a sheet to select whole UV charts with U in [0,1). A triangle crossing a chart limit fails validation.
* Omit `piece` for a cap whose exterior is already clipped by its material. A rigid cap with one joint can use `"follow":{"actor":"speaker","expressions":["jaw"],"bound":2}` to follow up to 32 named expression weights. The absolute weight limit defaults to 2. Weights outside it fail validation. This mode cannot be combined with `jointPose`, `targetPose` or `chartU`.

### Trim an earlier cut

On an exterior slice, put additional cuts in `planes` in the order they occurred. Each entry takes a `point`, outward `normal` and optional positive UV `scale` in the same space as the first cut. Each new plane trims both the surviving shell and all earlier closing surfaces. The recipe supports at most 256 planes including the first. It cannot combine extra planes with `follow` or `skinRegion`.

To separate a new piece, give two outputs the same cut history and reverse the last normal on one of them. Keep the output pieces and any cap slots distinct. Send the entire history on each edit. The indexed source stays intact. The game still supplies the new collision shapes, mass and motion.

### Match texture detail across cut faces

Each face normally has a separate UV origin and scale. To keep the
same growth rings on successive cuts through a branch, set the same
`capChart` on every capped output, including the detached pieces.
For a branch growing along Y, try
`"capChart":{"origin":[0,0.31,0],"u":[4,0,0],"v":[0,0,4]}`.
This puts the centre of the texture at the chosen origin and advances
one tile per 25 cm along X and Z. The vectors are UV gradients in the
coordinate space of the cutting planes. Choose independent gradients
whose projection gives every cap triangle a nonzero area. For example,
if one cut runs along the branch, tilt the projection to cover it.

### Stop a cut inside a solid

Use `"tip":{}` to lift a tapered fragment out of a single skin patch.
Choose an interior `point` and repeat that exact value for all the entries
in `planes`. Supply three to eight outward normals in total, counting
the first `normal`. For example, to remove the upper front right
corner of a block, use three axis-aligned normals pointing left,
down and back from a point just inside its corner.

Give the remaining surface the same planes and `"tip":{"keepOutside":true}`.
Each output needs an exterior and a cap slot. The walls join the same rim
to the same interior point. Use bind coordinates on a patch weighted
entirely to one joint. Keep the rim away from seams and openings. A
disconnected, folded or open contour fails the edit. Omit `skinRegion`,
`follow`, `chartU` and `jointPose`. As for a through cut, split the
collision volume with the same planes.

## Character exports

A character GLB needs nothing new to import. Everything below is optional, and a file without it reads as it did before: families come from the import settings, hair direction from the UVs, skin depth from the mesh, and no strands grow.

| In the file | Form | Read as | Without it |
| --- | --- | --- | --- |
| Base colour texture | sRGB, alpha in the fourth channel | Colour. Bake no lighting or scattering tint into skin. Alpha is coverage on a `MASK` material. | The material's colour factor |
| `alphaCutoff` on a `MASK` material | 0 to 1 | The level every pass tests coverage at, and the level the mips keep their covered area at | 0.5 |
| Normal texture | Linear, tangent space, green up as glTF has it | The mapped normal. On skin it lights diffuse and highlights; pores are added on top for highlights alone. `flipGreen` reads the other convention. | The vertex normal |
| Occlusion, roughness, metallic texture | Linear: occlusion in red, roughness in green, metallic in blue | Roughness sets both skin highlights and the width of the hair highlight | The material's factors |
| `TEXCOORD_0` on hair cards | V grows from root to tip | Fibre direction, and the line each strand follows | Direction from screen derivatives |
| `_FLOW` on a hair primitive | `VEC3` of floats, the mesh's own space before any node transform, any length | Root-to-tip direction at the vertex. It follows skinning. A vector with no part in the surface leaves the vertex to its UVs. | Direction from the UVs |
| `_THICKNESS` on a skin primitive | `SCALAR` float, metres whatever the node's scale | Depth of body under the vertex, stored from 0.5 to 64 mm. Zero leaves the vertex to be measured. | Measured at the rest pose |
| `_WIND_WEIGHT` on a standard or foliage primitive | `SCALAR` float, 0 to 1 | Opt-in bend weight for wind sway driven by `weather.wind` (0 = anchored root/wood, 1 = flexible crown tip). Stored in the fourth normal byte and evaluated across color, motion vectors, depth prepass and shadows. | Height above `rootHeight` when `wind` is enabled; rigid without `wind` |
| `extras.psychoengine` on a material | Object with `version` 1 | The material's own `shading`, `groom`, `wind`, `wetness`, `loadEarly`, `relief`, `heightMm` and `displacement`, and a `height` texture as `{"index":N}` | The import settings |
| `KHR_materials_anisotropy` on a material | Strength, rotation and texture | [Anisotropy](#anisotropy) on the standard and clearcoat families | Round highlights |

Positions are in metres on glTF's axes. Material names are matched exactly.

A material can carry its own settings, so a character keeps its skin and hair wherever it is imported:

```json
{"name":"Example.hair","alphaMode":"MASK","alphaCutoff":0.27,
 "extras":{"psychoengine":{"version":1,
   "shading":{"family":"hair","weight":0.66,"roughness":0.47},
   "groom":{"strands":4000,"widthMm":0.08}}}}
```

`shading`, `groom`, `wind`, `wetness`, `loadEarly`, `relief`, `heightMm` and `displacement` take the forms that `settings.materials.<name>` takes. Each is used unless the import names the same key for that material, so `"groom":false` in the import settings leaves a carried groom out and keeps the carried shading. Carried settings come before a `shading` set for the whole model. A file of another version, or one with a key this version does not know, is refused by name, so nothing is read by half. The import report lists `carried` with the `version` and the `materials` that supplied something.

[Scattering and cavity maps](#skin) and the regions of [wrinkle maps](#wrinkle-maps) have a place in skin's relief map, the wrinkle maps have slots of their own, and a file carries them all as it carries the rest. The cavity map takes the place of a pore map's occlusion; the fine relief of pores still comes from the tiling noise. A mask over skin for a second layer such as makeup has none: the [two-layer blend](#two-layer-blend) puts its mask in the relief map's green, which skin's wrinkle regions now hold, and the program for skin does not draw a second layer. Paint freckles, lips, scars and cosmetics into the base colour and roughness.

## Clearings

The ground of a scene grows its own grass and flowers. A `Clearing` keeps them out of rectangles that stand and turn with an entity, such as the floor of a house:

```venom
place("house", model("house"), [0.0, 0.0, 0.0], with: [component("Clearing", r#"{"areas":[{"size":[6.4,6]},{"center":[0,4],"size":[2,2]}]}"#)])
```

`center` and `size` are metres along the entity's own X and Z, and the transform's scale is not applied. The ground keeps its colour there, unlike under `terrain.paths`. Plants placed with `scattered` are things of their own and stay.

## Bend volumes

A bend volume presses foliage down under an object, such as a pack set on the ground, and lets it rise again when the object goes. It moves only model vertices that carry a [wind bend weight](#character-exports), whether that came from `_WIND_WEIGHT`, height or a vertex colour. Trunks, roots and models without `wind` stay where they are. It works in still air as well.

Put a `BendVolume` on the object:

```venom
place("pack", model("pack"), [0.0, 0.0, 0.0], with: [component("BendVolume", r#"{"size":[1.1,0.9,0.7]}"#)])
```

The volume is a box. Its position is the centre of its underside and it reaches `size[1]` metres up from there. Leaves inside end up just below the underside, along the box's own -Y axis, so a tilted object presses along its tilt.

| Field | Default | Meaning |
|---|---|---|
| `size` | required | Width, height and length in metres, 0.05 to 16. Make the height reach the tips of the tallest leaves, not only the top of the object |
| `offset` | `[0,0,0]` | Centre of the underside in the entity's space. The transform's scale is not applied |
| `rotation` | `[0,0,0,1]` | Unit quaternion that turns the box in the entity's space. A model whose up is +Z takes `[0.7071068,0,0,0.7071068]` |
| `contactPlaneY` | omitted | Optional world Y of the planting surface in metres. On a box, capsule or sphere Body, track the lower contact area and press vertically as the body rolls. Omit `offset` and `rotation`. The width and length in `size` cap the footprint, and height sets the foliage reach above the plane. |
| `edge` | 0.15 | Metres outside the box over which the press fades out. Leaves farther out do not move |
| `strength` | 1 | Share of the way down |
| `splay` | 0 | Outward sweep as a share of the drop, from 0 to 1. Try 0.72 on a shoe. Moving volumes with splay leave a short trail that recovers over `easeOut` |
| `flex` | 0.1 | Bend weight from which a leaf goes all the way down. Lighter weights move in proportion. Lower it if stiff lower leaves still show |
| `easeIn`, `easeOut` | 0.2, 0.5 | Seconds to press down and to rise. Leaves can cross an object until `easeIn` has passed, so shorten it for one that lands fast |
| `active` | true | `false` lets the leaves rise and keeps the volume |

The volume follows the nearest actor at or above its entity. When an actor disappears the leaves rise where it last stood. An enabled body can still press with its own mesh hidden, for example a foot below a skinned character. Disable the body to release it. An authored volume starts fully pressed, so nothing moves as a level opens.

A game script adds, changes and removes volumes with `bends`. An authored volume has its entity's ID. In a compiled script:

```rust
@derive(std.Json)
struct Rug { translation: [f32; 3], size: [f32; 3] }
@derive(std.Json)
struct Rugs { rug: Rug }
@derive(std.Json)
struct Put { set: Rugs }
@derive(std.Json)
struct Drop { remove: Vec<str> }

f.bends(Put { set: Rugs { rug: Rug { translation: [4.0, 0.0, 2.0], size: [2.0, 0.6, 1.2] } } })
f.bends(Drop { remove: ["rug"] })
```

A script that takes and gives JSON answers with `{"bends":{"set":{"pack":{"attach":"pack-base","size":[1.1,0.9,0.7]}}}}` or `{"bends":{"remove":["pack"]}}`.

A new volume needs a `size`. The other fields are those of the table, with `translation` in place of `offset` and without `contactPlaneY`. With `attach` they are in the space of that actor, without it in the world. A field that is left out stays as it is, and `"attach":null` lets go of the actor. `remove` and `clear` ease out in place. A change of `size`, `edge`, `strength` or `flex` applies at once. A wrong name, field or value stops the tick with a message, and so does a list in place of the object.

A volume that jumps farther than its own footprint in one tick eases in at the new place while the old leaves rise. Position, rotation and the ease are interpolated between ticks.

### Limits

- A level holds 4,096 volumes, authored and scripted. One more is a scene issue (`bendVolume.capacity`) or stops the tick of the script. A picture bends leaves for the 64 of them that matter most around the camera.
- Volumes are read when a level starts, and those of a streamed cell when it loads. One that a script changed or removed stays that way until the level starts anew.
- The effect is visual. Bodies, queries and navigation do not see it. Volumes are part of the saved state and ease by tick, so a pause holds the leaves and a replay repeats them. A game without volumes keeps its state digest.
- Colour, depth, motion vectors, sun and lamp shadows, both levels of detail and clustered geometry use the same displacement. Culling boxes grow by the press, and cached shadows are redrawn while a volume eases or moves.
- Surfaces inside a volume, and up to 0.35 m past its soft edge, keep less temporal history while it eases or moves. Pressed leaves uncover ground at almost their own depth, and without this they would leave an after-image. Edges there are a little less smooth for those frames.
- Without a volume the GPU cost is within measurement noise. Eight pressed volumes in view added about 0.1 to 0.4 ms to a 6.6 ms frame of dense plant beds at 1280×800 on an Apple GPU. `renderer.foliageBends` reports how many are active.
- The grass tufts of [streamed worlds](streaming.md) bend too. The built-in terrain cover and `Prop` plants sway by a rule of their own, have no bend weights and do not bend.
- Leaves move by their vertices. Nothing past the soft edge moves, except that a leaf card with one end under the volume tilts as a whole, so its far end can shift a little outside. Finer meshes bend closer to the edge. Leaves keep their shading normals, as they do in wind.

## Check a build

Read `metrics.graphics.surfaceFamilies` on the presented player. Counts refer to submitted pieces. `models.inspect` with `table:"pieces"` shows imported factors. Use the indirect, specular, base colour, normal and material passes to isolate contributions.

```sh
python3 scripts/author.py tests/fixtures/shading.venom --out target/light-stage --browser
REPORT=target/light-stage FRAMES=target/light-stage-view W=1280 H=720 node tests/e2e/shading.mjs
```

The script compares the seven families with a second row of standard surfaces under matching lights. The camera switches with Space. It checks the actual family counts, samples 14,071 pixels per surface at this resolution and verifies that all six specialised layers alter the image. Indirect light and spatial variation can affect even the control surface. The measurement detects a missing response and cannot certify an exact BRDF.

It then opens the same build in the test harness, in both profiles, and draws the fixture's detail row, out of view of both stages, with each material depth feature on and with it off. The models come from `tests/fixtures/shading.assets`, written by `tests/fixtures/material_depth_assets.py`, which `scripts/author.py` imports before the scene. A brick tile with a 24 mm height map must move its texture under parallax, shadow its own joints from a low sun in the standard profile and not in the compact one, and lose at least 15% of its indirect light to its occlusion map while its direct light changes by less than 0.5%. A brushed metal sphere's highlight must be more than three times as wide as it is tall under the sun and under a lamp, and round within 30% without anisotropy, and its reflection of the surroundings must change. Under a 20 cm sphere lamp it must stretch the same way and keep, within 15%, the energy anisotropy keeps under the point lamp: 0.92 against 0.99 in the standard profile and 0.94 against 1.00 in the compact one, where a lobe the sphere did not widen keeps 0.54. Anisotropy must add no lone bright pixels, more than four times the median of their neighbours, under the lamp or the sun. On the wrinkle tile, the stretched half must lean along +U and the half compressed by half up the image, as far as the [wrinkle maps](#wrinkle-maps) say, and both must lie flat without them. Through an eye's cornea the pupil must look larger, the limbus must darken the iris, the cornea's highlight must be crisp and lie over the iris, and the iris must keep less than 70% of the specular light it shows as a standard surface. On the tangent row, a coarse sphere's normal map must tilt within 3° of the true sphere's on average, and within 5° at the 95th percentile, and less than half as far off as with the gradient frame; its green must tilt up the image in either frame; and the coarse brushed sphere must differ from the dense one by less than 70% of what the gradient frame leaves, with smaller steps between faces. The readings go to `material-depth.json` in `FRAMES`.

Scenery's normal map frames have a fixture of their own, which [Scenery and terrain](#scenery-and-terrain) describes:

```sh
python3 scripts/author.py tests/fixtures/normal-frames.venom --out target/normal-frames --browser
node tests/e2e/normal-frames.mjs target/normal-frames
```
