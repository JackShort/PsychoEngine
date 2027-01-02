# PsychoEngine Modeler

Make a model with `model.build`, then check its shape, dimensions and materials with `model.inspect`. For geometry computed by a script or fitted cloth with `anchoredCloth`, use `model.mesh` (see `pe guide "model levels"`). For existing asset files, read `pe guide models`.

`model.build` turns a recipe, a Venom program with a `pub fn model() needs { Recipe }` entry point, into a model asset. It returns pictures, checks and what changed. `model.inspect` measures and compares. Read `guide "model api"` once before the first recipe: it lists every function. `model driving` is about cars in a game. Smaller topics: `model shapes`, `model edges`, `model placing`, `model joints`, `model reach` for rams, struts, chains and hoses between two moving parts, `model materials`, `model shading` for skin, hair, eyes and cloth, `model coats` for feathers, fur, scales, shingles, leaves and straw, `model scattering` for rivets, pebbles, moss and other pieces that find their own places, `model vines` for ivy, creepers and roots, `model forms` for rounding, padding, lattices and warping, `model variants` for many models from one recipe, `model checks`, `model levels` for cheaper versions of any model and for comparing two, `model baking` for normal and other maps from a detailed model, `model export` for files with a budget, `model workflow`, `model library` for ready-made parts, `model together` for several agents on one model. By type: `model weapons`, `model vehicles`, `model furniture`, `model buildings`, `model characters` for people, `model creatures` for animals, birds and cartoon figures. `model examples` lists finished recipes to learn from.

```json
{"name": "model.build", "args": {"base": "r_…", "id": "chair", "source": "pub fn model() needs { Recipe } { part(\"seat\", box(0.45, 0.04, 0.45).shift([0.0, 0.45, 0.0])) }", "requestKey": "chair-1"}}
```

- `source` is the recipe, or `path` a file in the project. Omit both to rebuild the stored recipe with new `params`.
- Building the same `id` again is an ordinary revision. `revision.revert` undoes it.
- `only: ["leg"]` draws a few parts and saves nothing. `dryRun: true` does everything but save. `strict: true` refuses to save a model with problems.
- `views: ["front", {"azimuth": 30, "elevation": 10, "focus": ["hinge"], "pose": {"door": 90}, "section": {"axis": "x", "at": 0}, "wireframe": true}]`, `poses: [{"door": 90}]`, `views: []` for none.
- `look: "game"` draws the views with the game's own renderer, in the light of a new project. See `model workflow` for when.
- Look closely: `"focus": {"at": "muzzle", "size": 0.1}` shows a picture 0.1 m wide around a socket, a part or a surface, in any pose. `at` may be `[x, y, z]`, as findings give it. Without `view` it looks from the side the place faces.
- Look from any place: `{"eye": [0.6, 1.1, -1.8], "target": [0, 0.4, 0], "fov": 35, "aspect": 1.5}`, with `roll` in degrees to tilt it. `aspect`, or `size: [1200, 800]` in pixels, also shapes the usual views. All looks take the same camera.
- A rig bends the same way: `"pose": {"forearm_right": [0, 0, 90]}` turns a bone about x, y and z, and `"focus": ["forearm_right"]` looks at it closely. `{"forearm_right": {"reach": [0.1, 1.3, -0.3], "pole": [1, -1, 0]}}` puts the wrist there. `{"view": "front", "clip": "wave", "time": 0.5}` draws a clip. Bend elbows, knees, shoulders and hips far before you call a character done.
- `reference: {"path": "assets/photo.png", "view": "front"}` lays both outlines over each other and scores them. A photograph is better compared through its own camera, `{"path": …, "camera": {…}}`: see `model workflow`.
- `restore: {"part": "seat", "revision": "r_…"}` brings one part back and leaves the rest alone.
- `place: {"as": "chair_1", "at": [0, 0, 2], "turn": 90}` puts it in the scene with colliders and working joints. The height in `at` counts from the ground there, also on terrain from `terrain.build`. Grass of the ground stays out of its floor by a `Clearing` component. A model with bones gets a kinematic capsule for `moveAndSlide` and plays its first clip, or `"clip": "walk"`.
- `update: true` moves a model to the newest version of the libraries it uses.
- `variants: 6` makes six more models from the recipe, with other values for the parameters that may vary, and a prefab for each: guide `model variants`.
- `morphs: {"heavy": {"bulk": 1.2}}` gives the model a slider that a game can move, from other values of its parameters: guide `model morphs`.
- `quality`: `draft`, `standard`, `high` or `ultra` textures. `draft` also leaves out the fine bumps of `displace`, so rough models rebuild faster. It stays until you name another.
- `ms` in the answer says where the time went. Most of a large model goes to `textures` and `levels`. Both are kept with the project while the shapes, masks and level settings stay, so a build that only changes colours is quick, also from a new command. Settle the shapes with `quality: "draft"` or `only` first.

`model.inspect` takes `id`, `revision?` and one of these:

| Ask | Get |
| --- | --- |
| nothing | every part with size, position, material and joint |
| `part` | one part in full, with its recipe lines and findings |
| `what: "surfaces", part` | surface and edge names to select by |
| `part, to` | distance or overlap, also in a `pose` |
| `section: {"axis": "x", "at": 0}` | a cut, drawn and measured |
| `what: "walls"` | the thinnest wall of each part, or with `part, at` the thickness at one point |
| `from: "r_…"` | what changed since that revision, before and after |
| `what: "recipe"` | the stored recipe and parameters |
| `what: "place"` | scene edits, colliders and joints to send yourself |
| `views`, `poses`, `reference` | fresh pictures |
| `look: "game"` | the same views from the game's renderer, also of an earlier `revision` |
| `look: "traced"` | the same views with exact light, for final pictures |
| `passes: ["geomNormals", "uvChecker"]` | what the mesh holds: normals, texture layout, turned faces |

`model.export {id, path: "dist/chair.glb"}` writes the model for other programs and tells what is in the file. It takes a budget: guide `model export`.

**Your work is private until you hand it over.** A session opens on a branch of its own, so a model you build and place is saved there and nowhere else: the project's files and other sessions do not have it. When it is finished, open `main`, merge your branch into it, and write the files. `session.attach` names your branch.

```json
{"name":"session.open","args":{"project":"/work/game","branch":"main","requestKey":"main-1"}}
{"name":"branch.merge","args":{"session":"<main session>","base":"<its revision>","from":"<your branch>","requestKey":"merge-1"}}
{"name":"workspace.sync","args":{"session":"<main session>","base":"<merged revision>","requestKey":"sync-1"}}
```

Colliders, textures and shapes are kept while one session stays open. Work through `pe mcp --session ID`, or a `script.run`, when you build often: a separate `pe` command for every build starts with nothing but the stored model.

## workflow

1. **Study the thing.** Look at a reference if there is one. Write down real sizes in metres as constants at the top: overall size, thickness, gaps, radii. Decide what moves, and about which axis.
2. **Block out.** The two to five biggest shapes, no detail. Build it.
3. **Check the outline.** Compare `front` and `right` with a drawing, or see the model through the photograph's own camera. Fix proportion now. It never gets cheaper.
4. **Secondary shapes.** Rails, panels, handles, openings, feet.
5. **Bevel** every edge that light would catch, wider on big shapes.
6. **Small detail.** Bolts, seams, buttons, where the eye goes. Repeat with `row`, `ring` and `grid`. A `row` runs on from its first piece, but `at` centres the whole of it.
7. **Materials last.** Three to five, with colours that differ in brightness. Cast iron, sand-cast and hammered skins are a material's `relief`, not `displace`.
8. **Fix what the checks report.** Then look closely, at one part at a time and at each place where parts meet, with `focus`.

Look at the pictures after every build and say what is wrong with them before you change anything. Change one part at a time. If two rounds of fixes do not help a part, delete its code and build that part a different way: another outline, another method. If a change made things worse, `restore` the part.

**From a photograph.** Find its camera once, before you settle the sizes, and compare through it after every change:

1. `model.camera {path, points: [{pixel: [300, 560], at: [-0.3, 0, -0.2]}, …]}`. Read pixels off the photograph, from its top left corner, for places whose position you know or have decided: six or more, spread over the picture and in depth. If you looked at a smaller copy, give its `size`. A round rim is worth many points: `circles: [{center: [0, 0.4, 0], axis: "y", radius: 0.25, on: [[x, y], …]}]` with ten points along it, also when half of it is hidden. A place that is not known may hold `null`, as in `[0, null, 0]`, and is found. With `id`, `at` can name a socket, a part or a surface.
2. Read the answer. `off` is how many pixels a point is off. One that is much worse than the others is misread, or your size there is wrong. `settled: false` says `why` and what would help: points in one plane seen straight on do not tell a wide lens from a long one, so give `fov` or a point at another depth. In the picture the crosses are yours and the rings the camera's.
3. `reference: {path, camera}` with the `camera` as returned. The sheet has the photograph, the model, both half and half and both outlines, all at the photograph's frame, so a photograph that shows only a part works too. `worst` names the pixels where the outlines are furthest apart, in metres, and whether the model has too much or too little there. Without an even background there is no score, and the picture half and half still shows it.
4. The same camera is a view, `views: [{…camera}]`, for `look: "game"` too.

One photograph says nothing of what it does not show, and a wrong depth can hide behind a camera that moved. Check a size that you know at the end.

**Two looks.** The quick pictures come with every build and are for shape: they mark findings and draw sections and wireframes, and only resemble the game's materials. `look: "game"` on `model.inspect` or `model.build` draws the views as players will see them: the stored asset in the game's renderer, in the light of a new project on plain grey ground, with nothing added to yours. Use it to choose materials and once before you hand a model over. It takes seconds and longer the first time, so not for every small step. `game` in the answer names the renderer and the time, or says what is missing. For the light of your own scene, `place` the model and use `render.capture`.

`look: "traced"` follows the light through that same stage: refraction and coloured shadows of glass, light that bounces inside and under things, exact highlights. It is worth its seconds to minutes for glass, for deep or enclosed shapes and for the last pictures, but players see `game`, so judge materials there. `trace: {"samples": 1024}` is cleaner, and `background: true` with a `requestKey` makes it a job for `job.wait` and `job.cancel`. `traced` in the answer has the time and, in `notTraced`, what was left out.

**See the mesh, not the light.** `pass` or `passes` draws what the surface holds. `{"views": ["hero", "back"], "passes": ["beauty", "geomNormals", "uvChecker"]}` gives one sheet, a row for each view. `guide "model passes"` finds the right one by the problem.

A model reads as real when parts have thickness, joints have gaps, and big calm areas sit beside small dense ones. Boxes with sharp edges in one flat colour do not.

## reach

A part that reaches begins at a place on one part and turns to face a place on another: the two halves of a ram, a gas strut, a steering rod, a lift chain, a hose. It has no joint of its own. Whatever moves its ends takes it along: a joint, a clip, a script or physics.

```venom
pub fn model() needs { Recipe } {
    let post = part("post", box(0.2, 1.0, 0.2).on(ground()).mark("pin", [0.0, 0.3,-0.1], FRONT))
    let bar = box(0.12, 0.12, 1.2).center_at([0.0, 0.9,-0.7]).mark("pin", [0.0, 0.84,-0.8], DOWN)
    let arm = part("arm", bar, parent: "post", touches: ["post"],
                   joint: hinge(RIGHT, point([0.0, 0.9,-0.1]), limits: [-10.0, 35.0]))
    let eye = cylinder(0.04, 0.06, axis: .X)
    part("barrel", [eye, cylinder(0.035, 0.6).center_at([0.0, 0.33, 0.0])],
         reach: reach(post.at("pin"), arm.at("pin")))
    part("rod", [eye, cylinder(0.02, 0.6).center_at([0.0, 0.33, 0.0])],
         reach: reach(arm.at("pin"), post.at("pin")))
}
```

- **Model it upright, from the origin.** y = 0 goes to `from`, and up points at `to`. The front of the shape stays in front. The build puts it in its place, so `on`, `at` and `parent` are not needed. Afterwards `barrel.at("top")` is a place in the model, as with any part.
- Both places are on other parts: `mark("pin", [x, y, z], FRONT)` on a shape names one, and `boom.at("pin")` finds it. The two parts must move against each other, or the build says `reach_still`.
- **A ram is two parts** that reach for each other's end and slide into each other. Together they must cover the longest way, and neither may be longer than the shortest. The checks go through the range of all joints between the two places: `reach_apart` names the joint value and the gap, `reach_too_long` says that one comes out behind.
- **`stretch: 0.0` is for what gets longer**: a hose, a cable, a rubber boot. It is not pulled out, which would draw out its texture. It is laid in equal pieces that slide over each other, up to 24, named `hose`, `hose_2` and so on. Model one piece no longer than the shortest way between the places. The longer it is, the fewer it takes. A shape that is the same all along its length hides where they overlap.
- **`stretch: 0.05` is for a pattern**: the metres after which it repeats, as the links of a chain or the teeth of a rack. Model a whole number of repeats, `link.row(12, [0, 0.05, 0])`. Pieces shift by whole links, so links keep their size and lie on each other. The far end then runs past `to` by up to one repeat. Let that vanish in an anchor or behind a wheel.
- A chain or hose over a wheel is two parts, one on each side, both `from` the wheel.
- Pose the ends to look at it: `poses: [{"arm": 35}]`. A name of a part that reaches is no pose, and no clip moves it.
- In a scene each is a child of the body it begins on, and the script `reach` moves it after the joints. It weighs on that body, collides with nothing and holds nothing up: a ram looks as if it lifted the arm, and the joint does it. Drive the joint, with `motorSpeed` and `maxTorque`.
- In a file of `model.export` the clips carry it along. Without a clip it stays as it was modelled.
- It is straight. A slack hose that hangs or bends is not among this: draw it with `spline` as a part of one side, or let it run over a wheel.

