# Making models from recipes

An agent, or a person, can make a 3D model by describing it. A recipe is a short JavaScript program that names parts, joints and materials. `model.build` runs it, measures the result, draws it and stores it as an ordinary model asset. `model.inspect` looks at what was built. There is no visual editor and no outside program.

Both commands are in the `model` toolset. MCP clients load it with `toolset.load` and `{"domain":"model"}`, or call either command through the generic `call` tool. The commands for imported files are in [`models`](models.md), which also works on built models.

The commands are a compiled plugin, [`plugins/modeler`](../plugins/modeler), and the standard `pe` includes it. Its [`src/kernel`](../plugins/modeler/src/kernel) holds the recipe language and everything that turns a recipe into a mesh, and knows nothing of the engine: the engine and the commands come with the feature `author`, and without it the kernel compiles and is tested alone. A finished model is an ordinary asset, so a build without the plugin still opens, plays and exports a project with built models. It cannot build models, or join two edits of one model by part.

```js
const oak = material("oak", "wood")
const body = part("body", box(0.6, 0.8, 0.4).on([0, 0, 0])
  .cut(box(0.56, 0.76, 0.4).at([0, 0.4, -0.02]), "inside"), { material: oak })
const door = part("door", box(0.594, 0.794, 0.02).at([0, 0.4, -0.212]), {
  parent: body, material: oak,
  joint: hinge({ axis: "y", at: [-0.3, 0.4, -0.202], limits: [0, 110] }) })
part("knob", sphere(0.015).at([0.25, 0.4, -0.236]), { parent: door, material: material("brass") })
```

```sh
pe --session "$SID" model.build --base "$REV" --id cupboard --path recipes/cupboard.js --key cupboard-1
```

Read `pe guide model` for the way to work and `pe guide "model api"` for every function. Smaller topics are `model shapes`, `model edges`, `model placing`, `model joints`, `model materials`, `model shading`, `model coats`, `model checks`, `model lint`, `model levels`, `model baking` and `model workflow`. `model weapons`, `model vehicles`, `model furniture`, `model buildings`, `model characters` and `model creatures` give sizes and methods for one type of thing. `model examples` lists the finished recipes in [`plugins/modeler/recipes`](../plugins/modeler/recipes), and `model example rifle` reads one. The function list has one source, [`plugins/modeler/recipes/API.md`](../plugins/modeler/recipes/API.md), which also belongs to the recipe language.

## Build

`model.build` needs `base`, `id` and a `requestKey`, or `dryRun`.

| Argument | Meaning |
| --- | --- |
| `source`, `path` | The recipe, or a file inside the project that holds it. Leave out both to rebuild the stored recipe. |
| `params` | Values for the recipe's `params()`. Without a new recipe they are added to the stored ones, and `null` returns one to its default. |
| `only` | Draw a few parts and save nothing. |
| `views`, `poses` | Which pictures to draw. By default the model is drawn from four sides. One with joints is also drawn from behind and with its joints open. `views:[]` draws none. |
| `reference` | Compare the model with a picture, through the camera of a photograph if there is one. |
| `restore` | Bring one part back from an earlier revision. |
| `place` | Put the model in the scene with working physics. |
| `quality` | `draft`, `standard`, `high` or `ultra`. Limits textures to 512, 1024, 2048 or 4096 pixels and sets how much detail the distant version keeps. |
| `strict` | Refuse to save a model that has a problem. |
| `author`, `license`, `distribute` | The asset's rights. A new model belongs to the session's actor and may be distributed. A rebuild keeps what was set. |

The answer holds the revision, digest, size, triangle count, findings, what changed by part, times in milliseconds and the pictures. MCP attaches the pictures as images, like `render.capture`. On the command line `previews` lists PNG files.

A recipe that fails returns `code`, `message`, a `fix`, and the `part` and `line` where it went wrong. Nothing is saved. Findings from the checks do not stop a build.

