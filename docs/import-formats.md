# Import formats

`asset.import` and `fab.import` convert each source below into the same cooked model, texture or sound that glTF, FBX, PNG and WAV sources produce. [Models, materials and animation](models.md) describes the shared settings, budgets and reports. This page lists what each additional format supports, what it leaves out and how to test it.

Every reader works on bytes already in memory. It opens no host path or URL, bounds each count, size and nesting depth, and returns an error that names the fault for malformed input. A ZIP resolves references between its own members only.

## Wavefront OBJ and MTL

Import a bare `.obj`, or a ZIP holding the OBJ, its `.mtl` libraries and their textures. A ZIP is the only way to bring materials with maps, since a bare file cannot reach its library.

```js
const result = await call("asset.import", {
  base:ctx.revision, id:"crate", path:"assets/source/crate.zip",
  author:ctx.input.author, license:ctx.input.license,
  distribute:ctx.input.distribute, requestKey:"crate-source",
  settings:{file:"crate/crate.obj", metresPerUnit:0.01, up:"Z", pivot:"floor"}
})
return result.details.report
```

An OBJ carries no unit or up axis. The importer assumes metres and Y up. Set `metresPerUnit` and `up` when the exporter used another convention. When a ZIP holds a GLB, glTF or FBX beside an OBJ copy, the importer keeps choosing the GLB, glTF or FBX. Name the OBJ in `settings.file` to select it.

| Source | Result |
|---|---|
| `v`, `vt`, `vn` | Positions, the first two texture coordinates and normals. V is flipped to the cooked convention. `v x y z r g b` adds an opaque vertex colour. |
| `f` | Triangles, quads and polygons up to 4,096 corners, with one-based or negative relative indices. Polygons up to 32 corners are ear clipped in their own plane, so concave outlines stay inside their boundary. Larger ones use a fan and add a warning. |
| `o`, `g` | Each distinct name becomes one rigid node at the origin. `nodes`, `excludeNodes` and `allNodes` select by that name or by its order of first use. Collision and LOD name prefixes are skipped by default, as for other formats. |
| `s` | Faces without `vn` get generated normals. Inside a smoothing group they average across shared positions. With `s off`, or no `s` statement, each triangle is faceted. |
| `usemtl`, `mtllib` | One material per name. Up to 16 libraries and 1,024 materials. A missing library or undefined material adds a warning and uses a grey default. |
| `Kd`, `d`, `Tr`, `Ke` | Base colour, opacity and emission. Opacity below one selects alpha blending. |
| `Ns`, `Pr`, `Pm` | Roughness is `1 − √(Ns / 1000)`, the Blender convention. An explicit `Pr` wins. `Pm` sets the metallic factor. |
| `map_Kd`, `map_d`, `map_Ke`, `map_Pr`, `map_Pm` | Colour, opacity, emission, roughness and metallic maps. `-s` and `-o` on `map_Kd` scale and offset the texture coordinates. |
| `norm`, `map_Bump`, `bump` | A tangent-space normal map, scaled by `-bm`. A greyscale height map is dropped with a warning. |
| `map_Ns`, `map_Ka` | Used as roughness or occlusion only when the linked filename states that role. |

Texture paths resolve relative to the library inside the archive, then by a unique matching filename. `settings.maps` and `settings.materials` override any channel, exactly as for FBX. A material with no library definition also searches the archive for an unambiguous texture set named after it.

Lines, points, curves and free-form surfaces are skipped with a warning. Specular, displacement, decal and reflection maps have no cooked channel. An OBJ has no hierarchy, skin, blend shape or animation, and `lightmap` needs a glTF source.

Limits: 1 MiB per logical line, 200 million entries per `v`, `vt` and `vn` list, 4,096 objects and groups, and the shared limits of 100 million triangles and 200 million vertices. Errors name the line, for example `OBJ line 812: face index 9 is outside the 8 elements defined so far`.

```sh
cargo test --locked -p engine --lib model::pipeline::tests::obj
```

## Compressed and quantized glTF

A GLB or glTF that uses any of these extensions is expanded in memory before the ordinary glTF reader validates it. Every setting, report field and budget in [Models, materials and animation](models.md) then applies unchanged. Such a file always converts to a cooked model, with or without `settings.visual`.