## linkage

A joint that moves with another one says which in `follows`. Then only the one that leads has a value: poses, clips, the checks and the game move that joint, and the others go along. Without it the check moves every joint alone and finds gaps and collisions that never happen.

```venom
pub fn model() needs { Recipe } {
    let post = box(0.1, 2.2, 0.1).center_at([-1.05, 1.1, 0.0]).mirror(.X)
    let lintel = box(2.2, 0.1, 0.1).center_at([0.0, 2.25, 0.0])
    part("frame", union([post, lintel]))
    let leaf = box(0.99, 2.15, 0.04)
    part("left", leaf.center_at([-0.5, 1.1, 0.0]), parent: "frame",
         joint: hinge(UP, point([-1.0, 1.1,-0.02]), limits: [0.0, 95.0]))
    part("right", leaf.center_at([0.5, 1.1, 0.0]), parent: "frame",
         joint: hinge(UP, point([1.0, 1.1,-0.02]), follows: "left", times: -1.0))
}
```

- `follows: "left"` moves by the same amount. `follows: "left", times: -1.0` is a ratio in recipe units: this one's degrees or metres for each of the other's. The second leaf of a door is -1, a gear with twice the teeth -0.5, a rack `times: 6.283185307179586 * r / 360.0`, the crossing arm of a scissor lift -2 about the middle of the first arm, and its deck 1 about the end of the second, which keeps it level.
- `follows: "lever", values: [[-25.0,-16.0], [-10.0,-6.0], [0.0, 0.0]]` lists pairs of the other's value and its own, with straight lines between. They cover the whole range of the other joint and have 0 at 0. For a cam on a `spin` they cover one turn: `[[0, 0], [180, 0.04], [360, 0]]`.
- **`follows: "lever", keeps: "link"` is for bars that push each other.** `link` is a part with `reach` from one to the other and without `stretch`. This joint then goes wherever `link` keeps the length it has at rest: a lever and the board it lifts, a crank and its piston, steering rods, folding legs. It stays on the side to which it is bent in the model. If all is in line at rest it could go either way: build it a little bent, or give this joint limits to one side. If the leader goes further than the link allows, the error names the value where it ends.
- Leave out `limits` for a joint that follows. They come from the one that leads, and `model.inspect` shows them.
- One can follow another that follows a third. Each fold of a bellows follows the board: `follows: "board", times: (i + 0.5) / 4.0`.
- What leads is a hinge, slider, spin or screw. A ball leads nothing, and neither a ball nor a screw follows. For a screw that follows, use a `spin` and a slider that follows it by the pitch / 360.
- `touches` still names parts that rub on each other where the loop closes, such as a roller under a deck.
- In a scene the script `linkage` moves those that follow, with the motors of their own joints. Drive only the leader: `f.tune_joint("gate.left", Swing { motorSpeed: 1.0f32, maxTorque: 40.0f32 })`. **It works one way.** A push on the second leaf does not move the first, and a load on the deck does not weigh on the arm that leads, so give the leader the strength that looks right.

## levels

A game needs a detailed model near the camera and a cheap one far away. Both kinds of model, built and imported, get their levels the same way.

```venom
finish(levels: [far(6000), far(800, error: mm(8.0)), far(300, maps: 512)])
```

```json
{"name":"model.levels","args":{"base":"r_…","id":"rock","levels":[4000,{"triangles":500,"error":0.02}],"hull":"convex","requestKey":"rock-levels"}}
```

- The model itself is level 0. Each entry is one level more, from fine to coarse, made from the one before. A number is a budget of triangles. `error` is the furthest that any place may be off, in metres. With both, whichever is met first ends the level.
- Kept: closed surfaces stay closed, texture seams, material borders and hard edges stay lines, skin weights stay four at most and add up to one, vertex colours stay, thin parts stay. All levels wear the textures of the first unless they ask for `maps`.
- The answer has, for each level, `triangles`, `error` as measured and `goodTo`: the size in pixels, corner to corner, up to which it looks the same. The player changes levels at that size. A notice names a level that is torn, which means that one can look through a gap in it, and one that is good to so few pixels that it hardly ever shows. The last level is always in memory and is what shows while the others load, so keep it under a few thousand triangles.
- Omitting `levels` in a recipe or, without `sharedVertices`, in `model.mesh` gives one automatic level up to 8,000 triangles and two above. In `model.mesh`, supply `"levels":[]` to keep just the resident mesh. Each ends at an allowed error, so none is torn. A draft of more than 30,000 triangles without a coat waits with them for the full build. Ask for your own when `goodTo` or the count does not suit you.
- Good starting points: half to a quarter, then a tenth. Look at `goodTo`: a level that is good to 60 pixels hardly ever shows. A prop as tall as a person fills 300 pixels at about 6 m.
- A model with large flat faces needs few triangles anyway. Bevels cost most of them, so `error: mm(3)` often removes just those.
- `maps: true` bakes what the finest level shows into textures of the level's own, with a layout of its own. Its triangles then need not end where textures do, small shapes stay as normals, and thin layers such as tiles over boards keep the colour of the outer one instead of turning into spots. Use it for the far levels of anything with many small parts or materials. It costs 0.2 to 0.5 MB at 512 texels and up to 2 MB at 1024, for each such level. The size follows from `goodTo`, or give 512, 1024 or 2048. Glass, leaves, hair and materials of the project keep the shared textures.
- A far level is made in two ways, and the one that is good to more pixels stays. `way` in the answer says which: `reduced` has the parts of the model with fewer triangles, `shell` is one closed surface around it without anything of the inside, with `maps` of its own. `otherGoodTo` is what the other way would have been good to. Roofs of single tiles, walls of loose stones and heaps of small parts are far better as a shell from about a tenth of their triangles on. A level without `maps` tries a shell only if it would be torn or hardly ever show. `shell: true` or `shell: false` decides it by hand.
- A shell closes slits, and doors and windows look closed where glass is in them, with what is behind painted on. Parts on a joint, in a clip or on a skeleton still move. Glass that stands free, leaves, hair and cloth in the wind keep a small mesh of their own, listed under `keeps`. `lost` is the width in metres of the widest wire or bar that went. An imported model whose parts a scene hides or moves one by one needs `shell: false`.
- `hull` also fits simple collision shapes round the cheapest level. `error` tells how much simpler the shape had to become for that. Each has `shape`, `translation` and `rotation` for a body. A recipe's parts have their own `collider`.
- `model.export` writes the levels of a recipe into the file with `MSFT_lod`, so programs that do not know it show the full model. `level: 1` writes one level as a file of its own.
- Importing a model again starts without levels. Send `model.levels` once more.

**Triangles that nobody sees.** A wall of single stones keeps the sides where two stones touch, and a roof the undersides of its slates. They take memory in every level, and no level can drop them, because they hold the stones in place. `model.unseen` leaves them out of an imported or listed model for good, and then makes its levels again:

```json
{"name":"model.unseen","args":{"base":"r_…","id":"castle-wall","requestKey":"castle-wall-unseen"}}
```

- The answer has `hidden`, and how many went from each piece. `dryRun` only counts.
- With `eyes`, a list of boxes `{min, max}` in the model's own space, only what can be seen from there stays. The far side of a wall goes too, so light and shadow find it open from behind.
- Keep the model whole if the game cuts it, breaks it, moves its parts or lets the camera inside.

**Levels over the same vertices.** `"sharedVertices":true` in `model.levels` or `model.mesh` keeps every vertex of the finest mesh and makes each level a shorter list of triangles over them:

```json
{"name":"model.levels","args":{"base":"r_…","id":"soldier","sharedVertices":true,"requestKey":"soldier-levels"}}
```

- Use it for whatever is skinned, shaped by `morphs`, dressed in fitted cloth or patched while it plays. All of that holds for every level, and nothing has to load when the level changes.
- Without `levels` it makes up to eight, each good for less than half the pixels of the one before, and leaves out those that would save less than a fifth of the triangles or be off by more than 3 % of the model. Give `levels` to choose them, with `triangles` and `error` only.
- `ids` takes a list of models in place of `id`. All of them land in one revision. `"all":true` takes every stored model of the project that has no levels yet, the largest first. For many large models give `most` as well, such as 20, and call it again until `left` is 0, so that an interruption costs little.
- Each piece is measured by itself, at rest, in bent poses and with its shapes, so styles of which one shows at a time do not hide each other. Where two pieces meet, both keep the vertices of the border.
- Hair, fur, grass and thatch made of thin separate ribbons thin out. From the distance at which several strands fit into a third of a pixel, one of them stands for its neighbours, as wide as all of them together and with fewer bends, so a coat keeps its cover and its colour. These few wider strands add vertices of their own, with the joints and shapes of the strand that they come from. A piece needs at least 64 strands for it. It does not apply to fitted cloth itself or with `levels` of your own.
- All vertices stay in memory. For a prop of many triangles that is mostly far away, levels of their own are smaller.

**From your own numbers.** `model.mesh` makes an asset from lists that a script computed, and `mesh(points, faces, crease: 40.0)` a solid inside a recipe, where edges that turn by more than `crease` are hard. Without it `mesh` finds the flat and the round surfaces by itself:

```json
{"name":"model.mesh","args":{"base":"r_…","id":"wedge","mesh":{"positions":[0,0,0, 1,0,0, 0,1,0, 0,0,1],"triangles":[0,2,1, 0,1,3, 0,3,2, 1,2,3]},"materials":[{"name":"steel","color":"#8a8f98","metallic":1}],"requestKey":"wedge-1"}}
```

Lists are flat or nested. `normals`, `uvs` and `colors` have an entry for each vertex or for each corner. Without normals, edges that turn by more than `crease`, 40 degrees, are hard, or the pairs in `hard`. `materials` has a number for each triangle, `joints` and `weights` any number of influences, of which the four strongest stay.

`"thin":0.0005` lets the finest mesh itself move by half a millimetre, so that it needs far fewer triangles. Use it for evenly spaced grids from a script or a sculpt: flat skin gives up most of them, creases keep theirs. It differs from a level in what it protects, as it is seen close up. A fold that only a morph makes counts as if it were bent already. Open edges stay point by point, so parts that meet there still meet. Loose sheets such as stitches all stay. Skin weights and morphs are read at the new place. `trianglesBefore` tells what it came from. An entry of `pieces` can have its own `thin`, or `false` for hair and the like. Measure anything that counts vertices, such as cut tables, on the full mesh. Cloth with `anchoredCloth` keeps all its points.

Add `"wind":{"amplitude":0.034,"flutter":0.006,"frequency":1.5,"rootHeight":0.002,"tipHeight":0.34,"exponent":1.55}` to a standard or foliage material in `model.mesh`. The two amplitudes are metres at unit `weather.wind`. Weight rises from zero at `rootHeight` (default 0) to one at `tipHeight` (default highest Y on the material). An `exponent` above one keeps lower stems stiffer. A `BendVolume` on a moving actor presses the same flexible vertices in calm air.

Add `morphs` to a mesh to shape it by name. For example, `"morphs":[{"name":"raise","indices":[2],"positions":[[0,0.02,0]]}]` raises vertex 2 by two centimetres at weight 1. Give one local displacement in metres per original vertex, or list distinct zero-based `indices` and give just those displacements in that order. Optional `normals` are changes to the unit normals in the same order. Omit them for no change. Each shape starts at `weight` 0 unless specified. Names are unique within a mesh. One shape moves every copy of a vertex across seams and materials.

**Fitted cloth.** In `model.mesh` set `"levels":[]` or `"sharedVertices":true` and put `anchoredCloth` beside `mesh` on a named, skinned entry of `pieces`. Choose a single material on that node. Other pieces and materials keep their normal skinning. For a three-by-three patch of wool with a waist shape, the field can be

```json
{"material":"wool","fitTargets":["waist"],"params":{"thickness":0.009,"selfCollision":true,"lraTethers":true},"panels":[{"id":"tail","visualRanges":[[0,9]],"grid":{"columns":3,"vertices":[0,1,2,3,4,5,6,7,8]},"pins":[0,1,2],"maxTravel":[0,0,0,0.03,0.03,0.03,0.12,0.12,0.12]}]}
```

