# Import formats

`asset.import` and `fab.import` convert each source below into the same cooked model, texture or sound that glTF, FBX, PNG and WAV sources produce. [Models, materials and animation](models.md) describes the shared settings, budgets and reports. This page lists what each additional format supports, what it leaves out and how to test it.

Every reader works on bytes already in memory. It opens no host path or URL, bounds each count, size and nesting depth, and returns an error that names the fault for malformed input. A ZIP resolves references between its own members only.

## Files beside a model

An FBX, an OBJ, a USD layer and a `.gltf` name their pictures, and an OBJ its library and a `.gltf` its geometry, instead of holding them. `asset.import` brings those files from the folder of the model. It looks for each picture under the name that the file gives, then by its bare name beside the model, in `textures/`, in `../textures/` and in `<model>.fbm/`. If it is in none of them, it looks through all of `assets/`. It never leaves `assets/`. `report.files` lists what was used with a digest of each, and a changed file makes the next import a new one.

Most sets name their pictures by a path on the computer of their maker, such as `D:\Work\Coat\Coat_Albedo.tga`. In `assets/` a file of that name counts first, then one with another ending, such as `Coat_Albedo.png`. Of several it is the one whose folders are most like those in the path, and then the nearest to the model. Two that are equally good give none, and the report names both.

A ZIP brings everything together, and is the only way for `fab.import`. There a picture is also found by its bare name in any folder.

A picture that is nowhere leaves its material with its plain values, and the report warns with its name:

```text
wood names the normal picture maps/wood_n.png, which is neither in the model nor in the project. Put it beside the model, or name one in settings.materials.wood.normal
```

Geometry that is nowhere stops the import. Only a USD comes in without its missing layers, and names each in a warning. What `settings.maps` and `settings.materials` say wins over the file, and nobody looks for a picture that they replace. `null` leaves one out.

Many FBX files have lost their links. In a ZIP, a material without a picture therefore takes the one whose name belongs to it: `T_Wood_BaseColor_2k.png` for `wood`. Each slot has its endings, such as `_albedo`, `_diffuse`, `_orm`, `_n`, `_rough`, `_metallic`, `_ao`, `_opacity` and `_emissive`. Two sets that fit as well give none. The same holds for an OBJ material that no library describes.

Outside a ZIP it takes such pictures only from near the model: from its folder and those in it, and from a folder `Textures`, `Maps`, `Materials` or `Images` beside that or beside one above it. The name of the file must begin with the whole name of the material and go on with what it shows, as in `Coat_Albedo` for `Coat`, `M_Coat` or `Coat.001`. `Coat_Red_Albedo` belongs to `Coat_Red` only. If no file is called so, a folder `Coat` with a single set belongs to `Coat`, whatever its files are called. The report says which pictures were taken this way. A value in `settings.materials` stops it for that slot, also a number.

A metallic picture whose alpha is not full holds there how smooth the surface is, as many sets pack it. It becomes the roughness, unless the material has one.

A normal map whose name ends in `dx`, `normaldx` or `directx` has its green pointing down and is turned round, unless `flipGreen` already says so.

## FBX