| Extension | Support |
|---|---|
| `EXT_meshopt_compression` | Buffer views in `ATTRIBUTES`, `TRIANGLES` and `INDICES` mode, with the `NONE`, `OCTAHEDRAL`, `QUATERNION` and `EXPONENTIAL` filters. A fallback buffer needs no bytes. Geometry, skins, morph targets and animation samples can all sit in compressed views. |
| `KHR_draco_mesh_compression` | Triangle-list primitives with sequential or EdgeBreaker connectivity, including streams written by older Draco versions. Positions, normals, texture coordinates, colours, joints and weights map by the extension's attribute ids. Point and face counts come from the stream, since Draco can split or merge points. |
| `KHR_mesh_quantization` | Integer `POSITION`, `NORMAL`, `TANGENT` and `TEXCOORD_n` accessors, normalized or not, on primitives and morph targets. They become floats. The node or texture transform that carries the dequantization scale applies as usual. |

Not supported: Draco point clouds and triangle strips, sparse accessors with integer geometry, and `KHR_meshopt_compression`. A file that marks another unsupported extension as required is still rejected by name.

The meshopt decoders are the ones in the bundled meshoptimizer library. Draco streams decode with the pure-Rust `draco-core` crate under explicit ceilings: the shared triangle and vertex budgets, and 384 MiB for all buffers of one file after expansion. Stride, count, mode and filter are checked before a decoder runs. A stream that fails to decode reports its buffer view or its mesh and primitive.

```sh
cargo test --locked -p engine --lib model::pipeline::tests::compressed
```

## Universal Scene Description

Import a `.usda` text layer, a `.usdc` binary crate, a `.usd` file holding either, a `.usdz` package, or a ZIP holding layers and their textures. A package's root is its first member. A ZIP with several layers needs `settings.file`.

```js
const result = await call("asset.import", {
  id: "kiosk", path: "assets/kiosk.usdz",
  author: "Studio", license: "CC-BY-4.0", distribute: true,
  settings: { fitHeight: 2.4, clips: ["Wave"] }
});
```