- Count source positions from zero. Assign all visible points on the selected material to disjoint `[first,count]` spans, including lining and trim. Keep each triangle inside one panel. UV and hard-edge splits follow the same source point.
- Give `grid.vertices` as source indices in row order. With `a,b` above `d,c`, a cell uses `[a,b,c]` and `[a,c,d]`. Set `grid.reverse` to true to flip winding. Edges stay open. Omit `grid` to solve the original triangles with controls in ascending source order. Each selected draw supports up to 8,192 physical triangles and 24,576 controls across its panels.
- Number pins and travel limits from zero in that panel's control list. Pin at least two distinct positions per connected sheet and leave some cloth free. Omit `maxTravel` for unrestricted movement off the pins. Otherwise use zero on pins, positive metres for a limit and `-1` for free travel.
- Optional `fitTargets` name the node's morphs that resize the garment. Other shapes animate its pose. Material wind, tearing and levels with vertices of their own are incompatible with this binding.
- Optional `params` accept the solver's three-component `gravity` and `wind` vectors, `drag` (0–8), `lift` (0–4), `damping` (0–20), nonnegative `stretchCompliance`, `shearCompliance` and `bendCompliance`, `thickness` (0–0.25 m), `layer` (0–255), `iterations` and `substeps` (1–16), `tetherScale` (0.5–2) and `friction`, `selfCollisionStiffness` and `tetherStiffness` (0–1). Use booleans for `selfCollision`, `lraTethers` and `limbs`. List up to 64 `colliders` with a `radius` above 0.0001 m and either a `center` or two endpoints `a` and `b`.
- When a box used for combat pushes a fitted garment out at the corners, give that garment a rounded contact surface. A collider with `"replaceBody":"waist"` follows the named joint and replaces the corresponding body only for this garment. Use the exact same name on a joint in the skin and a part of the wearer's ragdoll. Give the sphere centre or capsule endpoints in model bind coordinates in metres. The body still governs combat and contacts with other wearers.
- Set `"radiusDeltas":{"broad":0.012,"lean":-0.011}` on a replacement to add 12 mm at full broad fit and remove 11 mm at full lean fit. Each key must be in `fitTargets`. Changes add in proportion to their signed weights. Omit the field for a constant radius.
- `dryRun` validates the cooked mapping and returns the digest and counts in `anchoredCloth`. After saving, `model.inspect` with `what:"anchoredCloth"` returns the versioned binding in piece-local indices, which follow the points when `sharedVertices` gives them another order. Rebuild with the same source definitions after topology edits.

**Compare any two.** `model.compare` measures a cheap model against a detailed one, whoever made them:

```json
{"name":"model.compare","args":{"high":"rock","low":{"level":1},"pixels":300}}
{"name":"model.compare","args":{"high":"statue","low":{"id":"statue_low"}}}
{"name":"model.compare","args":{"high":"statue","low":{"mesh":{"positions":[0,0,0,1,0,0,0,1,0],"triangles":[0,1,2]}}}}
```

Read `verdict` first: one line with the size up to which `low` will do, and what gives it away. Then `surface.worst`, which has the place, the part and whether something is `missing` or `added`. `surface.visible` leaves out what nobody sees from outside. `outline` compares the silhouettes from several sides, `drift` the bounds and the pivot, `uvs` the stretch, the density and how far a texture slides, `materials` how far one lies from where it was, which ones are `lost` and how much is `insideOut`, `saved` the triangles, vertices and bytes. Lengths are metres and angles degrees. The same two models always give the same numbers.

The picture has a row for each view: `high`, `low`, and a map of how far apart they are, from pale for nothing to dark for `heat.to` metres and more. The ring marks the worst place, and the last row stands close to it. Magenta is the inner side of a triangle, which a player lights from the wrong side: a thin part folded onto itself, or a face turned round. In the map of a cut model, the cut is gray. `views` takes the views of `model.inspect`, with poses for bones, cuts and `wireframe`. `views: []` gives only the numbers.

`look: "game"` or `"traced"` draws both as players see them, and `differences` has numbers for each view, only where the models are: `ssim` is 1 for equal pictures and `psnr` over 40 is hard to see. Use it for what distances cannot tell, such as shading, textures and cut-out leaves.

```json
{"name":"model.compare","args":{"high":"rock","low":{"level":2},"look":"game","views":["hero",{"view":"front","focus":{"at":[0,0.4,-0.3],"size":0.3}}]}}
```

## passes

`pass: "backfaces"` or `passes: ["beauty", "matcap", "uvChecker"]` shows what the stored model holds instead of its light. Views and passes come in one labelled sheet, at most 36 pictures. `beauty` is the picture itself: `color` leaves glass solid with `look: "game"`.

The quick preview draws every pass in this table that needs no light: down to `metallic` and `ao`, also of a `section` or with `wireframe`. Add `look: "game"` or `look: "traced"` for `depth`, `ids`, the parts of the light, and for the values of a material of the project, which the quick preview only stands in for. Those two leave out the ground. `passes` in the answer says what each shows. `passes: "all"` goes with one view.

| Problem | Pass | What the fault looks like in it |
|---|---|---|
| Dark seams, a line in the light where parts of a texture meet | `tangentSign`, `tangents` | Magenta: the mesh stores a sign that contradicts its texture. In `tangents` the colour jumps across the seam while the surface is smooth |
| Bumps look like dents, light on them comes from the wrong side | `tangentSign`, `bitangents` | Magenta, or `bitangents` pointing down the image |
| Texture or writing mirrored | `uvChecker`, `tangentSign` | Digits read backwards. Orange, which is no fault by itself: both halves of a symmetric model may share one texture |
| Texture stretched, blurred on one side or too small | `uvChecker` | Squares are long, large or tiny beside those of the neighbours |
| Texture upside down | `uvChecker` | The arrows point down |
| Texture slides, repeats or shows a neighbour's part | `uv` | Blue: the coordinates leave the image |
| Faces missing, black or lit from behind | `backfaces` | Red where you should see the front. The renderer leaves no holes: it lights such a face from the wrong side |
| Dents, pinches, wavy or faceted surfaces | `matcap`, `geomNormals` | A break in the smooth shading. Compare both passes: `matcap` shades the same normals as clay |
| Odd light on a flat face | `geomNormals` against `normals` | A patch of another colour in `geomNormals` is a bent normal of the mesh. In `normals` alone it comes from the normal map |
| Too shiny, too dull, or metal where none should be | `roughness`, `metallic` | Black is 0, white is 1. Metal is either, seldom between |
| Dark corners or stains | `ao`, `albedo` | The stain is in the map, not in the light |
| Part at the wrong place, or two faces that flicker | `position`, `depth`, `ids` | Two parts have one colour of `position` where they should be apart |
| Too bright, too dark or tinted light | `direct`, `indirect`, `emission` | The part of the light that carries the fault |

Tangents are what a normal map is read along: red, green and blue are x, y and z, half bright for zero. `wireframe`, `cost`, `specular`, `shadow` and the other passes of `render.capture` belong to `look: "game"` alone.

## shading

A material can use the engine's own surfaces. The model then looks the same in every game it is placed in, with no import settings.

```venom
pub fn model() needs { Recipe } {
    let skin = material("skin", .Skin, color: "#d39a76", surface: surface(.Skin, weight: 0.6))
    let cloth = material("coat", .Fabric, color: "#8c2430", surface: surface(.Fabric, weight: 0.7, roughness: 0.6))
    let hair = material("hair", .Plain, color: "#4a2f1c", surface: surface(.Hair, weight: 0.8, roughness: 0.35))
    let eye = material("eye", .Plain, iris: "#4a7a9c", surface: surface(.Eye, ior: 1.376))
    let car = material("body", .Paint, color: "#8a1420",
                       surface: surface(.Standard, coat: ClearCoat { weight: 1.0, roughness: 0.05 }))
    let plate = material("plate", .Steel, brushed: 0.7, brushed_turn: 0.5)
    let finishes = [skin, cloth, hair, eye, car, plate]
    for i in 0..finishes.len() {
        part("sample_$i", sphere(0.05).shift([0.12*i.to_f64(), 0.05, 0.0]), material: finishes[i])
    }
}
```

| Family | Use it for |
| --- | --- |
| `skin` | living skin: light spreads under it and shines through ears and fingers |
| `hair` | hair, fur and plumes shaped as locks. The highlight runs across each lock, which the build finds by itself |
| `fabric` | cloth with a soft bright edge |
| `eye` | an eyeball, one for each eye. The build draws white, iris and pupil on it, see below |
| `foliage` | leaves with light coming through |
| `clearcoat` | varnish over one plain surface |
| `glass` | clear panes, as the preset `glass` makes them |
| `standard` | everything else, and the base for a `coat` or `sheen` |

- `weight`, `roughness` (both 0 to 1) and `ior` (1 to 2.5) belong to the family's own layer. The material's `roughness` stays that of the surface. On skin, leave `roughness` out to keep the surface's.
- `coat: { weight, roughness, ior, tint, normalScale }` is a clear layer over any family, for wet lips, lacquer or car paint. `sheen: { weight, roughness, color }` adds fuzz: velvet, dust, peach skin. `tint` and `color` are linear `[r, g, b]`, not `"#..."`.
- **Eyes.** Paint a ball: `ellipsoid(0.024, 0.024, 0.024).center_at([0.032, 1.62, -0.085]).mirror(.X).paint(eye)`. `color` is the white, `iris` the iris, `pupil: 0.38` how much of the iris the pupil takes, from 0.05 to 0.95, and there is nothing else to draw. Lids and sockets may cover part of it. It looks to the front, or straight out of the head when it sits on the side. `gaze: "front"`, `gaze: "out"` or a point `gaze: [0, 1.6, -3]` says otherwise. Flat, square or melted shapes cannot carry an eye, and the build refuses them. A flat cartoon eye is a disc with a smaller dark one on it, in plain materials.
- `iris` inside `shading` is the radius in the eye's picture, 0.16 for a person. 0.25 makes a big animal or cartoon eye.
- `anisotropy` stretches the highlight of brushed metal. `rotation` is in radians. It works on `standard` and `clearcoat`.
- `blendMask` needs a second layer, which only an import setting can add. `displacementScale` moves the drawn surface by up to that many metres, so keep it far below the wall thickness.

docs/materials.md explains every field.

## coats

`coat` covers a part with feathers, down, fur, scales, shingles, leaves or straw. Never lay such pieces one by one: a coat is cheaper, sits on the skin, bends with the bones and thins out far away.

```venom
pub fn model() needs { Recipe } {
    let ginger = material("ginger", .Plain, color: "#a8622c", roughness: 0.8)
    let cream = material("cream", .Plain, color: "#eadfca", roughness: 0.8)
    let cub = blend([
        ellipsoid(0.2, 0.2, 0.32).center_at([0.0, 0.14, 0.04]),
        ellipsoid(0.15, 0.14, 0.15).center_at([0.0, 0.26,-0.13]),
    ], 0.05).reduce(6000).paint(ginger)
      .paint_inside(cream, ellipsoid(0.12, 0.2, 0.3).center_at([0.0, 0.1,-0.12]))
    let eyes = sphere(0.009).center_at([0.035, 0.285,-0.187]).mirror(.X)
    let eye = material("eye", .Plain, color: "#15100d", roughness: 0.2)
    let spine = flow_along([[0.0, 0.27,-0.21], [0.0, 0.33,-0.13], [0.0, 0.24, 0.0], [0.0, 0.2, 0.18]])
    part("cub", cub.add(eyes.paint(eye)), coats: [
        coat(.Fur, length: 0.024, width: 0.018, flow: spine, bare: [patch_inside(eyes.scale(1.5))], triangles: 20000),
    ])
}
```

- **Color** comes from the paint under each root, so paint the part first, with `paint` and shapes as in `model creatures`. The pieces differ a little by themselves (`vary`, 0 to 1). `color` replaces the paint, `tip` is what the ends fade to. `wear` and `dirt` show too: set both to 0 on an animal.
- **Size**: `length` and `width` in metres, 5 to 10% of the body if you leave them out. Measure them on the photo. `cover` is how many pieces lie over one another. More hides the skin better and costs triangles.
- **Direction**: `flow` says where tips point: `[toward(BACK)]`, `[toward([0.0, -1.0, 0.3])]`, or `along_limbs: true` in its place for the way arms, legs and tails run, down rather than up and to the back rather than the front. `toward_at(point, way)` holds near a point and `flow_along([points])` beside a line. In a list of several the directions blend between them. Real coats run from the nose over the back to the tail, and down the legs.
- **Shape**: `lift` is the angle at the root, `bend` how far the piece turns back down, both in degrees. 30 and 30 is fluffy, 8 and 8 sleek.
- **Places**: `bare` keeps eyes, beak, nose and soles free, `on` covers only some of the part. Both take a list of `patch_inside(shape)`, a shape around the place, and `patch("top")`, a surface by name. For two kinds on one body give a list of coats, and the same shape as `on` in one and `bare` in the other: short down on the face, long feathers on the body.
- **Your own piece**: `coat_of(shape, length: 0.05)` in place of `coat(.Fur, …)`. Model it lying flat, front as the tip, with few triangles.
- **Budget**: `triangles` is the most a coat may have, 40,000 if you do not say. Feathers, fur, down, leaves and straw take 4 to 8 for a piece, scales and shingles some 20. Too few are made wider, up to three times. Beyond that the build says what would fit.
- A coat is only for looking at. Colliders, weight and checks read the body, so `bevel`, `cut` and `paint` go before it, on the shape. `touches` is not needed for it.
- Without `finish(levels: levels)` a model with a coat gets two: one with fewer and wider pieces, and the painted skin alone. That is why the paint should look right by itself.
- Look close at `look: "game"`: at the eyes, at a parting, along the outline, and with each bone bent far. A bald spot wants more `cover`, a hard comb-like edge more `lift` or `vary`.