| Source | Result |
|---|---|
| Embedded files, `RelativeFilename`, `FileName` | The picture, in this order. The first picture of a layered texture. |
| `DiffuseColor`, `BaseColor`, `NormalMap`, `Bump`, `EmissiveColor`, and the names of physical materials such as `Maya\|TEX_roughness_map` | Color, normal, glow, roughness, metal and occlusion. A grey picture under `Bump` is a height and becomes a normal map. |
| `ShininessExponent`, `Shininess` | Roughness is `1 − √value / 10`. A picture there is a gloss, unless its name says roughness or Blender wrote the file. |
| `ReflectionFactor` | Metal in a file that Blender wrote. Otherwise only a picture whose name says metal. |
| `TransparentColor`, `TransparencyFactor`, `Opacity` | Holes, cut at half opacity. When it is the color picture, its alpha counts. |
| A picture named `…_ORM` or `…_ARM` | Occlusion, roughness and metal from its red, green and blue, wherever it is linked. |
| `Translation`, `Rotation` and `Scaling` of a texture | How the pictures lie. One way for each material. |
| `LayerElementMaterial` | A mesh with several materials falls into one part for each. |
| `UnitScaleFactor`, `UpAxis` | Metres with Y up, in the points and the nodes themselves. |
| Pivots, `RotationOrder`, `PreRotation`, `GeometricTranslation`, `InheritType` | Where a part lies and how it turns, as in its program. |
| Polygons with more than three corners | Triangles, also where the face is hollow. |
| Smoothing groups and soft edges | Normals for a mesh that has none of its own. |
| `Skin`, `Cluster` | The four strongest bones of each point. |
| `BlendShape` | [Morph targets](models.md), one for each step of a shape. A shape without normals gets those of the bent surface. |
| `AnimationStack` | One clip for each, with its layers laid over each other. It is sampled at the frames per second of the file, between 30 and 120, and keys that change nothing are left out. |

Binary and text files are both read. What a file holds and the import leaves out is named in a warning: lamps, cameras, curves, NURBS, point caches, constraints, a third UV set, a second set of vertex colors, and the smooth surface of a mesh whose file holds only the coarse cage. Hidden parts come in, and a warning names them.

