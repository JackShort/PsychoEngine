# Cooked mesh and skin access

Use `models.mesh` to build an attachment, clothing panel or another derived asset against an exact local mesh. This read-only authoring operation needs the project's `read` grant. It checks the bytes of a registered `model`, `glb` or `gltf` before decoding. Import FBX, archives and other model sources through the [model pipeline](models.md) first. A prepared `model` avoids reconverting glTF on every page. The original source's license and distribution conditions still apply to derived assets.

```sh
pe describe models.mesh
pe --session "$SID" models.mesh --id coat
pe --session "$SID" models.mesh --id coat --revision "$REV" --pin "$PIN" --table vertices --piece 0 --lod fine --limit 128
```

`REV` and `PIN` are the `revision` and the `pin` of the answer before.

MCP exposes `models_mesh` with `pe mcp --tools models`. Use the same JSON arguments and take the response from `structuredContent`. In an authoring script the session is filled in. This short example for `script.run` retrieves a triangle and its vertices in piece-local order. It relies on the first-reference numbering described below.

```venom
@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
  {"op":"models.mesh","args":{"id":"$input.id","revision":"$revision","piece":0,"lod":"fine","table":"triangles","limit":1}},
  {"op":"models.mesh","args":{"id":"$input.id","revision":"$revision","piece":0,"lod":"fine","pin":"$calls.0.pin","table":"vertices","limit":3}}
],"return":{
  "meshId":"$calls.0.meshId",
  "stream":"$calls.0.stream",
  "triangle":["$calls.1.rows.0.restPosition","$calls.1.rows.1.restPosition","$calls.1.rows.2.restPosition"]
}}"#)
}
```

Use a host-side loop for bulk reads. A single script run has separate limits on host calls and total reply bytes. This Python example takes a callable `call(name, **args)` bound to one session.

```python
header = call("models.mesh", id="coat")
assert header["version"] == 1
base = dict(id=header["asset"], revision=header["revision"], pin=header["pin"])

def rows(table, piece=0, lod="fine"):
    args = dict(**base, table=table, piece=piece, lod=lod, limit=4096)
    offset = 0
    while True:
        page = call("models.mesh", **args)
        assert page["start"] == offset and page["meshId"] == header["meshId"]
        yield from page["rows"]
        offset += len(page["rows"])
        if not page["truncated"]:
            assert offset == page["total"]
            break
        args["cursor"] = page["cursor"]

nodes = list(rows("nodes"))
joints = {(j["skin"], j["joint"]): j for j in rows("joints")}
for piece in rows("pieces"):
    vertices = list(rows("vertices", piece["index"]))
    for tri in rows("triangles", piece["index"]):
        assert [vertices[i]["streamIndex"] for i in tri["indices"]] == tri["streamIndices"]
```