`model example guinea_pig` is an animal in fur, `model example duck` one in feathers. For a tiled roof, use `coats: [coat(.Shingles, length: 0.32, width: 0.2, flow: [toward(DOWN)])]` on the roof part.

## scattering

Two functions lay pieces on a finished shape and find the places themselves. Use them for anything that repeats and has to follow a surface: rivets, bolts, studs, pebbles, moss, mushrooms, barnacles, rubble. Never work out such places by hand.

```venom
pub fn model() needs { Recipe } {
    let stone = material("stone", .Stone)
    let moss = material("moss", .Plain, color: "#4d6b2a", roughness: 1.0)
    let boulder = rock(1.2, 0.9, 1.0, seed: 4u32).on(ground()).paint(stone)
    let tuft = blend([sphere(0.03), sphere(0.022).shift([0.03, -0.005, 0.01])], 0.01).reduce(80).paint(moss)
    let green = scatter_on(boulder, tuft, every: 0.045, facing: UP, angle: 50.0, patches: 0.35, cover: 0.6, vary: 0.4, sink: 0.012)
    part("boulder", union([boulder, green]))
    let iron = material("iron", .Iron)
    let hatch = box(0.9, 0.05, 0.6).center_at([1.4, 0.3, 0.0]).paint(iron)
    let rivet = sphere(0.014).slice([0.0, 0.0, 0.0], UP).paint(iron)
    part("hatch", union([hatch, scatter_along(hatch, "top", rivet, every: 0.06, face: "top", inset: 0.03, sink: 0.001)]), parent: "boulder")
}
```

- **Both give the pieces alone.** Join them with `union`, or make them a part of their own. Paint the pieces first. They keep their materials.
- **How many**: `every` is the least distance between two of them in `scatter_on`, and the even step in `scatter_along`. `count` is a number instead, for each edge in `scatter_along`. One call lays at most 10,000.
- **Where, on a surface**: `on` and `bare` take `patch("top")` or `patch_inside(shape)`. `facing: UP, angle: 40.0` keeps to level ground, and `facing: DOWN` to undersides. `above` and `below` are heights. `near: post, reach: 0.2` keeps to the foot of something. `patches: 0.35, cover: 0.6` leaves gaps, as moss does. All of them hold at once.
- **Where, along edges**: name edges as for `bevel`. With `face` the pieces stand on that face, `inset` metres in. Without it they stand out from the edge itself. Rows keep one rhythm around corners. `margin` equal to `inset` puts one piece into each corner.
- **How they stand**: with their own top away from the surface. `front` turns them all one way, `spin` lets them differ, `lean` tips them, `upright: 1.0` makes plants grow up on a slope, and `vary` changes sizes. Without `sink` each goes in as deep as its underside needs, so round things want a `sink` of their own, about a third of their height.
- **Mix**: `[pebble, pebble, moss]` gives twice as many pebbles as moss.
- **Triangles** add up: 800 pieces of 80 triangles are 64,000. `reduce` the piece first.
- For places that you do know, such as tiles in rows, `scatter(shapes, places)` takes a list. For hair, leaves and scales that overlap all over, use a `coat`. For ivy on a wall, see `model vines`.

## vines

`vine` grows ivy, creepers and roots over a finished shape. Stems cling to the surface, fork, go around windows and doors by themselves and get thinner to their ends. Leaves sit along them. Never lay such stems by hand with `sweep`.

```venom
/// An ivy leaf that lies on the ground with its tip to the front: five lobes around a raised middle.
fn ivy_leaf(size: f64) -> Shape needs { Recipe } {
    let rim: Vec<[f64; 2]> = [[0.0, -0.32], [0.05, -0.05], [0.28, -0.14], [0.46, 0.2], [0.24, 0.38], [0.0, 0.85], [-0.24, 0.38], [-0.46, 0.2], [-0.28, -0.14], [-0.05, -0.05]]
    let points: Vec<[f64; 3]> = [[p[0] * size, 0.0, -p[1] * size] for p in rim]
    points.push([0.0, 0.1 * size, -0.2 * size])
    points.push([0.0, 0.06 * size, -0.2 * size])
    let faces: Vec<Vec<u32>> = []
    for i in 0u32..10u32 { faces.push([i, (i + 1u32) % 10u32, 10u32]); faces.push([(i + 1u32) % 10u32, i, 11u32]) }
    mesh(points, faces, names: ["leaf"], crease: 60.0)
}

pub fn model() needs { Recipe } {
    let age = param("age", 2.6, min: 0.4, max: 4.0, vary: 1.0, about: "metres that the ivy has climbed")
    let brick = material("brick", .Brick)
    let bark = material("bark", .Wood, color: "#5b4a38", roughness: 0.95)
    let green = material("green", .Plain, color: "#3f5f2a", roughness: 0.55)
    let dark = material("dark", .Plain, color: "#2c4a22", roughness: 0.5)
    let window = box(1.0, 1.2, 1.0).on(ground()).shift([0.4, 1.0, 0.0])
    let wall = box(3.6, 3.0, 0.3).on(ground()).cut(window, label: "opening").paint(brick)
    part("wall", wall)
    let ivy = vine(wall, [[-0.3, 0.0, -0.15], [1.4, 0.0, -0.15]], reach: age, every: 0.28, width: 0.03, on: [patch("front")], leaves: [ivy_leaf(0.075).paint(green), ivy_leaf(0.085).paint(dark)])
    part("ivy", ivy.paint(bark, on: "stem"), touches: ["wall"])
}
```

- **Roots**: a list of points where it comes out of the ground, at the foot of the wall. Each one moves to the nearest place on the surface. Several roots make several plants, which share the wall between them.
- **Size**: `reach` is how far the longest shoots get, in metres along the surface. Let a parameter be this, and the plant has an age. With `vary` on it each variant is older or younger. `every` is how far apart shoots end: 0.3 is open, 0.15 dense. `width` is the thickness at the root.
- **Habit**: it grows up, and `pull` says how much it keeps to that: 0 spreads to all sides, 1 goes nearly straight. `toward: DOWN` hangs from a ledge or roots down a rock. `wander` from 0 to 1 makes shoots crooked.
- **Where**: `on: [patch("front")]` keeps it to one face. Without `on` it goes around corners, over the top, down the back and into the sides of windows, but not under the face that the shape stands on. Cut openings with a label and give `bare: [patch("opening")]` to keep it out of them. `bare: [patch_inside(shape)]` keeps any place free: leave 10 cm around doors and windows that open, or the checks say that they push into leaves. `above` and `below` are heights.
- **Leaves**: each is modelled lying on the ground with its front as the tip, like a piece for `coat_of`, and with few triangles: 20 are enough. `leaf_every` is the way from one to the next, half a leaf if you leave it out. `lift` is how many degrees their tips stand off, `vary` how much they differ in size. Young leaves at the ends are smaller by themselves, and the oldest stems have none. Two or three greens look better than one.
- **It gives the vine alone.** Paint leaves first, and the stems with `paint(bark, on: "stem")`. Make the vine a part of its own with `touches` for the wall, so that a game can hide or move it.
- **Triangles**: a wall of 3 by 3 metres takes about 30,000 with leaves of 20. Half as many leaves are half of that.

## forms

These work on the distance to a surface, so they take any closed shape, whatever its edges look like. Each gives an even mesh of its own, denser than the exact shapes. Use `bevel`, `cut` and `union` wherever those fit: they are exact, light and quick. Reach for these where edges run every way, or for forms that grow.

```venom
pub fn model() needs { Recipe } {
    let clay = material("clay", .Plain, color: "#b5633c", roughness: 0.9)
    let steel = material("steel", .Steel)
    // The nose keeps a tight seam and the ear a wide one.
    let head = blend([
        sphere(0.1),
        sphere(0.022).center_at([0.0, 0.0, -0.105]),
        ellipsoid(0.04, 0.12, 0.08).center_at([0.1, 0.05, 0.0]).mirror(.X),
    ], 0.04, radii: [0.04, 0.006, 0.04]).reduce(5000)
    part("head", head.on(ground()).paint(clay))
    // Edges that no single bevel gets around.
    let grip = union([box(0.1, 0.03, 0.03), box(0.03, 0.09, 0.03), cylinder(0.012, 0.09, axis: .Z)]).soften(0.004)
    part("grip", grip.on(ground()).shift([0.3, 0.0, 0.0]).paint(clay))
    let filter = cylinder(0.05, 0.1).lattice(.Gyroid, 0.03, 0.004).reduce(20000)
    part("filter", filter.on(ground()).shift([-0.3, 0.0, 0.0]).paint(steel))
}
```

- **`blend(shapes, radius, radii: […])`**: one radius for each shape. A seam takes the smaller of its two, so `radius` is for the body and a small one keeps a nose, an eyelid or a nail crisp. `minus: [shape]` melts a hollow in, and `minus_radius` is how soft its rim gets.
- **`soften(radius)`** rounds every edge, those that stand out and those that go in. `inner: 0.0` leaves the ones that go in sharp, `soften(0.0, inner: 0.01)` rounds only those. The radius must stay under half the thinnest wall and half the narrowest gap, or the build says what fits. `fills: true` lets the second kind close narrow gaps instead, as skin does over two muscles.
- **`inflate(by)`** grows the shape by that much on every side, or shrinks it by a number below 0. Outer corners get round when it grows. For padding, snow or a glove: `hand.inflate(0.004)`. For a sheet around something, cut the original out of it.
- **`lattice(kind, size, wall)`** leaves only a lattice inside the shape, one repeat every `size`. `.Gyroid`, `.Diamond` and `.Bubbles` are curved sheets, `.Bars` and `.Braces` round bars. For bone, sponge, coral, foam and printed parts. Keep `wall` between a twentieth and a fifth of `size`. Its surface is called `lattice`, and the outer faces keep their names. It is by far the heaviest of these: a repeat takes some thousand triangles, so give it large repeats and `reduce` it. For a solid core, fill only a shell and add the core.
- Seams, cracks, veins, weld beads and other lines thinner than all of these are `carve` and `raise`, in `guide "model lines"`.
- **`warp(by, size, seed:)`** pushes a shape softly to every side, up to `by` and about `size` from one push to the next. For driftwood, old stone, hand-made pots, tentacles. `by` stays under a quarter of `size`. It bends what is there and adds no bumps, which `displace` does. Names and flat faces survive, but the faces are no longer flat.
- `cell` is the smallest detail that is kept. Leave it out first. A smaller one costs time and triangles with its square.
- Plain boxes, balls, cylinders, cones, capsules and rings are measured by formula here, so their number of segments does not matter from 5 on. With 3 or 4 they are prisms and pyramids and stay so. After a `cut`, a `bevel` or a `union` their triangles count, so give round things enough segments first.

## lines

`carve` cuts a thin line into a surface and `raise` lays one onto it. Both take points on or near the surface, a width, and a depth or height. The mesh is split only beside the line, so a seam of one millimetre stays sharp on a shape with large triangles, and everything away from it stays as it is.

```venom
pub fn model() needs { Recipe } {
    let bone = material("bone", .Plain, color: "#c9b48c", roughness: 0.75)
    let dark = material("dark", .Plain, color: "#4a3522", roughness: 0.95)
    // A seam that winds like those of a skull, with its own colour.
    let dome = ellipsoid(0.15, 0.14, 0.19)
        .carve([[-0.07, 0.02, -0.03], [0.0, 0.07, -0.04], [0.07, 0.02, -0.03]], mm(1.2), mm(0.8), wander: mm(2.0), step: mm(6.0), seed: 3, name: "seam")
        .paint(bone)
        .paint(dark, on: "seam")
    part("dome", dome.on(ground()))
    let steel = material("steel", .Steel)
    // A weld around a pipe, and a vein down a limb.
    let ring: Vec<[f64; 3]> = [[0.03, 0.1, 0.0], [0.0, 0.1, 0.03], [-0.03, 0.1, 0.0], [0.0, 0.1, -0.03]]
    let pipe = cylinder(0.03, 0.2).on(ground()).raise(ring, mm(5.0), mm(2.0), closed: true)
    part("pipe", pipe.shift([0.2, 0.0, 0.0]).paint(steel))
    let limb = capsule(0.04, 0.3).on(ground()).raise([[0.0, 0.25, -0.04], [0.012, 0.18, -0.04], [-0.004, 0.08, -0.04]], mm(5.0), mm(1.5), across: .Soft, fade: 0.4)
    part("limb", limb.shift([-0.2, 0.0, 0.0]).paint(bone))
}
```

