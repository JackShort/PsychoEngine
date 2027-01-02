# Making models from recipes

A model recipe is a Venom program that names parts, joints and materials. `model.build` runs the program, measures the result, draws it and stores it as a model asset. Use `model.inspect` to measure parts, check motion, compare revisions or request another view.

Both commands are in the `model` toolset. MCP clients load it with `toolset.load` and `{"domain":"model"}`, or call either command through the generic `call` tool. The commands for imported files are in [`models`](models.md), which also works on built models.

The standard `pe` includes [Modeler](../plugins/modeler). Its [recipe library](../packages/recipe/src) and [geometry kernel](../packages/kernel/src) also build and run independently. A build without Modeler can still open, play and export projects with finished assets. Building models and merging their parts require the plugin. Save the following program as `recipes/cupboard.venom` in the project.

```venom
pub fn model() needs { Recipe } {
    let oak = material("oak", .Wood)
    let body = box(0.6, 0.8, 0.4).on(ground())
        .cut(box(0.56, 0.76, 0.4).center_at([0.0, 0.4, -0.02]), label: "inside")
    part("body", body, material: oak)
    let door = box(0.594, 0.794, 0.02).center_at([0.0, 0.4, -0.212])
    let pin = point([-0.3, 0.4, -0.202])
    part("door", door, parent: "body", material: oak, joint: hinge(UP, pin, limits: [0.0, 110.0]))
    let knob = sphere(0.015).center_at([0.25, 0.4, -0.236])
    part("knob", knob, parent: "door", material: material("brass", .Brass))
}
```

```sh
pe --session "$SID" model.build --base "$REV" --id cupboard --path recipes/cupboard.venom --key cupboard-1
```

Read `pe guide model` for the way to work and `pe guide "model api"` for every function. Smaller topics are `model shapes`, `model edges`, `model placing`, `model joints`, `model materials`, `model shading`, `model coats`, `model scattering`, `model vines`, `model forms`, `model lines`, `model variants`, `model morphs`, `model joint sliders`, `model checks`, `model lint`, `model levels`, `model baking` and `model workflow`. `model weapons`, `model vehicles`, `model furniture`, `model buildings`, `model characters` and `model creatures` give sizes and methods for one type of thing. `model examples` lists the finished recipes in [`plugins/modeler/recipes`](../plugins/modeler/recipes), and `model example rifle` reads one. The function list has one source, [`plugins/modeler/recipes/API.md`](../plugins/modeler/recipes/API.md), which also belongs to the recipe language.

## Build

`model.build` needs `base`, `id` and a `requestKey`, or `dryRun`.

| Argument | Meaning |
| --- | --- |
| `source`, `path` | The recipe, or a file inside the project that holds it. Leave out both to rebuild the stored recipe. |
| `params` | Overrides for parameters declared with `param`, `param_flag` or `param_word`. Without a new recipe they are added to the stored ones, and `null` returns one to its default. |
| `only` | Draw a few parts and save nothing. |
| `views`, `poses` | Which pictures to draw. By default the model is drawn from four sides. One with joints is also drawn from behind and with its joints open. `views:[]` draws none. |
| `reference` | Compare the model with a picture, through the camera of a photograph if there is one. |
| `restore` | Bring one part back from an earlier revision. |
| `place` | Put the model in the scene with working physics. |
| `variants` | Make this many more models from the recipe, up to 24. An object takes `count`, `seed`, `prefabs` and `body`. `true` makes the stored ones anew. |
| `morphs` | Sliders for the model: a name for each, with the parameters that it changes, or with a bone and the parameter that bends the shape there. They stay until the next `morphs`. `false` removes them. |
| `quality` | `draft`, `standard`, `high` or `ultra`. Limits textures to 512, 1024, 2048 or 4096 pixels and sets how much detail the distant version keeps. |
| `strict` | Refuse to save a model that has a problem. |
| `author`, `license`, `distribute` | The asset's rights. A new model belongs to the session's actor and may be distributed. A rebuild keeps what was set. |

The answer holds the revision, digest, size, triangle count, findings, what changed by part, times in milliseconds and the pictures. MCP attaches the pictures as images, like `render.capture`. On the command line `previews` lists PNG files.

A recipe that fails returns `code`, `message`, a `fix`, and the `part` and `line` where it went wrong. Nothing is saved. By default checks report findings alongside the model. With `strict: true` any problem stops the build. Use `log("message")` to include up to 20 lines in the reply. Each line holds up to 200 characters.

A running engine, such as `pe mcp` or `pe daemon`, keeps shapes in memory for the session, so a change to one part rebuilds that part. Single command line calls start fresh each time, except for colliders: those are stored with the model and fitted again only for a part whose shape changed. `ms.reused` says how many shapes and colliders were not worked out again.

### Building a project's authoring package

A project with a linked game can keep a trusted offline Venom package next to it. For example, a workshop that calls `pe_modeler.mesh_cmd` can import the same dimensions and joint names as the game. Give the package a `package.blood` with an entry point and a `src/` folder. From the directory containing `project/` and `author/`, set `PE` to the engine checkout and run

```sh
"$PE/scripts/with-env" python3 -B "$PE/scripts/author_tool.py" --build-only project author
"$PE/scripts/with-env" python3 -B "$PE/scripts/author_tool.py" project author
```

The first command prints the executable path. The second builds and runs it, forwarding any arguments after the tool directory. The tool inherits your working directory and environment. Only run source you trust.

Each tool has a stable workspace and compiler slot. The engine updates changed inputs and removes stale sources under the build lock. Venom checks whether the previous executable is still valid. The player and its cache are separate.

## History

The recipe, its parameters and a table of parts with their joints, sockets and fitted colliders are stored with the asset, inside the project's own revision. Every revision can therefore rebuild its own model, a branch carries its recipes along, and `revision.revert`, `branch.merge` and `revision.diff` work as for anything else. A recipe may be 128 KiB. The recipe and the part table together may be 1 MiB.

An exported game gets the finished mesh. It never contains the recipe, the parameters or the part table.

