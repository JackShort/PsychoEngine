# Recipe API

A recipe is plain JavaScript for one model, without clock, imports, regex or `Math.random`. Metres and degrees. Y up, front -Z, right +X.

Every method returns a new shape: `s = s.bevel(...)`. Arguments go in order or by name: `cylinder(0.2, 1, { axis: "x" })` is `cylinder({ radius: 0.2, height: 1, axis: "x" })`. `name=value` is a default. A point is `[x, y, z]` or `{ y: 1 }`. Parts and lists work as shapes.

Limit: 100 million steps. A turn of a loop or a call of your function takes 1 or 2, `Math.sqrt` or `push` 50, `random` 100, `vec` 800, `box()` 2000.

## model

- `params({ name: { value, min, max, options, about } })` returns the values. Once.
- `part(name, shape, { parent, joint, material, sockets, collider="auto", touches, decals, bone, mass })` Parts are for what moves. `mass`: kilograms, if not solid material. `parent` defaults to what it was placed on or hinged to. `touches` lists parts it may overlap. A `gap` below 0 adds its support.
- `part(name, shape, { coat: "fur" })` or feathers down scales shingles leaves straw: `coat: { kind, length, width, cover, lift, bend, flow: "back", on, bare, vary, color, tip, triangles }`, or a list. The paint below gives the color. See `guide "model coats"`.
- Joints: `hinge({ axis, at, limits })`, `slider(...)` alike, `spin({ axis, at="center" })`, `screw({ axis, at, pitch, limits })` (metres a turn), `ball({ at, lean })` either way. `axis` is `"x"` or a direction. Model it at joint value 0. `physics: {}` passes extra settings.
- `at` is a spot: `other.at("top")`, `spot([0, 1, 0], "front")`, a point, or `"bottom"` of the part itself.
- `sockets: { muzzle: "front", rail: { at: spot, accepts: ["scope"] } }`
- `collider`: auto, box, sphere, capsule, hull, hulls, none, a simpler shape, or a list that does not overlap.
- `clip(name, { seconds, loop=false, tracks: { part: [[time, value, ease="linear"], ...] } })` Values are in the joint's units. Without one: `{ time, move, rotate, scale, ease }`, turning x, y, then z about [0, 0, 0] or the jointed part above. Eases: linear smooth step.
- `rig([{ name, parent, head, tail, radius, mirror }], { skin: [parts] })` Bones, parents first. `head` defaults to the parent's tail. `mirror: true` makes `arm_right` at +X and `arm_left`, children too. It skins parts without a joint. `radius` limits a bone's reach, 0 bends no skin. `part("helmet", shape, { bone: "head" })` carries it whole. `bone: "arm"` gives the +X half to `arm_right`, the rest to `arm_left`.
- Clip tracks take bones too. A key has `rotate`, or `{ time, reach: [x, y, z], pole }`, which puts the end of a forearm or shin there, elbow or knee toward the direction `pole`. `aim: point` points a bone's tail, `look: point` a head's front. `roll` turns about its length. Between two reaches a foot stays while the hips move.
- `budget({ triangles, materials, size: [x, y, z], held })` warns when over. `held: true`, or a socket that accepts `"hand"`: it need not stand.

- `assembly(base, { leaf: { shape, joint, parent, material, sockets, collider, touches, decals, mass } }, { sockets, ... })` is one shape of moving pieces. Place it, then `part("door", it)` makes `door` and `door_leaf`. `parent` is a piece or `"base"`. Reshaping fuses it.
- `const stock = use("stock@1")` gives ready shapes and assemblies: `stock.bolt({ size: 0.01 })`.

## materials