- **Order**: after `blend`, `reduce` and `displace`, which build the surface anew and would lose a line. Then `paint`.
- **Points** drop onto the nearest place of the surface, so roughly right is enough. The line runs through them in a curve, or with `straight: true` from one to the next. `closed: true` leads it back to the first. Where the surface bends a lot between two points, add one.
- **`across`** is its shape: `.Round` for a tool mark or a weld bead, `.Vee` for a crack or a sharp ridge, `.Flat` for a panel gap or a strap, `.Soft` for a vein under skin, without a rim.
- **`fade`** is the share of the length over which each end runs out to a point, 0.12 by itself. `fade: 0.0` leaves the ends blunt.
- **`wander`** strays that far to both sides and `step` is the distance between turns, for cracks and seams. Another `seed` gives another line. Keep `wander` under half of `step`, or the line runs into itself.
- **`name`** names the triangles of the line, for `paint(…, on: "seam")`.
- **Triangles**: about 35 for each stretch as long as the line is wide. A seam of 1 mm that is 300 mm long takes ten thousand, so give game models wider lines, or `model.bake` the fine model onto a light one. A depth of up to twice the width works. It must stay inside the wall.

## variants

One recipe can make many models that are alike and never the same: boulders, trees, crates, books, houses of one street. The recipe says what may differ, and the build makes each of them. A placement graph then lays them out.

```venom
pub fn model() needs { Recipe } {
    let wide = param("wide", 1.1, min: 0.5, vary: 0.4)
    let tall = param("tall", 0.8, min: 0.4, vary: 0.3)
    let form = param("form", 4.0, min: 0.0, vary: 500.0, step: 1.0).to_u32()
    let mossy = param_flag("mossy", true, vary: true)
    let tone = param_word("tone", "#8d897f", options: ["#8d897f", "#7c7f86", "#9a8f7d"], vary: true)
    let stone = material("stone", .Stone, color: tone)
    let moss = material("moss", .Plain, color: "#4d6b2a", roughness: 1.0)
    // It lies in the earth a little, so no stone balances on its tip.
    let boulder = rock(wide, tall, wide * 0.8, seed: form, worn: 0.4).on(ground()).shift([0.0, -0.15 * tall, 0.0]).paint(stone)
    let whole: Vec<Shape> = [boulder]
    if mossy {
        let tuft = blend([sphere(0.03), sphere(0.022).shift([0.03, -0.005, 0.01])], 0.01).reduce(80).paint(moss)
        whole.push(scatter_on(boulder, tuft, every: 0.05, facing: UP, angle: 45.0, patches: 0.35, cover: 0.5, vary: 0.4, sink: 0.012, seed: form))
    }
    part("boulder", union(whole))
    budget(held: true)
}
```

```json
{"name": "model.build", "args": {"base": "r_…", "id": "boulder", "path": "recipes/boulder.venom", "variants": {"count": 6, "seed": 1}, "requestKey": "boulder-1"}}
```

- **What may differ**: `vary` on a `param` is how far a variant may go to either side of its value, in the parameter's own unit and inside `min` and `max`. `step: 1.0` keeps to whole numbers, as counts and seeds need. `param_word` with `options` and `param_flag` take `vary: true`. A parameter without `vary` is the same in all of them.
- **A form for each**: let one parameter be the seed of `rock`, `displace`, `random` and `scatter_on`, with a wide `vary` and `step: 1.0`. Then no two have the same bumps.
- **What comes out**: `boulder` itself and the models `boulder_v1` to `boulder_v6`. Each keeps the recipe with its own values, so `model.inspect` and `model.export` work on it. The last picture shows all of them at one scale. `variants` in the answer lists their values, sizes and findings.
- **Look first**: `quality: "draft"` with `dryRun: true` shows them soon and saves nothing. Another `seed` gives other ones. More of them leave the first ones as they are.
- **After a change of the recipe** the variants stay behind until a build says `variants: true`, which makes the same ones anew. `variants: false` lets go of them.
- **In the scene**: a prefab with the name of each model, with its colliders as one fixed body. Joints stay at rest. `variants: {"count": 6, "body": false}` leaves the bodies out, for pebbles and plants. `"prefabs": false` leaves the scene alone. A prefab that is there keeps what you set on it.
- **Lay them out** with `geometry.pcg`. Each point gets one of `prefabs`, and `weight` makes some more frequent:

```json
{"name": "geometry.pcg", "args": {"base": "r_…", "id": "boulders", "recipe": {"seed": 3, "nodes": [
  {"id": "at", "type": "sample", "bounds": [-30, -30, 30, 30], "count": 80, "spacing": 3},
  {"id": "turn", "type": "transform", "input": "at", "yawDegrees": [0, 360], "scale": [0.8, 1.2]},
  {"id": "out", "type": "spawnPrefab", "input": "turn", "prefabs": [{"prefab": "boulder", "weight": 2}, "boulder_v1", "boulder_v2", "boulder_v3"]}
]}, "requestKey": "boulders-1"}}
```

- Copies of one model share its mesh and textures, and each variant has its own. Four to eight are enough for a field: turned and scaled, nobody finds the same one twice.

## morphs

One sculpt can carry its lean, its heavy and its flexed form as sliders, which a game moves while it runs. The recipe needs nothing new: a slider is a name with other values for its parameters.

```venom
pub fn model() needs { Recipe } {
    let bulk = param("bulk", 1.0, min: 0.6, max: 1.5)
    let bone = capsule(0.035, 0.3)
    let belly = ellipsoid(0.08 * bulk, 0.17, 0.08 * bulk).center_at([0.0, 0.02, 0.022 * bulk])
    part("arm", blend([bone, belly], 0.012, cell: 0.004).on(ground()), material: material("skin", .Skin))
    budget(held: true)
}
```

```json
{"name": "model.build", "args": {"base": "r_…", "id": "arm", "path": "recipes/arm.venom", "morphs": {"lean": {"bulk": 0.8}, "heavy": {"bulk": 1.25}}, "requestKey": "arm-1"}}
```

- **What happens**: the build runs the recipe once more for each name and moves the model's own points onto that shape. The triangles, materials, bones and seams stay as they are, and every cheaper level gets the sliders too. Hair of a `coat` goes where its skin goes.
- **In a game** they are ordinary morph targets of the part, as those of `model.mesh`: 0 is the model, 1 the other values. Several add up, so judge two together before a game mixes them.
- **They stay** until a build says `morphs` again, also after a change of the recipe. `morphs: false` lets go of them. Variants get the same ones.
- **What the answer says**: `moves` is how far the furthest point goes and `off` how far the result is from the shape that these values make, both in metres. `folded` counts triangles that turned over. A picture shows the model and each slider at 1.
- **For a joint that bends**, such as an elbow, see `model joint sliders`.
- **What a slider cannot do**: add triangles, parts, holes or fingers. Every part must exist for all values. Where a muscle rises out of nothing, give the model enough triangles there, or choose the middle form as the model and make both ends sliders.

## joint sliders

Bones pinch a bent joint: an elbow goes flat like a hose, and a knee loses its cap. A joint slider puts that right. You sculpt the limb bent at a few angles, the engine finds the one slider that brings the skin there, and the bone fills it by itself as it bends.

A recipe with a parameter that bends the flesh, and a bone at the same place:

```venom
pub fn model() needs { Recipe } {
    let a = param("bend", 0.0, min: 0.0, max: 150.0) * std.f64.PI / 180.0
    let foot: [f64; 3] = [0.0, 0.5 - 0.4 * std.f64.cos(a), 0.4 * std.f64.sin(a)]
    let thigh = limb([[0.0, 0.9, 0.0], [0.0, 0.5, 0.0]], [0.075, 0.055])
    let shin = limb([[0.0, 0.5, 0.0], foot], [0.055, 0.04])
    part("leg", blend([thigh, shin], 0.02, cell: 0.006), material: material("skin", .Skin))
    rig([
        bone("thigh", [0.0, 0.5, 0.0], head: [0.0, 0.9, 0.0]),
        bone("shin", [0.0, 0.1, 0.0], parent: "thigh"),
    ])
}
```

```json
{"name": "model.build", "args": {"base": "r_…", "id": "leg", "path": "recipes/leg.venom", "morphs": {"kneeFlex": {"joint": "shin", "bend": "bend", "angles": [60, 100, 130]}}, "requestKey": "leg-1"}}
```

`joint` is the bone that turns, `bend` the parameter that bends the sculpt, in degrees, and `angles` where to look.

A mesh that did not come from a recipe, such as an imported character, takes its sculpts from stored models:

```json
{"name": "model.morphs", "args": {"base": "r_…", "id": "athlete", "morphs": {"kneeFlex": {"joint": "knee", "bent": {"60": "leg_60", "100": "leg_100", "130": "leg_130"}}}, "requestKey": "knee-1"}}
```

- **Sculpts** need no bones and no matching triangles, only the surface. Three bends are a good number: a small one, a right angle and the widest. Make them from one shape, so that each leads on to the next. They stand where the model stands. If not, `at` is the place of the joint in the sculpts. `mirror: true` uses the sculpts of a left limb for the right one.
- **`pivot`** is the place about which the joint bends, when its node stands elsewhere, such as in the middle of a body. The answer says so if it finds that.
- **The axis** is found by itself when it is x, y or z. Otherwise give `axis`, by the right hand rule.
- **`reach`** is how far the slider goes along the limb: one length, or `[past the joint, before it]`. It fades out towards both ends. Without it, two fifths of the shorter side.
- **Which parts**: all whose skin goes over from one bone to the other there, with their hair and what is joined to them along a seam. `read` and `moved` name them. With a sleeve over the arm, say what the sculpt shows: `skin: ["arm"]`. The sleeve then folds along.
- **The unbent sculpt**: if the model is another shape than your sculpt, such as a hose over the leg, give `straight` too. The model then takes the bend and keeps its own width.
- **What the answer says**: for each bend, how far the skin is from the sculpt in millimetres, `before` with the bones alone and `after` with the slider. `middle` is the usual distance, nine of ten places are closer than `nine`, and `most` is the furthest, which `worst` places. `hidden` is the skin inside the fold that no sculpt can show. It goes along with its neighbours and is held inside the sculpts, and `out` is how far it still comes out at most. A picture shows each bend: the sculpt, the bones alone, and with the slider.
- **In a game** there is nothing to do: the joint fills the slider whenever a clip, IK or a script bends it. `value` is how full it is at each bend: with h = cos(angle / 2) it is (1 − h) / (1.4 · max(0.4, h)), at most 1. Beyond the widest sculpt it stays as it is there. A game that names the slider in `animation.morphs` or as an expression control sets it by hand instead.
- **Export** writes the slider into a GLB as an ordinary shape. Other programs, and a model that is imported again, have to fill it themselves.
- **What it cannot do**: serve two axes at once. A shoulder needs one slider for each way it turns, and they add up. It corrects skin, so a hinge between rigid parts has no use for it.

## layers

`wear` and `dirt` are enough for most things. Use layers when you want to say what lies on what, such as paint over primer over steel:

```venom
pub fn model() needs { Recipe } {
    let drum = material("drum", .Steel, wear: 0.0, layers: [
        layer("primer", preset: .Paint, color: "#8c8a80", except: [on_edges(mm(9.0), strength: 0.75)]),
        layer("coat", preset: .Paint, color: "#2c5f8f", except: [on_edges(mm(14.0), strength: 0.85)]),
        layer("dust", color: "#a3967f", roughness: 1.0, amount: 0.7, on: [on_slope(UP)]),
    ])
    part("drum", cylinder(0.29, 0.88).on(ground()), material: drum)
}
```

- The list goes from the bottom up, at most 6. A layer takes `preset`, `color`, `roughness`, `metallic`, `relief`, `scale`, `seed` and `wear` like a material. Without a preset it is one flat colour.
- `on` says where it lies, `except` where it is gone. Several masks in one of them add up. With neither it covers everything.
- `on_edges(mm(8.0))`, `on_corners` and `on_cavities` take a width. Edges are outer ones, corners inner ones, and cavities are places that see little of the sky. `strength` is the share that is covered: `on_edges(mm(8.0), strength: 0.5)` leaves half of each edge bare.
- `on_below(0.1)` and `on_above(0.6)` count from the model's lowest point, and `width` is how softly they end. `on_slope(UP)` takes faces that look up, `on_slope(FRONT, angle: 30.0)` those within 30 degrees of a side. `on_near("pipe", width: cm(3.0))` follows another part.
- `amount` thins the whole layer. `soft: 1.0` fades where 0 breaks off in chips, `uneven: 0.0` removes the noise and `thick: mm(1.0)` raises it.
- On a large model such as a house, `finish(repeat: true)` lets wide walls and floors repeat a sharp image of their own. A material with layers, `dirt` or `brushed` can not, and turns blurry there. Give wide faces a plain material, whose edges do not wear there, and small parts the layered one. The build says when this happens. `masks` needs every face in one image and turns it off.
- To let an under-layer show around the bare metal, give it the narrower `on_edges`.

