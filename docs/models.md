# Models, materials and animation

Use `pe guide models` to find the authoring operations. The CLI takes a dotted name, then its fields as options or as one JSON object. In a Venom script the same name is the `op` of a call, and the host binds the session. On MCP use `pe mcp --tools models` and replace each dot with an underscore, for example `models_pose`. Include the session ID in CLI and MCP project operations. Discovery commands such as `guide` take no session. In the commands below `$SID` is the session and `$REV` its current revision.

For immutable mesh access from an asset cooker, see [Cooked mesh and skin access](model-mesh.md). `models.mesh` pages both levels of geometry, joint maps, inverse bind transforms and morph deltas, with stable IDs for matching simulation poses to rendered vertices.

For a replaceable face, fitted outfit, held prop, named action set or controller shape, see [Modular characters](characters.md). It covers `models.character`, `models.assemble` and `models.cast`, including expression layers and posed garment checks.

The cooker checks model counts against the project's geometry budget. Without a preset or explicit override, a visual stream may exceed the tactical preset. The file still requires addressable ranges, valid triangle indices and complete data. At playback the resident vertex and index buffers must fit the device. Check the active adapter's `maxBufferSize` and `maxStorageBufferBindingSize` before distributing a large foundation. [Clustered geometry](clustered-geometry.md) can keep eligible detail pages out of the fixed buffers.

## A working example

