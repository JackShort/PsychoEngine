# MetaHuman characters

A character made with Epic Games' MetaHuman tools can come into a project through the ordinary [model importer](models.md). The importer treats the export as any other skinned FBX or glTF file. It reads the skeleton, the skin weights, the blend shapes, the clips and the materials. It does not merge separate body and face files, bake facial poses, unpack Epic's packed textures or compile `.dna` files. It does not connect to a running Unreal Engine session. It reads exported files only.

No real proprietary Epic MetaHuman export file was used to test this. [What is verified](#what-is-verified) lists what the tests cover.

## Export routes

Epic offers several ways to get a MetaHuman out of Unreal Engine. They carry different data.

| Route | What it writes | Engine support |
|---|---|---|
| Content Browser FBX export of the skeletal meshes | One FBX per mesh: skeleton, skin weights, levels of detail, blend shapes if requested, material names | Import each FBX as a model of its own. |
| MetaHuman Creator **Geometry Export** | Skeletal Mesh assets inside the Unreal Engine project: head, body, or one combined full-body mesh | Export the combined mesh as one FBX. Then the body and the face share one skeleton. |
| MetaHuman Creator **DCC Export** | `.dna` files for head and body, PNG textures and JSON files in a ZIP. No FBX. Hair and clothing are not included | The PNG textures can be used with `settings.materials`. The `.dna` files are not used. |
| glTF Exporter plugin | One GLB per mesh, one level of detail, no blend shape animation. Skin, eye and hair shading become generic materials | Import each GLB as a model of its own. |
| Expression Editor in Maya | FBX and DNA, Z up | The FBX goes the same way as a Content Browser export. |

Sources: [MetaHuman Creator export tool](https://dev.epicgames.com/documentation/metahuman/metahuman-creator-export-tool-in-unreal-engine), [assembly pipelines](https://dev.epicgames.com/documentation/metahuman/assembly), [level of detail specifications](https://dev.epicgames.com/documentation/metahuman/platform-support-and-lod-specifications-for-metahumans), [materials and textures](https://dev.epicgames.com/documentation/metahuman/metahuman-materials-and-textures), [FBX export options](https://dev.epicgames.com/documentation/unreal-engine/API/Editor/UnrealEd/UFbxExportOption), [Alembic for Grooms specification](https://dev.epicgames.com/documentation/unreal-engine/alembic-for-grooms-specification-in-unreal-engine) and [how the glTF Exporter handles Unreal Engine content](https://dev.epicgames.com/documentation/unreal-engine/how-the-gltf-exporter-handles-unreal-engine-content). Pages were read on 18 December 2026 for Unreal Engine 5.9.

A MetaHuman has a body mesh on the `metahuman_base_skel` skeleton and a face mesh on `Face_Archetype_Skeleton` (or one combined full-body skeletal mesh from Geometry Export). The face repeats the spine, neck and head joints and adds several hundred `FACIAL_` joints. At level 0 the face has 713 joints, up to 12 skin influences per vertex and 669 blend shapes. Those shapes are correctives that refine the joint-driven expressions of Epic's rig logic. They are not expressions on their own. The face has eight levels of detail and the body four.

## Export a character from Unreal Engine

1. Open the character's assembled blueprint and find its skeletal meshes, named like `SKM_<Name>_BodyMesh` and `SKM_<Name>_FaceMesh` (or a combined full-body `SKM_<Name>_CombinedMesh` from Geometry Export). A groom's card mesh can also be exported if the character has card hair.
2. Right-click each mesh in the Content Browser and choose **Asset Actions › Export**. Choose FBX. In the export options set **Export Morph Targets** on if you want the file to carry blend shapes.
3. Export the material textures you want to keep, either from Unreal Engine or from a MetaHuman Creator **DCC Export**.
4. Put one FBX and its textures in a ZIP under the project's `assets/` folder.
5. Import the ZIP.

```sh
pe --session "$SID" asset.import --base "$REV" --id aria --path assets/characters/aria.zip \
  --author "Studio" --license "$LICENSE" --distribute true --key aria-source
```

`REV` is the `revision` of `session.attach`, and later the `revision` that the edit before returned. `details.report` in the answer has the materials, joints and clips that came through.

## The face

The engine drives faces with blend shapes. Name them after the 52 ARKit shapes, so the same names work for `profile.expressions` in [characters](characters.md) and the speech bindings of `plugins/character-animation`. A MetaHuman's own shapes, named `head_lod0_mesh__<name>`, are correctives and not expressions.

The `character-animation` plugin also has a facial rig that turns 52 ARKit controls into shapes, bone movement and wrinkle weights while the game runs. Turn the plugin on and put the rig on the character:

```json
[
  {"op":"game.set","field":"pluginConfigs","value":{"character-animation":{}}},
  {"op":"create","id":"hero","at":[0,0,0],"components":{
    "Driver":{},
    "Visual":{"kind":"model","asset":"hero-actor","clip":"idle"},
    "PluginData":{"character-animation.RigLogic":{"preset":"metahuman_arkit52","headJoint":3}}}}
]
```

`headJoint` is the index of the head in the model's skeleton. A game script sets the controls with the plugin's command `attachRigLogic`.

### Bake a pose clip

The importer does not turn a clip of facial poses into blend shapes. Make the shapes in Unreal Engine or in a modelling tool, and export them as morph targets.

## Skeleton, 8-influence skinning, animation and locomotion

MetaHuman body and face meshes commonly exceed 4 skin influences per vertex (up to 8 on body/face LODs and up to 12 at face LOD0). A cooked vertex keeps the four strongest, and their weights are scaled to add up to one.

MetaHuman body joint names are Unreal Engine names. `pelvis`, `spine_01`, `neck_01`, `head`, `thigh_l`, `calf_l`, `foot_l`, `ball_l`, `upperarm_l`, `lowerarm_l` and `hand_l` resolve through the same anatomy aliases as the engine's own humanoid rig. Retargeting from an engine humanoid needs no map, and `locomotion:true` finds the pelvis and feet.

```sh
pe --session "$SID" models.prepare --base "$REV" --id hero --source aria \
  --settings '{"retarget":{"source":"walker","prefix":"walker-"},"locomotion":true}' --key aria-hero
pe --session "$SID" models.assemble --base "$REV" --id hero-actor --source hero --key aria-actor
```

`models.assemble` also takes a `profile` with roles and expression groups, as [characters](characters.md) describes.

## Levels of detail

The engine builds its own coarse level from the imported mesh. Use `settings.nodes` to choose one of the levels that the file has, and `triangles` and `coarseTriangles` for the two targets.

Blend shapes exist only at face level 0 in a MetaHuman.

## Materials and packed textures

Give each material its family and maps in `settings.materials`, by the name that the report lists.

| Part | Family | Notes |
|---|---|---|
| Head, body, cartilage | skin | |
| Teeth | clearcoat, partial | |
| Eyes | eye | Opaque. The view [refracts through the cornea](materials.md#eyes) onto an iris that lies deeper than the sclera, the limbus darkens and the cornea carries its own sharp highlight. The eye texture must be centred on the iris. |
| Eyelashes, hair cards, hair mesh | hair | Need a coverage map as opacity. |
| Clothing | fabric | |
| Eye occlusion, lacrimal fluid, saliva | leave out | They are overlays for Unreal Engine shaders. Name them in `settings.excludeNodes`. |

Split packed textures into single maps first. `SRMF` has specular in red, roughness in green, metallic in blue and fuzz in alpha. `ORM` has occlusion in red, roughness in green and metallic in blue.

## Hair grooms and strand metadata

`asset.import` cooks the curves of an Alembic (`.abc`) file in the Ogawa layout, or the `BasisCurves` of a USD file, into a groom of format `hair`. The report has the number of guides and strands. Import the groom as an asset of its own. Files in the HDF5 layout are not read.

## Budget

A prepared asset must fit `game.budgets.assets.maxFileBytes`, 24 MiB in the `web` profile and not limited by default. Lower `settings.textureEdge` or `triangles` when it does not fit.

## Options

There are no settings of its own for a MetaHuman. `triangles`, `coarseTriangles`, `clips`, `materials`, `maps` and the fit settings work as in [Models](models.md#import-settings).

## The report

`details.report` is that of any other model. It has the materials, triangle counts, joints, clips, bounds and warnings.

## Licence

This is a reading of Epic's public terms on 18 December 2026. It is not legal advice.

- The [MetaHuman licence page](https://www.metahuman.com/license) says MetaHumans can be used with any engine or creative software, that the licence is included in the Unreal Engine licence from version 5.6, and that runtime use in other engines pays no royalty.
- The [Unreal Engine EULA](https://www.unrealengine.com/eula/unrealengine), last updated 10 December 2026 (update 23), governs. It no longer mentions MetaHumans by name. The previous version (update 22) said asset files such as character models remain Non-Engine Products, free of royalty, even in products that use other engines. Update 23 drops that sentence and renames Non-Engine Products to Linear Products, meaning products that contain no Licensed Technology, such as rendered video.
- Update 23 defines Epic Code as Unreal Engine code "and related content that Epic provides with Unreal Engine". It does not say whether a MetaHuman character counts as such content. If it does, a game that ships one is a Product under the EULA. The MetaHuman page's statement that runtime use in other engines pays no royalty rests on the older Non-Engine Products wording.
- The [change log](https://www.unrealengine.com/eula-change-log/unreal) shows a restriction on using MetaHuman characters and animation curves to build databases or to train or test AI. Update 21 added it on 3 June 2025 and update 22 removed it on 30 October 2026. The MetaHuman page's FAQ still states that restriction.
- Check the current terms before shipping a MetaHuman in a PsychoEngine game, and keep the export's author and licence in the `asset.import` fields. If the royalty position matters, ask Epic or a lawyer.

The engine does not acquire MetaHumans, so there is no acceptance step like [Fab](fab.md)'s. A MetaHuman is a local asset. The person importing it supplies `author`, `license` and `distribute`, and the asset keeps them.

## Limits

- `.dna` files are not used by the importer, and a ZIP from a DCC export without a mesh is refused.
- One model per ZIP. Body and face files are not merged into one skeleton.
- Eyes are opaque and their cornea does not bulge in the silhouette. Skin uses the engine's skin family without Epic's scatter profile or peach fuzz.
- Each instance animates the kept skeleton. With all face joints that is several hundred extra joints.

## What is verified

```sh
./scripts/with-env venom test --release plugins/importers/src/fbx_simplify_audio_tests.blood
./scripts/with-env venom test --release plugins/importers/src/locomotion_tests.blood
./scripts/with-env venom test --release plugins/importers/src/hair_import_tests.blood
./scripts/with-env venom test --release plugins/character-animation/src/facial_bridge_tests.blood
```

All automated tests run against synthetic files. No real proprietary Epic MetaHuman export exists in this repository. The tests cover:

- binary FBX files, blend shapes with in-between targets, and baked animation;
- the Unreal Engine joint names, retargeting and locomotion;
- Alembic and USD curves cooked into a groom;
- the facial rig of `character-animation`.

A real proprietary Epic MetaHuman export is still needed to confirm:

- how a live Content Browser FBX export lays out levels of detail, embedded texture links, and combined full-body Geometry Export mesh hierarchies in UE 5.6–5.9;
- the exact blend shape names and count in a live UE5 FBX with morph targets enabled;
- exact real-world Ogawa property group naming and curve unit conventions in UE5 exported `.abc` grooms.
