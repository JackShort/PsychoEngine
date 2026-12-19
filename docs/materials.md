# Surface response

The renderer shares a material table across browser play and offline frames. Slots run from 0 to 127. One texture stores base colour and coverage, another stores tangent-space normal XY, roughness and metal. Emissive maps are independent. Smooth opacity, coverage and instance fades have separate meanings.

## Setting a layer

Attach `shading` to a non-group `Visual`. Set `settings.shading` on an import for all materials or `settings.materials.<name>.shading` for one region. The instance takes precedence. An explicit `{"family":"standard"}` resets a previously layered surface.

```js
const stage = {
  kind: "model", asset: "facade",
  shading: {family:"clearcoat",weight:0.64,roughness:0.19,ior:1.49}
}
```

| Family | Response |
|---|---|
| `standard` | Base PBR surface, direct and indirect lighting and reflections |
| `clearcoat` | Dielectric reflection, local light and sky with attenuation below the coat |
| `glass` | Transparent pane or solid with angle-dependent opacity, refraction, highlights, fractional GI and dithered shadows |
| `skin` | RGB diffuse wrap and backlit colour for shallow scattering |
| `hair` | Two specular lobes along the V direction of the UVs, with partial backlighting |
| `fabric` | Pigment-tinted grazing sheen and a softer diffuse edge |
| `foliage` | Two-sided light transmission and damped metallic response |

Each piece uses one family. Weight and layer roughness range from 0 to 1. Defaults are 1 and 0.18. The index of refraction `ior` ranges from 1 to 2.5, default 1.5. The shader uses this value for dielectric reflectance and, on glass, to [bend the view](lighting-depth.md#refraction) of the opaque scene behind it. Layer roughness blurs that view, and the glass colour tints it more along longer paths through the piece. Smooth glass also reflects the opaque scene around it. Skin and hair use local approximations. Retain PBR maps for variation within a surface. All families share one shader.
glTF scalar `KHR_materials_clearcoat`, `KHR_materials_transmission` and `KHR_materials_ior` are read on import. Transmission takes precedence when both optical layers are active. The report warns about separate coat or transmission maps the importer cannot represent. Override or clear the layer using `settings.materials.<name>.shading` with the desired values or `null`.

## Tiling and cutouts

`uvMeters:[2,1]` gives a two-by-one-metre tile in local primitive space. Boxes use separate face dimensions. A plane uses X and Z. Cylinders, tubes and cones unwrap their measured perimeter and height and use planar dimensions for the caps. The cone's texture narrows with its surface. `size` contributes to physical tiling. Subsequent instance transforms can stretch the final result. `repeat` multiplies the UVs and defaults to 1. Imported geometry retains its own UV islands. Use the [geometry tools](geometry.md) for splines or arbitrary meshes.

Legacy FBX materials can link an opacity image through `TransparentColor` and roughness through `ShininessExponent`. These auxiliary paths require a matching image name. A named override can supply a file or disable the link with `alpha:null`. The half-alpha cutout test is distinct from blended transparency. Coverage compensation applies only to the default 0.5 mask threshold, while all alpha layers weight colour and response by opacity when downsampling. No separate shadow texture is required.

The importer recognises masked materials named for leaves, fronds, foliage and grass. `settings.materials.<name>.foliage` can force or suppress that texture flag. Set `cutoff` for a region to a value from 0 to 1. Zero requests opaque treatment.

## Check a build

Read `metrics.graphics.surfaceFamilies` on the presented player. Counts refer to submitted pieces. `models.inspect` with `table:"pieces"` shows imported factors. Use the indirect, specular, base colour, normal and material passes to isolate contributions.

```sh
python3 scripts/author.py tests/fixtures/shading.psy --out target/light-stage --browser
REPORT=target/light-stage FRAMES=target/light-stage-view W=1280 H=720 node tests/shading.mjs
```

The script compares the seven families with a second row of standard surfaces under matching lights. The camera switches with Space. It checks the actual family counts, samples 14,071 pixels per surface at this resolution and verifies that all six specialised layers alter the image. Indirect light and spatial variation can affect even the control surface. The measurement detects a missing response and cannot certify an exact BRDF.
