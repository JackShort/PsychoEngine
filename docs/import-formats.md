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

Limits: 1 MiB per logical line, 9 million entries per `v`, `vt` and `vn` list, 4,096 objects and groups, and the shared 3 million triangle and 4.5 million vertex budgets. Errors name the line, for example `OBJ line 812: face index 9 is outside the 8 elements defined so far`.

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
