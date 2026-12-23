# MetaHuman characters

A character made with Epic Games' MetaHuman tools can come into a project through the ordinary [model importer](models.md). The importer recognises a MetaHuman export and prepares a skinned character from it. It merges separate body and face skeletons (or imports a single combined full-body FBX directly), compiles binary `.dna` behavior and `AnimatedMaps` wrinkle tables in pure Rust, unpacks UE5 packed textures (`SRMF`/`ORM`), splits misassigned teeth-on-face sections, preserves up to 8-influence skinning metadata alongside the 4-influence `ModelVertex` stream, inspects Alembic/card groom readiness, assigns material families and fits the asset budget. It does not connect to a running Unreal Engine session. It reads exported files only.

Everything on this page was tested against synthetic exports that copy the documented structure of a MetaHuman. No real proprietary Epic MetaHuman export file was used. [What is verified](#what-is-verified) lists what is covered by synthetic UE5-layout fixtures and what still needs a real export to confirm.

## Export routes

Epic offers several ways to get a MetaHuman out of Unreal Engine. They carry different data.

| Route | What it writes | Engine support |
|---|---|---|
| Content Browser FBX export of the skeletal meshes | One FBX per mesh: skeleton, skin weights, levels of detail, blend shapes if requested, material names | **Supported.** Separate body, face and hair-card FBX files merge into one skeleton. |
| MetaHuman Creator **Geometry Export** | Skeletal Mesh assets inside the Unreal Engine project: head, body, or one combined full-body mesh | **Supported via FBX export.** Both combined single-mesh full-body FBX and single-FBX multi-mesh exports are recognised, kept on one unified skeleton and assigned consistent LODs across face and body sections. |
| MetaHuman Creator **DCC Export** | `.dna` files for head and body, PNG textures and JSON files in a ZIP. No FBX. Hair and clothing are not included | **Reusable with FBX/glTF meshes.** Binary `.dna` files and DCC PNG naming conventions (`head_color_map.png`, `head_srmf_map.png`, `head_wm1_normal_map.png`, `Maps/Body/color_map.png`, etc.) pair automatically when combined in one ZIP with FBX/glTF skeletal meshes. A geometry-less DCC ZIP stops with a structured diagnostic listing the reusable `.dna` and texture assets found and pointing to the FBX mesh export step. |
| glTF Exporter plugin | One GLB per mesh, one level of detail, no blend shape animation. Skin, eye and hair shading become generic materials | Recognised. Skeleton, 8-influence metadata and materials map. Face expressions are limited to a generated jaw clip unless the file has standard shape names or a bundled binary `.dna`. |
| Expression Editor in Maya | FBX and DNA, Z up | An FBX and `.dna` from this route go through the same path as a Content Browser export. |

Sources: [MetaHuman Creator export tool](https://dev.epicgames.com/documentation/metahuman/metahuman-creator-export-tool-in-unreal-engine), [assembly pipelines](https://dev.epicgames.com/documentation/metahuman/assembly), [level of detail specifications](https://dev.epicgames.com/documentation/metahuman/platform-support-and-lod-specifications-for-metahumans), [materials and textures](https://dev.epicgames.com/documentation/metahuman/metahuman-materials-and-textures), [FBX export options](https://dev.epicgames.com/documentation/unreal-engine/API/Editor/UnrealEd/UFbxExportOption), [Alembic for Grooms specification](https://dev.epicgames.com/documentation/unreal-engine/alembic-for-grooms-specification-in-unreal-engine) and [how the glTF Exporter handles Unreal Engine content](https://dev.epicgames.com/documentation/unreal-engine/how-the-gltf-exporter-handles-unreal-engine-content). Pages were read on 18 December 2026 for Unreal Engine 5.9.

A MetaHuman has a body mesh on the `metahuman_base_skel` skeleton and a face mesh on `Face_Archetype_Skeleton` (or one combined full-body skeletal mesh from Geometry Export). The face repeats the spine, neck and head joints and adds several hundred `FACIAL_` joints. At level 0 the face has 713 joints, up to 12 skin influences per vertex and 669 blend shapes. Those shapes are correctives that refine the joint-driven expressions of Epic's rig logic. They are not expressions on their own. The face has eight levels of detail and the body four.

## Export a character from Unreal Engine

1. Open the character's assembled blueprint and find its skeletal meshes, named like `SKM_<Name>_BodyMesh` and `SKM_<Name>_FaceMesh` (or a combined full-body `SKM_<Name>_CombinedMesh` from Geometry Export). A groom's card mesh can also be exported if the character has card hair.
2. Right-click each mesh in the Content Browser and choose **Asset Actions › Export**. Choose FBX. In the export options set **Level of Detail** on so every level is written, and **Export Morph Targets** on if you want the file to carry blend shapes.
3. Optional but recommended: bake a face pose clip, described in the next section. Export it with the face mesh.
4. Export the material textures you want to keep — either from Unreal Engine (`T_Head_Basecolor.png`, `T_Head_SRMF.png`, `T_Head_Cavity.png`, `T_Eyelashes_Coverage.png`) or directly from a MetaHuman Creator **DCC Export** (`head_color_map.png`, `head_normal_map.png`, `head_cavity_map.png`, `head_srmf_map.png`, `head_wm1_normal_map.png`, `Maps/Body/color_map.png`).
5. Put the FBX files, textures, any binary `.dna` face file, and any `.abc` groom file in one ZIP under the project's `assets/` folder. Binary MetaHuman `.dna` files (v2.1 and v2.2+) are compiled at import time into deterministic expression and wrinkle-map driver rules; Ogawa `.abc` strand grooms are inspected for curve/guide/attribute metadata and linked to fallback hair cards.
6. Import the ZIP.

```js
const imported = await call("asset.import", {
  base:ctx.revision, id:"aria", path:"assets/characters/aria.zip",
  author:ctx.input.author, license:ctx.input.license, distribute:ctx.input.distribute,
  requestKey:"aria-source", settings:{}
})
return imported.details.report.metahuman
```

Detection is automatic when a model in the archive has `FACIAL_` joints or DNA-style mesh names such as `head_lod0_mesh`. Set `settings.metahuman:true` or an object of options to force it, or `false` to turn it off. With it off, a ZIP holding several FBX files needs `settings.file` like any other archive.

## The face

The engine drives faces with blend shapes. The importer gives the face a set named after the 52 ARKit shapes, so the same names work for `profile.expressions` in [characters](characters.md) and the speech bindings of `plugins/character-animation`.

There were three options:

- **Evaluate Epic's C++ RigLogic at runtime.** This requires a native C++ dependency (`OpenRigLogic`) and bloats WebAssembly builds. Not done.
- **Keep the face joints as ordinary skinning.** On its own this gives a face that cannot form new expressions without authored clips.
- **Bake standard blend shapes AND compile binary `.dna` behavior and `AnimatedMaps` tables at import time in pure Rust.** Chosen. Standard ARKit shapes remain fast and compatible with `profile.expressions` and speech plugins, while a bundled binary `.dna` file (v2.1 `SectionLookupTable` or v2.2+ tagged `IndexTable`) is read directly at import time in pure Rust—zero C++ dependency, zero Wasm bloat—and compiled into deterministic `rig.expressions` rules (GUI-to-raw conditionals, `RawPSDMatrix` corrective combinations such as `mouthSmileLeft * eyeBlinkLeft`, corrective `RawBlendShapeChannels`, arc-preserving `RawJointGroup` joint rotations/translations, and `RawAnimatedMaps` wrinkle-map conditional drivers).

So the importer does this:

1. If a face mesh carries shapes with standard names (`jawOpen`, `eyeBlink_L`, `CTRL_expressions_mouthSmileLeft` and similar spellings), they are read.
2. If the archive includes a binary MetaHuman `.dna` file (`b"DNA"` header, v2.1 or v2.2+), its `Descriptor` (units), `Definition` (control, joint, blendshape and animated map names) and `Behavior` (`RawControls` conditionals + `RawPSDMatrix`, `RawJoints` `RawJointGroup` matrices, `RawBlendShapeChannels`, and `RawAnimatedMaps` wrinkle conditionals; skipping ML deformer and DNA geometry sections) are compiled into bounded `rig.expressions` rules (`<= 256`) and deterministic wrinkle-map driver bindings (`<= 256`).
   - Any corrective shapes and facial joints referenced by compiled `.dna` rules are automatically retained under `shapes:"auto"` and `faceJoints:"driven"` (up to 64 DNA-driven facial joints).
   - Compiled `AnimatedMaps` drivers map facial control curves onto PsychoEngine's 4-region signed `MorphTarget::wrinkle` weights and automatically bind matching wrinkle normal maps (`head_wm1_normal_map.png`, `head_wm2_normal_map.png`, `head_wrinkle_regions.png`, etc.) onto the head skin material. Summaries are reported under `report.metahuman.face.dna[i].animatedMaps` and `report.metahuman.face.wrinkles`.
3. If the face file has a **pose clip**, each frame after a neutral first frame is one pose. The importer skins the face at every frame and stores the difference from rest as a blend shape. The clip is then removed.
4. MetaHuman's own shapes, named `head_lod0_mesh__<name>`, that are not referenced by a compiled `.dna` are dropped by default (`shapes:"auto"`).
5. Remaining face joints are folded into `FACIAL_C_Jaw`, `FACIAL_L_Eye`, `FACIAL_R_Eye`, any DNA-driven facial joints and any joint the kept clips animate. Each vertex keeps its rest position exactly. `faceJoints:"all"` keeps every joint instead.
6. With no standard shapes and no pose clip, a one-key additive clip `face.jawOpen` rotates the jaw joint so the mouth can at least open for speech.

### Bake a pose clip

The default reading of a pose clip is frame 0 neutral, then the 52 ARKit poses in the Live Link Face order at 30 frames per second. The clip is found by a name containing `ARKit` or `FacePose`. In Unreal Engine, a sequence that plays the MetaHuman ARKit mapping pose asset (`PA_MetaHuman_ARKit_Mapping` in recent versions) one pose per frame can be baked to the face skeleton and exported with the face mesh. Epic's documentation does not describe this workflow, and the frame order of Epic's mapping asset has not been checked against a real export. If your clip has another order or rate, give the names.

```json
{"metahuman":{"poses":{"clip":"AS_Aria_Poses","fps":24,"neutral":true,
  "names":["jawOpen","mouthSmileLeft","mouthSmileRight","eyeBlinkLeft","eyeBlinkRight"]}}}
```

A pose that moves nothing is reported in `face.poses.emptyPoses` and gets no shape. `keep:true` keeps the clip, and with it the joints it animates, which is useful for checking a bake.

Between rest and a full pose a baked shape moves each vertex in a straight line. A joint rotation follows an arc. Large jaw and eye turns are therefore a little flatter at half weight than in Unreal Engine.

## Skeleton, 8-influence skinning, animation and locomotion

Separate body and face files are merged into one skeleton: joints with the same name and rest pose in both files become one joint, with the body read first so the face hangs from the body's own head. Combined full-body FBX exports arrive already on one unified skeleton (`mergedJoints: 0`). Twist, corrective and IK joints stay in the skeleton, and unused nodes from dropped LODs are pruned.

MetaHuman body and face meshes commonly exceed 4 skin influences per vertex (up to 8 on body/face LODs and up to 12 at face LOD0). The importer cooks and validates an optional **8-influence skinning sidecar** (`art::visual::skin::Skin8Sidecar`, compact binary `SKN8` schema) preserving up to 8 normalized bone influences per vertex mapped onto the final skeleton, while keeping the runtime 44-byte `ModelVertex` on a deterministic top-4 renormalized fallback so existing rendering stays bit-identical and ready for a future 8-influence GPU skinning pass. Exact counts, weight-loss metrics and binary byte size are reported under `report.metahuman.skeleton.skinning8`.

MetaHuman body joint names are Unreal Engine names. `pelvis`, `spine_01`, `neck_01`, `head`, `thigh_l`, `calf_l`, `foot_l`, `ball_l`, `upperarm_l`, `lowerarm_l` and `hand_l` resolve through the same anatomy aliases as the engine's own humanoid rig. Retargeting from an engine humanoid needs no map, and `locomotion:true` finds the pelvis and feet. `spine_04` is reported as the `chest` role, because the engine's chest alias would otherwise pick `spine_02`. The report includes maps for a Mixamo source and for the engine humanoid in `skeleton.retargetMaps`.

```js
const hero = await call("models.prepare", {
  base:ctx.revision, id:"hero", source:"aria", requestKey:"aria-hero",
  settings:{retarget:{source:"walker"}, locomotion:true}
})
const actor = await call("models.assemble", {
  base:hero.revision, id:"hero-actor", source:"hero", requestKey:"aria-actor",
  profile:imported.details.report.metahuman.profile
})
```

`report.metahuman.profile` holds roles for the chest, jaw and eyes and an expression group for each available shape, plus `blink`, `smile`, `frown`, `jawOpen` and `browRaise`. `report.metahuman.characterAnimation.face` lists bindings for the speech plugin's `profile.face`: the jaw drives mouth open, funnel and pucker drive round, stretch drives spread, close and press drive seal, and the brow, smile, frown, squint and blink shapes drive the expression and eye channels. `characterAnimation.eyes` names the eye joints for gaze.

## Levels of detail

For each component (face, body, hair and anything else), the importer picks the coarsest authored level that still has that component's share of the `triangles` budget. The shares are 45% face, 40% body, 10% hair and 5% other (or 85% combined when face and body share a single combined full-body mesh node). The simplifier then has the least work to do. The engine builds its own coarse level from the chosen one. Other authored levels are dropped and counted in the report. `metahuman.lod` overrides the choice with one level or a level per component (if `face` and `body` differ on a combined single-mesh export, the finer level is chosen and recorded in `approximated`). A level the export lacks falls back to the nearest one. A `nodes` selection in the settings turns this off.

Blend shapes exist only at face level 0 in a MetaHuman. A pose clip still bakes at any level, because it works from joints.

## Materials and packed textures

Each material section is assigned a part by its material name first on multi-section meshes (and when a container DNA mesh such as `head_lod0_mesh` carries a more specific material such as `MI_Teeth_Baked`), then its mesh name: head, body, teeth, eye, eyelashes, eye occlusion (`eyeshell`), lacrimal fluid (`eyeEdge`), saliva, cartilage, hair cards, hair mesh or clothing.

If a face mesh section has teeth-skinned geometry (`FACIAL_C_TeethUpper` / `FACIAL_C_TeethLower`) embedded inside a head section — or if an export misassigned the teeth material onto the face section covering head and teeth triangles — the importer detects the mixed skinning before face-joint collapse, splits the section into separate `head` (`skin` family) and `teeth` (`clearcoat` family) pieces while compacting blend shapes intact, and records the split under `report.metahuman.sectionSplits`.

| Part | Family | Notes |
|---|---|---|
| Head, body, cartilage | skin | Base colour, normal, roughness, metallic, cavity (in skin's relief map and colour occlusion), plus optional DNA-driven wrinkle normal maps. Head up to `textureEdge` pixels, body up to 1024. |
| Teeth | clearcoat, partial | |
| Eyes | eye | Opaque. The view [refracts through the cornea](materials.md#eyes) onto an iris that lies deeper than the sclera, the limbus darkens and the cornea carries its own sharp highlight. The eye texture must be centred on the iris. |
| Eyelashes, hair cards, hair mesh | hair | Cut out by a coverage map. Tinted with `hairColor`. Eyelashes without a coverage map are dropped. |
| Clothing | fabric | |
| Eye occlusion, lacrimal fluid, saliva | dropped | They are overlays for Unreal Engine shaders. `overlays:true` keeps them as faint glass. |

Textures are matched to parts by file name tokens and parent directory fallbacks, so UE5 Content Browser names (`T_Head_Basecolor.png`, `T_Head_Cavity.png`), MetaHuman DCC Export names (`head_color_map.png`, `head_normal_map.png`, `head_wm1_normal_map.png`) and directory-grouped layouts (`Maps/Body/color_map.png`) all map automatically.

UE5 packed textures are unpacked in memory instead of being dropped:

- **`SRMF` / `SRM`** (`T_Head_SRMF.png`, `head_srmf_map.png`): `G` unpacks to `roughness`, `B` unpacks to `metallic`, `R` (`specular`) unpacks to skin `cavity` when no standalone cavity map takes priority, and `A` (`fuzz`) is reported as dropped (no peach-fuzz shader channel).
- **`ORM` / `ARM`** (`T_Body_ORM.png`, `Maps/Body/orm_map.png`): `R` unpacks to `occlusion` (plus skin `cavity` on skin parts), `G` unpacks to `roughness`, and `B` unpacks to `metallic`.

Exact channel provenance and byte ranges appear under `report.metahuman.packedTextures` and each material's `packedChannels`. Scatter maps, animated blood-flow colour deltas (`cm1`..`cm3`), underwear variants and hair attribute maps remain listed as dropped. Anything in `settings.materials` for a material name wins over the plan, including `shading`.

## Hair grooms and strand metadata

Alembic (`.abc`) strand grooms are not rendered directly as curves yet, but the importer no longer skips them blindly:

- **Ogawa `.abc` containers** are inspected in pure Rust within strict memory/recursion bounds to extract curve count, control point count, guide curve count, representative guide roots, width range (assuming UE5 centimetre units unless metre metadata is present), and UE5 groom attributes (`groom_width`/`widths`, `groom_root_uv`, `groom_guide`, `groom_group_id`, `groom_flow`, `groom_color`).
- **HDF5 `.abc` containers** and non-Alembic placeholders are identified honestly without claiming curve decoding.
- **Fallback card linkage**: each `.abc` groom is paired deterministically with matching hair card meshes (`Hair_S_Bob.abc` -> `Hair_S_Bob_CardsMesh`), and hair card pieces are inspected via `art::visual::groom::inspect_cards` for card count, estimated strand curve count, guide roots, width bounds and flow coverage.
- **Presentation guide-strand simulation**: `plugins/importers/src/model/strands.rs` extracts simulatable guide-strand polyline chains (`extract_alembic_guides` / `guides_from_card_metadata`) and 4-guide vertex skinning weights (`bind_card_vertices_to_guides`) for the presentation-only Verlet/XPBD hair solver (`HairStrandGroomSim` and `sim_xpbd.wgsl` in `plugins/cloth/src/xpbd/mod.rs`; see [cloth.md](cloth.md#interactive-presentation-gpu-simulation)).
- Structured readiness (`ready-strands`, `ready-fallback-cards`, `metadata-only`, `cards-only`, `missing-coverage`, `unsupported`) is reported under `report.metahuman.grooms`.

## Budget

A prepared asset must fit `game.budgets.assets.maxFileBytes`, 24 MiB in the `web` profile and not limited by default. After building, the importer encodes the result. If it is over `budgetMiB`, it halves the head textures, then the body textures, then cuts triangles by a quarter at a time, rebuilding each time. Every step is in `budget.steps`. If the smallest textures and 2,000 triangles still do not fit, the import fails with the size.

## Options

`settings.metahuman` accepts `true`, `false` or an object with these fields.

| Field | Default | Meaning |
|---|---|---|
| `lod` | `"auto"` | A level, or `{face, body, hair, other}` levels. |
| `hair` | `"cards"` | `"none"` leaves hair meshes out. |
| `faceJoints` | `"driven"` | `"all"` keeps every face joint. |
| `shapes` | `"auto"` | `"auto"` reads standard shapes and DNA-referenced correctives, `"all"` also reads remaining correctives up to 256 per mesh, `"none"` reads none. |
| `poses` | found by name | `false`, `true` or `{clip, names, fps, neutral, keep}`. |
| `textureEdge` | `1024` | Head texture edge: 512, 1024 or 2048. The body stops at 1024. |
| `budgetMiB` | `24` | Size limit for the prepared asset, up to 24. |
| `hairColor` | `"#3b2a20"` | Tint for eyelashes and hair as `#RRGGBB`. |
| `overlays` | `false` | Keep eye and saliva overlays as glass. |
| `jawClip` | `true` | Add `face.jawOpen` when there is no jaw shape. |

The ordinary import settings still apply. `triangles`, `coarseTriangles`, `clips`, `materials`, `maps` and the fit settings work as in [Models](models.md#import-settings).

## The report

`report.metahuman` in the import result and in the asset's stored settings has these fields.

- `layout`: `"separate-files"`, `"combined-single-file"`, or `"combined-single-mesh"`.
- `detected`: what the recognition was based on. `files`: models, layout, textures, DNA files and grooms found.
- `lod`: chosen level, available levels, triangle count and reason, per component.
- `skeleton`: source and final node counts, merged joints, face joints folded and kept, `skinning8` (8-influence `SKN8` sidecar summary & weight-loss metrics), roles and retarget maps.
- `face`: blend shape counts by kind, compiled `.dna` expression and `animatedMaps` wrinkle driver summaries (`face.dna`), `face.wrinkles`, the pose bake, the jaw clip and expression names, and the standard shapes still missing.
- `materials`: each material's part, bound textures, `packedChannels`, `wrinkles` and texture edge. `packedTextures`: top-level SRMF/ORM channel mapping table. `sectionSplits`: any teeth-on-face splits performed. `pieces`: the part of each prepared piece, in order.
- `grooms`: structured Alembic + card groom inspection metadata, fallback card linkage and readiness.
- `dccReuse`: count and paths of reused MetaHuman DCC Export textures, compiled DNA files and wrinkle maps.
- `mapped`, `approximated` and `dropped`: plain sentences about what came through, what was changed and what was left behind.
- `profile` and `characterAnimation`: ready to pass to `models.assemble` and the speech plugin.
- `licence` and `budget`.

## Licence

This is a reading of Epic's public terms on 18 December 2026. It is not legal advice.

- The [MetaHuman licence page](https://www.metahuman.com/license) says MetaHumans can be used with any engine or creative software, that the licence is included in the Unreal Engine licence from version 5.6, and that runtime use in other engines pays no royalty.
- The [Unreal Engine EULA](https://www.unrealengine.com/eula/unrealengine), last updated 10 December 2026 (update 23), governs. It no longer mentions MetaHumans by name. The previous version (update 22) said asset files such as character models remain Non-Engine Products, free of royalty, even in products that use other engines. Update 23 drops that sentence and renames Non-Engine Products to Linear Products, meaning products that contain no Licensed Technology, such as rendered video.
- Update 23 defines Epic Code as Unreal Engine code "and related content that Epic provides with Unreal Engine". It does not say whether a MetaHuman character counts as such content. If it does, a game that ships one is a Product under the EULA. The MetaHuman page's statement that runtime use in other engines pays no royalty rests on the older Non-Engine Products wording.
- The [change log](https://www.unrealengine.com/eula-change-log/unreal) shows a restriction on using MetaHuman characters and animation curves to build databases or to train or test AI. Update 21 added it on 3 June 2025 and update 22 removed it on 30 October 2026. The MetaHuman page's FAQ still states that restriction.
- Check the current terms before shipping a MetaHuman in a PsychoEngine game, and keep the export's author and licence in the `asset.import` fields. If the royalty position matters, ask Epic or a lawyer.

The engine does not acquire MetaHumans, so there is no acceptance step like [Fab](fab.md)'s. A MetaHuman is a local asset. The person importing it supplies `author`, `license` and `distribute`, and the report repeats the licence links.

## Limits

- ML deformer behavior (`mlbh`) and DNA geometry sections are not read; DNA-only DCC exports without FBX/glTF meshes still refuse with a structured diagnostic listing reusable `.dna`/texture files and pointing to the FBX mesh export step. Compiled DNA expression tables are capped at 256 rules, 256 animated wrinkle drivers and 64 driven facial joints per rig.
- Direct Alembic strand curve rendering is not evaluated yet; Ogawa `.abc` grooms are inspected for metadata and linked to fallback hair cards, while HDF5 `.abc` curves are not decoded.
- Runtime GPU rendering currently reads 4 skin influences per vertex from `ModelVertex` (top-4 renormalized fallback); up to 8 influences per vertex are preserved and validated in the `SKN8` sidecar metadata ready for a future 8-influence GPU skinning pass. MetaHuman face LOD0 can author up to 12.
- Eyes are opaque and their cornea does not bulge in the silhouette. Skin uses the engine's skin family without Epic's scatter profile or peach fuzz (SRMF alpha is omitted).
- One material per part (except teeth-on-face splitting). Clothing from the body mesh is recognised only by a material name containing clothing words.
- Each instance animates the kept skeleton. With `faceJoints:"all"` that is several hundred extra joints.

## What is verified

All automated tests run strictly against **synthetic UE5-layout fixtures** — no real proprietary Epic MetaHuman export exists in this repository:

- `plugins/importers/src/model/metahuman/tests.rs` and `fixture.rs` verify:
  - separate body + face FBX exports (713 `FACIAL_` joints, 8 face LODs, 4 body LODs, 669 correctives, skeleton merge, rest-pose preservation, face joint folding, pose-clip baking, standard shapes, jaw clip, LOD selection, material overrides, budget reduction, glTF import, and the full `asset.import` -> `models.prepare` -> `models.assemble` -> `models.character` route);
  - combined full-body FBX exports (both single-mesh-per-LOD combined full-body FBX and single-FBX multi-mesh exports, unified skeleton, consistent LOD selection, morph preservation);
  - teeth-on-face section splitting (teeth triangles embedded in head sections, UE5 `MI_Teeth_Baked` misassigned onto mixed head+teeth face sections, and multi-section DNA `head_lod0_mesh` classification);
  - MetaHuman DCC Export PNG naming reuse (filename and directory-hinted maps paired with FBX + binary `.dna`) and structured diagnostics on geometry-less DCC ZIPs;
  - UE5 `SRMF` and `ORM` packed texture decoding & exact pixel channel verification in cooked material tiles and skin relief cavity maps;
  - pure-Rust binary `.dna` v2.1 and v2.2 expression AND `AnimatedMaps` wrinkle-driver compilation, `MorphTarget::wrinkle` persistence across binary `Package` round-trips, wrinkle normal map binding, and malformed `.dna`/`anmp` rejection;
  - 8-influence skinning preservation (`SKN8` sidecar validation, weight-loss metrics, and 4-influence fallback accuracy) and Ogawa `.abc` hair groom metadata cooking + fallback card linkage.
- `crates/art/src/visual/skin.rs` unit tests verify 8-influence packing, duplicate joint merging, top-4 renormalized fallback, joint remapping, CPU LBS evaluation, and `SKN8` binary round-trip/rejection.
- `crates/art/src/visual/groom.rs` and `plugins/importers/src/model/strands.rs` unit tests verify hair-card & grown-ribbon metadata inspection, Ogawa/HDF5/placeholder `.abc` parsing, cyclic-header safety, fallback card linkage, and readiness states.

A real proprietary Epic MetaHuman export is still needed to confirm:

- how a live Content Browser FBX export lays out levels of detail, embedded texture links, and combined full-body Geometry Export mesh hierarchies in UE 5.6–5.9;
- the exact real-world material and texture filenames for eyelashes, eye occlusion, lacrimal fluid, saliva, cartilage, wrinkle maps (`wm1`..`wm3`), and hair cards across current MetaHuman Creator releases;
- the exact blend shape names and count in a live UE5 FBX with morph targets enabled;
- the pose clip workflow and frame order of Epic's `PA_MetaHuman_ARKit_Mapping` asset;
- whether real UE5 `SRMF` maps always use `R=Specular, G=Roughness, B=Metallic, A=Fuzz` across every MetaHuman shader preset (and whether `R` matches skin cavity expectations visually);
- exact real-world Ogawa property group naming and curve unit conventions in UE5 exported `.abc` grooms;
- exact real-world binary `.dna` v2.1/v2.2+ `AnimatedMaps` channel names and conditional curve ranges from a live MetaHuman Creator DCC Export.