USD is a large format. The [`openusd`](https://crates.io/crates/openusd) crate parses the layers and composes them, and the importer reads this subset of the composed stage:

| Area | Read | Left out |
|---|---|---|
| Composition | Sublayers, references, payloads, inherits, variant selections and scene graph instances, between members of the archive. Every instance of a prototype shares its cooked material. | Layers outside the archive, which stop the import with the missing name. Value clips and nested `.usdz` packages. |
| Stage | `upAxis` Y or Z and `metersPerUnit`, converted to Y up and metres. A stage that states no unit is in centimetres, as USD defines. `settings.up` and `settings.metresPerUnit` apply on top. `timeCodesPerSecond` and the start time code set clip time. | Cameras, lights, physics and render settings. |
| Transforms | `xformOpOrder` with translate, scale, rotateX, rotateY, rotateZ, the six three-axis rotations, orient and transform ops in any precision, and `!invert!`. Each `Xform`, `Mesh`, `SkelRoot`, `Skeleton` or prim with ops becomes a node. | Animated ops. An attribute with time samples and no default value uses its earliest sample, with a warning. |
| Meshes | `Mesh` points, polygons of up to 4,096 corners with ear clipping, holes, left-handed orientation, normals and `primvars:normals`, one texture coordinate set, and indexed primvars in constant, uniform, vertex, varying and face-varying interpolation. `GeomSubset` face sets with their own material. `visibility` and the `guide` and `proxy` purposes hide a subtree. | Subdivision: a mesh whose `subdivisionScheme` is not `none` imports as its control cage with smooth normals, with a warning. Creases and corners, which are ignored. Point caches, which use their earliest sample with a warning. `Cube`, `Sphere` and the other shape prims, curves, points, volumes and `PointInstancer`, each named in a warning. |
| Materials | `material:binding`, inherited down the hierarchy, with the preview purpose preferred. `UsdPreviewSurface` diffuse color, emissive color, roughness, metallic, opacity, opacity threshold, normal and occlusion, as values or `UsdUVTexture` files, through material and node graph interfaces. A single channel output picks that channel. `UsdTransform2d` scale and translation and the `UsdPrimvarReader_float2` primvar name. A mesh without a surface shader shows `displayColor` and `displayOpacity` as vertex colors. | MaterialX, MDL and other shader networks, which import plain with a warning. The specular workflow, clearcoat, IOR and displacement. Texture rotation, wrap modes and `<UDIM>` tiles. Collection based bindings. |
| Skeletons & Blend Shapes | `Skeleton` joints with rest and bind transforms, either derived from the other when one is absent. `skel:skeleton`, inherited. Joint indices and weights of any element size in vertex or constant interpolation, reduced to the four strongest, a mesh's own `skel:joints` order and `geomBindTransform`. `skel:blendShapes` and `skel:blendShapeTargets` pointing to `BlendShape` prims (`offsets`, optional `normalOffsets`, sparse `pointIndices`, and progressive `inbetweens:<name>` attributes with `weight` metadata and optional `:normalOffsets`), honoring `settings.morphs:false` and matching cooked glTF/FBX morph budgets. | Sub-skeleton blend shape remapping beyond the bound mesh points. |
| Animation | `SkelAnimation` translations, rotations, scales and `blendShapes` / `blendShapeWeights` time samples (on skinned meshes or morph-only meshes without a skeleton), one clip per `(skeleton, animationSource)`, selected with `settings.clips`. Samples keep their times, insert exact progressive in-between threshold crossings, and interpolate linearly. | Spline curves. |

Texture files resolve against the layer that names them, then by the usual archive lookup. The texture coordinate primvar is the one the material's reader names, else `st`, `UVMap`, `st0`, `uv` or `map1`.

Limits: 64 layers and 256 MiB of them per archive, 64 MiB per text layer, 256 layers in one composed layer stack, 65,536 composed prims nested at most 64 deep, 4,096 nodes and joints together, 1,024 materials and 1,024 subsets per mesh, and the shared triangle, vertex, key and clip budgets. Before a binary crate is opened its header, section table and every value are checked: versions 0.4 to 0.12, at most 1,048,576 entries in a table, 256 MiB for one decoded array and 256 MiB for all samples of one attribute. A count that exceeds these is refused before anything is allocated for it. USD composes a sublayer once for every path that reaches it, so in an archive of several layers each layer stack is counted that way before the stage is composed. The text parser stops at 256 nested prims or dictionaries and runs on its own stack. A parse error is reported as one line without an excerpt of the file.

The `openusd` crate is MIT licensed and carries OpenUSD schema definitions under the Tomorrow Open Source Technology License 1.0, whose text and notice are in its archive. [Third-party inventory](release-licenses.md) lists it for review.

```sh
cargo test --locked -p engine --lib model::pipeline::tests::usd
```

## KTX2 and Basis Universal textures

A `.ktx2` file is accepted wherever a PNG, JPEG, TGA or WebP texture is: as a named surface, as a map in a ZIP, as an FBX, OBJ or USD material texture, and as a glTF image. Only the base level is decoded, to RGBA8. It then follows the ordinary path through `crates/art`, so the cooked tiles, sizes and budgets are the same as for a PNG of the same pixels.

| Content | Support |
|---|---|
| Basis Universal ETC1S | BasisLZ supercompression, with or without an alpha slice. |
| Basis Universal UASTC | LDR 4x4 blocks, plain or Zstandard supercompressed. |
| Uncompressed | `R8`, `R8G8`, `R8G8B8`, `B8G8R8`, `R8G8B8A8` and `B8G8R8A8` in `UNORM` and `SRGB`, and `R16`, `R16G16`, `R16G16B16` and `R16G16B16A16` in `UNORM`, reduced to 8 bits. Plain, Zstandard or zlib supercompressed. |
| glTF `KHR_texture_basisu` | A texture that names a KTX2 image uses it, also when a PNG or JPEG fallback is present. Such a file always converts to a cooked model. |

Colour values keep the encoding they were stored with, as they do for PNG, so the map's role decides between sRGB and linear. `KTXorientation` is honoured, and premultiplied alpha is divided out. A one-channel texture is grey. A two-channel texture, including the red-green layouts of ETC1S and UASTC, is read as a tangent-space normal and its Z is rebuilt.

Not supported: mip levels other than the base, array, cube and 3D textures, video, float and packed formats, GPU block formats stored directly (BC1 to BC7, ETC2, ASTC), UASTC HDR and the newer Basis codecs, and KTX version 1. Each is rejected by name, for example `unsupported KTX2 texture: ... (vkFormat 145)`. A bare `.basis` file is not a texture source either: a named surface refuses it with the list of accepted formats. Give the same data a KTX2 container instead, for example with `basisu -ktx2`.

Limits: 8,192 texels per edge, 14 levels in the index and 256 MiB of decoded pixels. Every offset and length in the header, level index, data format descriptor and metadata must lie inside the file, and a level must have exactly the size its dimensions imply before and after inflation. Basis Universal data decodes with the pure-Rust `basisu` crate, Zstandard with `ruzstd`.

```sh
cargo test --locked -p engine --lib ktx
```

## Streamed long audio

The player decodes a sound imported whole into memory before it plays: a minute of 48 kHz stereo takes 22 MiB. A project can limit such files in `game.budgets.assets`. For long music, dialogue, ambience or high-fidelity recordings, import with `settings.stream:true` on `asset.import`, `media.import` or `fab.import` (lifting the 90-second whole-sound trim cap on `media.import` and `fab.import`). The file is decoded in independent blocks at import and again at playback, and is never held as whole PCM on either side.

```js
const result = await call("asset.import", {
  base:ctx.revision, id:"theme", path:"assets/theme.flac",
  author:"Composer", license:"Commissioned work", distribute:true,
  settings:{stream:true, codec:"flac"}
})
return result.result.report
```

A streamed asset works uniformly across `play.audio`: as looping `music` / `ambient` beds, one-shot `cues`, [sound cursors](sound-cursors.md), procedural graph `sample` nodes (finite or continuous), and imported convolution `reverb` impulse responses.

| Stage | What happens |
|---|---|
| Import | The source is a WAV, FLAC, Ogg Vorbis or MP3 file of up to 1 GiB, with 1 to 8 channels at 8 to 96 kHz. Sources with more than two channels (such as quad, 5.1 or 7.1) fold deterministically to stereo (or mono with `settings.mono:true`) using ITU-R BS.775 speaker weights normalized by the largest channel sum to prevent clipping. `settings.start` and `settings.seconds` (up to 3,600 s) select a span, `settings.gain` (0 to 8) scales it and `settings.codec` selects `"adpcm"` (default, alias `"ima-adpcm"`) or lossless `"flac"`. |
| Storage | Both codecs keep asset format `wav` and export as `audio/<id>.wav` with sealed `settings.stream` metadata. `"adpcm"` stores 4-bit IMA ADPCM in 2,041-frame independent blocks (~4:1 compression, 30–46 dB SNR). `"flac"` stores standard RFC 9639 lossless 16-bit FLAC with a `SEEKTABLE` and 2,048-frame independent blocks (~1.6–3× compression, bit-exact 16-bit lossless / >96 dB SNR). |
| Playback | The player fetches the file once, checks its length and SHA-256 against the build manifest and keeps only the encoded bytes resident. In `web/audio.mjs`, looping beds, finite one-shot cues and seeking sound cursors decode half-second windows ahead of the device clock with 64-frame complementary overlap ramps. In `crates/world/src/audio` (native and Wasm `SoundBank`), graph `sample` nodes use a bounded 2-block LRU cache (`<= 16 KiB` decoded) for sample-identical interpolation across block boundaries. |

The report gives `codec`, `rate`, `channels`, `frames`, `seconds`, `blocks`, `encodedBytes`, `sourceBytes`, `peakBeforeClipping`, and `sourceChannels` / `folded:true` when a multi-channel source was folded down. `audio.inspect.files` marks the row with `stream:true`, reports `codec`, and adds `streamBytes` and the stream limits.

Limits: by default the size of a cooked stream is not limited. A project can set `game.budgets.assets.maxFileBytes`, 24 MiB in the `web` profile. In IMA ADPCM that is about 8 minutes 42 seconds of 48 kHz stereo (9 minutes 28 seconds at 44.1 kHz, twice as long in mono); in lossless FLAC capacity depends on signal compressibility (typically 3–5 minutes of 48 kHz stereo). A source that exceeds 24 MiB fails with an actionable error. A project can limit all its streams together with `game.budgets.assets.maxAudioStreamBytes` (48 MiB in the `web` profile). Each stream counts three seconds of decoded samples against `maxAudioDecodedBytes`.

Before decoding, every `RIFF....WAVE` header in the source is walked the way the decoder will walk it. The decoder picks a container by its content, not by the file's name, so this happens whatever the source is called, and `media.import` and `fab.import` do the same for their sounds. A header is refused if it states a sample rate of 0, holds ADPCM samples, has more than 4,096 chunks before its samples, has chunk sizes adding up to more than 4 GiB, or has an INFO entry that runs past the end of the file. A source with more than 16 such headers is also refused.

The decoding itself runs in a child process. `media.import`, `fab.import` and a streamed import start the running engine binary again with the internal argument `__audio`, pass it the sound or its path on standard input and read the result back. The decoders come from symphonia 0.5.5, which panics on some damaged Ogg Vorbis setup headers and packets, and a release build aborts on any panic, so in the child a panic ends only the child. The import then fails with `the recording stopped the audio decoder: it is damaged or uses a feature the decoder cannot read`. Errors the decoder reports itself, such as an unreadable or unsupported file, come back unchanged.

Remaining limits: sources with more than 8 channels are refused, and lossless FLAC streams are stored at 16-bit depth. A `sample` file in a sound graph follows [the limits in `game.budgets.assets`](sample-reader.md#clocks-and-limits).

```sh
cargo test --locked -p engine --lib audio::stream
cargo test --locked -p engine --lib audio::isolated
cargo test --locked -p engine --lib audio::budget
cargo test --locked -p world --features compiler --lib audio::sample
node tests/unit/audio-stream.mjs
node tests/unit/pcm-source.mjs
```