Look before you tune: `model.inspect {id, mask: "coat"}` draws in white where a layer lies, `{id, layer: "coat"}` what it looks like alone, and `{id, mask: "edges"}` a mask of the shape. A layer that shows nowhere is reported by the build.

Old brick needs no layer. `material("hearth", .Brick, mortar: "#6b6258", wear: 0.7, dirt: 0.7)`: above 0.2, `wear` rounds the bricks, breaks pieces off and washes out the joints, and `dirt` darkens the joints and leaves clouds of smoke on the wall. `mortar` is the colour of the joints, for this preset only. Soot around a fire is a layer that follows a part: `layer("soot", color: "#120f0d", roughness: 1.0, amount: 0.95, uneven: 0.8, on: [on_near("fire", width: 0.45)])`.

Brushed metal: `brushed: 0.7` stretches highlights along the grain, on every face alike. The previews do not draw it. The game does.

`finish(masks: true)` adds one more texture to the model for a shader of your own: edges in red, corners and cavities in green, height in blue, up in alpha. `edges`, `corners` and `cavities` in `finish()` set how wide they are. Otherwise edges and corners are two hundredths of the model's size and 3 cm at most, and cavities a tenth and 40 cm at most. The answer names the picture as `masks.file`, and an exported file carries it as well. It lies like the model's other textures, so a shader reads it at `p.uv`. Faces with a `shared_material` have no place in it. It costs a texture, so leave it out unless something reads it.

## shared

When several models should share a look, or a surface needs a shader, use a material of the project. Make it once with `material.set` (`guide materials`) and name it in the recipe:

```venom
pub fn model() needs { Recipe } {
    let hull = shared_material("hull", "painted_steel")
    let rubber = material("rubber", .Rubber)
    part("tank", box(2.0, 0.8, 1.2).bevel("all", cm(3.0)), material: hull)
    part("seal", box(2.02, 0.04, 1.22).center_at([0.0, 0.2, 0.0]), parent: "tank", material: rubber)
}
```

- `shared` takes the ID of a Material or a MaterialInstance. Every face with `hull` then uses it. Change it with `material.set` and every model that names it changes in the game, without a new build.
- It takes nothing beside `shared`. Set colour, roughness and shader on the project's material, or on a `material.instance` of it for one model. `wear`, `dirt`, `layers` and decals are painted by the modeler, so they need a material of the recipe's own: give those faces one with `.paint()`, or a thin plate.
- One unit of the texture coordinates is one metre, upright on walls and along the grain where you set one. `repeat: 2` in the project's material therefore shows its image twice a metre.
- The quick pictures show a plain stand-in with its colour, roughness and metallic. `look: "game"` draws the real material, with its images and shader.
- `model.export` writes that plain version too, because other programs do not have the material.

## checks

Every build is measured. `problem` means it is broken or will misbehave, `warning` is probably a mistake, `note` is for your information. Each finding says what it saw, names the parts, and suggests one change. Marks in the pictures show where.

- **Overlap**: also tested through the whole movement of each joint. Move the parts, narrow the limits, or list the part in `touches` when it is meant, like a pin in its hole.
- **Floating**: a part touches nothing. Sink it in a few millimetres with `gap: -0.003`, or set its parent.
- **Size and budget**: `budget(size: size, triangles: triangles)` in the recipe is checked every time. Use it when the size is known.

Findings do not block a build. Leave one alone only when you can say why.

## lint

`scene.lint` finds what a picture of a scene hides. It measures the surfaces that the game draws, of models from recipes, imported ones and primitives alike. `scene.audit` looks at the colliders instead, so a scene wants both.

- `moving`: something goes into another thing while the game runs, with how deep, where, and from which tick to which.
- `inside`: a body that is not fixed stands in something at rest.
- `floats`: a thing hangs less than half a metre above what is under it and touches nothing. Higher up it counts as hung there.
- `buried`: most of it is under the ground.
- `flicker`: two surfaces lie in one plane, look the same way, and somebody on the floor could see them.
- `hidden`: a thing lies in another as a whole.
- `dark`: a lamp stands inside something, its light ends within 5 cm, or nothing is near enough to be lit.
- `texture`: a picture without coordinates, or pulled to more than eight times its length over a fifth of the surface.

Two more only answer when you name them in `kinds`, since much of what they say is meant. `collider` tells how far each collider stands out of what is drawn, so that a player bumps into nothing, or falls short of it, so that they walk into the thing. `coarse` names models with less than an eighth of the texels per metre of the solid things beside them.

At rest it needs nothing but the scene. For what moves, start a run, step it through what you want to see (open the door, work the bellows), and pass `run` with `ticks: [from, to, step]`. `near: 5` then also tells where something passes another thing with less than 5 mm between them.

Two fixed things that stand in each other are only counted, since walls, posts and rocks are built that way and no measurement tells a band across a door from a gate in its frame. Look at them once with `kinds: ["built"], pictures: true`. Parts of one placement, and things that a joint holds together, are never told against each other: the checks of `model.build` do that. Name other pairs that are meant in `allow`.

Work with a baseline in a scene that has old faults: `save: "monday"` keeps what is there, `against: "monday"` tells only what is new or got more than a millimetre and a tenth deeper, and what is solved. A thing that was renamed is found again if the same asset stands within 5 cm.

It leaves out models past three million triangles in sum and pairs whose surfaces are too tangled to follow, such as two dense trees in one place, and says which (`left`, `givenUp`). A character with bones is measured in the pose it was modeled in, and a thing that changes its size during a run is not measured there.

## weapons

Read `model example rifle` or `model example sword` first. Millimetres, off two lines: the bore (or blade) and the trigger.

| | Size |
| --- | --- |
| Carbine | 850 to 900 long, bore to rail top 36, sights 62 above the bore, trigger to butt 300 to 340 |
| Receiver | 36 wide, magazine well 31. Magazine 23 × 62 × 180. Handguard 46, barrel 18, brake 23 |
| Rail | 21.2 wide, notches 5.2 wide and 3 deep every 10 |
| Grip | 31 × 45 × 105, leaning 20° |
| Pistol | 190 × 135 × 32 |
| Sword | blade 750 to 900 × 50 × 6.5, thinning to 2 at the tip. Grip 100, or 200 for two hands, oval |

**Methods.** Almost everything is a side outline extruded along x, or a cross-section extruded along z. Write a helper for each that takes millimetres. Barrel and brake: `revolve`. Blade: `loft` of one section with the same points at every height: edge, shoulder, fuller. Keep a small edge flat (0.5) and end the tip 4 wide. Write its fuller as `edge("fuller", [x, y])` and paint it by that name.

**Hollow it.** Cut one bore through receiver and stock tube, then the well, the port and the trigger slot into it. Bolt and magazine then fit with 0.5 to play and show through the port.

**What moves** (limits from rest): bolt and charging handle `slider` z, 0 to +65. Magazine `slider` along `[0, -1, 0]`, and its top 80 must be straight. Trigger `hinge` x, -10 to 0. A rear sight that folds forward is -90 to 0, a front sight 0 to 90. Sockets: muzzle, grip (accepts hand), optic.

**Mistakes to avoid**
- A cross pin through the magazine well. Put it ahead of the well.
- One dark metal for everything. Near-black hides all the work: use mid grey receivers, one light furniture colour, one accent on controls only.
- Notches over the whole top. Leave a plain spine between two rails.
- Hard bends in a magazine: give the curve 8 steps.
- Grooves longer than the flat between two bevels end in black holes.
- A grip socket that accepts `"hand"` says that it is held, so it need not stand. Without one, write `budget(held: true)`.

**Triangles**: rifle 9,000 to 16,000, sword 4,000 to 7,000.

## vehicles

Read `model example pickup` first. Metres.

| | Size |
| --- | --- |
| Small 4×4 | 4.2 × 1.65 (1.83 over the flares) × 1.8, wheelbase 2.55 |
| Car | 4.4 × 1.8 × 1.45, wheelbase 2.65, belt 0.95 |
| Tyre | radius 0.39 × 0.26 off road, 0.32 × 0.21 on road, 5 to 8 cm of air in the arch |
| Cab | belt 1.1, seat 0.85, wheel rim 0.35 across at 28°, walls 0.055 |

**One shell, then cut it up.** Extrude the whole side outline, `slice` both sides above the belt so the cab leans in, and bevel. Cut the cabin, bed and arches out. A door is `shell.intersect(line.offset(-0.005))` and the body is `shell.cut(line)`: skin, thickness and gap always fit.

**Glass** is a 6 mm skin: the cabin shape inset 18 mm, minus the same inset 24 mm, intersected with each window.

**What moves**: wheel `spin` x, child of a hub with a `hinge` y, ±32. Right door `hinge` y at the outer skin, 0 to 65, left door -65 to 0. Tailgate `hinge` x, 0 to 90. Steering wheel `hinge` about its tilted column, -180 to 180.

**Drive it**: `place: {"as": "truck", "drive": true}`, then play: W A S D, Space brakes, F opens the doors, and a camera follows. `model driving` has the rest.

**What makes it real**: flares wider than the body, a recessed nose with lamps built in layers, axles and rails below, seats and dashboard, shut lines, a lighter roof. Tyres need cut lugs and rims need depth.

**Mistakes to avoid**
- Paint a cutting tool only when the opening is of another material, such as a black grille. Otherwise its rim takes what it cuts.
- A placed model has room for 32 pieces: one for each material of each moving part and of all that is fixed together. `too_many_pieces` names the line to change. Give wheels two materials and doors three.
- A mirror arm that starts on the window hangs in the air. Start it below the belt.
- One automatic collider fills the cab. Pass the chassis a list of boxes: `collider: [floor, bonnet, roof, ...]`.
- Dirt above 0.1 on body paint looks like mould.

**Triangles**: 40,000 to 60,000 for one you drive, a third of it in the wheels. 8,000 for traffic.

## driving

`place: {"as": "truck", "drive": true}` in `model.build` makes a game you can drive at once. It sets up:

- the `vehicles` plugin on the body, in its `PluginData`: tires, brakes, a motor, and springs chosen from the weight so that it stands as modelled
- the script `vehicle`, which turns and steers the wheels, bound to the body in its `Driver`
- keys: `moveY`, `moveX`, `brake` (Space) and `doors` (F). The answer says which keys, if those were taken
- a camera that follows, if the game script was still empty

**What the model needs**: wheels are parts with `spin` about x, on the body or on a hub with a `hinge` about y, which then steers. Wheels behind those that do not steer turn the other way. At most 12. A steering wheel with a hinge that turns both ways goes along. Doors are upright hinges with one limit at 0.

**Place it again** after every change to the model. It goes on driving without `drive`, and takes the new numbers. `"drive": false` makes it stand on its own wheels again. Scripts and settings that you changed stay. `false` drops the settings, and a notice lists them.

**Tune it** in `Driver.bindings.vehicle.params.tune`: `power` and `brakes` are 1 as made and 2 at most, `steering` 1 at most, `top` is the highest speed in metres per second. `bounce` is how stiff the springs are, in swings per second: 1.6 as made, 0.8 for a soft old car, 4 to 6 for a machine with solid tires, such as a forklift. `player: false` parks a car. Only the first car listens to the keys. All of these also go into the build, `"drive": {"bounce": 5, "top": 4}`, and are kept when it is placed again. A new `bounce` needs that, since the springs are made then. In `PluginData["vehicles.Vehicle"]`, `abs`, `traction`, `stability`, `steerRate`, `terrain` and `wetLoss` are yours too. Other values there follow the model until you change one. Say in the recipe what the real car weighs, with `mass` on the body, doors and wheels, since a recipe draws sheet metal thick. The springs, motor and brakes are chosen for that, or for the `Body.mass` you set in the scene. Place it again after a change. Never edit `params.car`, which is written again.

**Your own rules.** Keep the camera call in the generated script, `follow(mut f, mut s.heading, "truck", [1.8f32, 1.8f32, 4.5f32])`. Its last argument is the vehicle size in metres. The optional `distance` and `height` use car lengths and heights, and `fov` uses degrees. Tune a door with `f.tune_joint` and the motor limits returned by the build.

**Let something else drive.** Set `player: false` and give the body a second behavior with `plugins: ["vehicles"]`. Reuse the typed `Request` record from the generated vehicle behavior. Each tick, call `vehicles.call(mut f, "drive", "drive", Request { target: id, throttle: 0.4f32, steer: 0.0f32, brake: 0.0f32, park: 0.0f32 })` on `f.plugin("vehicles")`. The generated behavior still poses the wheels and doors from telemetry.

**On a hill** it is placed as steep as the ground under its wheels, and its handbrake holds it.

**It cannot be scaled in the scene.** Make the recipe larger or smaller.

## furniture

Read `model example desk` first. Metres.

