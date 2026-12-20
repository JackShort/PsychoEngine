# MetaHuman characters

A character made with Epic Games' MetaHuman tools can come into a project through the ordinary [model importer](models.md). The importer recognises a MetaHuman export and prepares a skinned character from it. It merges the body and face skeletons into one and gives the face standard blend shapes. It picks levels of detail, assigns material families and fits the asset budget. It does not connect to a running Unreal Engine session. It reads exported files only.

Everything on this page was tested against a synthetic export that copies the documented structure of a MetaHuman. No real MetaHuman file was used. [What is verified](#what-is-verified) lists what still needs a real export to confirm.

## Export routes

Epic offers several ways to get a MetaHuman out of Unreal Engine. They carry different data.

| Route | What it writes | Engine support |
|---|---|---|
| Content Browser FBX export of the skeletal meshes | One FBX per mesh: skeleton, skin weights, levels of detail, blend shapes if requested, material names | **Supported.** This is the route described below. |
| glTF Exporter plugin | One GLB per mesh, one level of detail, no blend shape animation. Skin, eye and hair shading become generic materials | Recognised. Skeleton and materials map. Face expressions are limited to a generated jaw clip unless the file has standard shape names. |
| MetaHuman Creator **Geometry Export** | Skeletal Mesh assets inside the Unreal Engine project: head, body, or one combined full-body mesh | Export those meshes as FBX through the Content Browser route. A combined full-body FBX goes through the same path, but only separate body and face files are tested. |
| MetaHuman Creator **DCC Export** | `.dna` files for head and body, PNG textures and JSON files in a ZIP. No FBX. Hair and clothing are not included | Not read. The import stops with a message that points to the FBX route. |
| Expression Editor in Maya | FBX and DNA, Z up | An FBX from this route goes through the same path as a Content Browser export. |

Sources: [MetaHuman Creator export tool](https://dev.epicgames.com/documentation/metahuman/metahuman-creator-export-tool-in-unreal-engine), [assembly pipelines](https://dev.epicgames.com/documentation/metahuman/assembly), [level of detail specifications](https://dev.epicgames.com/documentation/metahuman/platform-support-and-lod-specifications-for-metahumans), [materials and textures](https://dev.epicgames.com/documentation/metahuman/metahuman-materials-and-textures), [FBX export options](https://dev.epicgames.com/documentation/unreal-engine/API/Editor/UnrealEd/UFbxExportOption) and [how the glTF Exporter handles Unreal Engine content](https://dev.epicgames.com/documentation/unreal-engine/how-the-gltf-exporter-handles-unreal-engine-content). Pages were read on 18 December 2026 for Unreal Engine 5.9.

A MetaHuman has a body mesh on the `metahuman_base_skel` skeleton and a face mesh on `Face_Archetype_Skeleton`. The face repeats the spine, neck and head joints and adds several hundred `FACIAL_` joints. At level 0 the face has 713 joints, up to 12 skin influences per vertex and 669 blend shapes. Those shapes are correctives that refine the joint-driven expressions of Epic's rig logic. They are not expressions on their own. The face has eight levels of detail and the body four.

## Export a character from Unreal Engine

1. Open the character's assembled blueprint and find its skeletal meshes, named like `SKM_<Name>_BodyMesh` and `SKM_<Name>_FaceMesh`. A groom's card mesh can also be exported if the character has card hair.
2. Right-click each mesh in the Content Browser and choose **Asset Actions › Export**. Choose FBX. In the export options set **Level of Detail** on so every level is written, and **Export Morph Targets** on if you want the file to carry blend shapes.
3. Optional but recommended: bake a face pose clip, described in the next section. Export it with the face mesh.
4. Export the material textures you want to keep, such as the head and body base colour and normal maps, the teeth and eye base colour, and eyelash and hair card coverage maps. Use names that say the part and the channel, for example `T_Head_Basecolor.png` or `T_Eyelashes_Coverage.png`.
5. Put the FBX files, textures and any binary `.dna` face file in one ZIP under the project's `assets/` folder. Binary MetaHuman `.dna` files (v2.1 and v2.2+) are compiled at import time into deterministic expression rules; strand grooms (`.abc`) and non-binary `.dna` placeholders are listed in the report and skipped.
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
- **Bake standard blend shapes AND compile binary `.dna` behavior tables at import time in pure Rust.** Chosen. Standard ARKit shapes remain fast and compatible with `profile.expressions` and speech plugins, while a bundled binary `.dna` file (v2.1 `SectionLookupTable` or v2.2+ tagged `IndexTable`) is read directly at import time in pure Rust—zero C++ dependency, zero Wasm bloat—and compiled into deterministic `rig.expressions` rules (GUI-to-raw conditionals, `RawPSDMatrix` corrective combinations such as `mouthSmileLeft * eyeBlinkLeft`, corrective `RawBlendShapeChannels`, and arc-preserving `RawJointGroup` joint rotations/translations).

So the importer does this:

1. If a face mesh carries shapes with standard names (`jawOpen`, `eyeBlink_L`, `CTRL_expressions_mouthSmileLeft` and similar spellings), they are read.
2. If the archive includes a binary MetaHuman `.dna` file (`b"DNA"` header, v2.1 or v2.2+), its `Descriptor` (units), `Definition` (control, joint and blendshape names) and `Behavior` (`RawControls` conditionals + `RawPSDMatrix`, `RawJoints` `RawJointGroup` matrices, and `RawBlendShapeChannels`; skipping `animatedMaps`/wrinkle maps and geometry) are compiled into bounded `rig.expressions` rules (`<= 256`). Any corrective shapes and facial joints referenced by compiled `.dna` rules are automatically retained under `shapes:"auto"` and `faceJoints:"driven"` (up to 64 DNA-driven facial joints), and reported under `report.metahuman.face.dna`.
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

## Skeleton, animation and locomotion

The body and face files are merged into one skeleton. Joints with the same name and rest pose in both files become one joint. The body file is read first, so the face hangs from the body's own head. Twist, corrective and IK joints stay in the skeleton. The importer removes nodes that no skin or clip uses.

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

For each component (face, body, hair and anything else), the importer picks the coarsest authored level that still has that component's share of the `triangles` budget. The shares are 45% face, 40% body, 10% hair and 5% other. The simplifier then has the least work to do. The engine builds its own coarse level from the chosen one. Other authored levels are dropped and counted in the report. `metahuman.lod` overrides the choice with one level or a level per component. A level the export lacks falls back to the nearest one. A `nodes` selection in the settings turns this off.

Blend shapes exist only at face level 0 in a MetaHuman. A pose clip still bakes at any level, because it works from joints.

## Materials

Each material section is assigned a part by its material name, then its mesh name: head, body, teeth, eye, eyelashes, eye occlusion (`eyeshell`), lacrimal fluid (`eyeEdge`), saliva, cartilage, hair cards, hair mesh or clothing.

| Part | Family | Notes |
|---|---|---|
| Head, body, cartilage | skin | Base colour, normal and cavity as occlusion. Head up to `textureEdge` pixels, body up to 1024. |
| Teeth | clearcoat, partial | |
| Eyes | eye | Opaque. The view [refracts through the cornea](materials.md#eyes) onto an iris that lies deeper than the sclera, the limbus darkens and the cornea carries its own sharp highlight. The eye texture must be centred on the iris. |
| Eyelashes, hair cards, hair mesh | hair | Cut out by a coverage map. Tinted with `hairColor`. Eyelashes without a coverage map are dropped. |
| Clothing | fabric | |
| Eye occlusion, lacrimal fluid, saliva | dropped | They are overlays for Unreal Engine shaders. `overlays:true` keeps them as faint glass. |

Textures are matched to parts by file name tokens, so `T_Head_Basecolor.png`, `Face_BaseColor.png` and `head_color_map.png` all reach the head colour channel. Packed specular (SRMF), scatter, animated wrinkle and blood flow maps, underwear variants and hair attribute maps have no slot and are listed as dropped. Anything in `settings.materials` for a material name wins over the plan, including `shading`.

## Budget

A prepared asset must fit 24 MiB. After building, the importer encodes the result. If it is over `budgetMiB`, it halves the head textures, then the body textures, then cuts triangles by a quarter at a time, rebuilding each time. Every step is in `budget.steps`. If the smallest textures and 2,000 triangles still do not fit, the import fails with the size.

## Options

`settings.metahuman` accepts `true`, `false` or an object with these fields.

| Field | Default | Meaning |
|---|---|---|
| `lod` | `"auto"` | A level, or `{face, body, hair, other}` levels. |
| `hair` | `"cards"` | `"none"` leaves hair meshes out. |
| `faceJoints` | `"driven"` | `"all"` keeps every face joint. |
| `shapes` | `"auto"` | `"auto"` reads standard shapes, `"all"` also reads correctives up to 256 per mesh, `"none"` reads none. |
| `poses` | found by name | `false`, `true` or `{clip, names, fps, neutral, keep}`. |
| `textureEdge` | `1024` | Head texture edge: 512, 1024 or 2048. The body stops at 1024. |
| `budgetMiB` | `24` | Size limit for the prepared asset, up to 24. |
| `hairColor` | `"#3b2a20"` | Tint for eyelashes and hair as `#RRGGBB`. |
| `overlays` | `false` | Keep eye and saliva overlays as glass. |
| `jawClip` | `true` | Add `face.jawOpen` when there is no jaw shape. |

The ordinary import settings still apply. `triangles`, `coarseTriangles`, `clips`, `materials`, `maps` and the fit settings work as in [Models](models.md#import-settings).

## The report

`report.metahuman` in the import result and in the asset's stored settings has these fields.

- `detected`: what the recognition was based on. `files`: models, textures, DNA files and grooms found.
- `lod`: chosen level, available levels, triangle count and reason, per component.
- `skeleton`: source and final node counts, merged joints, face joints folded and kept, roles and retarget maps.
- `face`: blend shape counts by kind, any compiled `.dna` expression table summaries (`face.dna`), the pose bake, the jaw clip and expression names, and the standard shapes still missing.
- `materials`: each material's part, the textures bound to it and its texture edge. `pieces`: the part of each prepared piece, in order.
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

- Animated wrinkle maps (`animatedMaps`), ML deformer behavior (`mlbh`) and DNA geometry sections are not read; DNA-only DCC exports without FBX/glTF meshes still stop and point to the FBX route. Compiled DNA expression tables are capped at 256 rules and 64 driven facial joints per rig.
- Strand grooms are not supported. Export cards or a hair mesh.
- Four skin influences per vertex are kept. The face has up to 12 at level 0.
- Eyes are opaque and their cornea does not bulge in the silhouette. Skin uses the engine's skin family without Epic's scatter profile or peach fuzz.
- One material per part. Clothing from the body mesh is recognised only by a material name containing clothing words.
- Each instance animates the kept skeleton. With `faceJoints:"all"` that is several hundred extra joints.

## What is verified

Tests in `crates/engine/src/model/metahuman/tests.rs` run against a synthetic ZIP built from boxes. It has body and face FBX files with the documented joint counts, eight face levels with sections per part, 669 correctives named like a DNA export, baked material names, hair cards, a groom and DNA placeholder, and a texture set. They cover recognition, the skeleton merge and rest-pose preservation, face joint folding, the pose bake against the clip it came from, shapes with standard names, pure-Rust `.dna` v2.1 and v2.2 binary parsing and end-to-end corrective/arc-preserving expression evaluation, malformed `.dna` rejection, the jaw clip, level selection, material families and textures, budget reduction, a glTF conversion, and the full route through `asset.import`, `models.prepare` with retargeting and locomotion, `models.assemble` and `models.character`.

A real export is needed to confirm:

- how a Content Browser export lays out levels of detail in FBX, and whether it embeds or names textures;
- the exact material and texture names for eyelashes, eye occlusion, lacrimal fluid, saliva, cartilage and hair cards in current versions;
- the blend shape names and count in an FBX with morph targets on;
- the pose clip workflow, and the frame order of Epic's ARKit mapping asset;
- a reported case where an export put the teeth material on the face section;
- the channel layout of the packed SRMF map.
- that a single combined full-body FBX from Geometry Export imports like separate body and face files;
- whether the PNG texture names in a DCC Export ZIP match the importer's name tokens, so they can be reused with the FBX route.
