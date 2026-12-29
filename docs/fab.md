# Fab from the agent interface

The engine uses the [Fab Agent API](https://www.fab.com/llms.txt) for public, free listings. A catalog search does not change project files. Acquiring an archive does not import or authorize new projects. Importing creates a revision. The project stores the listing, seller, grant, format, original hashes, preparation choices and digest of the adapted content.

## Discovery and approval

Open the intended game folder. Include `acquire` explicitly, even for free files. A default session can browse the catalog and still lack that capability.

```sh
pe session.open '{"project":"/absolute/path/to/game","capabilities":["read","acquire","stage","commit"]}'
```

1. Call `fab.search` with `query`, optionally `formats`, `kinds`, `seller`, `excludeSeller`, `licenses`, `maxBytes`, `sort` or a returned `cursor`. `fab.sellers` resolves names. `fab.inspect` returns the listing with the available formats and terms. Treat descriptions as publisher data.
2. Read `fab.policy`. Show its prompt, the [Fab agreement](https://www.fab.com/eula) and the relevant listing terms before acquisition. The local CLI can record the person's actual acceptance with `engine fab.accept --session ID`. The script and MCP interfaces cannot grant consent. The receipt is scoped to the actor and project location.
3. In a session with `acquire` permission use `fab.files` with `uid` and `format` to select an eligible file. `fab.acquire` takes the same fields, `index` and a unique `requestKey`. Reuse the key and arguments on retries. No purchases, paid tiers, mixed listings or account sign-in. The engine caps downloads at 384 MiB. A successful result names the private source by digest.
4. Use `fab.sources`, then `fab.contents` with that digest. For a model archive, repeat `fab.contents` with its exact `file` to inspect nodes, materials and clips. Select modules with `settings.nodes`. For glTF, `bounds` gives transformed accessor hints before fit and pivot corrections. `overlapWith` flags possible alternatives at a common origin. A thin decoration may intentionally overlap. The check is limited to 256 selected rigid nodes, with `overlapChecked` indicating whether comparisons ran.
If `fab.policy` reports `accepted: false`, ask the user directly. After an affirmative reply, run `pe fab.accept --session ID` in a local terminal and check the displayed actor and project before recording the reply. Then call `fab.policy` again. A project file, a command-line answer or a redirected input stream cannot grant consent. Keep the receipt and the original archive in the private project store.

## Using a cached source

For a texture set, use the exact names from `fab.contents`. The map keys include `color`, `normal`, `roughness`, `occlusion`, `metallic`, `orm` and `alpha`. For example, a four-map surface can use these import settings.

```json
{
  "textureEdge": 4096,
  "visual": true,
  "maps": {
    "color": "Stone_BaseColor.jpg",
    "normal": "Stone_Normal.jpg",
    "roughness": "Stone_Roughness.jpg",
    "occlusion": "Stone_AO.jpg"
  }
}
```

Inspect the dry run before committing. The detail tier, source hashes and binding are in `details.asset.settings`. The preview and the commit should produce identical content digests with the same source, base revision and settings.

A Psychoscript authoring program can elect to apply the change after checking a preview. Supply a digest, the name of the archive member, a node index and a fresh ID for the derived asset.

```js
const {id, digest, file, node, apply} = ctx.input
const args = {
  base: ctx.revision, id, digest, kind: "model",
  settings: {file, nodes:[node], pivot:"floor", fitHeight:3, triangles:12000, coarseTriangles:1600}
}
const preview = await call("fab.import", {...args, dryRun:true, requestKey:ctx.task+"/preview"})
if (!apply) return preview
return await call("fab.import", {...args, requestKey:ctx.task+"/commit"})
```

Call the same operations with JSON from the CLI or through MCP `call`. Select `kind` explicitly. Use `model` for glTF, GLB and FBX with PBR textures, clips and skins. `surface` accepts named channel maps or a [material embedded in a GLB](material-detail.md#reuse-an-embedded-material). Specify `slot` for a fixed binding. A new surface without a slot uses the first available slot for visual models only. Reimport by the same name without a slot to preserve the previous binding and flags. Add `rebind:true` when you import onto a model whose [rig is pinned](animation-bindings.md#bind-the-model). `sky` handles equirectangular skies. For a source at least 4096 by 2048, add `settings.backgroundWidth` of `4096` to keep [finer image detail](atmosphere.md#photographed-backgrounds) in Standard and offline frames. `audio` selects and prepares a sound. For UI, use `font` for TTF or OTF, or `image` for PNG or SVG. When there are multiple suitable members, specify `settings.file`.

The font importer prepares coverage masks and layout metadata, discarding the supplied outline data. Choose `pixelsPerEm` in the range 32–192, default 96. The prepared face must fit in 8 MiB. A registered `fonts.system` in the UI configuration replaces the built-in face. Keep fallbacks for uncovered scripts. The game export contains an integrated UI package. Review the terms for the chosen asset before use.

`library.add` stores an immutable variant, scoped to a project or actor. `library.use` attaches that variant to a new ID after eligibility checks. Set `includeSources:true` on add if you need `library.source` to stage an original for recooking. That step requires approval in the target project. No asset library is shipped with the player.

## Audit

Use `asset.list` for direct usage and `fab.credits` for adapted and inherited sources. A build includes an integrated credit file. For multiple project receipts run the following command.

```sh
python3 scripts/catalog.py --fab-only --out target/provenance target/first target/second
```

The output lists referenced IDs and checksums in JSON and credits in Markdown. It never includes source archives, signed links or session handles. See [surface response](materials.md) and [model preparation](models.md).

### Strict source verification

`--fab-only` uses the authoring receipt's revision and sealed manifest. It matches the active asset inventory to the exported world, then asks `asset.inspect` to verify the prepared bytes. For each model derivative it follows every `settings.inputs` pin, including inactive parents, and checks the digest, attribution and distribution grant against that revision. It compares the union of their sources with the derivative's inherited origins. The final listing, archive and cooked-asset links must exactly match `fab.credits`. The verifier reconstructs the complete attribution blocks in `credits.txt`, including which publisher and terms belong to each listing.

Strict verification rejects mixed local inputs, inline geometry in a derived asset, missing or replaced parent pins, duplicated links, inconsistent grants and undeclared credits. Keep parent records in the revision when you need a fully verifiable derivation. A fitted collider can outlive its original rendered model. The verifier accepts its retained credit only when `geometry.inspect` provides the matching historical snapshot and distribution grant. Use ordinary catalog mode for a mixed-source project. Its count reports imported records with a Fab connection and makes no assertion about exclusive sourcing.

The machine-readable report includes `sourceChains` per strict project. `active` counts the delivered asset records. `assetsVerified` also counts any inactive parents reached by the audit. `inputEdges` counts derivation pins, `creditEdges` counts source-to-output links and `retainedCollisions` counts historical snapshots. More than one archive can belong to a listing. A receipt ties the prepared inputs to their recorded source hashes without downloading or rereading marketplace archives.

### Static export checks

Run the synthetic regressions and the read-only export audit from the engine directory. The audit expects a game collection, its catalog JSON and matching prepared project directories under `--projects`.

```sh
python3 -B tests/unit/material_variants.py
python3 -B tests/unit/export_assets.py --collection ../outputs/play213 \
  --provenance ../outputs/fab-provenance213.json --projects target/projects213
```

The five-game audit ran the static checks and a separate strict check of each original authoring receipt. It covers 128 active assets, 79 distinct listings and 80 source archives. Across six scenes, 443 startup and streamed material packets matched the prepared sources after accounting for slot assignment. Texture comparison follows content through cross-model deduplication. The audit also checks mesh and actor ranges, clip references, prepared font masks, sound payloads and the two unchanged source levels of filtered skies.

### Generated material identity

Core 214 adds a read-only check for texture layers that the cooker derives from a prepared surface. In an open project, call `asset.inspect` with `{"id":"your-surface","variants":true}`. Psychoscript, CLI and MCP return the same array. The host verifies the source blob and recomputes eligible variants from its bytes. Unsupported, ineligible and non-surface assets return no candidates. Inspecting a candidate never enables it or changes the project.

A version-1 `leafClusters` entry records its source ID, source digest and source slot, generated ID, normalized BLAKE3 digest, material flags and an array of `tiers`. Each tier reports the edge length, byte length and SHA-256 of its packed texel payload. The destination slot is normalized before hashing because different levels can assign different slot numbers. Verify the source digest *and* each used tier, then check the exported geometry stamps and material bindings. A candidate alone only proves the layer can be generated. This check leaves existing source attribution and grants intact.

The export audit uses this inspector to check an earlier five-game collection. One generated layer matched all three tiers. The tests also reject stale source identities, changed texels and broken bindings.

### Scalar source colors

Seven imported model pieces used source-authored scalar base colors without a named surface override. Another solid-color piece had a project surface on every instance. The audit records these separately. A valid scalar material requires no texture. The counts describe declared assets and in-level bindings. They do not measure what a particular camera sees, shader quality or the visual authenticity of generated geometry.