- `material(name, preset?, { color, roughness, metallic, wear=0.15, dirt=0.15, opacity, shadow, glow, strength, scale=1, seed, relief })` Colors are `"#8a5a2b"`, also `glow`; `strength` its brightness. `scale` is the pattern's size. A preset's name uses it. `material(name, { shared: id })` alone uses the project's material `id`.
- Presets: steel stainless gunmetal iron aluminium titanium chrome silver brass bronze copper gold rust paint plastic rubber carbon wood oak walnut leather fabric glass ceramic concrete stone brick skin bone plaster rooftile foliage. None: a flat color: `color`, else one that a whole word of the name says (`red_door`, `cast_iron`), else grey.
- Patterns have real size. Grain runs along a piece's longest side, so make planks boxes, or set it: `.paint(oak, { grain: "x" })`. `relief`: `"cast"`, `"sand"` or `"hammered"`, no triangles. `wear` bares edges, `dirt` fills corners. 0 new, 0.4 used, 0.8 derelict.
- `layers: [{ preset: "paint", color, except: { edges: mm(8) } }]` lays coats over a material. Masks: `edges corners cavities height slope near`. See `guide "model materials"`.
- `finish({ wear, dirt, detail: { body: 2 }, atlas, bake=true })` for all. `detail` sharpens a part, `atlas`: texture size. `levels: [2000, { triangles: 300, maps: true }]` sets the versions for far away (chosen if left out).
- Signs and text: `part("door", shape, { decals: [{ text: "UNIT 07", at: "front", size: 0.1 }] })`, or `image: "logo.png"`, or a `sign`: stripe hazard arrow warning circle panel screw vent. `size`: height or `[width, height]`. Also `offset: [right, up]`, `angle`, `color`, `glow`, `strength`, `depth` engraves (below 0 raises). `at` is a spot.

## solids

Centred on the origin. Round shapes take `axis="y"` and `segments`.

- `box(width, height, depth, { round=0 })` or `box({ from: [x, y, z], to: [x, y, z] })`, `wedge(width, height, depth, { lip=0 })`, low in front
- `cylinder(radius, height, { top })` `top`: far radius, 0 for a cone
- `tube(radius, wall, height)`, `sphere(radius)`, `capsule(radius, height)`, `torus(radius, tube)`
- `extrude(outline, height, { axis, taper=1, twist=0 })`
- `revolve(outline, { axis, angle=360 })` Points: `[distance from axis, position along it]`.
- `sweep(outline or radius, path, { scale: [1, 0.5], twist, segments })` `rect(wide, thick)` lies flat on a level path. `segments`: steps in a bend, a spline span and a turn of `twist`.
- `loft([[outline, height], ...], { smooth, axis })` at those heights
- `mesh(points, faces, { names, crease })`
- `union(...)`, `hull(...)`

## soft forms

- `blend(shapes, radius, { minus, cell })` melts shapes together and `minus` into them. Paint shapes first. Closer than half the radius fuses. `cell`: smallest detail kept.
- `ellipsoid(width, height, depth)`
- `limb(points, radii, { flat=1 })` a round-ended tube, one radius a point
- `rock(width, height, depth, { seed=1, faces=14, worn=0.5, rough=0.5, triangles=3000 })`

## outlines

- `rect(width, height, { round })`, `circle(radius)`, `ellipse(x, y)`, `ngon(sides, radius, { round })`, `star(points, outer, inner)`, `slot(length, width)`, `gear(teeth, radius, depth, { bore })`, `polygon(points, { holes })` or just points
- `outline([start, [x, y], arc(through, end), curve([control, ...], end)])` closes itself. `edge("fuller", step)` as a step names its face for `paint`, `at`.
- Methods: `offset(by, { round })` `round(radius)` `move([x, y])` `turn(angle)` `scale(by or [x, y])` `add` `cut` `intersect`
- With axis y an outline's x, y become x, z. With z: x, y. With x: z, y.
- Paths: points, `line(points, { round, closed })`, `spline(points, { closed })`, `helix(radius, pitch, turns, { axis })`

## shape

