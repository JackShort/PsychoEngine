# Modular characters

A character is a regular model asset. Assemble a body, skinned clothing, a face and rigid props once. Play the resulting model with the existing `Visual` component and animation controls. Its coarse and fine geometry share the reference rig, socket nodes, animation clips, facial controls, event timing and motion index. The build needs only the selected character asset for playback. Keep the original body and selected donors available in the authoring project for edits.

| CLI or Venom authoring program | MCP with `engine mcp --tools models` | Purpose |
| --- | --- | --- |
| `models.character` | `models_character` | Inspect a package or preview edits with poses and fit diagnostics |
| `models.assemble` | `models_assemble` | Bake a reversible outfit into a new project model |
| `models.cast` | `models_cast` | Find registered characters by actions, measurements, expressions and sockets |

CLI and MCP calls include a session. Inside `script.run`, the host binds the session and resolves `$revision` to the result of the last successful edit. As with [model preparation](models.md), use `base` and a fresh `requestKey` on writes. Pass `dryRun:true` for a preview without publication.

## Dress a character

Run [dress-character.venom](../examples/programs/dress-character.venom) with `script.run`. Pass the file contents as `source`, a fresh `requestKey` and the following object as `input`. The program previews the requested parts at bind, assembles compatible outfits and searches the cast at the resulting revision. This example assumes a prepared `walker` with a `take-seat` clip and left hand, a compatible weighted `uniform` and a rigid `lantern`. Adjust the region and fit intervals to your source.

```json
{
  "source": "walker",
  "id": "guide",
  "profile": {
    "actions": {"sit": "take-seat"},
    "regions": {"trim": [1, 2]},
    "sockets": {"grip": {"role": "hand.L", "offset": [0, -0.166, 0.026], "accepts": ["lantern"]}}
  },
  "parts": {
    "light": {"asset": "lantern", "socket": "grip", "kind": "lantern"},
    "jacket": {"optional": true, "options": [
      {"asset": "uniform", "hide": ["trim"], "fit": {"height": [1.88, 2.02], "shoulderSpan": [0.62, 0.68]}}
    ]}
  },
  "requires": {"actions": ["sit"], "accepts": ["lantern"], "parts": ["light"]}
}
```

A fitted garment can still intersect geometry in an animated pose. Review the fit rows for relevant times before using the outfit. The assembly operation checks compatibility and reports the winning candidates. An optional slot can be omitted if every option fails. A required slot with no match produces a preview with `compatible:false` and prevents publication. Candidate failures are recorded in `summary.choices` in the preview and `details.character.choices` in the write response.

To take the lantern off, submit `models.assemble` with `source:"guide", id:"guide-day", parts:{light:null}`. Unmentioned slots retain their chosen donors. An explicit `profile` replaces the whole previous profile. Rebuilding starts from the original body and checks source digests. Removing a slot restores body regions that no remaining slot hides. The derived record inherits credit and distribution constraints from the original body and selected donors. Rejected candidates do not become dependencies. Use `models.compatibility` before `models.replace` with the complete package. A detachable face can change the rig and morph layout, so live replacement may require a fresh build or restart.

A whole-package replacement keeps the new character's assembly metadata. A partial mesh, texture, material or animation swap produces a standalone model. The compatibility report flags `character_recipe_removed` before such a swap. To retain the editable recipe, make the change through the profile or part selection and replace the whole package.

## Inspect a body

Call `models.character` with `id` alone for a first preview. A source needs nodes. For an unrigged mesh, prepare a suitable rig with `models.prepare` first. Passing a published ID without any edits reads its snapshot directly. Adding a profile or parts requests a new trial. The model digest is the current asset. The preview digest is `summary.proposedDigest`.

| `table` | Rows |
| --- | --- |
| `sockets` | Fitted bind and sampled matrices, parent node, accepted item types |
| `roles` | Anatomical names, resolved node names and stable `#index` keys |
| `regions` | Visible output pieces, source body indices, named regions, slots, material, skin and triangle counts |
| `parts` | Chosen donor, digest, placement, palette mapping and output piece indices |
| `actions` | Clip names and semantic aliases with durations and channel counts |
| `controls` | Each effective expression target with rest, full and sampled weights |
| `fit` | Proper surface crossings per part against visible body geometry in the requested pose |

Use `limit` and `cursor` to page. The summary includes the reference skeleton fingerprint, ambiguities, hidden body pieces, measurements, capsule, per-level costs, accepted choices and compatibility issues. The `pose` field reports the resolved clip, animation settings, time, bounds and missing targets.

### Body and sockets