A running engine, such as `pe mcp` or `pe daemon`, keeps shapes in memory for the session, so a change to one part rebuilds that part. Single command line calls start fresh each time, except for colliders: those are stored with the model and fitted again only for a part whose shape changed. `ms.reused` says how many shapes and colliders were not worked out again.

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

A recipe can use pieces that others made. This gives the cupboard above a handle instead of its knob:

```js
const stock = use("stock@1")
part("handle", stock.handle({ width: 0.16 }).turn("z", 90).against(door, "front").move([0.2, 0, 0]), { parent: door })
```

`stock` comes with the engine and has 24 entries. `model.parts` searches the libraries a project can use and draws their entries. With `entry` it shows one in full: parameters with ranges, pieces that move, pictures and the line that uses it. An unknown library, version, entry or parameter, or a value outside its range, fails with the nearest right one.

A library is one recipe file with a `library(id, { version, license, about })` line and an `entry(name, { about, tags, params }, make)` for each piece. It is confined like a recipe: no files, network, clock, unseeded randomness or regular expressions. `kit.apply {path: "parts/fence.psy"}` wraps the file as a [kit](kits.md) and installs it after building every entry, so it is versioned, pinned in `game.lock`, bundled and carried between projects like any other kit. A project's own parts are simply a kit of its own. Libraries may use other libraries.

A model stores the version, licence and digest of each library it used, with the code of the entries it called. An old revision therefore builds the same model after the library is upgraded or removed. A plain rebuild stays on the stored version and mentions a newer one in `notices`. `update: true`, or a list of names, moves to the newest.

## Textures

Materials become one shared set of textures for the whole model: colour, normal, roughness and metal, and light where something glows. The size follows from the model: enough to look sharp when it fills a view 700 pixels wide, or 1,400 pixels for `ultra`. It is worked out from the area to cover and the finest decal, never from an earlier build, so the same recipe always gives the same size. `changes.texture` says when an edit moved it. `quality` caps it. `finish({ atlas })` in the recipe asks for a size instead. The answer gives the size as `texture`, and why. `finish({ bake: false })` leaves plain colours. The pictures from `model.build` show the same textures that are saved.

On a large model, such as a house, the shared set would be coarse up close. Its large plain faces of brick, wood, plaster, concrete, stone, fabric and the like then repeat an image of their own at full sharpness, in register with their neighbours. Dirt and shade there come from vertex colours, and edges do not wear. Small pieces, signs and bodies with bones stay in the shared set. `finish({ repeat: false })` keeps everything in it.

Every pattern has a real size, which `guide "model materials"` lists in millimetres. When the textures have no room for one, `texture` in the answer says how much larger it is drawn, or that it hardly shows and which `scale` would.

A material can carry up to six layers, such as paint over primer over steel. Each uses a preset or a colour and lies where masks of the finished shape let it: near outer edges or inner corners, in cavities, by height, by slope, or near a named part. The masks are measured on the model, so a changed shape wears in the right places without new numbers. A model uses at most eight different ones. Everything is painted into the shared textures, so layers cost nothing to draw, and materials with layers do not repeat an image of their own on a large model. `finish({ masks: true })` also exports the masks as one linear RGBA texture: edges in red, corners and cavities in green, height from the bottom to the top in blue, and up in alpha. The GLB names it in the material's `extras.modeler.masks`. It is off by default, because it costs a texture.

`anisotropy` stretches highlights as on brushed metal. The recipe's `rotation` counts from the grain of each piece, or from its longest side. The model keeps the direction in one image for all its materials, so it does not turn where the texture is cut, and dirt and paint over the metal are not brushed. The engine puts it in the relief map that the baked shade already uses.