Only `pe` reads FBX files, with [ufbx](https://github.com/ufbx/ufbx) in a process of its own, so a damaged file ends with a sentence and not with the session. A file may take 3 GiB of memory and two minutes, and a large one more: twelve times its own size, and a minute for each 256 MB. When that is not enough, the import says which of the two it was, and `settings.readLimits` allows more, such as `{"memoryGiB":32,"minutes":20}`. A game never holds the reader: its models are finished when it is built.

A color picture with clear and solid texels cuts holes, also when nothing links its alpha. A material without values is plain grey, half rough and no metal. A picture that is linked to something else, such as `SpecularColor`, is named in a warning.

## Wavefront OBJ and MTL

Import an `.obj` with its `.mtl` libraries and their textures beside it, or a ZIP holding all of them.

```sh
pe --session "$SID" asset.import --base "$REV" --id crate --path assets/source/crate.zip \
  --author "Studio" --license "CC0-1.0" --distribute true --key crate-source \
  --settings '{"file":"crate/crate.obj","metresPerUnit":0.01,"up":"Z","pivot":"floor"}'
```

`REV` is the `revision` of `session.attach`. The file has to be in the project's `assets/` folder. Read `details.report` in the answer.

An OBJ carries no unit or up axis. The importer assumes metres and Y up. Set `metresPerUnit` and `up` when the exporter used another convention. When a ZIP holds a GLB, glTF or FBX beside an OBJ copy, the importer keeps choosing the GLB, glTF or FBX. Name the OBJ in `settings.file` to select it.

| Source | Result |
|---|---|
| `v`, `vt`, `vn` | Positions, the first two texture coordinates and normals. V is flipped to the cooked convention. `v x y z r g b` adds an opaque vertex colour. |
| `f` | Triangles, quads and polygons up to 4,096 corners, with one-based or negative relative indices. Polygons up to 32 corners are ear clipped in their own plane, so concave outlines stay inside their boundary. Larger ones use a fan and add a warning. |
| `o`, `g` | Each distinct name becomes one rigid node at the origin. All of them are imported, also collision meshes and baked levels: `nodes`, `excludeNodes` and `allNodes` select in glTF, GLB and FBX files only. |
| `s` | Faces without `vn` get generated normals. Inside a smoothing group they average across shared positions. With `s off`, or no `s` statement, each triangle is faceted. |
| `usemtl`, `mtllib` | One material per name. Up to 16 libraries and 1,024 materials. A missing library or undefined material adds a warning and uses a grey default. |
| `Kd`, `d`, `Tr`, `Ke` | Base colour, opacity and emission. Opacity below one selects alpha blending. |
| `Ns`, `Pr`, `Pm` | Roughness is `1 − √(Ns / 1000)`, the Blender convention. An explicit `Pr` wins. `Pm` sets the metallic factor. |
| `map_Kd`, `map_d`, `map_Ke`, `map_Pr`, `map_Pm` | Colour, opacity, emission, roughness and metallic maps. `-imfchan` picks the channel of a single value. `-s` and `-o` scale and offset the texture coordinates, one way for each material. |
| `norm`, `map_Kn` | A tangent-space normal map, scaled by `-bm`. |
| `map_Bump`, `bump` | The same. A grey picture is a height and becomes a normal map: at `-bm 1`, white lies one hundredth of the picture's width above black. |
| `map_Ns` | A gloss, whose opposite is the roughness. It is the roughness itself when its name says so. |
| `map_Ka` | The occlusion, only when its name says so. |

Texture paths resolve relative to the library. `settings.maps` and `settings.materials` override any channel, exactly as for FBX. A material with no library definition also searches the archive for an unambiguous texture set named after it.

Lines, points, curves and free-form surfaces are skipped with a warning. Specular, displacement, decal and reflection maps have no cooked channel and are named in a warning. An OBJ has no hierarchy, skin, blend shape or animation, and `lightmap` needs a glTF source.

Limits: 1 MiB per logical line, 200 million entries per `v`, `vt` and `vn` list, 4,096 objects and groups, and the shared limits of 100 million triangles and 200 million vertices. Errors name the line, for example `OBJ line 812: face index 9 is outside the 8 elements defined so far`.

```sh
./scripts/with-env venom test --release plugins/importers/src/importers_tests.blood
```

## Compressed and quantized glTF

A GLB or glTF that uses any of these extensions is expanded in memory before the ordinary glTF reader validates it. Every setting, report field and budget in [Models, materials and animation](models.md) then applies unchanged. Such a file always converts to a cooked model, with or without `settings.visual`.

| Extension | Support |
|---|---|
| `EXT_meshopt_compression` | Buffer views in `ATTRIBUTES`, `TRIANGLES` and `INDICES` mode, with the `NONE`, `OCTAHEDRAL`, `QUATERNION` and `EXPONENTIAL` filters. A fallback buffer needs no bytes. Geometry, skins, morph targets and animation samples can all sit in compressed views. |
| `KHR_draco_mesh_compression` | Triangle-list primitives with sequential or EdgeBreaker connectivity, including streams written by older Draco versions. Positions, normals, texture coordinates, colours, joints and weights map by the extension's attribute ids. Point and face counts come from the stream, since Draco can split or merge points. |
| `KHR_mesh_quantization` | Integer `POSITION`, `NORMAL`, `TANGENT` and `TEXCOORD_n` accessors, normalized or not, on primitives and morph targets. They become floats. The node or texture transform that carries the dequantization scale applies as usual. |

Not supported: Draco point clouds and triangle strips, sparse accessors with integer geometry, and `KHR_meshopt_compression`. A file that marks another unsupported extension as required is still rejected by name.

The decoders are `plugins/importers/src/meshopt_codec.blood` and `plugins/importers/src/draco.blood`. They work under explicit ceilings: the shared triangle and vertex budgets, and 384 MiB for all buffers of one file after expansion. Stride, count, mode and filter are checked before a decoder runs. A stream that fails to decode reports its buffer view or its mesh and primitive.

```sh
./scripts/with-env venom test --release plugins/importers/src/gltf_expand_tests.blood
```

## Universal Scene Description

Import a `.usda` text layer, a `.usdc` binary crate, a `.usd` file holding either, a `.usdz` package, or a ZIP holding layers and their textures. A package's root is its first member. A ZIP with several layers needs `settings.file`.

```sh
pe --session "$SID" asset.import --base "$REV" --id kiosk --path assets/kiosk.usdz \
  --author "Studio" --license "CC-BY-4.0" --distribute true --key import-kiosk \
  --settings '{"fitHeight":2.4,"clips":["Wave"]}'
```

A stage may be spread over many files. Those beside the model are brought along, as far as references lead. A layer or a prim that is nowhere gives a warning with its name, and the rest comes in. What the table calls left out gives a warning too.

| Area | Read | Left out |
|---|---|---|
| Composition | Sublayers with their time offsets, inherits, variants, references, payloads and specializes, in the order of OpenUSD. List edits with `prepend`, `append`, `add`, `delete` and `reorder`. Packages inside packages. Scene graph instances, whose materials are cooked once. | Value clips, relocates and splines. Inactive prims, patterns (`class`) and prims that only a stronger layer speaks of (`over`), which are not part of a stage and give no warning. |
| Stage | `upAxis` Y or Z and `metersPerUnit`, converted to Y up and metres. A stage that states no unit is in centimetres, as USD defines. `settings.up` and `settings.metresPerUnit` apply on top. `timeCodesPerSecond` and the start time code set clip time. | Lamps, in a warning. Cameras, physics and render settings, without one. |
| Transforms | `xformOpOrder` with translate, scale, rotateX, rotateY, rotateZ, the six three-axis rotations, orient and transform ops in any precision, and `!invert!`. Each `Xform`, `Mesh`, `SkelRoot`, `Skeleton` or prim with ops becomes a node. | Animated ops, which stand as they do at the first moment, with a warning. |
| Meshes | `Mesh` points, polygons of up to 4,096 corners with ear clipping, holes, left-handed orientation, normals and `primvars:normals`, one texture coordinate set, and indexed primvars in constant, uniform, vertex, varying and face-varying interpolation. `GeomSubset` face sets with their own material. `visibility` and the `guide` and `proxy` purposes hide a subtree. A skeleton in it still moves its mesh. | Subdivision: a mesh whose `subdivisionScheme` is not `none` imports as its control cage with round normals, with a warning. Creases and corners, which are ignored. Point caches, which use their earliest sample with a warning. `Cube`, `Sphere` and the other shape prims, points, volumes and `PointInstancer`, each named in a warning. Curves, which are hair and come in with `settings.hairGroom`. A stage without a mesh is taken for hair by itself. |
| Materials | `material:binding`, inherited down the hierarchy, with the preview purpose first and `full` last. `UsdPreviewSurface` diffuse color, emissive color, roughness, metallic, opacity, opacity threshold, normal and occlusion, as values or `UsdUVTexture` files, through material and node graph interfaces. A single channel output picks that channel. `inputs:scale` tints a color and turns a value round. Clearcoat and IOR as values. `UsdTransform2d` scale, rotation and translation, one way for each material, and the `UsdPrimvarReader_float2` primvar name. A mesh without a surface shader shows `displayColor` and `displayOpacity` as vertex colors. | MaterialX and MDL shaders other than `ND_UsdPreviewSurface_surfaceshader`, which import plain with a warning. The specular workflow, displacement, collection based bindings, and all but the first `<UDIM>` tile, each with a warning. Wrap modes: a picture repeats. |
| Skeletons & Blend Shapes | `Skeleton` joints with rest and bind transforms, either derived from the other when one is absent. `skel:skeleton`, inherited. Joint indices and weights of any element size in vertex or constant interpolation, reduced to the four strongest, a mesh's own `skel:joints` order and `geomBindTransform`. `skel:blendShapes` and `skel:blendShapeTargets` pointing to `BlendShape` prims (`offsets`, optional `normalOffsets`, sparse `pointIndices`, and progressive `inbetweens:<name>` attributes with `weight` metadata and optional `:normalOffsets`), honoring `settings.morphs:false` and matching cooked glTF/FBX morph budgets. | Sub-skeleton blend shape remapping beyond the bound mesh points. |
| Animation | `SkelAnimation` translations, rotations, scales and `blendShapes` / `blendShapeWeights` time samples (on skinned meshes or morph-only meshes without a skeleton), one clip for each `SkelAnimation`, which moves all that name it, selected with `settings.clips`. Samples keep their times, insert exact progressive in-between threshold crossings, and interpolate linearly. A file with only a movement comes in too, also without a skeleton. | Spline curves. |

Texture files lie in the package, or beside the layer as [above](#files-beside-a-model). The texture coordinate primvar is the one the material's reader names, else `st`, `UVMap`, `st0`, `uv` or `map1`.

`settings.variants` chooses variants, by set for the whole stage as in `{"size":"big"}`, or for one prim as in `{"/Chair":{"size":"big"}}`. Otherwise the file's own choice counts. The import report lists them below `variants`: the prim, the set, its names and the chosen one.

Limits: 1,024 layers, 4,096 of them below one layer, 1,048,576 prims nested at most 256 deep, references that lead on at most 256 times, and the shared budgets for nodes, materials, triangles, vertices, keys and clips. Layers and pictures count against the [size of the source](#files-beside-a-model). Crates of version 0.4 to 0.12 open, with at most 1,048,576 entries in a table and 2 GiB in one list. Counts are checked before anything is allocated for them. A reference that leads back to itself gives a warning and ends there.

```sh
./scripts/with-env venom test --release plugins/importers/src/importers_tests.blood
```

## KTX2 and Basis Universal textures

A `.ktx2` file is accepted wherever a PNG, JPEG, TGA or WebP texture is: as a named surface, as a map in a ZIP, as an FBX, OBJ or USD material texture, and as a glTF image. Only the base level is decoded, to RGBA8. It then follows the ordinary path through `packages/art`, so the cooked tiles, sizes and budgets are the same as for a PNG of the same pixels.

| Content | Support |
|---|---|
| Basis Universal ETC1S | BasisLZ supercompression, with or without an alpha slice. |
| Basis Universal UASTC | LDR 4x4 blocks, plain or Zstandard supercompressed. |
| Uncompressed | `R8`, `R8G8`, `R8G8B8`, `B8G8R8`, `R8G8B8A8` and `B8G8R8A8` in `UNORM` and `SRGB`, and `R16`, `R16G16`, `R16G16B16` and `R16G16B16A16` in `UNORM`, reduced to 8 bits. Plain, Zstandard or zlib supercompressed. |
| glTF `KHR_texture_basisu` | A texture that names a KTX2 image uses it, also when a PNG or JPEG fallback is present. Such a file always converts to a cooked model. |

Colour values keep the encoding they were stored with, as they do for PNG, so the map's role decides between sRGB and linear. `KTXorientation` is honoured, and premultiplied alpha is divided out. A one-channel texture is grey. A two-channel texture, including the red-green layouts of ETC1S and UASTC, is read as a tangent-space normal and its Z is rebuilt.

Not supported: mip levels other than the base, array, cube and 3D textures, video, float and packed formats, GPU block formats stored directly (BC1 to BC7, ETC2, ASTC), UASTC HDR and the newer Basis codecs, and KTX version 1. Each is rejected by name, for example `unsupported KTX2 texture: ... (vkFormat 145)`. A bare `.basis` file is not a texture source either: a named surface refuses it with the list of accepted formats. Give the same data a KTX2 container instead, for example with `basisu -ktx2`.

Limits: 8,192 texels per edge, 14 levels in the index and 256 MiB of decoded pixels. Every offset and length in the header, level index, data format descriptor and metadata must lie inside the file, and a level must have exactly the size its dimensions imply before and after inflation. `plugins/importers/src/basisu.blood` decodes Basis Universal data and `plugins/importers/src/zstd.blood` Zstandard.

```sh
./scripts/with-env venom test --release plugins/importers/src/ktx_tests.blood
```

## Streamed long audio

The player decodes a sound imported whole into memory before it plays: a minute of 48 kHz stereo takes 22 MiB. A project can limit such files in `game.budgets.assets`. For long music, dialogue, ambience or high-fidelity recordings, import with `settings.stream:true` on `asset.import`, `media.import` or `fab.import` (lifting the 90-second whole-sound trim cap on `media.import` and `fab.import`). The file is decoded in independent blocks at import and again at playback, and is never held as whole PCM on either side.

```sh
pe --session "$SID" asset.import --base "$REV" --id theme --path assets/theme.flac \
  --author "Composer" --license "Commissioned work" --distribute true --key import-theme \
  --settings '{"stream":true,"codec":"flac"}'
```

A streamed asset works uniformly across `play.audio`: as looping `music` / `ambient` beds, one-shot `cues`, [sound cursors](sound-cursors.md), procedural graph `sample` nodes (finite or continuous), and imported convolution `reverb` impulse responses.

| Stage | What happens |
|---|---|
| Import | The source is a WAV, FLAC, Ogg Vorbis or MP3 file of up to 1 GiB, with 1 to 8 channels at 8 to 96 kHz. Sources with more than two channels (such as quad, 5.1 or 7.1) fold deterministically to stereo (or mono with `settings.mono:true`) using ITU-R BS.775 speaker weights normalized by the largest channel sum to prevent clipping. `settings.start` and `settings.seconds` (up to 3,600 s) select a span, `settings.gain` (0 to 8) scales it and `settings.codec` selects `"adpcm"` (default, alias `"ima-adpcm"`) or lossless `"flac"`. |
| Storage | Both codecs keep asset format `wav` and export as `audio/<id>.wav` with sealed `settings.stream` metadata. `"adpcm"` stores 4-bit IMA ADPCM in 2,041-frame independent blocks (~4:1 compression, 30–46 dB SNR). `"flac"` stores standard RFC 9639 lossless 16-bit FLAC with a `SEEKTABLE` and 2,048-frame independent blocks (~1.6–3× compression, bit-exact 16-bit lossless / >96 dB SNR). |
| Playback | The player fetches the file once, checks its length and SHA-256 against the build manifest and keeps only the encoded bytes resident. In `web/audio.mjs`, looping beds, finite one-shot cues and seeking sound cursors decode half-second windows ahead of the device clock with 64-frame complementary overlap ramps. In `packages/sound` (native and Wasm `SoundBank`), graph `sample` nodes use a bounded 2-block LRU cache (`<= 16 KiB` decoded) for sample-identical interpolation across block boundaries. |

The report gives `codec`, `rate`, `channels`, `frames`, `seconds`, `blocks`, `encodedBytes`, `sourceBytes`, `peakBeforeClipping`, and `sourceChannels` / `folded:true` when a multi-channel source was folded down. `audio.inspect.files` marks the row with `stream:true`, reports `codec`, and adds `streamBytes` and the stream limits.

Limits: by default the size of a cooked stream is not limited. A project can set `game.budgets.assets.maxFileBytes`, 24 MiB in the `web` profile. In IMA ADPCM that is about 8 minutes 42 seconds of 48 kHz stereo (9 minutes 28 seconds at 44.1 kHz, twice as long in mono); in lossless FLAC capacity depends on signal compressibility (typically 3–5 minutes of 48 kHz stereo). A source that exceeds 24 MiB fails with an actionable error. A project can limit all its streams together with `game.budgets.assets.maxAudioStreamBytes` (48 MiB in the `web` profile). Each stream counts three seconds of decoded samples against `maxAudioDecodedBytes`.

A WAV source that holds ADPCM samples or has a chunk that runs past the end of the file is refused before decoding. A damaged file fails with the reason that the decoder gives, for example `OGG Vorbis stream missing required header packets`.

Remaining limits: sources with more than 8 channels are refused, and lossless FLAC streams are stored at 16-bit depth. A `sample` file in a sound graph follows [the limits in `game.budgets.assets`](sample-reader.md#clocks-and-limits).

```sh
./scripts/with-env venom test --release packages/engine/src/asset_imports_tests.blood
./scripts/with-env venom test --release packages/sound/src/bank_parity_tests.blood
node tests/unit/audio-stream.mjs
node tests/unit/pcm-source.mjs
```