Anatomical roles use names such as `pelvis`, `spine`, `chest`, `neck`, `head`, `jaw`, `upperArm.L`, `lowerArm.L`, `hand.L`, `thigh.R`, `calf.R`, `foot.R` and `toe.R`. Common exporter names are normalized. Ambiguous automatic matches stay unresolved. Resolve them or add custom names with `profile.roles`, for example `{"hand.L":"#23","tailTip":"Tail_07"}`. Every resolved role has a same-named socket. Add or override sockets by giving exactly one `node` or `role`, optional `offset`, XYZW `rotation` and `accepts`. Empty `accepts` permits any rigid item. A nonempty list requires a matching `kind`.

Socket offsets use fitted metres along the parent's orthonormal bind axes. The generated `socket.<name>` child removes exporter scale at bind while preserving handedness. It follows subsequent parent motion and animated scale. Matrices are column-major with translation at indices 12–14. Multiply by the entity transform for world space. Browser skeleton diagnostics on skinned rigs expose socket matrices already in world space.

Measurements use the original fitted body in its fine bind pose before hiding or adding pieces. Set `profile.measurePieces` to select the intended geometry if the source includes carried props, hair or accessories. Available `summary.measurements.values` include bounding `height`, `width` and `depth`, landmark distances such as `shoulderSpan`, `hipSpan`, `handSpan`, `torsoLength`, `armLength.L` and `legLength.R`. Horizontal mesh slices near the hips, waist and chest provide estimates such as `waistCircumference`. At each section 48 radial rays measure the first surface. A missing ray suppresses that section's dimensions. Inspect the section centers, hit counts and selected geometry before treating the estimates as fit constraints.

The suggested `capsule.shape` fits the trunk and measured height. Its `center` is in model space. Use `visualOffset` on the visual if the physics body origin is the capsule center. A profile override provides `{center:[x,y,z],radius:r,halfHeight:h}` where `h` is half the cylindrical segment. This route does not edit the controller, body, scene or collision assets.

## Fit rules

Assign a material to a body region with `profile.materials`, for example `{"jacket":{"surface":"blue-wool","color":"#e4e4ff","roughness":0.82,"repeat":3}}` where `jacket` names a region in `profile.regions`. A part's `material` applies the same options to its selected donor pieces. Other fields include `metallic` and linear RGB `glow`. Color replaces the base RGB factor and multiplies any texture. Each visible piece gets at most one assignment. A named project surface pins its digest and contributes its provenance and distribution grant. A fully hidden body region consumes no additional surface layer.

Set `maxCrossingTriangles:0` on a candidate to reject it if a part triangle cuts through the body at bind on either geometry level. Increase the threshold for intentional intersections. Each option is tested against the body with only its own `hide` regions removed. This avoids depending on another part staying equipped. Check `summary.parts.<slot>.alignment.bindFit` for both level counts. An incomplete bind test rejects that candidate.

Each slot accepts a single part, ordered `{options:[...],optional:true}` or `null`. Each part selects an `asset` and optionally specific donor `pieces`. Use `hide` for named regions on the original body. Restrict eligible bodies with `reference` set to `summary.skeleton.reference` or give `fit` as measurement keys mapped to inclusive metre intervals. A missing measurement fails that option. Placement uses positive `scale`, XYZW `rotation`, then `translation` in fitted metres. The report counts omitted donor clips in `ignoredClips`. Retarget skeletal motion onto the body before assembly.

* A rigid part specifies `socket`. Its donor rest transforms are baked into socket-local geometry. Rigid morph targets ride a new child named `part.<slot>.<donorNodeIndex>`. This lets eye and mouth controls move independently of head motion.
* On a socket part, use `clips:{flutter:"wave-cloth"}` to keep a donor weight animation under a unique action name. Each channel must target a selected piece's morph weights. The assembler repacks the keys and redirects them to the new child. Clips outside the map are omitted. See [Cloth](cloth.md) for a moving garment on a walking body.
* A weighted outfit omits `socket`. All used influences across both levels must map to a compatible existing skin on the body. The matcher checks explicit `map` entries from donor joint to body node, matching names and anatomical roles. It checks ancestry, joint positions and inverse bind transforms. `tolerance` controls landmark error in metres and defaults to 0.02. A common bind conversion must align bounds within 0.25 mm. Weighted morphs require compatible target labels. Use a properly bound donor for a different body shape.
* Use `table:"fit"` with `action` or `clip`, `seconds`, `animation` and `lod:"fine"` or `"coarse"`. A triangle hierarchy finds candidate body surfaces after deformation. Each row reports crossing part triangles, crossing pairs and example positions. A result with `complete:false` reached the query budget. The test excludes tangencies, coplanar surfaces, complete containment and part-to-part intersections. It is a sampled check. It cannot certify an entire clip or simulate cloth.