A recipe can also name one of the project's own materials: `material("hull", { shared: "painted_steel" })`, with the ID of a [Material or MaterialInstance](custom-materials.md). The build binds that slot through the importer's `settings.materials.hull.material`, so the engine draws the material as it is now, and a change to it needs no new build. The modeler paints nothing for those faces. It lays them out in real size, where one unit is one metre, upright on walls and along a piece's grain where the recipe sets one, and `repeat` in the material counts per metre. Nothing else may stand beside `shared`: looks belong to the project's material or an instance of it, and `wear`, `dirt`, `layers` and decals to a material that the recipe makes. An unknown ID fails with the project's list. If the material is missing later, for example after a merge, the build and `model.inspect` report `shared_material_missing` and the game draws those faces plain white. The quick pictures and `model.export` use its colour, roughness and metallic alone, and say so. `look: "game"` draws the real one.

A decal's `image` is a PNG path inside the project, up to 16 MiB. The bytes are kept with the revision, so rebuilding or restoring an old one shows the old picture even when the file changed or is gone. Passing `source` or `path` reads the files again. Without them the stored pictures stay, and a notice names those that differ. The stored copies are files in `assets/data` like other asset sources, and a game never contains them.

## Coats

A part can wear feathers, down, fur, scales, shingles, leaves, straw or pieces of a shape of its own:

```js
part("body", skin, { coat: { kind: "fur", length: 0.02, flow: "back", bare: eyes, triangles: 20000 } })
```

The pieces hang on the finished surface. They follow it from root to tip, point where `flow` says, take their colour from the paint below and go with the bones of the skin they grow on. Feathers, down, fur, leaves and straw are small sheets of 4 to 8 triangles with a cut-out picture that the modeler draws, with single barbs and hairs. Scales and shingles are thin plates with a rim. On a roof shingles and straw lie face by face from the eave up, end at the edges and cover each ridge and hip with a row of its own. All pieces of one kind share one more material, `fur.coat` and so on, with vertex colours.

A coat is only for looking at. Shapes are cut, bevelled and unwrapped without it, and colliders, weight, `touches` and the checks read the body alone. The same recipe always gives the same coat, and a changed colour moves no piece.

A model with a coat gets two cheaper levels unless `finish({ levels })` says otherwise. In the first some pieces are gone and the others wider, so that the coat covers as much and keeps its colour. With less than a fifth of its pieces it would look worse than none, so the last level is the painted body alone. `guide "model coats"` has every option.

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