When preparing a new mesh from these rows, [pin its source assets](models.md#keep-source-credits-through-a-custom-cooker) with `models.prepare.derivedFrom`. This keeps the credits, dependency links and distribution restrictions on the result.

## Request and response, version 1

`describe` returns the complete input and output JSON schemas. The response schema associates the row shape with the selected `table`. Every request accepts the following fields.

| Field | Meaning |
| --- | --- |
| `id` | Required local project asset ID. No path or URL. |
| `revision` | Optional immutable project revision. The first response resolves the current head if omitted. Send that revision on subsequent calls. |
| `pin` | Optional lowercase 64-hex snapshot ID from a previous page. Send it on every later request, including other tables and detail levels. `mesh_changed` means discard the partial cook and rediscover the asset. |
| `table` | One of the seven tables below. Defaults to `pieces`. |
| `piece` | Zero-based piece for geometry and morph reads. Defaults to 0. |
| `lod` | `fine` by default, or `coarse`. The returned `stream` gives the actual level, including fallback to `coarse` on a single-level model. |
| `limit` | 1–4096 rows, default 128. Row JSON also stops at 512 KiB. |
| `cursor` | Opaque token for the next page. Keep revision, asset, requested LOD, table and piece unchanged. A mismatched token returns `cursor_expired`. |

Each response carries `version`, `revision`, `asset`, `table`, `piece`, `lod`, `stream`, `summary` and the identifiers below. Read `rows` starting at zero-based `start`. `total` counts the entire selected table, `truncated` means another page exists, and `cursor` is null on the last page. A valid table can be empty.

| Identifier | Domain |
| --- | --- |
| `assetKey` | Unsigned FNV-1a-32 of the UTF-8 project asset ID, matching `psy_key` in the simulation SDK. |
| `digest` | BLAKE3 of the exact registered asset bytes, including embedded materials in a prepared package. |
| `rigId` | BLAKE3 fingerprint of node hierarchy, bind data, skin palettes, morph definitions, clips, exact keys and coordinate correction before clips are packed and catalogs relocate them. |
| `meshId` | BLAKE3 deformation ID covering `rigId`, exact packed vertices, indices and morph deltas in both streams, and the piece and LOD mappings. Retargeting keys changes this ID. Atlas renumbering, proxy boxes and global catalog offsets leave it unchanged. |
| `pin` | Cooker snapshot of the operation version, local ID, source digest, asset settings and `meshId`. A material-only replacement can change this while preserving `meshId`. |

The summary gives `pieces`, `nodes`, `skins`, `joints`, `hasDetail`, `streamVertices`, `streamIndices` and the coordinate `correction`. `selected` contains the selected piece's `node`, `skin`, `materialIndex` and `streamFirst`.

## Row shapes

`index` is zero-based within the entire table. Matrices are 16 column-major floats acting on column vectors. Coordinates follow the cooked asset. `correction` converts rig space into fitted, Y-up model metres.

| Table | Fields and interpretation |
| --- | --- |
| `pieces` | `node` and `skin` are nullable indices. `material` contains the piece's linear finish. `materialIndex` is its asset-local texture layer or null for an untextured finish. `streamFirst` counts indices before this draw. `vertices` counts distinct referenced vertices in the piece. `triangles` and `targets` give the other row counts. |
| `nodes` | `poseKey` equals `index`. `key` is the textual `#index` selector. Names can repeat. A null `parent` means a root. The bind transform is `local` relative to the parent. `matrix` is the product from the root with `correction` applied once. |
| `joints` | Key by the pair `(skin, joint)`. `node` and `poseKey` are the rig node index. `inverseBind` preserves the source skin's transform. `palette` equals the node's fitted bind matrix times `inverseBind`. |
| `vertices` | Piece-local `index` maps to model-local `streamIndex`. `position`, unit `normal` and floating `uv` are the base attributes. `normalBytes` contains four signed bytes and `color` four unsigned bytes. `joints` contains four skin-local indices, `weights` four unsigned bytes summing to 255. `nodes` resolves the four pose keys or is null for unskinned geometry. `morphedPosition` and `morphedNormal` use rest weights before skinning. `restPosition` is the fitted, skinned point in model metres. |
| `triangles` | `indices` and `streamIndices` are the same oriented triangle in piece-local and stream addresses respectively. There are three indices per row. |
| `targets` | Target `index` on the piece's `node`, `name`, rest `weight` and the corresponding stream's quantization `scale`. |
| `morphs` | Dense target-major deltas. `target` selects the target, `vertex` the piece-local vertex and `streamIndex` the stream vertex. `position` and `normal` are decoded deltas. Apply no further `scale`. |

The local index follows first reference in this piece's triangles. Keep equal positions distinct across UV islands and normal seams. Two pieces may reference the same stream vertex. A fine index is independent of the coarse index with the same number. Generate a separate map for each level. The API describes cooked data after import, repair, splitting and simplification. Original DCC control-point numbers do not survive those operations.

For an animated vertex, add the weighted position deltas to `position`. For a skinned piece, transform the result by each joint's `nodeMatrix * inverseBind` and sum with `weight / 255`. Ignore zero-weight slots. For a rigid piece use its node matrix, or the correction alone when no node is present. Use `models.pose` to inspect a sampled clip. To reconstruct local normals start with `normalBytes.xyz / 127`, add weighted normal deltas and normalize.

## Simulation and rendering

Use `plugin.animation.bind` and `plugin.animation.inspect` for simulation placement. Rows name each placement by entity and by a path such as `Visual` or `Visual.parts.0.parts.2`. [Bone queries](hit-regions.md#direct-bone-and-hit-region-queries) return the world transform of a joint or socket of a pinned model.

The render catalog stores `mesh_id` before relocating indices and animation keys. In a conventional coarse draw, the foundation vertex is `vertex_base + streamIndex` with `streamIndex < vertex_count`. Detail vertices use their own page with zero base and `streamIndex < detail_vertex_count` before upload. Resolve the current page's residency and upload base before addressing GPU memory. Legacy catalogs with no mesh ID can still render. Clustering replaces the original streams with a different partition. Skinned, morphing and animated meshes retain conventional streams.

## Reproduce the checks

The host 171 result covers 2,514 vertices across both streams. Maximum positional error was under 0.000000064 m at rest and 0.000000152 m while animated. The test checks a nested placement's asset and part keys, rig identity and all eight words of the cooked mesh ID through `plugin.animation.bind` and `plugin.animation.inspect`. It also rejects a different mesh's ID on that binding.

Run `python3 tests/e2e/model_mesh.py --engine ./pe` against a built host. The test generates an original skinned glTF, reconstructs both levels from public pages, checks sampled and rest positions against the engine, compares all three transports and rejects stale cursors and pins. It uses a temporary project and requires no GPU. The Venom tests in `plugins/importers/src/model_morphs_tests.blood` and `plugins/importers/src/rigging_tests.blood` also check pages, stale pins, refused arguments and the exchange of a cooked mesh:

```sh
./scripts/with-env venom test --release plugins/importers/src/model_morphs_tests.blood
./scripts/with-env venom test --release plugins/importers/src/rigging_tests.blood
```