## Calibrate an attachment and scan motion

Imported bones can use different local axes. Check the hand and finger names in `models.pose` with `table:"nodes"`. Use [characters.venom](../examples/programs/lib/characters.venom) as the `source` of each `script.run` call. The program asks the engine for measurements and returns the result under `result`. For example, this `input` locates a hand socket using two fingertips.

```json
{
  "op": "calibrateSocket", "id": "walker", "role": "hand.L",
  "anchors": ["index_03_l", "middle_03_l"],
  "pose": {"clip": "walk_inplace", "seconds": 0.62},
  "fraction": 1.04, "direction": [0, -1, 0], "accepts": ["lantern"]
}
```

`calibrateSocket` uses one parent `role` or `node` and one to eight named anchor nodes. The desired point is the parent origin plus `fraction` of the vector to the mean anchor position plus an optional fitted `shift`. The item's local `axis` defaults to −Y. It aligns to the fitted `direction` supplied at calibration or to the anchor vector if omitted. The parent then drives that constant offset and rotation through every pose. This leaves authored fingers and wrist motion intact.

`seatAttachment` is optional. Use it when an item begins inside a contact surface and a short outward translation clears that surface. The axis here is in the parent socket's normalized local frame. The helper bisects the interval using actual triangle crossings. It returns a clear socket and the final intersecting-to-clear interval in metres. An optional `reserve` adds an outward allowance for movement after bisection. The helper checks that the new offset is still clear on the supplied samples. The interval measures the search precision along that line. Multiple disjoint surfaces or containment can still produce unwanted placements. Recheck hand contact in the rendered frames.

For a contact search, set `op` to `seatAttachment`, `id` to the body ID, `socket` to the returned socket, and `axis` to the outward direction. Pass the selected `item`, for example `{"asset":"lantern","kind":"lantern"}`. Choose a positive `reach` up to one metre, 1–10 bisection `steps` and up to four pose and level combinations. Assign the returned `socket` to `profile.sockets.grip` before assembly.

Use `sampleOutfit` to check up to 16 pose requests against both geometry levels. Each pose can specify a clip, time, layers and expressions. The result distinguishes incomplete tests from crossings, records an example per failing sample and reports each slot's highest count. The default limit is zero. Supply `limits` to permit intentional intersections and `levels` to select a subset.

```json
{
  "op": "sampleOutfit", "request": {"id": "guide"},
  "poses": [{"action": "sit", "seconds": 0.85}, {"action": "sit", "seconds": 1.3}],
  "levels": ["coarse", "fine"], "limits": {"jacket": 3}
}
```

## Expressions and casting

For named morph targets, declare a control once in `animation.expressions`. In later ticks, call `f.set_expression(actor, "blink", weight)` to change that control on every node with a matching target. Other controls, clip playback and materials stay as they are. A weight of zero explicitly selects the rest shape. The accepted range is −32 to 32.

```venom
@derive(std.Json)
struct Face { jaw: f32, blink: f32 }
@derive(std.Json)
struct FaceAnimation { expressions: Face }

fn animate_face(mut f: pe.Frame, actor: pe.Id, starting: bool, blink: f32) {
    if starting {
        f.set_field(actor, "animation", FaceAnimation { expressions: Face { jaw: 0.35f32, blink: 0.0f32 } })
    }
    f.set_expression(actor, "blink", blink)
}
```

A complete `expressions` map replaces all controls. Include the dynamic names in it whenever you replace the map. In the world step, the complete animation edit applies first, then the last value for each named control. An undeclared name fails the tick.

Removing a face or hiding all pieces using a control suspends inherited expression groups that need its targets. See `summary.skeleton.inactiveExpressions`. Restoring a compatible module reactivates those groups. New profile definitions must resolve every target on visible geometry.

Matching morph names suggest `smile`, `blink`, `jawOpen`, `frown` and `browRaise` when present. Define or override a group in `profile.expressions` with one or more existing morph targets, for example `{"wink":[{"node":"part.face.0","target":"blinkLeft","weight":1}]}`. Each target has a full-strength `weight` and an optional `mix` from its authored default. Use `models.character` with `table:"controls", action:"sit", seconds:0.8, expressions:{smile:0.85,wink:0.4}`. Copy `pose.clip` and `pose.animation` to the actor. The generated layers add weighted differences from rest, so controls on the same target accumulate.