- `add(...)` `cut(tool, ..., label?)` (its faces keep the material, unless the tool is painted) `intersect(...)` `slice(point, normal)` keeps the normal's side
- `bevel(edges="all", width, { segments, curve, fit })` `curve` outside: 0 flat, 1 round, -1 hollow. Inside: 1 a smooth fillet, -1 a raised bead
- `fit: true` narrows it to fit, to a quarter of `width` at least (`0.5`: half)
- Edges: `"all"`, `"convex"`, `"concave"`, `"vertical"`, `"horizontal"`, a surface name, `{ between: ["top", ["bore", "slot"]], of, axis, convex, angle: [least, most], longer, min, max, not }`, or a list
- Surfaces: `top bottom front back left right` on boxes. `top bottom side` on round shapes, where `top` is the + end of their axis. `side.0`... on extrusions and lofts, one between hard edges each. `edge()` gives better names. A cut's start with its label: `bore.side`.
- `shell(wall, { open: "top" })` `bend(axis, angle, { toward, hold=0.5 })` curls what runs along `axis` and holds its middle, or low end with `hold: 0` `twist(axis, angle)` `taper(axis, scale)`
- `subdivide(levels, { keep: edges, hold })` rounds all, a box to a pebble. To hold the form bevel first, or `keep` edges: sharp, or a tight round with `hold: 1.5`.
- `displace(by, size, { relief="soft", seed, detail, stretch })` adds bumps up to `by`, `size` apart. Relief: soft ridged plates. `stretch: 5` draws out along limbs, `[1, 5, 1]` along an axis. Last, after blending. Finer than 2 cm: use a material's `relief`.
- `reduce(triangles)` rebuilds evenly, fewer where flat
- `mirror(axis, { at=0, both=true })` `row(count, [x, y, z])` `ring(count, { axis="y", center, angle=360 })` `grid([x, y, z], [stepX, stepY, stepZ], { centered })` all include the original
- `scatter(shapes, places, { seed=1, turn, shift, scale })` puts one at each place, `[x, y, z]` or `{ at, turn, scale }`, varied by up to these.
- `paint(material, where?)` `where`: a surface name, or a shape, and what lies in it takes the color: `body.paint(white, belly)`. `name(newName, surface?)` `mark(name, point, normal)`

## placing

- `on(target)` stands it on top, `on([0, 0, 0])` on the ground. `on(base.at("front"))` turns it to stand out there.
- Placing centres the whole size: add what sticks out on one side later.
- `under(target)` `against(target, "front")` `beside(target, "right")`, level floors
- These start centred and slide to touch. `touch: false` stops at bounds.
- Options for these: `gap` (below 0 sinks in), `align: "left"` or `["front", "left"]` lines edges up, `inset` moves in, `spin`, `offset: [right, up]` from outside, `tilt: true` for slopes
- `at([x, y, z])` puts its centre there. `move([x, y, z])` `turn("y", 45, { pivot })` `scale(2 or [x, y, z])`. Turn and scale go about the origin, so move last.
- `facing(direction, side="front")` aims a side: `rod.facing([0, 1, 1], "top")`
- `at("top")`, `at("top", "back")`, `at("top", ["front", "left"])` is a spot at the middle, an edge or a corner. Marks, surface names and copies work too: `"bore.0"`.

## helpers

`mm(5)` `cm(5)` `deg(radians)` `range(4)` `range(from, to, step)` `polar(radius, angle, y=0)` from front to right. `random(seed)` gives `between(a, b)` `whole(a, b)` `pick(list)`. `vec`: add sub scale mix dot cross length distance unit. `console.log`

## example

```js
const { arm } = params({ arm: { value: 0.5, min: 0.3, max: 0.8, about: "arm length" } })
const paint = material("body", "paint", { color: "#3d6b8c", wear: 0.2 })
const steel = material("steel")

const bolt = (r) => cylinder(r, r).bevel("top", r * 0.2).paint(steel)
const plate = box(0.3, 0.04, 0.3).bevel("vertical", 0.03).bevel("top", 0.006).on([0, 0, 0])
const bolts = bolt(0.015).grid([2, 1, 2], [0.22, 0, 0.22], { centered: true }).on(plate)
const base = part("base", [plate.paint(paint), bolts])

const post = cylinder(0.05, 0.2).bevel("top", 0.01).on(plate)
const beam = box(0.06, 0.06, arm).cut(box(1, 0.03, arm * 0.6), "slot").bevel(0.004).on(post, { align: "back", inset: -0.02, gap: -0.02 })
part("arm", [post, beam], {
  parent: base, material: paint,
  joint: hinge({ axis: "y", at: plate.at("top"), limits: [-90, 90] }),
  sockets: { tip: beam.at("front") },
})
clip("swing", { loop: true, tracks: { arm: [[0, -60, "smooth"], [2, 60, "smooth"], [4, -60]] } })
```

Bevel edges that catch light, wider on big forms. Sink joined pieces in a few mm.