`changes` compares with the build before: parts added, removed and changed, with short reasons, the shape first and decals last, such as `reshaped: size in x 0.6 → 0.9 m, volume +49.2%`, `moved (0.15, 0, 0) m` or `joint hinge 0..90° → hinge 0..110°`. `model.inspect` with `from` shows the same between any two revisions, with pictures of both.

### Several agents on one model

Agents work on branches cut from one revision and build the same model ID. `branch.merge` compares the finished models of both sides with their common ancestor: every part, material, clip, parameter, and the rig, finish and budget as a whole. Code that was rewritten and still makes the same part counts as unchanged.

The recipes are then joined as text, by lines and within a line by words. The engine runs the candidates and keeps the first one that makes everything either side changed. The answer lists `ours`, `theirs` and `combined` under `details.models`. If no joined text can do it, one side's recipe stays and the other side's things are stored beside it, as a restored part is, and are named under `kept`. A part that is neither side's version is only accepted as `combined` when no text that it depends on was left out. Parameters that the merged recipe does not declare as one side did are named under `dropped`. The merged model is always rebuilt from its stored state before it is saved.

If both sides changed one thing differently, or one deleted a part the other hung something on, the merge stops with `model_conflict`, saves nothing, and says what each side did. `choose: {"cabinet": {"knob": "theirs"}}` settles an item, and `choose: {"cabinet": "ours"}` all of them. A side chosen for `param:width` also settles the parts that differ only by the width.

The licence, author and `distribute` flag of the asset merge the same way, as `asset:license`, `asset:author` and `asset:distribute`. Each comes from the side that changed it. If nothing says which side did, a model is only distributed when both allow it.

A placed model whose bodies both sides rewrote is placed again from the merged shapes, with what people set on either side. The joints of the scene merge one by one, and only one that both sides changed differently is a conflict. If only one side placed it, the answer has a `notice` with the call that refreshes it. `revision.revert` uses the same merge, so undoing an old edit keeps later changes to other parts.

### Undo one part

```json
{"name":"model.build","args":{"base":"r_…","id":"cupboard","requestKey":"knob-back","restore":{"part":"knob","revision":"r_…"}}}
```

A recipe is a program, and its lines share constants and helper functions, so moving old lines into a new recipe could change other parts or fail to run. A restore works one step later. A finished recipe is a list of operations with every number filled in. The engine runs the old recipe, takes the operations that make this one part, and puts them in the place of the current ones. The part's shape, joint, sockets and colliders come back as they were. Its parent stays the current one. A material with the same name keeps its current look.

The restored part stays in later builds for as long as the recipe's own version of that part stays the same. When someone edits that part in the recipe, or a parameter reshapes it, the edit wins, the restored version is let go, and the answer says so in `notices`. `restore:{"part":"knob"}` without a revision lets it go by hand. The recipe text does not show restored parts, so `model.inspect` marks them, and it is good practice to write the better version into the recipe when that part is next edited.

## Parts libraries

A recipe can use pieces that others made. To give the cupboard a handle, replace both lines about the knob with these three lines inside `model`.

```venom
let stock = use("stock@1")
let pull = stock.handle(width: 0.16).turn(.Z, 90.0).against(door, "front")
part("handle", pull.shift([0.2, 0.0, 0.0]), parent: "door")
```

`stock` comes with the engine and has 24 entries. `model.parts` searches the libraries a project can use and draws their entries. With `entry` it shows one in full: parameters with ranges, pieces that move, pictures and the line that uses it. An unknown library, version, entry or parameter, or a value outside its range, fails with the nearest right one.