Use a typed game script to drive the clip and expression layers. In this example the `pilot` actor must have a model with the three named clips.

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
struct Layer { clip: str, additive: bool = true, speed: f32 = 0.0f32, weight: f32 }
@derive(std.Json)
struct Animation { layers: Vec<Layer> }

pub fn step(mut _s: State, mut f: pe.Frame) {
    let blink = if f.tick % 180u32 < 5u32 { 1.0f32 } else { 0.0f32 }
    f.set_clip("pilot", "wave")
    f.set_seconds("pilot", f.tick.to_f32() / 60.0f32)
    f.set_field("pilot", "animation", Animation { layers: [
        Layer { clip: "expression.smile", weight: 0.85f32 },
        Layer { clip: "expression.blink", weight: blink },
    ] })
}
```

A character can play only the clips and targets it actually contains. Action aliases resolve to exact clip names. The cast query `{"requires":{"actions":["sit"],"expressions":["smile"],"accepts":["lantern"]},"includeRejected":true}` checks published assemblies at the selected revision and reports missing capabilities. `accepts` searches explicitly declared socket item types. `parts` requires equipped slot names. Other filters include `roles`, `sockets`, `fit` and `distribute`. All supplied conditions must hold.

For motion-selected action phases, `animation.locomotion` accepts the [same requests as model pose inspection](locomotion.md). For authored clips, choose one `action` alias or a raw `clip` name. When blending face and body motion, a named expression adds one layer to any existing `animation.layers`.

A package can have up to 256 slots, 512 candidates total, 512 sockets including automatic roles, 1,024 expressions and 4,096 clips including generated expression clips. Each expression can use up to 2,048 morph controls. The character record is limited to 4 MiB. The model and animation budgets in [Models](models.md) also apply. Page large queries and check animation status if a requested blend exceeds the runtime layer budget.

## Reproduce the acceptance check

From the repository root, build the host and run both fixtures. Each creates an isolated project and constructs its own models.

```sh
scripts/with-env python3 tests/plugins/model_character.py
scripts/with-env python3 tests/plugins/model_character_script.py
```

The first checks both geometry levels, weighted clothing, rotated and animated sockets, fit limits, coating permissions, facial targets and reversible edits. The second exercises the Venom programs against real measurements. It checks the returned clearance bracket independently, confirms that rejecting an outfit leaves the project unchanged and inspects the published outfit through MCP.

### Earlier Rust acceptance measurements

The original export and the private walking build used the same WebGPU client in Chromium 147 on Apple Metal at 800 × 600. Each profile rendered a startup frame before any detail page, followed by eight checkpoints with the detail pages resident. Both restored tick 42, reproduced tick 99 and returned to the same recorded state.

| Check | Original character | Prepared walking character |
| --- | ---: | ---: |
| Build | `ada1d75b8aaddd5eb4c0` | `e7a2a956205c6a9701f7` |
| Height at bind | 1.955 m | 1.860 m |
| Joints in either level | 16 | 78 |
| Sockets checked per checkpoint | 18 | 23 |
| Coarse / fine triangles | 6,170 / 8,996 | 12,090 / 68,424 |
| Foundation transfer with Brotli | 85,586 B | 577,300 B |
| Model detail transfer with gzip | 92,742 B | 1,161,512 B |
| Largest absolute matrix component difference | 2.99 × 10⁻⁸ | 8.95 × 10⁻⁸ |
| Smallest visible lamp area | 1,229 px | 1,017 px |
| Largest visible lamp center error | 1.84 px | 1.52 px |
| Poses scanned natively | 200 | 141 |
| Crossing part triangles / sampled part triangles | 0 / 1,155,600 | 0 / 148,896 |

Foundation transfer includes the test scenery. The table excludes client, textures, scripts, audio and other pages. Matrix comparison uses the submitted browser pose and the native prediction with the entity transform applied. The visible lamp center is the centroid of warm emitted pixels on the selected character. The projection accounts for the camera-facing portion of its cylindrical glass. The bright center can be displaced from the cylinder's central axis by up to 8.53 px in these shots. Both errors are recorded.

At the fixed face camera, the neutral-to-smile change affected 10,107 emission pixels. Closing the eyes changed another 16,579 pixels. The body and all socket matrices were unchanged at those three checkpoints. The blue vest remained visible over at least 8,254 pixels. An earlier lower triangle limit left gaps in the thin hem. Preparing that small, hollow part at full resolution in both streams removed every differing vest-mask pixel in the held-versus-resident camera. The body still uses two geometry levels. These observations are scoped to these assets and camera paths. The native tests measure proper crossings against the body. They do not measure cloth dynamics, surface clearance in every direction or the motion between fixed samples.