The ground of a scene grows its own grass, which would stand in the rooms of a house. A fixed model with a floor of 1 m² or more, no higher than 35 cm above the ground, gets a [`Clearing`](materials.md#clearings) of up to 32 rectangles in the shape of that floor. It moves with the entity, and placing again keeps one that you wrote or took away.

### Joints that move together

A lever and the board it lifts, two leaves of a door, gears, a scissor lift, steering rods and folding legs have one value between them. The joint that others go by is an ordinary one. Each of the others says which it `follows`, and by how much:

```js
const frame = part("frame", box(2.2, 0.1, 0.1).at([0, 2.25, 0]))
const leaf = box(0.99, 2.15, 0.04)
const left = part("left", leaf.at([-0.5, 1.125, 0]), { parent: frame, joint: hinge({ axis: "y", at: [-0.98, 1.1, -0.02], limits: [0, 100] }) })
part("right", leaf.at([0.5, 1.125, 0]), { parent: frame, joint: hinge({ axis: "y", at: [0.98, 1.1, -0.02], follows: { joint: left, times: -1 } }) })
```

| `follows` | Where the joint is |
| --- | --- |
| `left` or `{joint:left}` | at the same value |
| `{joint:left, times:-1}` | that many of its own degrees or metres for each of the other's |
| `{joint:cam, values:[[0,0],[180,0.04],[360,0]]}` | on straight lines through pairs of the other's value and its own |
| `{joint:lever, keeps:"link"}` | where the part `link` with a `reach` keeps the length it has at rest |

The last is a linkage in the sense of mechanics: with a hinge on both sides a four-bar linkage, with a slider a crank and piston. While the recipe is built, the loop is solved in steps of half a degree or a 400th of the way, from rest outward, so it stays on the branch in which it was modelled. The result is stored as a smooth curve of up to 96 points, which the length of the link tests to 0.05 mm. A leader that goes further than the link allows is an error with the value where it ends (`follow_reach`), and so is a loop that is in line at rest and could go either way (`follow_either`).

The limits of a joint that follows come from the one that leads. The checks move the whole linkage as one, and so do the pictures, `pose`, clips and exports. An exported file has no such links: the motion is sampled into the clips, and `extras.joint.follows` of the node says how the joints belong together.

In a scene each part keeps its body and its joint, and the script `linkage` on the model's root drives the motors of the joints that follow. It aims for where they should be at the end of the tick, and corrects what is left. It runs only while one of those bodies moves. The motors are strong enough for 50 times the weight they carry. **It works one way**: what follows never pushes back. A blow against the right leaf does not move the left one, and a load on a deck does not weigh on the arm that leads.

### Parts that reach between two others

A ram, a gas strut, a steering rod or a lift chain hangs between two parts that move on their own joints. Such a part has `reach` instead of a joint: the place where it begins and the place that it faces.

```js
const post = part("post", box(0.2, 1, 0.2).on([0, 0, 0]).mark("pin", [0, 0.3, -0.1], "front"))
const arm = part("arm", box(0.12, 0.12, 1.2).at([0, 0.9, -0.7]).mark("pin", [0, 0.84, -0.8], "bottom"), {
  parent: post, joint: hinge({ axis: "x", at: [0, 0.9, -0.1], limits: [-10, 35] }), touches: ["post"],
})
const half = (r) => cylinder(r, 0.6).at([0, 0.33, 0]).add(cylinder(0.04, 0.06, { axis: "x" }))
part("barrel", half(0.035), { reach: { from: post.at("pin"), to: arm.at("pin") } })
part("rod", half(0.02), { reach: { from: arm.at("pin"), to: post.at("pin") } })
```

The shape is modelled upright from the origin. It turns the shortest way from how it rests, so it never rolls about its own length by more than that takes. With `stretch: true`, or the length after which its pattern repeats, it also covers a way that gets longer: as a row of up to 24 equal pieces that slide over each other in whole steps of the pattern. No piece is ever scaled, so chain links and textures keep their size.

One piece of code says where such a part is, for the checks, the quick pictures, the game's look, `model.compare`, the clips and the placement. The checks go through every joint between the two places and tell where the halves of a ram come apart (`reach_apart`) or stick out behind (`reach_too_long`), and at which joint value. They also find what a ram runs into on its way.

In a scene a part that reaches is an entity without a body, a child of the body it begins on. One behavior on the model's root, the script `reach`, moves all of them after the joints. It takes the speed of the two bodies into account, because scripts run before physics. It [watches](sdk.md#execution-contract) those bodies, so it runs only in ticks in which one of them moves. At rest only the entities remain: 150 diggers with six ram halves each took 3.7 ms a tick together, and 2.0 ms without the rams, on a busy laptop with 12 cores. In a game with the limits for the web each part that reaches counts as one of the 512 actors. It counts towards the weight of the body it begins on. The levels for far away treat it as a moving part of its own.

A GLB file has no such links. An export has the motion sampled into the clips, to within 0.1 mm. Without a clip, or when another program turns the joints itself, these parts stay as they were modelled.

What does not work:

- A slack hose or cable. It would have to bend, and these pieces are stiff. [Spline models](https://people.eecs.berkeley.edu/~barsky/Papers/Theetten_2008_Computer-Aided-Design.pdf) and rods made of short segments do it with a solver and a skin for each hose, which is more than a placed model at rest should cost. A hose that runs over a wheel works, as two parts with `stretch`.
- A joint on such a part, bones at one of its ends, and forces: a ram follows the arm and does not push it.
- With a repeating pattern the far end runs past its place by up to one repeat.

### Models with bones, and the scene around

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

```js
finish({ levels: [6000, { triangles: 800, error: mm(8) }] })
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

### Maps of a level's own

`{ triangles: 1500, maps: true }` bakes the finest level into textures for that level alone. The level is made without regard to texture seams and vertex colours, since its maps hold them, and is laid out anew. Of several thin layers within one pixel, at the size that the level is good to, the outermost shows. The size of the image follows from `goodTo`, with about two texels for each pixel, and 512, 1024 or 2048 in place of `true` sets it. One image serves all opaque materials. Glass, cutouts, hair, eyes, plants in the wind, second layers, wrinkles and materials of the project keep the shared textures, and so do middle levels of parts with blend shapes. The limits on sliding textures and lost colours do not apply to such a level, so `goodTo` rises where those were the limit. Instead, a hole that shows what nobody could see in the finest mesh, such as the dark space under a lost tile, counts as a gap there.

In the asset, each piece has `level_materials` beside `material`: one entry for each level after the finest, empty for those that wear the shared material. The player, the bundle and the path tracer read them. `model.export` leaves them out and says so.

### A closed shell for a far level

A roof of single tiles or a wall of loose stones cannot lose many triangles as it is: whole tiles go, and one looks through the gap. Seen from far away only the outer surface counts. So a level can be a shell: one closed surface around the model, which is reduced, laid out anew and painted with the rays of a level's own maps.

```js
finish({ levels: [8000, { triangles: 2000, maps: true }, { triangles: 600, shell: true }] })
```

With `maps`, and for a level without them that would be torn or hardly ever show, both ways are made with the same number of triangles and measured alike. The one with the higher `goodTo` stays. `way` says which it was, `shell` or `reduced`, and `otherGoodTo` how far the other one was good. `shell: true` or `shell: false` decides by hand.

- The surface comes from distances on a sparse grid. The model is grown by one cell and shrunk again ([Nooruddin and Turk 2003](https://doi.org/10.1109/TVCG.2003.1196006)), which closes slits up to about three cells and keeps flat walls and corners where they were. All that lies inside is gone. The grid is as fine as a few hundred thousand triangles allow, about 1/250 of the size of the model.
- What is thinner than the grid, such as a sheet, a rail or a blade, gets a thin closed skin of its own instead of falling through. `lost` gives the width in metres of the widest bar that a level has no longer.
- No step may make two triangles run through each other. A closed surface without such places never shows its inner side, from anywhere.
- Parts on a joint, those that a clip moves and those on a skeleton each have a shell for themselves, so a door still opens. On a skeleton the weights come from the nearest place of the model. What hangs on a bone without weights follows that bone.
- Glass with something behind most of it becomes part of the surface, and what is behind it is painted on. Glass that stands free, cutouts, hair, eyes, plants in the wind and materials of the project keep a small mesh of their own, named in `keeps`.
- An imported model says only by its clips and skeleton what moves. Give `shell: false` if a scene hides or moves its parts one by one.

A shell takes about 6 to 11 seconds in a release build on a busy 12-core machine, for models from a shed to a cottage. Shapes decide it, so a build that only changes colours takes it from `.engine/models` and bakes the maps again, which takes about 3 seconds a level. `shell: true` saves the time of trying the other way.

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

This writes one GLB for other programs, at the textures the model was built with. Parts are named nodes with their pivots, sockets are empty nodes beneath their part, and a figure has its skeleton and clips. The `extras` of a part hold its `joint` (axis in the part's space, limits in radians or metres), its `mass` in kilograms and its `centerOfMass`. The same revision always gives the same bytes. An existing file is only written over with `replace: true`.

The levels that a recipe states are in the file as `MSFT_lod`. Programs that do not know that extension show the full model. The nodes of the levels, such as `door.lod1`, stand outside the scene, and a part that others hang on carries its mesh on a node `door.mesh` of its own, so that a change of level leaves its children alone. `levels: false` leaves them out, and `level: 1` writes that level alone, with all parts, joints and clips.

A model that was not built from a recipe is written from its asset, as the game has it: nodes, skins, blend shapes, clips and one level, the finest unless `level` names another. `notices` lists what a GLB cannot say, such as wind, wrinkle maps or a material of the project. `rights` repeats the licence and author given when it was imported, and whether it may be distributed.

Every file is checked against the glTF 2.0 rules, under the codes of the Khronos validator, and is not written if it breaks one. `issues` lists the rest, such as unused objects. The check covers what the engine writes and is no replacement for the Khronos validator.

Surfaces with a map of normals, or with a brushed look, have tangents in the file. The specification lets each program work them out itself, and then a baked map bends light a little differently in each. `tangents: true` adds them to every surface with texture coordinates, and `tangents: false` leaves them all out.

### Budgets

```json
{"name":"model.export","args":{"id":"lamp","path":"dist/models/lamp-web.glb","budget":{"triangles":20000,"bytes":4000000,"maxTexture":512},"compress":true,"requestKey":"lamp-web"}}
```

There is no limit unless the call sets one. `triangles`, `vertices`, `bytes`, `materials` and `bones` are the most that the file may hold. A file that holds more is not written, and the error `over_budget` says by how much (`over`), what costs most (`costs`: parts, images, levels) and what to try first (`fix`). `maxTexture` is the longest side of an image. Larger ones are halved until they fit, colours as light and normals as directions, and `smaller` lists them. Only the file changes. The asset keeps its images.

### Contents

`contents` in the answer is read back from the finished file:

| Field | Meaning |
| --- | --- |
| `triangles`, `vertices`, `materials`, `bones`, `min`, `max` | What the scene shows at rest, each time that it shows it. `stored` counts every mesh once, levels too. |
| `bytes` | `geometry`, `levels`, `textures`, `animation`, `other` and `all`. `images` has the twelve largest with their size and what they are for. |
| `mesh` | `flat` triangles without area, `open` edges with one face, `crowded` edges with more than two, `doubled` triangles that lie on one that faces the same way, within 0.02 mm. `worst` names a part for each. |
| `uv` | Triangles `outside` the image where it does not repeat on purpose, and the `shared` part of the used image that several faces show, for materials with painted shadows. |
| `texels` | Texels for a metre of surface at a twentieth, the middle and nineteen twentieths of the area, and the `coarsest` material. |

None of these breaks a rule. An open edge is a fault in a cupboard and right in a flag.

### Smaller files

`compress: true` packs meshes and clips as `EXT_meshopt_compression` and stores directions as whole numbers, as `KHR_mesh_quantization` allows. Both are required to open the file, so it is off by default. PNG images are written again with more effort and keep every texel. Measured on three recipes:

| Model | Plain | `compress` | Meshes alone | `compress` and `maxTexture: 512` |
| --- | --- | --- | --- | --- |
| cottage, 82,902 triangles | 23.3 MB | 14.6 MB | 5.7 to 1.4 MB | 5.8 MB |
| guard, 77,364 triangles | 6.0 MB | 3.0 MB | 3.7 to 0.8 MB | 1.6 MB |
| digger, 7,616 triangles | 2.8 MB | 2.2 MB | 0.39 to 0.09 MB | 0.9 MB |

Points move by 0.05 mm at most, or by a 16,000th of the mesh if that is less. The packer measures it, and `compressed.moved` has the result in metres. Texture coordinates keep a sixteenth of a texel at 4096, and the times of clips are exact. The importer reads such files.

## Live games

A rebuild under the same ID is an ordinary change to a model asset. Build the game again and send the two build IDs to `models.preflight` and `models.swap`. Reshaping parts and changing materials works in a running game. Adding or removing parts, moving a joint's pivot or changing colliders changes the rig or the simulation, and `models.preflight` says so.