Save this script as `marker.venom` and run it in the session of a blank project. It makes a skinned, curved marker entirely from local geometry. It inspects a pose before placing the model in the world. Change the sample credit and distribution fields for your own geometry.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r##"{
        "calls":[
            {"op":"models.prepare","args":{
                "id":"marker","requestKey":"$task/prepare",
                "geometry":{
                    "kind":"capsule","color":"#d45630","roughness":0.32,"metallic":0.18,
                    "size":[0.46,2,0.46],"translation":[0,1,0],"segments":32
                },
                "author":"Example author","license":"Original example","distribute":true,
                "settings":{
                    "rig":{"type":"chain","axis":"Y","segments":5},
                    "topology":"repair","uv":{"mode":"atlas","padding":3,"bake":true},
                    "triangles":2200,"coarseTriangles":180,"threshold":84
                }
            }},
            {"op":"models.pose","args":{"id":"marker","clip":"rig-check","seconds":0.75,"table":"bones"}},
            {"op":"scene.patch","args":{"requestKey":"$task/place","ops":[
                {"op":"create","id":"sign","at":[0,0,0],"components":{
                    "Visual":{"kind":"model","asset":"marker","clip":"rig-check"}
                }}
            ]}}
        ],
        "return":{
            "revision":"$last.revision","joints":"$calls.1.rows",
            "variants":"$calls.0.details.report.preparation.variants"
        }
    }"##)
}
```

```sh
pe --session "$SID" script.run marker.venom --key marker-1
```

Each edit returns a new `revision`. Supply this value as the next `base`. In a script the engine does that for you. Preview an edit with `dryRun:true` before publishing. Give each distinct mutation its own stable request key. Use `scene.patch` to add a `Driver` or `Body` to a root when a game script or physics should move it. Static animated models use simulation time.

## Visual components

Coordinates are right-handed metres with Y up. Entity roots use terrain-relative placement. Child entity transforms are local to their parent. A Visual adds its own local transform after the entity transform. Quaternions are unit XYZW values. Positive dimensions and scales avoid ambiguous mirror transforms.

```json
{
  "id":"beacon",
  "components":{
    "Driver":{},
    "Visual":{
      "parts":[
        {"kind":"box","size":[1.4,0.18,1.4],"translation":[0,0.09,0],"bevel":0.04,"color":"#485060"},
        {"kind":"cylinder","size":[0.27,2,0.27],"translation":[0,1.18,0],"metallic":0.65},
        {"kind":"sphere","size":[0.52,0.52,0.52],"translation":[0,2.26,0],"color":"#ff7933","emission":4}
      ]
    }
  }
}
```

| Field | Meaning |
|---|---|
| `kind` | `group` by default. A group must contain `parts`. Other kinds may also have children. |
| `translation`, `rotation`, `scale` | Local transform for the part and descendants. Scale defaults to [1,1,1]. |
| `size` | Multiplier applied only to this geometry. A unit sphere has diameter one. Plane width and depth use X and Z. Mesh and imported model coordinates are multiplied directly. |
| `box`, `plane`, `sphere`, `cylinder`, `cone`, `capsule`, `tube`, `torus` | Centred primitives. Lathed shapes revolve about Y. A plane lies in XZ with its normal up. `segments` accepts 3–128 and defaults to 24. `bevel` is a box corner radius before local scale. `tube` specifies wall thickness on a hollow cylinder or minor radius on a torus in unit mesh space. Default 0.12, minimum 0.001, below 0.5 on a tube and below 0.25 on a torus. |
| `mesh` | `positions` in local space plus optional zero-based triangle `indices`. Without indices, use triplets of positions. Optional `normals` and `uv` have one entry per position. Omitted normals are area-weighted. Omitted UVs are zero. Split shared vertices for hard edges and seams. Up to 240,000 positions and 720,000 indices per part. |
| `model` | `asset` references a model, GLB, glTF or static prototype ID. Optionally select `clip`, `speed` from −32 to 32 and `looping`, which defaults to true. Negative non-looping playback starts at the end. Use a model asset for skeletons, preparation and live replacement. |
| `color` | `#RRGGBB`, default white. Also accepts `tint`. Multiplies imported base color and emission. Each part has its own color. |
| `roughness`, `metallic` | Values from 0 to 1 for untextured primitives and meshes. Defaults are 0.55 and 0. Imported models use their material factors. |
| `material`, `repeat` | An optional project surface replaces the base, normal, roughness and metal maps. Apply to individual geometry. `repeat` scales UVs between 0.001 and 1024. |
| `emission`, `opacity` | Emission adds colored light from 0 to 128, subject to any imported emissive mask. Opacity multiplies down the hierarchy and defaults to 1. Transparent pieces draw back to front by piece centre. |
| `sortOffset` | Metres added to that distance, 0 by default. See [the order of see-through things](#the-order-of-see-through-things). Adds up through nested parts. |
| `visible`, `castsShadow`, `gi` | Default true. A disabled group blocks that feature for its descendants. GI uses proxy geometry. Shadows use the selected mesh level. |
| `receivesDecals` | Default true. False keeps [projected decals](lighting-depth.md#decals) off the piece and its descendants. Set it on characters and vehicles, so that the footprints, tracks and scorch marks they cross do not climb their feet and wheels. |
| `shadowOnly` | Default false. The piece and its descendants cast shadows but appear in no view and in no bounce light. Use it for a simpler caster in place of a detailed model, or for a cutout that gives smoke or other translucent cards a shadow. A `masked` material's cutout applies. Needs `castsShadow` and cannot be part of a viewmodel. |
| `solidFade` | Default false. While the opacity of its actor is below one, the piece and its descendants thin out in a fine grain and stay solid: full light, depth and decals, and nothing shows their inside. Works with every material. Strands of hair thin out with the rest. Glass and other see-through pieces fade as they always do. Set it on people, vehicles and props that `f.set_opacity` takes out of the camera's way or that appear and leave. Without it a fading solid is drawn like glass, which costs more. |

An entity can contain up to 2,048 Visual nodes and nest 16 levels. Repeated primitives or model IDs share vertex and index data. Keep a moving assembly under one driver or body. Static child entities follow the nearest driving ancestor through any intervening static transforms. A child can start its own clip using its authored Visual. For script control of clip clocks, markers or root motion, put the model directly on the driven entity as its top-level Visual.

### The order of see-through things

Translucent pieces draw from back to front by the distance of their centre from the eye. That goes wrong where two of them share a place: smoke round a flame, a decal of light on glass, the cards of one explosion. The nearer centre can change from frame to frame, and one piece then jumps in front of the other.

`sortOffset` adds metres to that distance and moves nothing else. Below 0 a piece draws later, over what stands nearer. Above 0 it draws earlier. Set it on a `Visual` or let a script change it:

```venom
// In `step`: the flame keeps in front of its smoke from every side
f.set_sort_offset("flame", -0.5f32)
```

The offset of a script adds to that of the scene. To keep a group in one order while its members move or grow, give each the difference between the distance that it should count as and the distance of its centre. Opaque pieces, shadows and particles ignore it.

### Camera-facing mesh cards

Set `billboard` on an actor to face its local XY plane toward the view. The renderer turns the model after interpolating the camera and actor. A camera move costs no script edits. The simulated transform, physics, attachments and saved position stay in world space. Call `f.set_billboard("cloud", pe.nothing())` to draw with the actor’s rotation again. For stereo, both eyes share the first view’s orientation.

```venom
@derive(std.Json)
struct Card { anchor: f32, roll: f32, clearance: f32, sortCenter: f32, sortClearance: f32 }

// A unit card from Y=0 to 1 with the foot of the cloud one fifth of the way up
fn show_cloud(mut f: pe.Frame) {
    f.set_translation("cloud", [3.0f32, 0.0f32, -4.0f32])
    f.set_scale("cloud", [10.0f32, 10.0f32, 10.0f32])
    f.set_billboard("cloud", Card { anchor: 0.2f32, roll: 0.08f32, clearance: 2.0f32, sortCenter: 0.5f32, sortClearance: 2.0f32 })
}
```

All fields are optional. An empty object centres the local origin at the actor’s position. `roll` turns about the viewing axis in radians. `anchor` places that local Y coordinate at the attachment. `clearance` pulls the card toward the camera to clear that many vertical metres. The renderer caps the pull near the horizon and at 45% of the eye distance, and scales perspective cards to preserve their apparent size. These fields default to zero.

For a translucent card whose centre moves as it expands, set `sortClearance` to sort about the attachment with that much clearance. Give `sortCenter` the local Y of the mesh centre (default 0). `sortOffset` still applies. Omit `sortClearance` to sort about the actual centre. Anchor, centre and roll range from −100 to 100. Both clearances range from 0 to 10,000 metres.

## Import local and licensed assets

Place local sources under the project's `assets/` directory outside `assets/data/`. Supply a self-contained GLB, glTF with embedded resources, FBX, OBJ, USD layer or USDZ package, or a ZIP containing a model and its dependent files. [Import formats](import-formats.md) lists what OBJ, USD, Draco and meshopt compressed glTF and the other additional formats support. Archive references resolve in memory. The importer does not fetch URLs or follow references to host files. Pin the local source with `digest` when available.

```sh
pe --session "$SID" asset.import --base "$REV" --id canopy --path assets/source/canopy.zip \
  --author "Example author" --license "Original example" --distribute true --key canopy-source \
  --settings '{
    "visual":true,"file":"scene/Canopy.fbx","pivot":"floor","fitHeight":4.2,
    "triangles":38000,"coarseTriangles":2100,"threshold":125,
    "materials":{"Roof":{"color":"maps/cloth.png","normal":"maps/cloth_n.png"}}
  }'
```

A ZIP of [MetaHuman](metahuman.md) body and face FBX exports is recognised and prepared as one character. FBX, OBJ, USD, ZIP, a request for preparation, and sources larger than 24 MiB select conversion automatically. Set `settings.visual:true` for predictable conversion of smaller GLB and glTF files. Small unconverted glTF assets can also serve older `Prop` references.

To import a changed clip for a model that is pinned for hit regions, ragdolls or bone queries, add `rebind:true`. See [Bind the model](animation-bindings.md#bind-the-model).

For a named local PBR surface, call `asset.import` with the same author, license and distribution fields and `settings:{kind:"surface"}`. Supply one PNG, JPEG, TGA, WebP or KTX2 as the base color, or a ZIP with `settings.maps` such as `{color:"oak.png",normal:"oak_n.png",orm:"oak_orm.png"}`. ZIP map names follow the table below except for emission. The report lists the source dimensions, channels, assigned slot and mip levels. Use the asset ID as `Visual.material` or `models.prepare`'s `settings.surface`.

An automatic slot is reserved for named Visual references. An explicit `settings.slot` from 0 through 2015 can also bind the material to a global scene role. Include `visual:true` with the slot to keep it exclusive to Visuals. `flags` defaults to 1 for cutout alpha and 0 otherwise. Set it explicitly to disable or enable masking. Use `roughness`, `metallic`, `gain` or `flipGreen` to adjust the conversion.

For Fab, use `fab.search`, `fab.inspect` and `fab.policy` first. Present the applicable terms and policy prompt to the user. Only after an affirmative response record acceptance using the local CLI and the matching terms. An acquisition-enabled session can list `fab.files` and acquire an eligible free source. Use `fab.contents` to identify files, nodes and clips. Import from the acquired digest in a separate edit. Here `DIGEST` is the digest of the acquired file and `file` is one of its members.

```sh
pe --session "$SID" fab.import --base "$REV" --id canopy --kind model --digest "$DIGEST" \
  --settings '{"file":"scene/Canopy.fbx","fitHeight":4.2,"pivot":"floor"}' --dry-run
```

Review `warnings` and counts in `details.report`. Submit `fab.import` with the same input, omit `--dry-run` and include a fresh `--key` to stage the asset. Keep each source within its approved project and permitted use. `asset.inspect` exposes the author, grant, settings, source metadata and users. `fab.credits` groups active Fab references by listing. The exported credit text includes local authors and derived inputs. Source archives and acquisition credentials stay out of the web player.

### Import settings

| Setting | Operation |
|---|---|
| `file`, `scene` | Exact ZIP member path if multiple models are present. `scene` is the zero-based glTF scene. The default scene or first scene is used otherwise. |
| `nodes`, `excludeNodes`, `allNodes` | Include or exclude mesh nodes by exact source name or index, singly or in arrays. Without a selection, common collision prefixes and baked LOD1–9 meshes are skipped. `allNodes:true` includes them. A node selection acts on individual geometry nodes. |
| `metresPerUnit`, `up`, `rotation` | Uniform scale and source up axis `X`, `Y` or `Z`. FBX import first converts file units and axes to metres and Y up. Optional Euler angles [x,y,z] are in radians and composed in YXZ order. |
| `fitWidth`, `fitHeight`, `fitDepth` | Choose one non-flat dimension. Uniformly resize fitted bind bounds to the given metres. |
| `pivot`, `offset` | Keep `source` origin, choose `center` or centre XZ at `floor`. Then add [x,y,z] in metres. |
| `clips`, `fps` | Select clips by name or zero-based index. An empty array omits all. FBX samples animation stacks at 30 Hz by default, clamped to 1–120 Hz. glTF retains step, linear or cubic keyframes. |
| `clipPrecision` | How far the skin may be off, in metres, when an export [packs the clips](#packed-clips). Defaults to 0.0001. `"exact"` keeps every key, and `{exact:["climb"]}` keeps those of single clips. Also available on `models.prepare`. |
| `morphs` | Defaults to true. Import blend shapes, rest weights and weight animation. Set false to use the original base vertices and remove the associated channels. Also available on `models.prepare`. |
| `triangles`, `coarseTriangles` | Targets per model. Fine can keep every triangle of the source, up to 100 million, and coarse up to 500,000. Give a model above 65,536 triangles [clustered geometry](clustered-geometry.md). Fine defaults to 32,000. Coarse defaults to one twelfth clamped to 64–2,400. The simplifier considers normals, UVs, common skin influences and each vertex’s largest positional morph. Small islands can raise delivered counts. Where loose planks, boxes or bolts cannot meet the coarse target without tearing, the small ones go whole and the others stay closed, up to four times the target or 2,000 triangles. Inspect both counts. |
| `preserveShells` | Off by default. Set `true` for multi-level meshes of loose planks, tiles or panels. If normal simplification tears a surface, the fallback may exceed twice the target to keep large connected pieces whole. A smaller level can then have more triangles than the preceding level. Inspect the delivered counts in the asset report. `lockBorders` and `maxCoarseError` still take priority. |
| `keepFoliage` | Off unless asked. Set `true` for a tree or shrub with masked leaf cards, to [keep its crown at the coarse level](#keep-a-crown-at-the-coarse-level). |
| `clustered` | Off unless asked. Set `true` or specify `{leafTriangles:192,pixelError:1.25,pageKiB:144}` to build a cluster hierarchy for opaque placements, rigid, moving or skinned. Omit it or set `false` for conventional levels. Worth asking for models of about 65,536 source triangles or more in levels that place a few hundred thousand of them near the camera; leave it off for small or distant props, light scenes and where download size matters. [Clustered geometry](clustered-geometry.md#when-to-turn-clusters-on) gives the measured guidance, from one Mac, and explains the per-region error target, residency, parent substitution, budgets and inspection. |
| `threshold`, `mergeStatic` | Fine geometry activates at a projected diameter of 112 pixels by default, within 1–8,192. Compact mode increases the threshold. Hysteresis reduces popping. Rigid models without skins, morphs or clips bake node transforms and batch compatible opaque materials unless `mergeStatic:false`. Disable merging to retain static hierarchy for later clip authoring. |
| `spatialChunks` | Defaults to true. Automatically splits large merged conventional opaque static pieces (larger than 32 m with at least 4,096 triangles) into spatially tight chunks with shared vertices so frustum and shadow culling remain effective, reporting counts under `report.spatialChunks`. Set `false` to keep one continuous welded piece per source material (for example on terrain or contact meshes that must not split across boundaries). Ignored when `mergeStatic:false`, `clustered` is enabled or UV baking is active. Also available on `models.prepare`. |
| `maps` | Override files by channel using `color`, `normal`, `orm`, `occlusion`, `metallic`, `roughness`, `alpha` and `emissive`. Set a channel to `null` to remove a link. ORM packs occlusion, roughness and metallic in RGB. Separate scalar maps use red and override the corresponding packed channel. |
| `materials` | Map exact source material names to channel overrides. Named overrides take precedence over global `maps`. FBX resolves embedded or linked maps, then searches unambiguous archive names. |
| `lightmap` | Set to true globally or by material name to [import a Blender/glTF lightmap](blender-lightmaps.md) on `TEXCOORD_1`. Defaults to false. |
| `vertexColors` | Color policy for FBX, GLB and glTF. Use `auto` (the FBX default), `rgb`, `rgba` or `ignore`. An opaque glTF material sets vertex alpha to one unless you ask for `rgba`, which keeps a mask there for a [custom material](custom-materials.md) to read as `p.vertex_color.a`. |
| `textureEdge` | Choose 512 (default), 1024, 2048 or 4096 as the upper resolution for a stored texture pair. 4096 streams as [virtual tiles](virtual-texturing.md). Per-material settings can override it. |
| `skinMapEdge` | Choose 512 (default), 1024 or 2048 as the upper resolution of [skin's scattering and cavity maps](material-detail.md#sharper-scattering-and-cavity-on-skin), up to the material's `textureEdge`. Per-material settings can override it. |
| `loadEarly` | Defaults to false. Set true to [stream a model's maps ahead of offscreen work](material-detail.md#load-held-items-early), for held items and other surfaces about to appear close up. Per-material settings can override it. |
| `flipGreen`, `gain`, `roughness`, `metallic`, `emission`, `cutoff` | Flip normal Y, adjust albedo gain from 0.05 to 4, override material factors and glow, or set an alpha mask threshold. |

Tangent-space normals follow glTF: red along the texture's +U and green up the image. A glTF `TANGENT` is kept, and every other vertex gets a generated tangent when the model is stored; see [Vertex tangents](materials.md#vertex-tangents). The renderer handles textured metallic and roughness response, tangent-space normals, coverage masks, alpha blending, vertex colors, shadow maps, environment light, view-dependent reflections and DDGI. Occlusion is baked into albedo. Imported alpha and metal values are losslessly compressed after resampling. Color, tangent XY and roughness use JPEG compression. Levels are 64, 256 and 512 pixels square by default. For closeups, [stream 1K or 2K material pairs](material-detail.md) with `settings.textureEdge` globally or by named material, or [4K pairs as tiles the camera needs](virtual-texturing.md). A mapped emissive channel consumes a separate layer. At runtime all channels share one repeating UV pair per vertex. By default they use the first authored texture coordinates and transform. The optional lightmap import reprojects the surface channels into the second UV atlas before packing. Arbitrary per-map runtime UV sets, point clouds, lines and material graphs are outside this pipeline. FBX reads the first skin deformer on each mesh. Use ordinary triangle geometry and PNG, JPEG, TGA or WebP maps. Review the import warnings for missing texture links and skipped geometry.

### Keep a crown at the coarse level

The coarse level normally reduces every material by the same ratio and drops the smallest separate pieces first. On a tree those are the cards at the top of the crown and the twigs its leaves hang from, so a distant conifer can lose its tip while needles float beside the trunk. Set `keepFoliage:true` on such a model:

```sh
pe --session "$SID" asset.import --base "$REV" --id spruce --path assets/spruce.glb --key import-spruce \
  --author "Example author" --license "Original example" --distribute true \
  --settings '{"visual":true,"triangles":12000,"coarseTriangles":2200,"keepFoliage":true}'
```

- A material counts as foliage if it has an alpha cutoff and consists of at least 16 separate cards, nearly all of 64 triangles or fewer. Without one the import reports a warning and cooks the same bytes as before.
- Bent cards are flattened first, the smallest ones before the others. If that isn't enough, cards go one by one across the whole crown, and each remaining card stands in for its neighbours. A card stays whole. It may grow to at most twice its length, evenly and from the point where it meets the wood, so its texture isn't stretched. The growth is set so that the crown hides as much of the sky as the detailed one, counting only the opaque part of the texture, and never leaves the crown's bounds.
- Branches that carry leaves keep their length, with at least eight triangles each as far as the budget goes. The larger parts of the same material, usually the stem, give up to half of their triangles for them.
- The total stays within `coarseTriangles`. The detailed level, pivot, bounds, UVs, normals, vertex colors and wind weights don't change.

`report.foliage` gives the number of cards at both levels, the largest growth and the `coverage` of each foliage material against the detailed level, where 1 is equal. A coverage well below 1 means the target is too low for this crown. Raise `coarseTriangles`. Cards at twice their length can look coarse up close, so keep `threshold` low enough that the detailed level takes over before that.

The model must be static with `mergeStatic` on, and can't use `lockBorders`, `maxCoarseError` or baked UVs. A placement drawn through [clustered geometry](clustered-geometry.md) uses the levels of its own hierarchy, which this setting doesn't shape.

### Opaque FBX vertex colors

Some FBX exporters leave unused parts of a vertex color set at zero RGBA. On a textured opaque material, `auto` treats an all-zero sample as neutral white, retains painted RGB at every other sample and sets vertex alpha to one. An opaque black sample remains black. The automatic rule preserves all channels for cutouts, blended or partly transparent materials and untextured pieces. Set `vertexColors:"rgb"` to retain every RGB value and discard vertex opacity, `"rgba"` for literal multiplication by all four channels or `"ignore"` to force white. GLB and glTF follow the same rules once `vertexColors` is set. Texture alpha and explicit material opacity are independent.

On a solid opaque model with no cutout, intermediate vertex alpha can store a material mask such as grime. It casts a solid shadow. Both camera and shadow coverage discard values below `0.005`, so keep an 8-bit mask in the range 2–255 if the whole surface should stay visible. Explicit cutouts, fades, glass and blended materials have their own coverage rules.

Read `report.vertexColors` after import or `summary.vertexColors` on `models.inspect`. A fresh import counts input vertices before simplification. Existing FBX packages with the original file recorded in their import report get the automatic rule during inspection and baking. Their report marks `legacy:true` and counts corrected records across both packed streams. The stored artifact and an already exported application remain unchanged. The updated stream receives a new mesh ID, so refresh any bindings pinned to the former mesh.

The ID comparison uses a licensed statue in an isolated Witchlight summit scene with the gameplay camera and a close view. Held and fully resident geometry each showed gaps of 71 to 241 rows before the repair. Neither profile had an empty row through the repaired silhouette. The fresh source import and the repaired legacy package matched vertex, index and texture streams. The current importer separately recomputes mean material albedo for indirect lighting.

### Blend shapes and morph animation

Import with `asset.import` and `settings.visual:true` or `fab.import` with `kind:"model"` on an acquired source. GLB and glTF support dense and sparse position and normal deltas, node weights overriding mesh defaults, `extras.targetNames` and step, linear or cubic weight tracks. Generated normals follow deformed triangles when the source lacks base and target normals. Texture tangents come from the current surface and UVs. Explicit tangent offsets have no separate runtime stream.

FBX channels use normalized weights. A source value of 100 percent gives a weight of 1 on an ordinary shape. The importer samples animated channels at `fps`, includes key times and resolves progressive in-between shapes into individual target weights. Use `models.inspect` with `table:"morphs"` to identify the exact runtime names and order. Missing or duplicated names receive a generated label. Both the node and its target accept `#` followed by a zero-based index.

```sh
pe --session "$SID" models.pose --id guide --table morphs --clip greet --seconds 0.35 --animation '{"morphs":[
  {"node":"Face","target":"Smile","weight":0.8},
  {"node":"Face","target":"#2","weight":0,"mix":0.5}
]}'
```

The weights are in `rows` and the bounds in `summary`. An animation can override up to 128 distinct node and target pairs. The sampler evaluates the base clip, crossfade and masked layers first. Each override interpolates toward `weight` using `mix` from 0 to 1, default 1. Signed weights from −32 to 32 permit corrective shapes and exaggeration. The same object works on an actor’s `animation.morphs` in a game script. Omit the field to retain the current controls. Send `morphs:[]` to clear them.

For a mesh with two targets, this `models.prepare` setting authors a weight clip. Each key has one scalar per target in node order. Cubic keys use three rows per time, in the same order as transform tracks.

```json
{"animations":[{"name":"blink","channels":[
  {"node":"Face","path":"weights","times":[0,0.09,0.21],"values":[[0,0],[1,1],[0,0]]}
]}]}
```

The cooker preserves vertex identity through simplification, UV seams, subdivision and re-rigging. Retargeting copies weights by matching target names on explicitly mapped or uniquely named mesh nodes. Unmatched destination shapes keep their rest weights. Review `retarget.unmatchedMorphs` or use `strict:true`. Compatible live swaps preserve each node’s target order, names and rest weights.

The player applies position and normal offsets in bind space before skinning, including in shadow and visibility passes. It retains previous weights for motion vectors. Signed displacement ranges expand culling and indirect-light proxy boxes. Collision fitting samples the rest weights. Animated morphs leave runtime colliders unchanged.

## Keep source credits through a custom cooker

When a cooker reconstructs geometry using [immutable mesh pages](model-mesh.md) or other asset data, include the original project inputs in `derivedFrom`. The field accepts 1–64 distinct asset IDs with their exact content digests. Use the asset's `digest` for each pin. The mesh pagination pin and SHA-256 verification field identify different things.

Read the digest of the source first. `DIGEST` is `asset.digest` in the answer.

```sh
pe --session "$SID" asset.inspect --id canopy --verify true
pe --session "$SID" models.prepare --base "$REV" --id canopy-low --geometry "$(cat canopy-low.json)" \
  --author "Example author" --license "Original example" --distribute true \
  --derived-from '[{"id":"canopy","digest":"'"$DIGEST"'"}]' --key canopy-low-1
```

The engine reads and verifies the immutable source bytes before baking. A missing asset, stale digest, duplicate ID or extra field in a pin rejects the request. The new model records the contributions in `details.inputs` alongside any inline geometry, source, retargeting inputs and surface. All contributors must permit distribution for the output to be distributable. The author and license on the new geometry describe the cooker's contribution. A pinned source contributes its own license and cannot be given a more permissive grant by the caller.

The dependency graph follows each recorded input while its ID and digest match, and retains the archived digest after removal or replacement. Fab and local credits survive further model derivation and source removal. The caller must declare every source used outside the engine. The pin proves which bytes were referenced and cannot prove how a custom program used them.

## Prepare a reusable variant

`geometry.kind:"drape"` creates a [fitted textile panel](cloth.md) with optional simulated motion. It can play as a model or follow a socket on a [modular character](characters.md).

`models.prepare` creates a new ID from an existing `source` asset or an inline `geometry` Visual. It leaves the input intact. Inline geometry accepts primitives, triangle meshes and nested parts. Supply `author` and `license`. Inline `distribute` defaults to false. To apply an existing surface, pass `settings.surface` with its project asset ID. A derived model retains its input digests, authors, licenses and Fab origins. It is distributable only if every input permits distribution.

```sh
pe --session "$SID" models.prepare --base "$REV" --source statue --id walking-statue --key fit-statue --settings '{
  "fitHeight":1.85,"pivot":"floor",
  "rig":{"type":"humanoid","forward":"-Z","testPose":true},
  "topology":{"mode":"rebuild","passes":1,"maxEdge":0.08,"relax":0.04},
  "triangles":26000,"coarseTriangles":1800,
  "uv":{"mode":"atlas","padding":3,"maxAngle":66,"bake":true}
}'
```

The result is in `details.report.preparation`. The model importer also accepts `rig`, `animations`, `topology`, `uv` and `measure:true` directly. Use `models.prepare` for operations involving another project asset, such as `surface` or `retarget`. The input to a derived operation is the highest available cooked level, so retain high-detail originals when making independent variants. Select existing clips with `settings.clips` on the derivative to remove unused keyframes before adding new clips.

### Rigging and skin weights

`rig:"auto"` tries an upright humanoid, then a quadruped, using mesh cross sections in the fitted rest pose. Humanoids need separated legs with outstretched or angled arms. Quadrupeds need four distinct lower limbs. `forward` defaults to `+Z` and accepts `-Z`. Poor orientation, fused limbs, an unusual pose or a different anatomy can produce `unsupported_anatomy` with diagnostic measurements. Inspect auto-fits visually. An accepted fit indicates the geometric tests passed.

A chain follows its chosen axis with 2–64 segments. Use `rig:{type:"chain",axis:"-X",segments:8}` for a flexible strip. For supervised placement, specify 1–256 unique joints in parent-first order. Coordinates and radii are in fitted model metres.

```json
{
  "type":"custom",
  "joints":[
    {"name":"base","position":[0,0,0]},
    {"name":"middle","parent":"base","position":[0,1,0],"radius":0.25},
    {"name":"tip","parent":"middle","position":[0,1.8,0],"tip":[0,2,0]}
  ]
}
```

Weights depend on distance to bone segments. Coincident seam positions share weights. `smooth` controls 0–8 neighbour passes and defaults to 3. `softness` controls falloff from 0.05 to 4 and defaults to 0.8. The four strongest influences are normalized to an exact byte sum of 255. Inspect `rigging.bones` and `rigging.weights`, including `unusedJoints` and `byInfluenceCount`. The optional `rig-check` clip bends the rig at 0.75 s and returns to rest at 1.5 s. Set `testPose:false` to omit it. Existing skins or clips require `rig.replace:true` to freeze bind geometry and build a fresh rig on the derivative.

Use `rig.zones` when closely spaced parts should follow different joints. Each zone lists the zero-based source pieces and joint names or `#index` keys permitted to influence them. A single joint rigidly pins those pieces. Multiple joints restrict automatic weighting and smoothing to that set. Coincident positions weld only within their own zone. Unlisted pieces use the full template. At most 256 zones are allowed and each piece can belong to one zone. The preparation report includes `rigging.weights.zones` for review.

```json
{"rig":{"type":"humanoid","zones":[
  {"pieces":[0,1],"joints":["pelvis","spine","chest"]},
  {"pieces":[2],"joints":["head"]}
]}}
```

Use the joint names returned for the selected template. The [character example](characters.md) uses these restrictions to keep a moving arm from distorting the torso of a fitted costume.

#### Dual-quaternion skinning

The desktop and web players use the same project switch for dual-quaternion skinning, soft body surfaces and ML deformation. Leave it off when the scene uses only linear skinning. The player skips all three discovery passes. If a figure uses one of the deformation bridges, enable the plugin even when that figure supplies its own vertex motion.

Use `pe-deformer` on a figure that loses volume when its wrist or shoulder twists. Set `pluginConfigs.deformer` to `{"enabled":true}` in `game.json`. In the level, add `"PluginData":{"deformer":"dq"}` next to that entity’s `Visual` component. Leave `Custom` for gameplay data with a declared component schema. Prefer an entity setting for a single hero who shares a model with a crowd. A model-wide setting can opt every instance into GPU work.

Build with the project path or include `deformer` in the custom player’s plugin list. The receipt lists `pe-deformer` under `presentation`. It has no simulation slot. One compute dispatch per registered piece supplies the skinned surface to the rendering passes. Each registered vertex needs a 64-byte rest record plus two 48-byte output records, in addition to pose data.

Check the wrist, shoulder, shadow and motion during a full twist. Revisit any shape authored to restore volume lost during linear skinning. Gameplay attachments that reconstruct a weighted point on the CPU must use the same blend as the displayed piece. A binding that follows a single bone remains rigid. Keep a dynamically replaced surface on its own carrier, separate from compute-skinned pieces.

#### Copying generated influences

Use `settings.rig.weightCopies` to keep a set of mesh vertices on the same blend of joints. For example, the eight boundary vertices of a panel can follow its centre. The example takes an indexed upright `mesh` with a row-major 3 × 3 grid from `panel.json`, such as `{"kind":"mesh","positions":[...],"indices":[...]}`. It works in a script with the same `models.prepare` arguments. The answer is in `details.report.preparation.rigging.weights`.

```sh
pe --session "$SID" models.prepare --base "$REV" --id panel --geometry "$(cat panel.json)" \
  --author Example --license Original --distribute false --key panel --settings '{
    "rig":{"type":"chain","axis":"Y","segments":4,"smooth":3,
      "weightCopies":[{"piece":0,"from":4,"to":[0,1,2,3,5,6,7,8]}]}
  }'
```

- `piece` follows `rig.zones` order. Count visible, non-group source pieces starting at zero, visiting each parent before its parts. `from` and each item in `to` are original zero-based **local positions** in that piece's `mesh.positions`. Triangle order and cooked GPU indices can differ.
- The solver fits the generated rig, smooths within zones and quantizes first. The copy uses all four joint slots and their exact normalized weight bytes before either LOD is reduced. It changes only the listed records, even when other UV seams share their positions. The ordinary simplifier can still remove vertices. Identical blends give identical skin transforms. Blended rotations can still shear a panel.
- Supply 1–8,192 groups and at most 65,536 destinations in total. Each group needs a nonempty `to` array. Sources may be reused. Each destination has a single writer and cannot also be a source. Self copies, chains, cycles and invalid addresses reject the whole preparation before publication. The limits on request bytes still apply.
- Use direct inline meshes with explicit triangle `indices` and a newly generated rig. A group stays inside one piece and skin. Imported assets, cooked `source` references, procedural primitive addresses, existing skins, `settings.topology` and `settings.uv` remapping are unsupported. Original per-vertex `mesh.uv` and normal arrays are supported.
- The optional `weights.weightCopies` report counts groups, destinations and changed destination records. `nonzeroBefore` and `nonzeroAfter` count nonzero influence slots across destinations. `quantizedSum` is 255 per record and `unweighted` is zero. The parent histogram and unused joints reflect the final assignments across all original records. Omit the option for the ordinary solve and report.

`plugins/importers/src/rigging_tests.blood` tests copies together with zones and the automatic rigs.

### Author and retarget clips

`settings.animations` takes an array of clips. Each channel targets a unique node name or `#` followed by the runtime node index. Translation and scale use triples. Rotation uses XYZW. Times are increasing local seconds. Omit `seconds` to use the last key. `curve` accepts `linear`, `step` and `cubic`. Supply [incoming tangent, value, outgoing tangent] as three consecutive rows per cubic key.

```json
{
  "animations":[{
    "name":"lean",
    "channels":[{
      "node":"middle","path":"rotation","curve":"linear",
      "times":[0,0.65,1.3],
      "values":[[0,0,0,1],[0,0,0.2,0.979796],[0,0,0,1]]
    }]
  }],
  "markers":{"lean":[{"time":0.65,"name":"apex"}]}
}
```

Use `settings.retarget` to bring clips from a second imported model to the current target skeleton.

```json
{
  "retarget":{
    "source":"motion-source","clips":["walk"],"prefix":"transfer-",
    "fps":30,"root":"Hips","translation":true,
    "map":{"Hips":"pelvis","LeftArm":"upperArm.L","Hair":null}
  }
}
```

Explicit mappings run from source to target. A null destination skips that source joint. Matched names, common side labels and aliases supply additional pairs where unambiguous. `strict:true` rejects unmatched source joints. Rotation deltas are measured in model space and applied to target rest transforms. Root translation defaults to the mapped pelvis or first mapped target and scales with the ratio of the longest bind dimensions. Override `scale` or disable `translation`. The transfer bakes linear keys at 1–120 Hz and retains marker names and scaled root samples. Inspect `retarget.mapping`, `unmatched` and the resulting clip names. Check contacts and limb lengths with `models.pose` on both skeletons.

### Packed clips

The model file keeps the keys as they were imported. An export and a preview pack them, and so does [binding a model](animation-bindings.md) for the simulation. Two synthetic characters with 81 and 339 joints shrank to a sixth of their size this way. Four characters of a real game, each with 53 joints and 15 to 17 clips of about 1.3 s, shrank to between a quarter and a third in 2 to 4 s, with 0.098 mm as the largest error. Compressed for the web, they still take less than a quarter of what the keys take. Packed clips take the same space in memory, and posing from them is faster than from keys.

A clip is sampled evenly, at the rate that leaves the least data, and cut into segments of 16 steps. In a segment each track gets as few bits as the skin allows. The limit is a distance at the skin: every joint has a box around all vertices that it moves, and the difference is measured at its corners through the whole chain of joints. A finished clip is read back the way the player reads it and compared at its samples, halfway between them and at the original keys. Between those times the limit may be passed by a few percent. Joints without vertices are measured 10 cm away, and those named `socket.` at 50 cm, because they carry something.

- **Layers and blends.** The limit holds for each clip. A blend of two clips stays at about the larger limit of the two. An additive layer adds its own, so a clip with one additive layer at full weight may be off by the sum of both, 0.2 mm by default.
- **Blend shapes.** In a clip that moves them, they get 30 percent of the limit and the joints the rest. No weight is off by more than 0.003.
- **Long clips with few keys.** Even samples of a joint that mostly rests, as in a walk of minutes, would take more space than its keys. Such a track keeps its keys instead, each with its step on a grid of 24 to 120 steps a second and with as few bits as the limit allows. They take about a third of the space.
- **What stays exact.** Tracks with `step` or `cubic` curves, keys that lie on no such grid and that no even rate meets closely enough, and any clip that would not become smaller.
- **What you can keep exact.** Set `clipPrecision:"exact"` for a model, or `{exact:["climb"]}` for clips where hands or feet must hold to the last bit. `{error:0.0005}` allows half a millimetre, for a crowd that is never close.

Preparing a model again starts from the exact keys, so errors never add up.

### Topology, UVs and fidelity

`topology:"repair"` welds matching vertices while protecting material boundaries, UV seams, normals and influences. It removes duplicate and degenerate triangles. `weld` selects a positional tolerance of 0–0.25 m. `mode:"rebuild"` adds conforming triangular subdivision, edge flips and optional tangential relaxation. Set `maxEdge` in metres to split long edges, or omit it to subdivide all eligible faces. Choose 1–3 `passes`, `relax` from 0 to 0.45, `flips` and `normals`. With `normals:true` the cooker recalculates vertex normals. This is triangular remeshing. It does not infer semantic loops or artist-directed quad topology.

Omit `uv` to keep authored UVs. `uv:"atlas"` unwraps connected, similarly oriented surfaces. `uv:"box"` uses principal-axis projections. Both pack padded chart rectangles on one 512×512 atlas. `padding` defaults to 2 and accepts 0–16 pixels. `maxAngle` is 1–85 degrees with a default of 66. `texelsPerMetre` caps the requested density. A dense or fragmented mesh may reach `atlas_full`. Reduce the number of islands, triangle targets or padding and inspect the result.

Unwrapping occurs after both levels are simplified. Changed coarse pieces occupy separate lower-density regions to avoid interpolation across unrelated seams. `bake` defaults to true when source textures exist. It resamples the original material with four coverage samples per texel, rotates tangent-space detail into the new UV frame and dilates chart borders. `bake:false` retains the old maps against the new coordinates and can visibly change their alignment. On very detailed assets prefer original UVs when they already fit the material.

`report.preparation.variants` contains fine and coarse triangle counts, bytes and comparisons to the input. Four 96×96 orthographic CPU views use 256-pixel material levels. `bind` tests the fitted bind pose. `deformation` uses the midpoint of the first nonzero-duration clip and records the sampled name and time. If there is no such clip, it reports `available:false`. `silhouetteError` is one minus intersection over union. `depthRmsMetres` and `materialContinuity` use pixels covered in both frames. Continuity is one minus mean absolute linear RGB albedo error. These estimates do not measure every pose, lighting effect or camera angle. Use WebGPU captures to judge the final appearance.

### Recover a distorted startup mesh

For a rigid source, start with [measured LOD advice](model-lod-advice.md). A dry run compares area and face allocations against your quality and startup limits. It returns settings and a checked digest for a separate derivative, or explains why the original stays in place.

Use [`models.refinement`](clustered-geometry.md#change-a-prepared-model) to change the build-time streaming policy of an existing prepared model or static prototype while preserving its source, verified bytes and grants.

When a textured model changes shape or smears as detail arrives, first check which geometry is drawn. [Clustered geometry](clustered-geometry.md) can use different startup triangles from the conventional coarse stream. For conventional models compare `models.inspect` with `table:"uv"`, `"charts"` and `"triangles"` at both levels. Check for newly collapsed or elongated UV faces. Repeating charts and intentional seams can already exist in the fine source. `threshold` changes when resident detail appears. `coarseTriangles` changes the startup mesh.

For a rigid model with split faces, preview a repair from its best cooked level. Supply the source ID, an unused ID for the candidate and the original triangle budgets. Keep any existing `mergeStatic` and `threshold` settings beside them. Omit transforms already baked into the model. Compare the levels in `details.report.preparation.variants`.

```sh
pe --session "$SID" models.prepare --base "$REV" --source shelf --id shelf-repaired --dry-run \
  --settings '{"triangles":12000,"coarseTriangles":1080,"measure":true,"topology":{"mode":"repair","weld":0}}'
```

Zero-tolerance welding reconnects matching vertices while keeping incompatible UV charts separate. Leave `uv` unset to preserve authored maps. Compare with a preview that omits `topology`. When both lose detail, test a higher coarse budget against startup bytes and visible instance counts. Check fine triangles, materials, deformation and collision compatibility before [replacing the model](#replace-content-without-losing-the-run). Keep the source pins, original grants and required archived inputs. Verify active credits and inspect matched WebGPU frames with and without the detail pages.

In the measured cases, the Low Signal shelf kept its original 1,080-face target. Its WebGPU corridor mask mismatch against resident geometry fell from 24.78% to 3.99%. The After Hours windows needed a larger budget for similar silhouettes in CPU projections. Their 3,050-face candidate added 69,168 raw startup bytes and 2,034 triangles per coarse instance.

## Inspect the result

`models.inspect` samples the bind pose. `models.pose` optionally accepts `clip`, `seconds`, `looping` and an `animation` object with layer, look or IK controls. With the model at the origin those target points are in fitted model coordinates. `looping` defaults to false in a pose query. Use `lod:"fine"` or `"coarse"`, `piece` index, a `limit` up to 250 and the returned `cursor`. A cursor expires when the revision or pose changes. Each response includes a digest, sampled bounds and counts.

```sh
pe --session "$SID" models.inspect --id marker --table charts --lod coarse
pe --session "$SID" models.pose --id marker --clip rig-check --seconds 0.75 --table vertices --piece 0 --limit 8
```

| Table | Data |
|---|---|
| `pieces` | Node, skin, local bounds, material factors and both triangle counts. |
| `nodes`, `bones` | Node index, parent, position and column-major matrices. Bones also report inverse binds, influence counts and weight sums. |
| `weights`, `vertices` | Indexed bind position, local normal, UV, sampled position and named joint weights for a piece. |
| `morphs` | Mesh node and name, target label and index, rest weight and sampled weight. The sampled vertices and bounds use this pose. |
| `triangles` | Piece-local face index, vertex IDs, UVs, sampled vertex positions, face normal and area in square metres. |
| `clips`, `materials` | Clip durations, marker times and root sample counts, or texture digests and per-level sizes. |
| `motion` | Indexed animation phases, predicted path points, fitted landmarks and active ankle contacts. See [Locomotion](locomotion.md). |
| `uv`, `charts`, `seams`, `overlaps` | Independent bind-pose checks for the actual selected stream, including chart areas, split edges, boundaries, positive-area overlaps and projected density. |

Check `overlapComplete` before relying on `overlapPairs`. Coverage is reported for complete in-bounds layouts without overlaps. Repeating or stacked author UVs can intentionally overlap. `safePaddingPixels` is a conservative lower bound from reconstructed UV island rectangles and the atlas border. A zero can indicate intersecting rectangles even when the chart triangles do not overlap. The requested packing margin and the measured values are separate fields.

### Locate a failing part

`asset.import` verifies the source mesh, rig, materials and LOD ranges. When the project is built, `export.web` also assigns shared texture slots and generates local proxy boxes for indirect light. This later step can uncover a cook error even when `models.inspect` returned a valid source mesh.

For a part validation error, read the asset ID and zero-based part number in the job message. Open `models.inspect` with the asset `id` and `table:"pieces"`. If present, the error also carries the rig node index and name. For a static merged part the node is unbound. A path like `material.color[3]` identifies the alpha channel. `boxes[2].y` means the third generated box has an invalid Y interval. Equal endpoints are legal for a plane. Report a generated-box error with the model digest, settings and engine pin. A geometry rebuild should preserve the original endpoints.

The regression imports six opposing flat triangles via public APIs and checks every proxy against its model bounds after a complete Web export.

## Drive animation at runtime

For automatic phase selection, stride matching and support-relative foot placement, prepare a model with `settings.locomotion:true`. Inspect the graph and sampled search with `models.match`. The [locomotion guide](locomotion.md) covers explicit clips, trajectories, contact intervals, moving platforms, retargeting and replay tests.

In a game module installed via `script.set`, change actors by entity ID. Actor fields that the script does not set keep their existing values. This example assumes a driven entity `guide` with the named clips and a direct upper arm, forearm and hand hierarchy. The positions are world targets.

```venom
@derive(std.Json)
pub struct State { pub steps: u32 = 0u32, pub clock: f32 = 0.0f32 }

@derive(std.Json)
struct Layer { clip: str, seconds: f32, mask: str, weight: f32, additive: bool }
@derive(std.Json)
struct Look { node: str, axis: [f32; 3], target: [f32; 3], limit: f32 }
@derive(std.Json)
struct Limb { root: str, joint: str, end: str, target: [f32; 3], pole: [f32; 3], weight: f32 }
@derive(std.Json)
struct Animation { fade: f32, rate: f32, layers: Vec<Layer>, look: Vec<Look>, ik: Vec<Limb> }

pub fn step(mut s: State, mut f: pe.Frame) {
    let walking = f.input("moveY") != 0.0f32
    f.set_clip("guide", if walking { "walk" } else { "idle" })
    f.set_field("guide", "animation", Animation {
        fade: 0.2f32, rate: 1.0f32
        layers: [Layer { clip: "breathe", seconds: f.tick.to_f32() / 60.0f32, mask: "spine", weight: 0.35f32, additive: true }]
        look: [Look { node: "head", axis: [0.0f32, 0.0f32, -1.0f32], target: [1.0f32, 1.65f32, -2.0f32], limit: 0.8f32 }]
        ik: [Limb {
            root: "upperArm.L", joint: "forearm.L", end: "hand.L"
            target: [0.42f32, 1.15f32, -0.35f32], pole: [1.0f32, 0.6f32, 0.4f32], weight: 0.6f32
        }]
    })
    // The walk lasts 1 s and its left foot lands at 0.21 s
    let clock = f.look("guide").seconds % 1.0f32
    if walking && s.clock < 0.21f32 && clock >= 0.21f32 { s.steps += 1u32 }
    s.clock = clock
}
```

A clip change resets the base clock. Sending the same name again preserves the clock. Send `seconds` for an explicit seek and `clip:""` to return the top-level model to its rest pose. Actor `rate` lives inside `animation` and ranges from 0 to 32. It scales the base clock. Visual `speed` controls signed sampling. `fade` blends the previous and current pose over 0–60 seconds.

After the base crossfade the sampler applies `layers` in order. Each accepts `clip`, `seconds`, `speed`, `looping`, `weight`, `mask` and `additive`. A layer starts at `seconds`, or at 0 without it, each time you send the list, and then runs by itself. A script that sends the list in every tick has to give the time, as above. The mask includes the named node and its descendants. Additive layers apply deltas relative to local rest transforms. A layer has its own clock, independent of base rate.

The sampler then solves `look` and `ik`. Each look target swings a nonzero local `axis`, default +Z, toward a point. `limit` is in radians up to π. Each two-bone IK chain uses a direct parent, child and grandchild with nonzero segment lengths. `pole` steers the bend. Reach clamps to the segment lengths. Weights range from 0 to 1. Provide up to eight entries per array. Pass an empty array to clear that group. Inspect `missingClips` and `unresolvedTargets` for unmatched names or degenerate chains.

Driver fields `visible`, `tint` as linear RGB, `opacity` and `emission` multiply or gate the rendered hierarchy. Use `translation`, `rotation` and `scale` for a driven root, or change a dynamic body's forces and velocities through the [physics tools](physics.md).

### Interrupting a crossfade

A character can start running while its idle-to-walk transition is still in progress. With a positive `fade`, the next transition starts from the full moving pose. Each previous clip continues at its own rate and the earlier fade finishes on its original schedule. The runtime blends local translations, scales, rotations and morph weights in time order. It applies overlays, look targets and IK once after that blend. A zero-duration change discards the previous clips immediately.

`animation.history` is read-only. It appears in actor inspection while older transitions still contribute. Send only the desired `clip` and authoring controls in a script command. Each source stores a clock and a mix, so seeking or restoring a recording does not require a saved render frame. The animation solver uses two reusable pose buffers. Motion matching, predicted sole positions and root displacement use the same carryover. Only the active destination publishes markers.

Up to six interrupted sources can contribute alongside the ordinary source and destination. An actor can therefore sample up to eight base clips, plus any authored layers. Further interruptions fold the least influential older source into the next one. This preserves the remaining scalar weights and bounds work. Rapid changes beyond that limit can introduce a small approximation, especially in rotations. The simulation charges each retained source when a plugin requests the evaluated skeleton.

The Witchlight measurements compare the same sealed export on SDK 209 and development player 211a. During a fast Shift toggle, the larger wrist displacement fell from 37.0 to 3.2 cm in one tick. The larger ankle displacement fell from 54.3 to 5.3 cm. Across 325 simulation ticks, both clients preserved root transforms, camera, primary clocks, and final state digests. The interrupted runs changed individual state digests while the extra history was present. Keep the original player for archived recordings ending in those intervals.

The Standard and Compact WebGPU checks used the game camera at 640 × 400. The largest joint movement on screen fell from 55.1 to 12.5 px. On both profiles the actor's visible mask changed at 20,696 pixels over seven adjacent tick pairs before the fix and 8,314 after. Some subsequent ticks moved farther as the motion spread over time. The three zero-time frame boundaries had 17,258 changed pixels before and zero after. The test also restored tick 21 and checked the submitted joint rows and visible pixel count again.

This is a continuity fix. A clip crossfade alone cannot plant a foot. On the scripted test actor, the real shoe surface still reached 7.8 cm below the terrain during a direct start. During the rapid toggle the peak improved from 6.6 to 6.1 cm, but the number of frames deeper than 2 cm rose from three to seven. Use [locomotion contacts](locomotion.md) for physical supports. The staff is scaled down in these clips, so the check measures the wrist socket offset. Separate IK tests hold both a hand and a foot within 0.025 mm of their targets over 512 consecutive clip changes and a restored checkpoint.

The tests of fades that interrupt each other are in `packages/world/src/animation_tests.blood`:

```sh
./scripts/with-env venom test --release packages/world/src/animation_tests.blood
```

### Cues and displacement

Set `markers` and `rootMotion` at import or preparation. For example, use the following settings with a clip that lasts at least 0.72 seconds.

```json
{
  "markers":{"walk":[{"time":0.21,"name":"left"},{"time":0.72,"name":"right"}]},
  "rootMotion":{"node":"pelvis","axes":[true,false,true],"fps":60,"strip":true,"clips":["walk"]}
}
```

A game script reads the base clip as `f.text(f.look(id).clip)` and its clock as `f.look(id).seconds`. The simulation does not pass markers or root displacement to scripts yet, so compare that clock with the marker times, as the example above does. Root motion samples the selected translation axes in corrected model space. `strip:true` converts the visual clip to in-place motion on those axes, and the script moves the actor. A string `rootMotion:"pelvis"` uses XZ, 60 Hz and stripping. Sampling is limited to 4,096 intervals per clip and 65,536 total samples.

## Replace content without losing the run

Keep assets and entity IDs stable. A donor asset must already exist in the project. `models.compatibility` reports affected references, geometry bounds, issues and warnings. `models.replace` runs the same checks and stages the selected content under the original ID. It leaves the donor unchanged.

| Mode | Content |
|---|---|
| `all` | Complete donor model, or a surface in the original texture slot. |
| `mesh` | Donor geometry and its levels, keeping the target's clip keys and per-piece material bindings. |
| `materials` | Donor material factors and textures by piece index, or one donor surface across the model. |
| `textures` | Replace texture layers and retain target factors. |
| `animations` | Donor clips and keyframes against the same rest skeleton. |

Subset mesh and material operations between models require matching piece counts. Review UVs and piece order before publishing. Live replacement requires compatible node names, indices, parents, bind transforms, skin palettes, inverse binds, clip names and durations. Changes to simulation clocks, cues, scripts, scene references or actual collider geometry require a new run. A bind-bound change above 2% of an original axis extent, with a 1 mm minimum tolerance, asks for collision review when a body or collider is attached to the hierarchy. A stale generated fit also triggers review. So does an entity or a terrain that the check of the fits cannot read: an `unreadable_fit_source` issue names each of them and says what is wrong. Use `keepCollider:true` only after reviewing the warning. It retains existing physical shapes and their source credits. [Regenerate a fit](geometry.md) separately with `geometry.fit`.

Replace only if the first answer has `compatible:true`:

```sh
pe --session "$SID" models.compatibility --id marker --replacement marker-blue --mode all
pe --session "$SID" models.replace --base "$REV" --id marker --replacement marker-blue --mode all --key switch-marker
```

A donor may itself depend on the model being replaced. The host snapshots the required original records under content-checked IDs before redirecting the new model's source pins. This keeps attribution, distribution grants and the live model ID intact. Inspect `preservedSources` for that mapping. These records consume project asset slots and storage budget. An archived source is immutable while referenced. Remove it only once no pins depend on it.

If the model is pinned for hit regions, ragdolls or bone queries, add `rebind:true` to both calls. Without it the replacement drops the pin and says so in `binding`, or is refused if a hit region needs the pin. See [Bind the model](animation-bindings.md#bind-the-model).

The donor stays unchanged. `staleInactiveInputs` identifies idle models to reprepare before using again. A stale active dependency, cycle, grant mismatch, missing upstream source or conflicting archive record blocks the replacement. Check the compatibility response before committing a replacement.

For a native simulation, apply the compatible revision with `run.reload` and the current `expectedTick`. To reverse a project edit use `revision.revert` with the published revision as both `base` and `revision` when it is still the branch head. Reload that inverse revision if needed.

For a running development browser, seal both revisions using `build.create` and `job.wait`. Use the same player and game program. Start the current build through `runtime.open` with `controls:true` and request `runtime.attach` with `access:"control"`. A read-only attachment can inspect the game. `CURRENT` and `NEXT` are the build IDs from `build.create`, and `CONTROL` is the control attachment. Swap only if the first answer has `compatible:true`. The second gives the `tick`, the `modelGeneration`, the `invalidated` histories and the `rollback`.

```sh
pe --session "$SID" models.preflight --from-build "$CURRENT" --build "$NEXT"
pe --session "$SID" models.swap --from-build "$CURRENT" --build "$NEXT" --attachment "$CONTROL" --key swap-marker
```

The development host validates the target manifest, fetches verified streams, stages new GPU resources, then publishes at a safe tick. Supply `expectedTick` when the game is paused and the exact boundary matters. The simulation, entity IDs and input stream survive. The renderer refreshes shadow, depth, motion, temporal and indirect-light histories and requests higher geometry and texture levels. `runtime.query` keeps the startup `build` and reports the current `modelBuild`. To undo, call `models.swap` with the returned `rollback` fields, the same control attachment and a fresh request key. Project edits and live publication have separate rollback operations. An exported player has no development host or swap route.

## Budgets and verification

* A local model source may be as large as the limit for one asset, and always up to 384 MiB. An archive may hold 4,096 members, each up to 256 MiB and all together up to 512 MiB when expanded. By default the number and size of assets in a project are not limited. The `web` budget profile sets 1,024 assets, 24 MiB each and 256 MiB combined, and `game.budgets.assets` sets your own.
* The cooker accepts up to 100 million input triangles, 200 million vertices, 1,048,576 pieces, 4,096 nodes and 256 selected clips per source. A scene has separate limits of 8 million Visual vertices, 18 million indices, one million key records, 65,536 placed pieces and 131,072 posed nodes or joints.
* A node can carry 256 blend shapes. Source expansion stops at 12 million vertex deltas. The cooked scene allows 4,194,304 records across both detail levels (48 MiB) and 131,072 placement rows, counting a header and one row per target per piece. Each 12-byte delta stores signed 16-bit position and normal components with a per-target position range. The scene cooker skips stationary targets and packs partially moving targets of at least 64 vertices when it saves space. Each group of 64 vertices uses one record for an offset and presence mask. A change to the normal alone still needs a delta. Source import reports describe the original data before scene packing. A limit set in `game.budgets.assets.maxFileBytes` still applies. Check `report.morphTargets`, `morphDeltas` and `morphBytes`. Reports with more than 256 targets omit the name list. Query `models.inspect` for those names. Lower the triangle budgets or exclude unused meshes when needed.
* Named surfaces and automatic model maps share the [material layers](delivery.md#check-the-asset-and-texture-budget-before-a-build), up to 2,016 in either player. WebGPU guarantees 256 and the browser can request more when the adapter supports them. Identical cooked model maps are deduplicated. The player starts with 64-pixel textures and coarse meshes. Priority surfaces in slots 12 and 19 through 22 or flagged as fur or armour start at 256 pixels. The player streams 512-pixel levels on Standard or 256 on Compact, and loads fine geometry by projected size. Optional 1K and 2K pairs stream into separate arrays on Standard. One fully resident layer with its mip chain costs about 2.67 MiB at full quality. The arrays allocate through the highest occupied slot.
* Opaque placements batch by geometry. Current and previous joint matrices support skinned motion vectors. Rigid indirect-light occluders are [boxes that follow the surface](mesh-tracing.md#boxes-that-stand-in-for-a-model). Animated occluders use dominant-joint bounds where useful. At most 24 boxes are used per piece, with a single-box fallback and prioritization under pressure. The proxies use coverage-weighted average albedo for model maps and named surface overrides, plus the mean color of mapped emission. Brightness changes flag nearby probes for a refresh. These approximations are separate from collision geometry.
* Query `renderer.geometry.visuals` through `runtime.query` for counts, resident bytes, visible parts, fine levels, draws, animated joints, proxies and omissions. A camera with `audit:true` also records per-entity IDs, controller roots, transforms, active clips and resolved targets.
* `morphParts` and `morphTargets` count active rows, including previous-frame weights needed for motion. `morphUpload` reports dynamic bytes this frame. `morphBytes` reports the GPU allocation, including reserved detail data and an empty binding when unused. The camera audit includes `morphCount` and the first 64 weight records per entity. Use `models.pose` for the full paged list.

After building the native engine and web client, run these tests from the engine directory. They use isolated temporary projects and local procedural sources.

```sh
scripts/with-env python3 tests/e2e/model_topology.py
scripts/with-env python3 tests/e2e/model_morphs.py
```

The first test checks topology repair, UV measurements and the grants of prepared models.

The morph test generates a five-target skinned glTF, authors and transfers a clip, drives a per-instance override, then compares [WebGPU diagnostic captures](visual-diagnostics.md) and native posed bounds at both levels. It saves a contact sheet, per-frame measurements and `proof.json`. Use `--native-only` to skip Chromium.
