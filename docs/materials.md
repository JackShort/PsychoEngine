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
| `skin` | [Diffuse light spread under the surface](#skin), two highlight lobes, pore relief and light through thin parts |
| `hair` | [Fibre reflection, transmission and coloured glints](#hair) along a root-to-tip direction, for every light |
| `fabric` | Pigment-tinted grazing sheen and a softer diffuse edge |
| `foliage` | Two-sided light transmission and damped metallic response |

Each piece uses one family. Weight and layer roughness range from 0 to 1. Defaults are 1 and 0.18. The index of refraction `ior` ranges from 1 to 2.5, default 1.5. The shader uses this value for dielectric reflectance and, on glass, to [bend the view](lighting-depth.md#refraction) of the opaque scene behind it. Layer roughness blurs that view, and the glass colour tints it more along longer paths through the piece. Smooth glass also reflects the opaque scene around it. Retain PBR maps for variation within a surface. All families share one shader.
glTF scalar `KHR_materials_clearcoat`, `KHR_materials_transmission` and `KHR_materials_ior` are read on import. Transmission takes precedence when both optical layers are active. The report warns about separate coat or transmission maps the importer cannot represent. Override or clear the layer using `settings.materials.<name>.shading` with the desired values or `null`.

## Tiling and cutouts

`uvMeters:[2,1]` gives a two-by-one-metre tile in local primitive space. Boxes use separate face dimensions. A plane uses X and Z. Cylinders, tubes and cones unwrap their measured perimeter and height and use planar dimensions for the caps. The cone's texture narrows with its surface. `size` contributes to physical tiling. Subsequent instance transforms can stretch the final result. `repeat` multiplies the UVs and defaults to 1. Imported geometry retains its own UV islands. Use the [geometry tools](geometry.md) for splines or arbitrary meshes.

Legacy FBX materials can link an opacity image through `TransparentColor` and roughness through `ShininessExponent`. These auxiliary paths require a matching image name. A named override can supply a file or disable the link with `alpha:null`. The cutout test is distinct from blended transparency. All alpha layers weight colour and response by opacity when downsampling. No separate shadow texture is required.

A cutout keeps its covered area at every mip, at the cutoff its material names. The cooker measures the share of the first level that passes the cutoff, as a bilinear sample would see it, and shifts each smaller level's alpha until the same share passes. The tile records the cutoff as a test level, and the colour, depth, motion, shadow and ID passes all test against that one level. A cutoff of 0.5 cooks as it always did, and tiles cooked earlier read as 0.5. Two more steps keep thin cards whole. Texels outside the triangles of a card are filled from its border for 1/32 of the map's edge before the mips are made, so clear ground does not thin the border. A card seen edge on takes up to four alpha samples along the stretched axis instead of one blurred sample. The alpha test is fixed, so a strand thinner than a pixel is either drawn or not: lashes at 0.055 lose about a quarter of their covered pixels between 1× and 8× reduction, where hair at 0.27 stays within 1%. `tests/character_coverage.py` measures this for any model.

A test against a level that differs at every pixel would keep such a strand as a share of its pixels. It was weighed for cards and left out. It needs each mip to hold the share of texels that pass, which the fixed test cannot read, and a tile has one alpha plane. Its noise is about ±50% of a pixel at half coverage in any one frame and only settles across frames, in the colour, depth, shadow and ID passes alike, and a shadow map keeps no history to settle it in. Cards keep the fixed test. [Strands](#strands) use the changing test up close, where the temporal resolve settles it.

The importer recognises masked materials named for leaves, fronds, foliage and grass. `settings.materials.<name>.foliage` can force or suppress that texture flag. Set `cutoff` for a region to a value from 0 to 1. Zero requests opaque treatment.

## Skin

Skin is the `skin` family on a material: `settings.materials.<name>.shading = {"family":"skin"}`. The surface keeps its own base colour, normal and roughness maps.

**Light under the surface.** One profile, the normalized diffusion of Christensen and Burley (2015), describes how far diffuse light travels before it leaves. Its shape `d` is 0.45, 0.09 and 0.072 mm for red, green and blue at full scale, and the mean distance is 2.5 `d`. `weight` scales these distances in sevenths, `round(7 × weight)` from 1 to 7, so the default of 1 is full scale and 0.57 gives four sevenths. The same profile is used in three ways.

- Near the camera a screen pass spreads the light. The forward pass writes diffuse light on skin to its own `Rgba16Float` target, and the pass filters that target alone with 16 taps placed where the red profile holds equal energy. Each tap is weighed per colour by its distance on the surface, taken from its radius on screen and its step in depth, so light does not cross a silhouette. Two bodies in contact do not share light. The brightness of the base colour is divided out before filtering and restored after, so freckles and paint stay where they are. The result is added before any transparent surface draws. Highlights, eyes, hair, cloth and armour are not in that target and stay sharp.
- At a distance the surface shader holds the profile integrated over the local curvature: Lambert with the terminator softened per colour, same total. Red sees the smoothest normal.
- Between the two the blend follows the mean red distance in pixels, from 0.75, where the pass starts, to 2, where it carries all of it. Both sides compute the same number, so a face keeps its complexion as the camera moves.

The pass does not run when no visible skin could reach 0.75 pixels, on the compact profile, in a diagnostic view, or on a draw that sets `shading.subsurface` to `false`. A world with no skin does not allocate the target, and nor does the compact profile. A project whose plugins request normals, object IDs and material IDs together leaves no room for it, and skin then uses the distant form at every range.

**Highlights.** The two GGX lobes use 0.75 and 1.3 times the surface roughness, mixed 85 to 15. The normal-variance filter keeps highlights stable at a distance. At import, an explicit `roughness` on an active skin layer sets the surface roughness factor. Omit it to keep the model's factor. In both cases the roughness texture still multiplies that factor. An instance layer uses the existing surface roughness.

`ior` sets the Fresnel curve. `skinSpecular` scales the reflected light from 0 to 1 without changing diffuse light, pore relief or scattering distance. Its default is 1. For example, `{"family":"skin","roughness":0.58,"skinSpecular":0.6}` on an imported material broadens the highlights of a smoother surface and keeps 60% of its reflection strength.

On glTF skin, the importer reads `KHR_materials_ior.ior` and `KHR_materials_specular.specularFactor` unless the selected layer supplies the corresponding field. A zero factor turns reflections off. The import report warns about unsupported specular textures and tint. Reimport the model and rebuild the game to pick up these values from an existing file.

**Pores.** Without a pore map the shader adds fine relief from tiling noise, about 21 mm to a tile whatever the unwrap. It bends the highlight normal, never the diffuse one, and dims the highlight in pores. Once the relief is smaller than a pixel it widens the highlight instead.

**Light through thin parts.** Each skin vertex stores how much body lies under it. The share of light that crosses is `¼e^(−s/d) + ¾e^(−s/3d)` per colour, so red passes first. The sun is tested for shadow on the far side. A lamp is looked up a second time only where the skin is thin enough to matter.

The importer measures that depth at the rest pose: 12 rays into the body from each vertex, combined so that a sheet reads its own thickness and one long path cannot hide a short one. It stores 0.5 to 64 mm in the fourth normal byte, 18 steps to a doubling. A glTF primitive can supply it instead as `_THICKNESS`, one float per vertex in metres whatever the node's scale. A vertex left at zero is measured. The import report lists `skinThickness` with `vertices`, `authored`, `thinVertices` and `thinnestMm`.

The fourth normal byte belongs to the family the import names. Set skin and hair there. A `shading` on an instance that turns another family's piece into skin finds no depth in it.

Check it with the `skin` pass of `render.capture` or `view.diagnose`: red is thinness, green the share of scattering left to the screen pass and blue its reach in pixels. `shading.subsurface` in the renderer's report says whether the pass was `available`, whether the last frame `drawn` it and the `reachPx` that decided.

## Hair

Hair, beards, brows and lashes are the `hair` family on cards or a cap. `weight` is the share of the fibre response over the plain surface, `roughness` the width of the highlight along the fibre and `ior` the fibre's reflectance.

**Direction.** A fibre needs a root-to-tip direction at every point. In order:

1. `_FLOW` on a glTF primitive, three floats per vertex in the mesh's own space. It is stored as an angle around the vertex normal in the fourth normal byte and follows skinning.
2. Otherwise the importer derives it from the texture: the direction in which V increases on each triangle, averaged at the vertex. Mirrored islands keep root to tip.
3. Where a triangle's UVs collapse, the shader takes the direction of V from screen derivatives, checks it against the size of its own inputs, projects it onto the surface and falls back to a fixed tangent of the normal if nothing is left.

The import report lists `fibreFlow` with `authored`, `fromUv`, `perPixel`, `collapsedTriangles` and `mirroredTriangles`.

**Light.** Three paths after Marschner and others (2003): a narrow white highlight shifted towards the root, light passed through the fibre and a broader pigment-tinted glint shifted towards the tip. The sun and every lamp in the cluster each get their own highlight, shadow and falloff. Thin wisps and rims pass more light than a dense card facing the camera. The environment contributes one wide lobe.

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

The cards always draw and always cast the hair's shadow. Once the hair is `pixels` wide and its detailed level has loaded, strands fade in over the cards across eight frames. They go again below 0.82 of that width. Each strand is a ribbon turned to face the camera, never drawn thinner than a pixel. It is lit as part of its lock: its card's normal says which side the light is on, from any view. A thinner strand covers that share of its pixels by a pattern that changes every frame and settles in the temporal resolve. Nothing of hair changes at play distance.

`shading.strands:false` on a draw leaves strands out. The compact profile never draws them. `shading.strands` in the renderer's report gives `enabled`, `drawn`, `parts`, `triangles` and `widestPx`. `tests/character-skin.mjs --feature strands` draws an exported stage with and without them and checks these rules.

`tests/character_stage.py` lights any character GLB with fixed cameras under snow daylight, firelight, a low sun from behind and a torch carried round the head, and writes matched frames per engine build. With `--export` it also seals a web build that `tests/character-skin.mjs` draws with the skin pass on and off. `--export-view portrait play21` seals one more build per named view with the camera held there, for the desktop player, which takes no camera from a script.

`tests/character-timing.mjs` draws that build from a portrait of each character, the dialogue view, three play distances and an empty view, and writes GPU time per frame, frame intervals and memory for each. The desktop player reports the same two close-up states under `metrics.graphics.closeUps`.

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

`tests/character_desktop.py` plays the held views in the desktop player and records what it reports. The player presents with the display and chooses 120 or 60 Hz from the GPU time it measures, and the GPU clocks to the load, so a reading there says which rate a run held and little about cost: 4 to 6.6 ms at 120 Hz and 10 to 12 ms at 60 Hz for the same work. On the same machine at 1920 by 1080 with the resolution held, twelve runs of each view on each build:

| View | Before | After |
| --- | --- | --- |
| Portrait, runs held at 120 Hz | 9 of 12 | 6 of 12 |
| Portrait, median reading at 120 Hz | 6.0 | 6.0 |
| Play from 21 m, runs held at 120 Hz | 9 of 12 | 10 of 12 |
| Play from 21 m, median reading at 120 Hz | 5.6 | 6.3 |

Twelve runs do not separate nine from six, and the portrait is the view to watch. The player also sizes its frame to the time it measures, and that was held here so the builds drew the same pixels. Memory there goes from 228 to 276 MiB.

[The record](evidence/skin-hair.json) holds every view, percentile and run. Run `tests/character-timing.mjs` on a stage before and after a change to these shaders to see whether the figures still hold.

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
| `extras.psychoengine` on a material | Object with `version` 1 | The material's own `shading` and `groom` | The import settings |

Positions are in metres on glTF's axes. Material names are matched exactly.

A material can carry its own settings, so a character keeps its skin and hair wherever it is imported:

```json
{"name":"Example.hair","alphaMode":"MASK","alphaCutoff":0.27,
 "extras":{"psychoengine":{"version":1,
   "shading":{"family":"hair","weight":0.66,"roughness":0.47},
   "groom":{"strands":4000,"widthMm":0.08}}}}
```

`shading` and `groom` take the forms that `settings.materials.<name>` takes. Each is used unless the import names the same key for that material, so `"groom":false` in the import settings leaves a carried groom out and keeps the carried shading. Carried settings come before a `shading` set for the whole model. A file of another version, or one with a key this version does not know, is refused by name, so nothing is read by half. The import report lists `carried` with the `version` and the `materials` that supplied something.

`tests/character_payload.py` writes such a file, with a head, hair cards and both attributes, imports it and checks the report. Use it as the pattern for an exporter:

```sh
python3 -B tests/character_payload.py --engine ./pe --keep target/example-character.glb
```

Pore, scattering, mask and wrinkle textures have no slot yet. Paint freckles, lips, scars and cosmetics into the base colour and roughness.

## Check a build

Read `metrics.graphics.surfaceFamilies` on the presented player. Counts refer to submitted pieces. `models.inspect` with `table:"pieces"` shows imported factors. Use the indirect, specular, base colour, normal and material passes to isolate contributions.

```sh
python3 scripts/author.py tests/fixtures/shading.psy --out target/light-stage --browser
REPORT=target/light-stage FRAMES=target/light-stage-view W=1280 H=720 node tests/shading.mjs
```

The script compares the seven families with a second row of standard surfaces under matching lights. The camera switches with Space. It checks the actual family counts, samples 14,071 pixels per surface at this resolution and verifies that all six specialised layers alter the image. Indirect light and spatial variation can affect even the control surface. The measurement detects a missing response and cannot certify an exact BRDF.