| | Size |
| --- | --- |
| Table, desk | top 0.74 to 0.77 high, knees 0.61 high × 0.58 wide |
| Chair | seat 0.45 high × 0.45 deep, back to 0.85 |
| Armchair | 0.8 × 0.85 × 0.85, seat 0.42, arms 0.62 |
| Boards | sides 0.022, rails 0.018, drawer box 0.011, top 0.032 |
| Gaps | 1.5 mm round each drawer and door |

**Build it like a joiner.** Every board is its own box, bevelled 2 mm, sunk 3 mm into its neighbour: wood grain runs along its longest side, or as `.paint(oak, grain: .Some(.X))` says. Write one function for a frame with panels, and one `drawer(name, x, bottom, height, width)` that returns a part. Take each front from its opening, less the gap.

**Methods**
- Raised panel: `loft` from the full rectangle to a smaller one 8 mm up, with `axis: "z"`. A bevel cannot make the wide slope.
- Mouldings: `bevel` with `curve: -1`. Knobs: `revolve`. Handles: `sweep` along a `spline` that bulges past its ends.
- Seat cushion: `box(0.6, 0.16, 0.58).bevel("vertical", 0.05).bevel(["top", "bottom"], 0.035).subdivide(2)`. Without the second bevel it is a throw pillow. Subdividing shrinks corners, so inset piping by 1 cm and round it 0.085.

**What moves**: drawer `slider` along `[0, 0, -1]`, from 0 to its length less 0.12. A door on the right (+X) is `hinge` y, -105 to 0, one on the left 0 to 105. Put the pivot on the outer edge, 4 mm in front of the face, or the leaf cuts into its frame.

**What makes it real**: drawers with a hollow box inside, a shelf behind the door, dividers that show at the front, a plinth or feet, a back that is finished too.

**Mistakes to avoid**
- Looking only at the closed piece. Open everything in `poses`: that is where missing sides show.
- `loft` starts at the heights you give. Other solids are centred, so mixed panels end up shifted.
- One brown for all. Give panels a lighter wood than the frame, and the top another material.
- `leather` shows dark clouds on large fields. Use `scale: 0.35` and `dirt: 0`.

**Triangles**: 10,000 to 15,000 with drawers, 3,000 to 6,000 for a chair.

## buildings

Read `model example cottage` first. Metres.

| | Size |
| --- | --- |
| Door | 0.9 to 1.0 × 2.1, step 0.15 |
| Rooms | floor to beam 2.3, walls 0.2 timber, 0.3 to 0.5 stone |
| Window | sill 1.0 above the floor, panes 0.4 × 0.8, bars 0.06 |
| Roof | tiles 45 to 55°, slate 30 to 40°, past the walls 0.3 |
| Tile | 0.24 × 0.37 × 0.024, showing 0.27 |
| Timber | posts 0.17, braces 0.15, 0.03 proud of the plaster |

**Parts**: `walls` with all that is fixed, `roof`, and each door. A separate roof can be hidden to look inside.

**Methods**
- Wall: draw the outline with its holes, `extrude` by the thickness, and turn it to its side. One function takes the outline, windows and timbers.
- Slope: lay it flat with the ridge at z = 0, tile it, then tip it by the pitch. Tip each tile by asin(thickness / shown) so it rests on the next.
- Tiles, shingles, leaves: `scatter([tile_a, tile_b], places, seed: seed, turn: turn, shift: shift)`. A loop that turns and paints 800 tiles one by one passes the limit of 5,000 nodes.
- Trim only the tiles a chimney or dormer touches. Cutting them all is slow.

**What moves**: door `hinge` y. Hung on its -X side it opens outward at 0 to 95, on +X at -95 to 0. Pivot in front of the leaf.

**Colliders**: one plain box for each piece of wall, floor and roof, 1 cm apart. Boxes that overlap melt into one hull, and that closes the doorway. So does `auto`.

**Look inside** with `section` through the door and the hearth. A plinth across the doorway and a wall behind the fireplace opening show in no outside view.

**Mistakes to avoid**
- Braces that end in plaster look painted on. Run them into a post.
- Everything level and equal. Vary width, depth and angle by 1 to 5% with `random("7")`.
- Flat glass on the wall. Set it 6 cm back, with frame, sill and bars.
- Ivy drawn by hand. `vine` grows it around the windows: `model vines`.
- Open eaves. Add boards under the tiles, rafters, and bargeboards.

**Triangles**: 60,000 to 90,000 to walk into, half of it tiles. 5,000 in the distance.

## creatures

Put these four code blocks in order inside `pub fn model() needs { Recipe } { … }`.

For animals, birds and cartoon figures. Read `model example duck` first: it has everything below. People and armour are in `model characters`, surfaces in `model shading`.

**1. Measure.** From the photo write down the height and, as shares of it: where the head, neck, belly and feet are, how wide and how deep the body is, how big the head, the eyes and the feet are. A front view gives widths only, so guess depths from the kind of animal. Use the real height in metres.

**2. One body.** Blend 3 to 6 soft forms, each a bit too large where it goes into the next, and give it an even skin:

```venom
let fur = material("fur", .Plain, color: "#884322", roughness: 0.8)
let body = blend([
    ellipsoid(0.36, 0.5, 0.34).center_at([0.0, 0.34, 0.0]),
    limb([[0.0, 0.5, 0.0], [0.0, 0.62,-0.01], [0.0, 0.7,-0.03]], [0.13, 0.09, 0.08]),
    ellipsoid(0.19, 0.18, 0.21).center_at([0.0, 0.74,-0.03]),
], 0.08).reduce(9000).paint(fur)
```

The radius of `blend` is how wide the fillet between two forms gets, and `radii` gives each form its own (`model forms`). Tail, ears and thick legs belong in the same blend, thin or hard things do not. If a small head on a big body looks faceted, `reduce` to more. Compare `front` and `right` with the photo (`reference`) now, before anything else.

**3. The coat.** `paint` takes a shape as the region: what lies inside it gets the color, with a clean curved border and no step. Later ones win.

```venom
let cream = material("cream", .Plain, color: "#eadfca")
let orange = material("orange", .Plain, color: "#ce6523")
let coat = body
    .paint_inside(cream, ellipsoid(0.3, 0.6, 0.3).center_at([0.0, 0.32,-0.16]))
    .paint_inside(orange, ellipsoid(0.08, 0.1, 0.1).center_at([0.09, 0.71, 0.0]).mirror(.X))
```

Push the region into the body from the side where you want the patch. A box makes a straight border, an ellipsoid a round one, a `limb` a stripe, a `blend` anything. Each color needs a material of its own.

**4. Eyes.** One small ball for each, from `ellipsoid(d, d, d)`, set into the skin until a third of it shows, less in a flat face, or it bulges. Add it after the coat:

```venom
let eye = material("eye", .Plain, color: "#241d18", iris: "#6b4322", surface: surface(.Eye, iris: 0.24))
part("body", coat.add(ellipsoid(0.03, 0.03, 0.03).center_at([0.065, 0.765,-0.088]).mirror(.X).paint(eye)))
```

They look to the front by themselves, or outwards on the side of a head. `color` is what lies around the iris: white for people and cartoons, dark for most animals. `pupil: 0.7` opens the pupil wide, as an owl's or a cat's at night. See `model shading`.

**5. Beak, wings, feet** are parts of their own, so they can be hard or thin.

- Beak or horn: `loft` of 4 or 5 ellipses with `smooth: true, axis: "z"`, the last one tiny, then `.turn(.Y, 180.0)`, because lofts run to the back. An upper and a lower half that open need two.
- Wing or flipper: a flat `ellipsoid`, or `limb(points, radii, flat: 0.3)`, blended with a few long feathers. `flat` thins an upright limb from front to back, so turn a flipper at the side by `.turn(.Y, 90.0)`. Lay it against the body, sunk in a little.
- Webbed foot: an `outline` through the toes with `curve` between them, extruded 5 mm, blended with one thin `limb` for each toe. Paws are 4 ellipsoids in a blend.
- Fur, feathers and scales are a `coat` on the part, see `model coats`. A mane: thick locks, `limb` with a thin end, 6 to 20 in a small `blend`, with the family `hair`.

**6. Bones** go through the middle of what they move, parents first: hips, spine, neck, head, tail, then `mirror: true` pairs for wing, thigh, shin and foot. A soft part bends by itself. `part("beak", shape, bone: "head")` is carried whole. Give a bone that only carries whole parts `radius: 0`, or it drags the skin beside it along. A part and a bone cannot share a name. Draw knees and heels slightly bent, or name a `pole`. Feet go below the middle of the belly, or the checks say that it tips over.

```venom
rig([
    bone("hips", [0.0, 0.45, 0.0], head: [0.0, 0.2, 0.0]),
    bone("neck", [0.0, 0.68,-0.02], parent: "hips"),
    bone("head", [0.0, 0.74,-0.13], parent: "neck"),
])
clip("look", [track("head", [
    pose(0.0, rotate: [0.0,-25.0, 0.0], ease: .Smooth),
    pose(1.0, rotate: [0.0, 25.0, 0.0], ease: .Smooth),
    pose(2.0, rotate: [0.0,-25.0, 0.0]),
])], seconds: 2.0, loops: true)
```

**7. Move it.** Turns are about the model's axes at rest: `[x, 0, 0]` looks up, `[0, y, 0]` aside, `[0, 0, z]` leans. Every key says something, `rotate: [0, 0, 0]` for rest. On the right side (+X) a positive z lifts a wing, on the left a negative one. For a walk place the ankles with `reach` on the shins and the toes with `aim`, so that feet stay on the ground while the hips sway. Lift a foot by a tenth of the leg: a joint folded past 90° creases. The `walk` of the duck can be copied: change the numbers, not the method.

**8. Look.** `{"view": "right", "clip": "walk", "time": 0.2}` at four moments, each bone bent far, and at last `look: "game"` from `hero` and on the head.

**Mistakes to avoid**
- Balls stuck together. If a joint between two forms shows, raise the blend radius or overlap them more.
- Everything round. Real animals have a flatter back, a keeled chest, a brow. One more ellipsoid does it.
- Eyes too high, small or flat to the front. They sit at half the height of the head or below.
- Fine texture instead of form. `displace` last, and only where a shadow should fall.

**Triangles**: 15,000 to 30,000.

## characters

Read `model example guard` for armour, `model example ranger` for cloth. Metres.

| | Size |
| --- | --- |
| Heights | total 1.8, shoulder 1.42, hip 0.92, knee 0.5, ankle 0.1 |
| Arm | shoulder to elbow 0.29, to wrist 0.55, to fingertip 0.73 |
| Shoulders | joints 0.43 apart, hips 0.2 |
| Heads tall | 7.5 real, 6 heroic, 4 cartoon |

**Order**: joints as constants, body with `blend` and `limb`, clothes, bones, bend, and only then detail. Draw an arm hanging straight down, then swing it out 40° with one helper that bones use too.

**Soft or hard.** Skin and cloth: one blended part, bent by the `rig`. Metal, helmets, boots and shields: `part("bracer", shape, bone: "forearm")`, carried whole. One part per bone: a scene tells 32 pieces apart, one for each material of each part.

**Methods**
- Plate: `loft` of a keeled outline at 5 or 6 heights, `smooth: true`. The same rows, 5 mm larger, cut to a band, make trim that always fits.
- Joints: a full cup at elbow and knee hides the gap at every angle.
- Quilting: a `limb` whose radius swells every 3 cm.
- Hair and plumes: 7 thin limbs in a small `blend`. Bumps on one thick shape look like crumpled paper.
- Fingers: `blend` at 0.007 with `cell: 0.004`, then `reduce`.

**What moves**: elbow and knee bend about the axis across the limb. Put hands and feet in place with `reach` on the forearm or shin, `pole` for the elbow or knee, and turn heads with `look`. Bone turns are about the model's x, y, z at rest: +x lifts a leg forward. In clips, key both arms from the first frame, or they stay out in the modelling pose.

**Mistakes to avoid**
- Clips nobody looked at. Draw the held pose and the middle of each move.
- Rigging late. Plates that touch at rest cut in when bent. Try elbow 110, thigh 40, knee 60, and see it from behind.
- A skirt narrower than the thighs. Flare it, and open it in front.
- A shield on the elbow. Hang it 0.12 outside the forearm, or the arm comes through.
- `bend(.X, angle)` curls what runs along x. For an upright shield that is its width. The middle stays, and `hold: 0` keeps the low end, as on a horn.

**Triangles**: 25,000 to 40,000 in cloth, 80,000 in full plate.

## baking

Give a cheap mesh the look of a detailed one. Rays go inward from every texel of the cheap surface, and what they meet on the detailed one ends up in the cheap one's normal, colour, roughness, metal and light maps.

```json
{"name":"model.bake","args":{"base":"r_…","id":"statue_game","high":"statue","low":"statue_low","size":2048,"requestKey":"statue-bake"}}
```

For a cheaper version of the same model you do not need this: `finish(levels: [far(1500, maps: 512)])` makes the mesh, the layout and the maps in one step (guide `model levels`). Bake when the cheap mesh is one you made yourself, or when several detailed models become one.

