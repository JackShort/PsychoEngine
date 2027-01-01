# Import a Blender lightmap through glTF

Use this path for static surfaces with tiling PBR textures and a separate baked lighting atlas. The importer works from an exported file. Blender is only needed for authoring. To bake the light of a whole level inside the engine instead, use [`scene.bake`](baked-light.md).

## Prepare the mesh

1. Keep the repeating surface unwrap on the first UV layer. In the exported glTF, base color, normal and metallic-roughness textures should reference `TEXCOORD_0`.
2. Unwrap the second layer in the unit square. Use distinct, non-overlapping islands with space for filtering between islands and at the border. Bake with a margin. Give each visible island enough area to cover texel centers at the 512-pixel fallback resolution.
3. For colored indirect light, bake the desired outgoing diffuse contribution to an RGB texture. Route that texture through the second UV layer to the material's emission input. Use a nonzero emission factor. On such a surface the baked light takes the place of the light from the sky and of bounced light. The sun and the lamps of the scene still add to it, so baking direct lights that also run in the scene can overexpose the result. For baked occlusion, use the red channel of a separate occlusion texture. The engine folds occlusion into albedo. A lightmapped material has no relief map, so its height and anisotropy are left out, and the import warns of that.
4. Export as GLB, self-contained glTF or a ZIP with the glTF and its local dependencies. Check that the mesh includes `TEXCOORD_1` and that `emissiveTexture.texCoord`, `occlusionTexture.texCoord` or both select `1`. An unused second UV layer alone has no effect.

## Import and inspect

Use [asset.import](models.md#import-local-and-licensed-assets). For a scene containing a lightmapped material called `Concrete`, the settings can be as small as

```json
{
  "visual": true,
  "materials": {
    "Concrete": { "lightmap": true, "textureEdge": 1024 }
  }
}
```

Use `{"visual":true,"lightmap":true}` to opt in all eligible materials. A named `false` overrides the global choice. An explicitly enabled material name must match a selected primitive with a lighting texture on the second UV set. Global opt-in also requires at least one such primitive. Leave the option off to preserve the previous single-set import behavior.

Read `asset.settings.report.lightmaps` on the import result. Each entry identifies the source material, mesh and primitive, the atlas coordinate set, and whether emission and occlusion use it. Repeated instances of the same primitive share its bake. For per-instance lighting differences, export distinct primitives with their own lighting UVs. Check the result in two camera views and at both texture quality levels. `models.prepare` refuses `lightmap`: a stored model keeps the lightmap it was imported with, so import the file again to change the choice.

## What survives the bake

The importer preserves the authored lighting UVs and resamples the first UV layer's channels onto that atlas. It rotates tangent-space normals into the new frame and fills chart margins before the usual [material packing and streaming](material-detail.md). The runtime still samples a single UV pair. The baked light stays attached to the mesh if it moves. Surface repetition is limited by atlas resolution, so split very large surfaces or increase `textureEdge` if detail becomes soft.

Use repeat addressing on the first UV layer. Base color, metallic-roughness and first-layer emissive maps support glTF texture transforms. Apply transforms on second-layer lighting, occlusion and normal maps in Blender before export. Omit additional `uv` preparation to retain the authored layout. With it, the light is packed again into the new atlas, and a model that also has glowing surfaces is refused. Overlap checks apply within each primitive. Invalid, degenerate, overlapping or out-of-range atlas triangles fail import. Work limits bound overlap checks, rasterization and total baked channel pixels across the model.

## Optional Blender bake helper

If you author in Blender 4.x or 5.x, [`tools/blender/bake_lightmap_glb.py`](../tools/blender/bake_lightmap_glb.py) automates UV2 unwrapping/clamping, Cycles diffuse indirect (or combined) baking, linear-to-sRGB + HDR `KHR_materials_emissive_strength` scaling, light denoising, optional bounded interior AO, and post-export `TEXCOORD_1` verification without modifying your `.blend` file:

```sh
blender --background scene.blend --python tools/blender/bake_lightmap_glb.py -- \
  --out room_lightmapped.glb --mode indirect --edge 1024 --samples 64
```

Useful tips for indoor scenes:
- **Enclosed-room AO:** Blender's built-in `AO` bake uses an unbounded ray distance and bakes solid black inside closed rooms. Pass `--ao-distance 0.8` (metres) to bake bounded ambient occlusion instead, or omit AO when baking full multi-bounce indirect lighting.
- **Live local shadows:** In PsychoEngine, point and spot lights default to box-proxy shadows. Set `"shadow": "map"` on `Light` components for mesh-accurate shadows alongside baked indirect light. The local shadow atlas holds 12 faces in `standard` (6 in `compact`), which covers up to 2 shadow-mapped point lights (6 faces each) or 12 spotlights (1 face each).
- **Detail budget:** Each lightmapped material adds an emissive detail texture alongside its surface maps. For multi-material GLBs near the 64 MiB per-model detail cap, assign `textureEdge` per material in `asset.import` or split large rooms into separate GLBs.