A library is one Venom file. The `// library` line names its ID, receiver type, version and license. Each `// entry` line describes a function and the options it takes. Close each entry with `// end`. The [library guide](../plugins/modeler/src/guide.md#library) includes a complete file. Save it as `parts/fence.venom` and call `kit.apply` with `path: "parts/fence.venom"` to install it. The engine builds every entry, checks its metadata and pins the library in `game.lock`. Use [kit bundles](kits.md) to carry it between projects.

A model stores the version, licence and digest of each library it used, with the code of the entries it called. An old revision therefore builds the same model after the library is upgraded or removed. A plain rebuild stays on the stored version and mentions a newer one in `notices`. `update: true`, or a list of names, moves to the newest.

## Textures

Materials become one shared set of textures for the whole model: colour, normal, roughness and metal, and light where something glows. The size follows from the model: enough to look sharp when it fills a view 700 pixels wide, or 1,400 pixels for `ultra`. It is worked out from the area to cover and the finest decal, never from an earlier build, so the same recipe always gives the same size. `changes.texture` says when an edit moved it. `quality` caps it. `finish(atlas: 2048)` in the recipe asks for a size instead. The answer gives the size as `texture`, and why. `finish(bake: false)` leaves plain colours. The pictures from `model.build` show the same textures that are saved.

On a large model, such as a house, the shared set is coarse up close. With `finish(repeat: true)` its large plain faces repeat an image of their own at full sharpness, in register with their neighbours. Edges do not wear there. Small pieces, signs, bodies with bones, and materials with layers, dirt or `brushed` stay in the shared set, which gets sharper because it holds less. Exported masks need every face in one image, so `masks` turns this off.

Every pattern has a real size, which `guide "model materials"` lists in millimetres. When the textures have no room for one, `texture` in the answer says how much larger it is drawn, or that it hardly shows and which `scale` would.

A material can carry up to six layers, such as paint over primer over steel. Each uses a preset or a colour and lies where masks of the finished shape let it: near outer edges or inner corners, in cavities, by height, by slope, or near a named part. The masks are measured on the model, so a changed shape wears in the right places without new numbers. A model uses at most eight different ones. Everything is painted into the shared textures, so layers cost nothing to draw, and materials with layers do not repeat an image of their own on a large model. `finish(masks: true)` also exports the masks as one linear RGBA texture: edges in red, corners and cavities in green, height from the bottom to the top in blue, and up in alpha. `edges`, `corners` and `cavities` in `finish()` set their widths in metres. Otherwise edges and corners are 2% of the model's size and at most 3 cm, and cavities 10% and at most 40 cm. No band is wider than a quarter of the piece it lies on. The build keeps it as a PNG in `assets/data` and names it as `masks.file` in the answer, and the GLB names it in the material's `extras.modeler.masks`. It is laid out like the model's own textures, so faces with a material of the project have no place in it. It is off by default, because it costs a texture.

`anisotropy` stretches highlights as on brushed metal. The recipe's `rotation` counts from the grain of each piece, or from its longest side. The model keeps the direction in one image for all its materials, so it does not turn where the texture is cut, and dirt and paint over the metal are not brushed. The engine puts it in the relief map that the baked shade already uses.

A recipe can also name one of the project's own materials: `shared_material("hull", "painted_steel")`, with the ID of a [Material or MaterialInstance](custom-materials.md). The build binds that slot through the importer's `settings.materials.hull.material`, so the engine draws the material as it is now, and a change to it needs no new build. The modeler paints nothing for those faces. It lays them out in real size, where one unit is one metre, upright on walls and along a piece's grain where the recipe sets one. A piece with a grain begins at its own place in the image, so boards side by side do not share one picture. `repeat` in the material counts per metre. Nothing else may stand beside `shared`: looks belong to the project's material or an instance of it, and `wear`, `dirt`, `layers` and decals to a material that the recipe makes. An unknown ID fails with the project's list. If the material is missing later, for example after a merge, the build and `model.inspect` report `shared_material_missing` and the game draws those faces plain white. The quick pictures and `model.export` use its colour, roughness and metallic alone, and say so. `look: "game"` draws the real one.

A decal's `image` is a PNG path inside the project, up to 16 MiB. The bytes are kept with the revision, so rebuilding or restoring an old one shows the old picture even when the file changed or is gone. Passing `source` or `path` reads the files again. Without them the stored pictures stay, and a notice names those that differ. The stored copies are files in `assets/data` like other asset sources, and a game never contains them.

## Coats

A part can wear feathers, down, fur, scales, shingles, leaves, straw or pieces of a shape of its own:

```venom
let fur = coat(.Fur, length: 0.02, flow: [toward(BACK)], bare: [patch_inside(eyes)], triangles: 20000)
part("body", skin, coats: [fur])
```

The pieces hang on the finished surface. They follow it from root to tip, point where `flow` says, take their colour from the paint below and go with the bones of the skin they grow on. Feathers, down, fur, leaves and straw are small sheets of 4 to 8 triangles with a cut-out picture that the modeler draws, with single barbs and hairs. Scales and shingles are thin plates with a rim. On a roof shingles and straw lie face by face from the eave up, end at the edges and cover each ridge and hip with a row of its own. All pieces of one kind share one more material, `fur.coat` and so on, with vertex colours.

A coat is only for looking at. Shapes are cut, bevelled and unwrapped without it, and colliders, weight, `touches` and the checks read the body alone. The same recipe always gives the same coat, and a changed colour moves no piece.

A model with a coat gets two cheaper levels unless `finish(levels: levels)` says otherwise. In the first some pieces are gone and the others wider, so that the coat covers as much and keeps its colour. With less than a fifth of its pieces it would look worse than none, so the last level is the painted body alone. `guide "model coats"` has every option.

Pieces that belong to the shape itself find their places with `scatter_on`, over a surface, and `scatter_along`, in rows on edges:

```venom
let moss = scatter_on(boulder, tuft, every: 0.045, facing: UP, angle: 50.0, patches: 0.35, cover: 0.6)
let rivets = scatter_along(plate, "top", rivet, every: 0.06, face: "top", inset: 0.03)
```

Slope, height, noise, nearness to another shape and the names of surfaces say where pieces may lie. All of them are cut, joined, unwrapped, checked and exported like any other shape, up to 10,000 in one call. The same recipe gives the same places, and nothing is left to do in the game. `guide "model scattering"` has every option.

Ivy, creepers and roots grow over a shape by themselves with `vine`:

```venom
let ivy = vine(wall, [[-0.3, 0.0, -0.15]], reach: age, every: 0.28, width: 0.03, on: [patch("front")], leaves: [leaf])
part("ivy", ivy.paint(bark, on: "stem"), touches: ["wall"])
```

Stems follow the cheapest ways along the surface from the roots to ends that lie `every` apart ([Xu and Mould 2015](https://doi.org/10.1111/cgf.12744)). Going up costs least, and a way never leaves the surface, so the plant forks, creeps around windows and holds on around corners. Stems get thinner with what they carry, and leaves sit along them, smaller at the ends. With a parameter as `reach` the plant has an age, and variants are older or younger. The result is a solid like any other, made once in the modeler, so a game does no work for it. `guide "model vines"` has every option.

A tool that puts something else on those ways, such as roots, cables or veins, gets them from `kernel.scatter.vine_stems`: places, the way off the surface and a radius for each stem, and each stem starts on one before it.

Some forms are easier to say with distances than with edges:

```venom
let head = blend([skull, nose, ears], 0.04, radii: [0.04, 0.006, 0.04])
let grip = union([bar, post, ring]).soften(0.004)
let filter = cylinder(0.05, 0.1).lattice(.Gyroid, 0.03, 0.004)
```

`blend` melts shapes into one, with a radius for each, `soften` rounds every edge at once, `inflate` grows or shrinks a shape, `lattice` leaves only curved sheets or bars inside it, and `warp` pushes it softly out of shape. Balls, boxes with or without round edges, cylinders, cones, capsules and rings are measured by formula, so the number of their segments does not show, except for prisms and pyramids with 3 or 4. Everything else is measured from its triangles, with the curves that they stand for. The surface comes from a sparse grid that follows it ([Ju et al. 2002](https://doi.org/10.1145/566654.566586)) and gets even triangles, sharp lines where the shape has them, and the names and materials of what it was made from. Cuts, bevels and unions remain exact and don't go through a grid. `guide "model forms"` has every option.

`carve` cuts a thin line into any surface and `raise` lays one onto it: seams, cracks, panel gaps, veins, weld beads. The mesh is split only beside the line, so a seam of one millimetre is sharp on a body of large triangles and the rest keeps its shape. `pe guide "model lines"` has the details.

## Variants

A recipe says how far each parameter may vary, and `variants` makes that many models from it:

```venom
let tall = param("tall", 0.8, min: 0.4, max: 1.4, vary: 0.3)
let form = param("form", 4.0, min: 0.0, vary: 500.0, step: 1.0).to_u32()
let mossy = param_flag("mossy", true, vary: true)
```

`model.build {id: "boulder", variants: 6}` saves `boulder` and `boulder_v1` to `boulder_v6`, each an ordinary recipe model with its own values, and shows all of them in one picture at the same scale. The values come from the `seed`, spread evenly over their ranges, and the first ones stay the same when more are asked for. The shapes of all are made before any textures, so a value that breaks the model is found early.

The scene gets a prefab for each, with its colliders as one fixed body. `spawnPrefab` in a [placement graph](geometry.md#composable-pcg-graphs-geometrypcg) takes them as `prefabs` and chooses one for each point. Everything happens while authoring: a game holds ordinary models and entities. A later build without `variants` leaves them as they are and says so. Building with fewer leaves the surplus models in the project.

## Morphs

`model.build {id: "arm", morphs: {lean: {bulk: 0.8}, heavy: {bulk: 1.25}}}` gives one model sliders between forms of its recipe. For each name the recipe runs once more with those values, and [`follow`](../packages/kernel/src/morph/follow.blood) finds where every point of the model goes:

- Two solids with the same triangles go from point to point.
- Otherwise both are cut into regions along edges sharper than 50 degrees. Each point walks in eight steps with the surface between the two signed distances, inside its own region. Points on a rim go to the rim between the same two regions.
- On free forms neighbours then even out their moves along the surface, so no triangle shrinks to nothing.

Normals turn as the faces around them do. The result fills the same morph targets as those of `model.mesh`, so levels, export and games need nothing new. `off` and `folded` in the answer measure how well a slider reaches its shape.

### Joint sliders

Bones send every point the straight way between the places that each of them wants it at. Around a bent elbow or knee that pinches the skin like a hose. A joint slider corrects it: one blend shape, found from the same limb sculpted bent at a few angles.

A recipe names the bone, the parameter that bends its shape, and the angles in degrees:

`model.build {id: "leg", morphs: {kneeFlex: {joint: "shin", bend: "bend", angles: [60, 100, 130]}}}`

[`model.morphs`](../plugins/modeler/src/morphs_cmd.blood) does the same for a stored mesh with bones, such as an imported character, from sculpts that are stored models:

```json
{"name":"model.morphs","args":{"base":"r_…","id":"athlete","requestKey":"knee-1","morphs":{
  "kneeFlex":{"joint":"knee","bent":{"60":"leg_60","100":"leg_100","130":"leg_130"}}
}}}
```

It reads the mesh's own skin weights, keeps its other shapes and textures, and makes its levels again with the slider in them. Optional fields are `pivot`, the place about which the joint bends if its node stands elsewhere, `at`, the same place in the sculpts, `mirror` for sculpts of the other side, `straight`, the unbent sculpt if the mesh has another shape than it, and for both commands `axis`, `reach` and `skin`. `pe guide "model joint sliders"` explains them.

[`bend`](../packages/kernel/src/morph/bend.blood) finds the slider:

- A net of rings around the limb, 64 places in each, is laid along its middle line. Each place is posed as the weights of the skin say. A ray from the posed middle line finds the surface of the sculpt, and undoing the pose gives the move that leads there.
- One move serves all angles. It is the best one by weighted least squares, in which each place also leans on its neighbours so that the skin stays smooth. A bend up to 60 degrees counts four times as much as one of 130, since the slider is nearly empty there.
- Skin inside the fold is hidden. The answer says how much and where. It goes along with its neighbours and is held inside every sculpt, so that it does not come out at the side. `out` says how far it still does, in millimetres.
- Right beside the fold a sculpt has less say. It often has a soft web between both halves of the limb, which two halves that lie on each other cannot have.
- The move fades out towards both ends of the reach. Points at one place move alike, so a seam between two parts stays closed.
- [`leans`](../packages/kernel/src/morph/bend_light.blood) finds the normals from the folded surface, and takes them back through the bones.

The model file keeps which joint fills the slider, about which axis, and up to which angle ([`MorphBend`](../packages/world/src/rig_bends.blood)). The engine measures the turn of the joint against its rest about that axis, after clips, IK and everything else that poses the model. With h = cos(angle / 2), the slider is full by (1 − h) / (1.4 · max(0.4, h)), at most 1: 0.11 at 60 degrees, 0.40 at 100 and 0.98 at 130. It stays as it is beyond the widest sculpt. A game that sets the shape itself, in `animation.morphs` or as an expression control, keeps it.

A GLB takes the slider along as an ordinary shape. It has no place for the joint that fills it.

## Inspect

`model.inspect` takes `id` and optionally `revision`. The other arguments decide the answer. `what` names it directly.

| Arguments | Answer |
| --- | --- |
| none | `parts`: name, size, centre, triangles, material, parent, joint and sockets |
| `part` | `part`: volume, area, origin, sockets, recipe lines and findings |
| `what:"surfaces"`, `part` | `surfaces`: the names of surfaces, and of edges with length and angle, to use in `bevel`, `paint` and `at` |
| `part`, `to` | `distance`: the gap and its two nearest points, or how deep they overlap. `pose` moves joints first. |
| `section:{"axis":"x","at":0}` | `section`: a drawn cut, with the area and size of each part in it. With `part`, also that part's outline. |
| `what:"walls"` | `walls`: the thinnest wall of each part. With `part` and `at`, a point in metres, the thickness there. |
| `from` | `compare`: changes since that revision, and both drawn from the same sides |
| `layer:"coat"` | `pictures`: one layer of a material alone. `drum.coat` names one of several, `drum.base` what lies under the layers. |
| `mask:"coat"` | `pictures`: white where that layer lies, or a mask of the shape: `edges`, `corners`, `cavities`, `height` or `slope` |
| `what:"recipe"` | `recipe`: source, parameters and restored parts. With `part`, only the lines that make it. |
| `what:"place"` | `place`: scene edits, bodies and joints |
| `views`, `poses`, `reference` | `pictures` |

A view is a name, or an object with `view` or `azimuth` and `elevation`, and any of `focus`, `pose`, `section`, `wireframe`, `label` and `aspect` or `size`. `{"eye":[0.6,1.1,-1.8],"target":[0,0.4,0],"fov":35,"roll":2}` looks from any place instead: `fov` is degrees from the top of the picture to the bottom, and a positive `roll` turns the picture clockwise. `aspect` is width over height, `size` is `[width, height]` in pixels, and all views of one sheet share it. The quick, the game's and the traced pictures take the same camera. Azimuth turns from the front toward the model's own right. `focus` lists parts and bones, or looks at one place: `{"at":"muzzle","size":0.1}`. `at` is a point or the name of a socket, a part or a surface, `door.grip` finds `grip` on `door` alone, and `size` is how many metres the picture shows across at that place.

The ordinary pictures come from a quick renderer inside the modeler. `look: "game"` on `model.inspect` or `model.build` asks the native player instead, the one that `render.capture` uses. It draws the stored asset of any revision, posed as asked, in the light of a new project on plain grey ground. Metal gets the reflection probe that a first placement brings. Your project is not changed. `game` in the answer names the renderer and the time. If the player has not been built, `./scripts/native.sh` builds it. Until then the answer says so and holds the quick pictures. Sections and wireframes exist only in the quick pictures, and a `focus` on parts hides the others, where the quick picture shows them faintly.

`reference` takes `path`, a PNG, JPEG or WebP in the project, or `artifact`, and the `view` it shows. The object is found by transparency or against an even background. Both outlines are drawn equally tall. `overlap` is their shared area, 1 for the same outline. `widths` and `hints` say where they differ. The sheet shows the reference, the model and both outlines. A photograph has perspective and the straight views do not, so even a perfect model does not score 1 against one. Find the camera first.

`model.camera` finds where a photograph was taken from. It takes `path` or `artifact`, or only `size`, the width and height in pixels, and what is where: `points` with `pixel` and `at`, `circles` with `center`, `axis`, `radius` and points `on` their image, and `lengths` between two points. `at` is `[x, y, z]` in metres, with `null` for a number that is not known, or with `id` the name of a socket, a part or a surface. Six points that do not lie in one plane settle it, or a circle and two points, or fewer with `fov`. The answer has the `camera`, how many pixels each point is `off`, how far the eye and the lens `mayBeOff` if every point is a pixel off, and `settled`. If that is false, `why` says what is missing, and `rival` is another camera that fits as well. The lens is taken to be straight and the photograph not cropped to one side.

`reference: {"path":"assets/photo.png","camera":{…}}` then draws the model through that camera at the photograph's frame, beside the photograph, half and half with it, and as two outlines. With `look: "game"` on `model.inspect` the game's renderer draws it. `overlap`, `outline` and `worst` count only what lies inside the frame, so a photograph of a part of the thing works. They need an even background. Without one the pictures come alone.

## Faults of a whole scene

The checks of a build look at one model. `scene.lint` looks at everything in a scene together, imported models and primitives too, and measures the surfaces that the game draws. `scene.audit` ([scene queries](scene-queries.md)) measures the colliders, so a scene wants both.

| Kind | What it says |
| --- | --- |
| `moving` | Something goes into another thing during a run: how deep, where, from which tick to which |
| `inside` | A body that is not fixed stands in something at rest |
| `floats`, `buried` | A thing hangs just above what is under it and touches nothing, or most of it is under the ground |
| `flicker` | Two surfaces lie in one plane, look the same way and can be seen from the floor |
| `hidden` | A thing lies in another as a whole |
| `dark` | A lamp stands inside something, its light ends within 5 cm, or nothing is near enough to be lit |
| `texture` | A picture without coordinates, or pulled to more than eight times its length over a fifth of the surface |
| `near` | Something passes another thing with a smaller gap than `near` allows |
| `built` | Fixed things that stand in each other. They are counted, and listed when you ask with `kinds`. |
| `collider` | How far a collider stands out of what is drawn, or falls short of it. Only when asked for in `kinds`. |
| `coarse` | A model with less than an eighth of the texels per metre of the solid things beside it. Only when asked for in `kinds`. |

Without a `run` it looks at the scene at rest. With one it looks at `ticks: [from, to, step]` of it. `allow` names pairs that are meant, `pictures: true` draws the worst pairs from outside and cut open, and `limit` says how many findings come back. `save: "monday"` keeps the findings in the project's `.engine` folder, and `against: "monday"` then tells only new and worse ones and counts those that are solved.

`scene.lint` never says that a scene is free of faults. It does not know whether two fixed things are meant to cross, so it only counts them. It measures a character with bones in the pose it was modeled in, leaves out what changes its size during a run, and does not read cutscenes. Three million triangles in distinct shapes and two million pairs of triangles for each two things are the most it looks at. The answer names what was over that, in `left` and `givenUp`.

## Joints and physics

`place` puts a model in the scene:

```json
{"place":{"as":"cupboard_1","at":[1,0,2],"turn":30}}
```

Parts that cannot move against each other become one rigid body. Each body is an entity that draws its own pieces of the same asset, through `Visual.sectionMask`. The base is called `cupboard_1` and stands still unless `fixed` is `false`. The door is `cupboard_1.door`. Its hinge has the same name, with the recipe's axis and limits, in `game.play.physics.joints`. See [Physics](physics.md). A game reads `f.joint("cupboard_1.door").angle`, or `f.joints["cupboard_1.door"].angle` without `play.sdk`, and opens the door by returning `joints:{"cupboard_1.door":{motorSpeed:1.5,maxTorque:20}}`, or `{spring:{stiffness:12,damping:1.6,rest:1.4}}` to bring it to an angle. A blow is a push on the body, `actors:{"cupboard_1.door":{torque:[0,6,0]}}`.

| Recipe | Physics joint |
| --- | --- |
| `hinge` | `hinge` with limits in radians |
| `slider` | `slider` with limits in metres |
| `spin` | `hinge` without limits |
| `ball` | `coneTwist` with `lean` as its swing |
| `screw` | `hinge` and `slider` with a small body between them, linked by a script |

Physics has no screw joint. The answer has a `script` that reads how far the hinge has turned, counts whole turns, and moves the slider by `pitch` for each. It costs one body, one joint and up to one tick of delay per screw. A push along the axis does not turn it, and lifting a load does not slow the turning.

`physics:{…}` on a joint in the recipe adds fields such as `motorSpeed`, `maxTorque` or `spring`.

`"drive": true` puts a model with wheels on the springs, tires, brakes and motor of the `vehicles` plugin, in the `PluginData` of its body. A wheel is a part with `spin` about X, on the body or on a hub with a `hinge` about Y, which then steers. Each steered wheel turns by its distance from the axles that do not steer, so rear wheels turn the other way. The body is dynamic. On a slope it is placed as steep as the ground under its wheels. Its springs are chosen from the weight on each wheel, so that it stands as it was modelled. The wheels have no body of their own: they become children of it, and `game.play.sdk.sceneGraph` is turned on so that a script can move them. Everything else a game needs is set up too: the script `vehicle`, bound to the body through its `Driver` with the numbers of this build, the keys and controller buttons for `brake` and `doors`, and a camera that follows, if the game script has no rules yet. Place the model again after a change. The numbers follow the model, while scripts, keys, the settings in `params.tune` and any value of the plugin that someone changed stay. A script that `model.build` made starts with a line that holds a digest of the rest, which tells whether it was edited. `"drive": false` puts the wheels back on their joints, and names the settings that went with the driving. Doors and lids hold against braking and bends until a script moves them, for example with `joints:{"truck.tailgate":{motorSpeed:1.5,maxTorque:200}}`. `guide "model driving"` has the settings.

A placed model stands on the ground of its own level. Every body is put at the height that keeps the model in one piece, on a slope, beside a [hole](terrain.md) and in the cells of a [streamed world](streaming.md). There, a model with joints or wheels is entered in `levels.shared`, because joints need bodies that never leave. In a level that lists its roots, new bodies of the model join the list of the first one.

A joint that gravity would move out of the modelled pose holds itself with friction, like the arm of a desk lamp or the barrel of a gun. The answer lists it as `holds`, with the torque or force it takes to move it. A level slider rubs with 0.3 of its weight, so that it stays where it is left. A door on upright hinges, a sign that hangs and a lid that rests on its stop stay free. Any `motorSpeed`, `maxTorque`, `maxForce` or `spring` in `physics` replaces this, and `physics:{maxTorque:0}` leaves the joint loose. A heavy part far out on a chain of joints can still creep, because the solver only approximates such a load. Give that joint a `spring` with a `rest`, or raise `game.play.physics.iterations`.

A standing body collides as it looks: with its own mesh up to 4,000 triangles, and above that with a simpler one that stays within 2 cm. Parts with a `collider` use those shapes instead. They may overlap, and openings between them stay open. A moving body uses boxes, cylinders and hulls for each part, or what `collider` asks for. A part whose hull would fill a cab or a room is split into several. Bodies of one placement share a `group`, so they never push each other: the joints hold them, and limits stop them. Physics wants the pieces of one moving body apart and at most 16 of them, so what two pieces share is cut from one, and above 16 the pieces that fill the least space between them become one hull. When that closes open space, or a collider fills the inside of its part, `notices` names the parts, the size and what to change. Weight is volume times a density, taking parts as solid. The density comes from the project's own material if the part wears one, then from the preset, then from a word in the material's name: `material("hull", "steel")` weighs 7800 kg/m³, and so does `darkSteel`. Several materials on one part count by the area they cover. `paint` is only a coat, so the name decides, and what nothing tells about weighs 700 like wood. The answer has the `kilograms` of each body and in `weighs` what they come from, heaviest first. A recipe draws sheet metal as a thick solid, so for something hollow state the weight of the real thing: `part("door", shape, { mass: 32 })`. That is in kilograms at the size it was modelled, it goes before the density, and a scaled placement scales it by volume too. `weighs` then says `stated`. When 300 kg or more of thick metal in a loose body was taken as solid, `notices` asks once whether that is meant. A `Body.mass` set in the scene goes before both and stays when the model is placed again. Joints, springs and brakes are chosen for the weight. The check `tips_over`, which finds a model whose centre of mass is outside its base, weighs the parts the same way, before anything is placed.

A model with bones stands as a character: one `kinematic` body with an upright capsule around its trunk, ready for [`moveAndSlide`](physics.md). The entity is the middle of the capsule, so `Transform` sits half the height above the ground and `Visual.translation` brings the feet back down. Arms stay outside the capsule. It plays `clip`, or the recipe's first clip when none is named. `clip:false` leaves it in the modelled pose. An explicit `fixed` treats it as any other object, for a flag or a rope. A model without bones or joints plays its clips the same way, on a body that stays where it is.

```json
{"place":{"as":"ranger_1","at":[0,0,3],"clip":"wave"}}
```

A new project looks at its middle from far away. As long as nobody has touched that camera, the answer has the edit that turns it to the placed model.

Metal shows what is around it. The first model with metal placed in an empty scene brings a reflection probe under its own name, listed as `changes.reflectionProbe`. Reverting the build takes it away again. In a scene that has other things but no probe or sky image, a notice gives the edit to send. See [box-projected reflections](environment.md#box-projected-local-reflections).

Placing under the same name again changes what the recipe changed and keeps what was set in the scene: the position, a door that was left open, whether it is fixed or loose, a clip or none, any field of a body, a picture or a joint, and every other component. The engine makes the model of the last placement again from the history and compares. A value that is no longer what that recipe gave is somebody's, and stays. When the recipe has a new value for it too, `notices` name both. A joint that was taken out stays out. A body that was taken out comes back, and a notice says so. A new `at` is a place in the world, also for a model that hangs on something. A name that belongs to something else is refused as `name_taken`, with a free one. A rebuild that changes a placed model says when its colliders are out of date.

A scene tells 32 pieces of one asset apart, where a piece is one part in one material. A jointed model with more is stored with its fixed parts joined, one mesh for each body and material. Its recipe, part table and pictures keep every part. A clip that moves fixed parts prevents this, and then `place` names the clip and the part.

## Levels of detail

Every model asset has a finest mesh, which loads near the camera, and a coarse one, which is always in memory. Levels put cheaper versions of your choice in place of the coarse one and between the two. Built and imported models get them from the same code, so they behave the same:

```venom
finish(levels: [far(6000), far(800, error: mm(8.0))])
```

```json
{"name":"model.levels","args":{"id":"rock","levels":[4000,{"triangles":500,"error":0.02}],"hull":"convex","requestKey":"rock-levels"}}
```

A model that asks for no levels gets them anyway, unless it has 300 triangles or fewer: one up to 8,000 triangles and two above. Each stops at an allowed error, so loose planks and boxes stay whole and only shells too small to see go. A model with a coat gets its own kind, the last of them bare. A draft of more than 30,000 triangles without a coat waits with them for the full build and says so.

A level ends at its number of triangles or at its allowed error in metres, whichever comes first, and each is made from the one before. The error is measured on both surfaces after the level is made, and the level is made again if it is off by more. A step that makes a colour disappear from its place costs as much as the spot is wide. The answer and `settings.levels.rows` of the asset have `triangles`, `vertices`, `bytes`, `error` and `goodTo` for each level.

`goodTo` is a size in pixels, from corner to corner of the bounds, up to which the level passes these limits: 99 of 100 visible places are off by at most one pixel, none by more than three, the outline by at most two, the texture slides by at most two, 99 of 100 places in the views show the same material at most one pixel away, no gap that one can look through is wider than two, and no bar wider than one is gone. A gap is a place where the finest mesh has a surface and the level shows nothing, or something at least twice as far behind as the place is wide. The player changes to the level below that size, with the same hysteresis as between the two meshes that every model has. It changes per model, not per part. A model that asks for [clusters](clustered-geometry.md) uses those instead.

Edges go in the order of what they cost over the whole model, so a budget is spent where it shows. The cost has the distance to the original surface, the texture coordinates, normals, colours and skin weights after [Hoppe 1999](https://doi.org/10.1109/VISUAL.1999.809869), and the largest distance of any original point, so that thin parts stay. Seams and material borders share their points, so no crack can open. Closed surfaces stay closed. Every material of every part keeps at least one shell, which limits how cheap a model with many small parts can be, and a notice says when that happened.

Taking edges away and judging the result read only shapes, texture coordinates, vertex colours and which face wears which material. What they gave is kept in `.engine/models` of the project, up to 384 MiB, under a digest of all that, so a build that changes a colour finds its levels there, also from another command. The layout of the textures, the light that reaches each place and the masks of layers are kept there in the same way, so only the painting is done again. Of the light it keeps what the rays found, and works out the rest again in a moment. What another version of the engine wrote goes first when the folder is full, then what was not used for longest. You can delete the folder at any time. `ms.levels` in the answer is the time for levels, and `ms.reused` ends with `levels` when they were kept.

Blend shapes stay with the vertices of the finest mesh. The middle levels of parts that have them use only those vertices. Importing a model again starts without levels.

`model.compare` measures any two models, revisions, levels or meshes from lists of numbers against each other, with distances both ways on samples spread by area. It shows both from the same places with a map of the distance, from the quick renderer, the game's own or the path tracer. `model.mesh` makes an asset from such lists. `guide "model levels"` has examples of all of them. For the measured choice of a startup mesh for a rigid model within a byte budget, see [startup mesh advice](model-lod-advice.md).

### Triangles that nobody sees

Two blocks that touch keep the faces between them, and a slate keeps its underside. Nobody ever sees these, but every level stores them, and they hold the blocks in place, so a coarser level needs more triangles than what shows. `model.unseen` leaves them out of a stored model and makes its levels again:

```json
{"name":"model.unseen","args":{"id":"castle-wall","requestKey":"castle-wall-unseen"}}
```

Lines go out from each triangle. It is seen when one of them gets away from the model, or to one of the boxes in `eyes`. Only the side of a triangle that is drawn stops a line. Materials with two sides, holes, glass, leaves, hair or a moving surface count as such. 24 lines go out at first. A triangle that is seen shows its neighbours the way, so what lies behind a narrow gap is found, and one that is still dark sends 256. A gap so narrow that none of them passes counts as closed, so look at the model afterwards where it has slits. The answer has `hidden` and the count for each piece. Nothing goes without being named there.

It is asked for, never done by itself. A wall that the game cuts or breaks needs its inner faces, and so does a model whose parts are moved or that the camera enters. Models with bones or clips are refused, and so are those from a recipe, whose next build would bring every triangle back.

| Model | Triangles | Hidden |
| --- | ---: | ---: |
| Wall of rough ashlar, each stone a closed block | 961,055 | 49% |
| Short wall of the same stones | 71,040 | 35% |
| Tower roof with lead and ribs | 1,415,046 | 25% |
| Slates on boards | 164,944 | 11% |
| Graves that stand free | 774,054 | 0% |

The first of them took 80 to 140 seconds on a busy Mac.

### Maps of a level's own

`{ triangles: 1500, maps: true }` bakes the finest level into textures for that level alone. The level is made without regard to texture seams and vertex colours, since its maps hold them, and is laid out anew. Of several thin layers within one pixel, at the size that the level is good to, the outermost shows. The size of the image follows from `goodTo`, with about two texels for each pixel, and 512, 1024 or 2048 in place of `true` sets it. One image serves all opaque materials. Glass, cutouts, hair, eyes, plants in the wind, second layers, wrinkles and materials of the project keep the shared textures, and so do middle levels of parts with blend shapes. The limits on sliding textures and lost colours do not apply to such a level, so `goodTo` rises where those were the limit. Instead, a hole that shows what nobody could see in the finest mesh, such as the dark space under a lost tile, counts as a gap there.

In the asset, each piece has `level_materials` beside `material`: one entry for each level after the finest, empty for those that wear the shared material. The player, the bundle and the path tracer read them. `model.export` leaves them out and says so.

### A closed shell for a far level

A roof of single tiles or a wall of loose stones cannot lose many triangles as it is: whole tiles go, and one looks through the gap. Seen from far away only the outer surface counts. So a level can be a shell: one closed surface around the model, which is reduced, laid out anew and painted with the rays of a level's own maps.

```venom
finish(levels: [far(8000), far(2000, maps: 512), far(600, shell: true)])
```

With `maps`, and for a level without them that would be torn or hardly ever show, both ways are made with the same number of triangles and measured alike. The one with the higher `goodTo` stays. `way` says which it was, `shell` or `reduced`, and `otherGoodTo` how far the other one was good. `shell: true` or `shell: false` decides by hand.

- The surface comes from distances on a sparse grid. The model is grown by one cell and shrunk again ([Nooruddin and Turk 2003](https://doi.org/10.1109/TVCG.2003.1196006)), which closes slits up to about three cells and keeps flat walls and corners where they were. All that lies inside is gone. The grid is as fine as a few hundred thousand triangles allow, about 1/250 of the size of the model.
- What is thinner than the grid, such as a sheet, a rail or a blade, gets a thin closed skin of its own instead of falling through. `lost` gives the width in metres of the widest bar that a level has no longer.
- No step may make two triangles run through each other. A closed surface without such places never shows its inner side, from anywhere.
- Parts on a joint, those that a clip moves and those on a skeleton each have a shell for themselves, so a door still opens. On a skeleton the weights come from the nearest place of the model. What hangs on a bone without weights follows that bone.
- Glass with something behind most of it becomes part of the surface, and what is behind it is painted on. Glass that stands free, cutouts, hair, eyes, plants in the wind and materials of the project keep a small mesh of their own, named in `keeps`.
- An imported model says only by its clips and skeleton what moves. Give `shell: false` if a scene hides or moves its parts one by one.

Shapes decide the shell, so a build that only changes colours takes it from `.engine/models` and bakes the maps again.

## Baking

```json
{"name":"model.bake","args":{"id":"rock_game","high":"rock","low":{"id":"rock","level":2},"size":512,"requestKey":"rock-bake"}}
```

`model.bake` makes a cheap model look like one or more detailed ones. Recipe models, imported ones, single levels and meshes in lists can stand on either side. The answer is a new model with an ordinary material. It has the parts, rig and clips of the cheap one and needs neither the plugin nor the detailed models afterwards. `settings.bake` of the asset says what it was made from, and author, license and the right to distribute come from both sides.

Rays run against the smooth normal of the cheap surface, whatever its hard edges, so no gap opens between two faces. Flat parts that lie under a flat cheap face are looked at straight, so lettering on a plate stays in place. Rays start `extrude` metres outside and look `reach` metres inside. Without these, each place gets half again the largest gap to the detailed surface near it. The normal map is written in the frame that the player's shader makes for the same vertices, with their normals and tangents rounded as they are stored. The space between charts is filled from smaller copies of the image, so no mip mixes in a foreign colour before two charts share a texel. The same input gives the same bytes on any number of cores.

| Argument | Meaning |
| --- | --- |
| `maps` | Which maps to take. `normal`, `albedo`, `roughness`, `metallic`, `emission` and `occlusion` by default, and only `normal` from a mesh in lists without colours. What is left out stays as the cheap model has it. `ao` adds the shade of the detailed shape. |
| `files` | More maps as PNG files: `objectNormal`, `bentNormal`, `curvature`, `cavity`, `thickness`, `height`, `position`. Those with a unit have 16 bits and a `range`. |
| `to` | `vertices` puts `albedo` and `ao` into the corners of the mesh, chosen by least squares over the whole surface after [Kavan, Bargteil and Sloan 2011](https://doi.org/10.1111/j.1467-8659.2011.01991.x). |
| `uv` | `new` or `keep`. By default the layout of the cheap model stays if it fits on an image without overlap. |
| `slots` | The materials of the cheap model to bake. |

`rays` has the shares of rays that met nothing (`missed`) or only an inner side (`back`), of detailed surface that no ray can reach (`beyond`), and of texels whose normal leans too far for a normal map (`steep`). `advice` turns them into changes, and `worst` and the pictures show the places. A vertex has one tangent, so where two halves of a layout are mirrored and share the vertices between them, light bends the wrong way along that line. `uv: "new"` avoids it.

## Export

```json
{"name":"model.export","args":{"id":"lamp","path":"dist/models/lamp.glb","requestKey":"lamp-glb"}}
```

This writes one GLB for other programs, at the textures the model was built with. Parts are named nodes with their pivots, sockets are empty nodes beneath their part, a joint is in the `extras.joint` of its part (axis in the part's space, limits in radians or metres), and a figure has its skeleton and clips. The same revision always gives the same bytes. An existing file is only written over with `replace: true`.

The levels that a recipe states are in the file as `MSFT_lod`. Programs that do not know that extension show the full model. The nodes of the levels, such as `door.lod1`, stand outside the scene, and a part that others hang on carries its mesh on a node `door.mesh` of its own, so that a change of level leaves its children alone. `levels: false` leaves them out, and `level: 1` writes that level alone, with all parts, joints and clips.

Every file is checked against the glTF 2.0 rules, under the codes of the Khronos validator, and is not written if it breaks one. `issues` lists the rest, such as unused objects. The check covers what the engine writes and is no replacement for the Khronos validator. Normal maps come without tangents. Programs then work them out themselves, as the specification says.

## Live games

A rebuild under the same ID is an ordinary change to a model asset. Build the game again and send the two build IDs to `models.preflight` and `models.swap`. Reshaping parts and changing materials works in a running game. Adding or removing parts, moving a joint's pivot or changing colliders changes the rig or the simulation, and `models.preflight` says so.