1. **Both must lie over each other.** `high` is a model, a level of one, a mesh in lists, or a list of up to 8 of these. `low` is any one of them. Neither changes. The result keeps the parts, joints, skin and clips of `low`.
2. **Look at `rays` and `advice` first**, then at the pictures: detailed, cheap with its maps, and the distance. `worst` names the places where most rays failed, and two of them are in the pictures.
3. Change what `advice` says and bake again. Usual causes:
   - `missed`: the cheap surface stands where the detailed model has nothing, or further away than the rays go. Raise `extrude` (outward) and `reach` (inward), both in metres. Without them each place gets half again the gap that is there.
   - `beyond`: a horn, a strap or a nose sticks out further than the rays start. Raise `extrude`, or give the cheap mesh a few triangles there.
   - `back`: the detailed model is open or its faces look inward.
   - `steep`: one flat cheap face stands for a sharp corner. Give the cheap mesh a hard edge or a bevel there.
   - `layout`: two places share texels. `uv: "new"` lays the cheap mesh out again.
   - `texels`: the maps are too small for the size at which the model will be seen. `sharpTo` is that size in pixels.

- A normal map bends light, not the outline. Spend triangles on the outline and on what is thicker than a finger, and leave the rest to the map.
- Keep the normals of the cheap mesh smooth. A hard edge needs a seam in the layout, which `uv: "new"` makes.
- Parts with equal names in both models go together, so a door does not end up on its frame. `match: false` turns that off.
- `maps: ["normal"]` keeps the colours of the cheap model. `"ao"` adds the shade that the detailed shape throws on itself. The game already darkens corners that it can see, so use it for depth that is only in the maps.
- `files: ["curvature", "thickness"]` writes more maps as pictures for a material of your own. Those in metres, or one over metres, have 16 bits and say in `range` what black and white mean.
- `to: "vertices"` puts the colours into the corners of the mesh and needs no texture. Good for things that stay small or far away. It cannot hold anything smaller than a triangle.
- `slots` bakes only some materials of the cheap model. Glass, leaves, hair and materials of the project always keep their own.

## export

One GLB beneath `dist`, for other programs. It works for recipes and for imported models.

```json
{"name":"model.export","args":{"id":"chair","path":"dist/chair.glb","budget":{"triangles":20000,"bytes":3000000,"maxTexture":1024},"requestKey":"chair-glb"}}
```

**Say what the file may hold.** There is no budget unless you give one. With `triangles`, `vertices`, `bytes`, `materials` or `bones` in it, a file that holds more is not written: the error `over_budget` has the excess in `over`, the costliest parts, images and levels in `costs`, and what to try first in `fix`. `maxTexture` is different. It halves larger images until they fit, in the file only. A start for one model, to be shared out if many are on the screen:

| For | triangles | bytes | materials | bones | maxTexture |
| --- | --- | --- | --- | --- | --- |
| a web page | 50000 | 3000000 | 4 | 60 | 1024 |
| a phone, main figure | 15000 | 2000000 | 2 | 60 | 1024 |
| a phone, small thing | 2000 | 300000 | 1 | 0 | 512 |
| a PC, main figure | 100000 | 30000000 | 8 | 150 | 2048 |
| a PC, small thing | 10000 | 5000000 | 3 | 0 | 1024 |

**Read `contents`.** It counts what a reader finds in the file:

- `triangles` and `vertices` as shown, so a mesh that three parts share counts three times. In `stored` it counts once, with the cheaper `levels`.
- `bytes`: `geometry`, `levels`, `textures` with each of the `images`, `animation`, and `other`, which is text.
- `mesh`: `flat` triangles without area, `open` edges with one face, `crowded` edges with more than two, and `doubled` triangles that lie on another one and face the same way, which flickers. `worst` names a part for each. Cloth, leaves and cards are open on purpose. A recipe's solids are closed.
- `uv`: triangles `outside` the image, and the `shared` part of the image that several faces show although it holds painted shadows. `of` names the materials.
- `texels` for a metre: a twentieth of the surface has fewer than `least`, half has fewer than `middle`. 500 is plenty for a thing in a room, and 1000 for one in the hand. `coarsest` is the material to look at first.

**Too large?** In this order:

1. `level: 1` writes a cheaper version alone, if the recipe has `levels`. `levels: false` leaves them out.
2. `maxTexture`. Half the edge is about a quarter of the bytes.
3. `compress: true` packs meshes and clips to about a quarter, and images a little. The reader needs `EXT_meshopt_compression` and `KHR_mesh_quantization`, which most web viewers and this engine have and many editors do not. `compressed.moved` is the most that a point moves, in metres, and never more than 0.00005.

- Surfaces with a map of normals get tangents, so that light bends the same everywhere. `tangents: true` gives them to all surfaces with an image, `false` to none.
- In a recipe's file every part has `mass` in kilograms and `centerOfMass` in its own space in its `extras`, beside its `joint`.
- An imported model goes out as the game has it, with its nodes, skins, blend shapes and clips. `level` chooses one of its levels. `notices` says what a file cannot hold, such as wind.

## library

Do not model a bolt, hinge, handle, wheel or pipe yourself. `model.parts {"query": "door handle"}` finds one, with a picture. `model.parts {"entry": "stock.hinge"}` gives its parameters, ranges and the line to copy.

```venom
pub fn model() needs { Recipe } {
    let stock = use("stock@1")
    part("frame", box(0.6, 2.0, 0.08).on(ground()))
    part("hinge", stock.hinge(height: 0.08).shift([0.3, 1.2, 0.0]), parent: "frame", touches: ["frame"])
    part("bolt", stock.bolt(size: 0.01).on(point([0.1, 0.02, 0.0])), parent: "frame")
}
```

An entry is an ordinary shape, or an assembly whose moving pieces become parts of their own: `hinge` and `hinge_leaf`. A model keeps the library version it was built with, in every revision. `model.build {id, update: true}` takes the newest.

Save the following library as `parts/fence.venom` inside the project. The library line declares its stable ID, its Venom receiver type, a three-part version and the license. Each entry starts with a JSON comment and ends at `// end`. Define shared helpers before the first entry.

```venom
// library {"id":"fence","type":"Fence","version":"1.0.0","license":"MIT","about":"Fence pieces"}
@derive(Copy)
pub struct Fence {}

// entry {"name":"post","about":"An oak post","tags":["wood","garden"],"params":{"height":{"value":1.2,"min":0.4,"max":2.5}}}
pub struct PostSize { height: f64 = 1.2 }
pub fn Fence.post(_f: Fence, size: PostSize = PostSize {}) -> Shape needs { Recipe } {
    box(0.09, size.height, 0.09).on(ground()).paint(material("oak", .Wood))
}
// end
```

An entry returns a shape or `assembly(…)` and leaves `part` and `param` to the calling model. Look with `model.parts {path, entry: "post", params}` at the smallest, the usual and the largest values. Then `kit.apply {path}` installs it, and `use("fence@1")` works in every recipe of the project. Raise `version` with every change. `kit.bundle` carries it to another project. A big recipe is best split this way too.

## together

Several agents can work on one model at once. Each opens a session on its own branch with `session.open {project, from: "main"}` and builds the same `id`. Agree who does which parts. Then, from the branch that collects the work:

```json
{"name":"branch.merge","args":{"base":"r_…","from":"task-knobs","requestKey":"merge-1"}}
```

Models merge by finished part, not by line. Different parts, or different lines of one part, merge by themselves, and a changed parameter reaches the other side's parts. `details.models` lists what came from `ours`, `theirs` or both (`combined`). Look at the merged model: two good halves can still collide, so read its `report`.

If both sides changed one thing in different ways, nothing is saved and `model_conflict` lists each item with what either side did. Choose:

```json
{"choose": {"cabinet": {"knob": "theirs", "param:width": "ours"}}}
```

`"ours"` is the branch you merge into. `{"cabinet": "ours"}` settles every conflict in that model. Items are part names, `param:…`, `material:…`, `clip:…`, `asset:license`, `asset:author` and `asset:distribute`. Settle a `param:` first: often the parts follow it.

Usually the merged recipe makes the merged model. If two rewritten recipes cannot be joined, one stays and the other side's things are stored beside it, listed under `kept` and by `model.inspect {id, what: "recipe"}`. They survive later builds until the recipe's own version of them changes. Write them into the recipe when you next edit them.

## sizes

From one to the next at `scale: 1`, in millimetres. `scale: 2` doubles it.

- steel, silver, brass, bronze, copper, gold: brush marks 0.7
- stainless: brush marks 0.5
- gunmetal, titanium: brush marks 0.6
- iron: dents 17
- aluminium: brush marks 0.9
- rust: flakes 28
- paint: ripples 3.5
- plastic: grains 1.1
- rubber: grains 2.4
- carbon: tows 3.2 across, and the twill repeats after 4
- wood: year rings 8.5 on a board 120 wide
- oak: year rings 5.5 on a board 120 wide
- walnut: year rings 7.5 on a board 120 wide
- leather: pebbles 3.6
- fabric: threads 2.1
- ceramic: pools of glaze 30
- concrete: sand grains 3.5
- stone: chips 34
- brick: bricks 225 long and 75 high with their joint
- skin: lines 3.2
- bone: grooves 4.5
- plaster: trowel sweeps 160
- rooftile: tiles 165 wide in courses of 100
- foliage: leaves 24

`relief` has sizes of its own, whatever the `scale`: `cast` 4.5, `sand` 1.8, `hammered` 16.

A texture shows what is at least four texels large. Threads, tows, pebbles, leaves and the lines of skin grow up to 3 times and a relief up to 4 times until they are. `texture` in the answer of a build says so when they are 1.5 times as large or more, or when a pattern is lost that the material needs or whose `scale` you set.

## shapes

All shape methods return a new shape. Dimensions are metres. Y points up and the front faces −Z. When sweeping an outline, its x axis points right along the path and its y axis points up. For example, `rect(0.1, 0.02)` on a level path produces a flat strip 0.1 m wide. On a path starting vertically, the strip's x axis stays on the model's x axis.

## edges

Use named surfaces to keep bevels and shells stable through edits. Request `model.inspect {id, what: "surfaces", part}` to read names, lengths and corner angles. A convex edge loses material when bevelled. A concave one gains it. Use `curve: 0.0` for a straight chamfer, `curve: 1.0` for a rounding or fillet, and `curve: -1.0` for a hollow or bead. A single segment makes a flat chamfer.

```venom
pub fn model() needs { Recipe } {
    let block = box(0.2, 0.08, 0.15).bevel("all", 0.006)
    let bore = cylinder(0.02, 0.12)
    let rim = edges(between: ["top", "bore"])
    part("block", block.cut(bore, label: "bore").bevel(rim, 0.002))
}
```

Bevel the large form first. Then cut smaller holes and bevel their rims by the labels of the cuts. The width of each bevel must fit the faces beside it. For an internal corner use `.bevel("concave", 0.01, curve: 1.0)`.

## joints

A positive angle about `UP` turns the front toward the left by the right-hand rule. Measure limits from the modelled pose and inspect both endpoints with `poses`. A scalar on a ball joint leans about x. Use a clip with `rotate: [x, 0.0, z]` to lean in another direction. A clip moves an unjointed part around its nearest ancestor joint, or the origin if none exists. Parts attached to a placed, articulated assembly follow its runtime bodies. Give a moving part a joint or attach it to its moving parent.

`screw(UP, neck.at("top"), 0.004, limits: [0.0, 1800.0])` rises 20 mm in five turns. A placed screw uses a hinge, a slider, an intermediate body and the generated `turn_screws` function. The returned game script shows where to set a speed in radians per second. The slider follows the rotation with one tick of delay. An axial push alone leaves the screw angle unchanged.

`model.build {id, place: {as: "door_1", at: [0, 0, 2]}}` groups rigidly connected pieces into bodies. The base is fixed unless `fixed: false`. Joint IDs take the form `door_1.leaf`. Read the angle in radians and travel in metres from `f.joint` in a game script. Send a typed patch with `f.tune_joint`. A joint can start with `physics: [setting("motorSpeed", 1.0f64), setting("maxTorque", 20.0f64)]`. A zero motor speed with positive torque holds an angle. Use `maxForce` for a slider. A spring takes stiffness, damping and its rest angle or travel. Release a holding motor when the spring takes over.

The build reports resistance under `holds` and mass estimates under `weighs`. Solid volume and the material preset determine the estimated mass. For a hollow object use `part("door", shape, mass: 32.0)` to specify kilograms at model scale. A scene override of `Body.mass` takes priority. Repeat `place` with just `as` to update an existing placement. The result lists conflicts with manual scene edits.

See `model reach` for rods that extend between parts and `model linkage` for joints that follow one another.

## materials

Quick previews show colors in the sun of a new project. Test the installed model in its scene with the intended light. For metal, provide a reflection probe covering the room or a sky image. Placement adds a probe to an empty scene. Transparent glass and materials with opacity below 0.6 can use an explicit shadow setting. See `model shading` for skin, hair and other special surfaces and `model coats` for geometric fur and feathers.
