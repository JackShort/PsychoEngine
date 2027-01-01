# Recipe API

Write a Venom file with `pub fn model() needs { Recipe }`. Every dimension is in metres and every model angle is in degrees. Y points up and the front faces −Z.

Pass options by name after the required arguments. For example, `cylinder(0.2, 1.0, axis: .X)` takes the remaining defaults from `CylinderMore`. The listings below show the underlying option records. Omit `@caller` when calling a function. `UNSET` leaves a field unspecified.

A point is `[x, y, z]` with floating-point coordinates. A direction such as `UP` or `RIGHT` is a vector. The corresponding axis is `.Y` or `.X`. Use `.paint` to apply a material to a shape, and `part` to add a finished shape to the model.

## example

```venom
pub fn model() needs { Recipe } {
    let w = param("width", 0.45, min: 0.3, max: 0.8)
    let walnut = material("walnut", .Wood, color: "#76563c")
    part("seat", box(w, 0.04, 0.45).bevel("all", 0.003).shift([0.0, 0.45, 0.0]).paint(walnut))
}
```

## model

Declare parameters once. A moving part names a parent and a joint. Give each socket, part, bone and clip a stable name so revisions can refer to it.

```text
param(name: str, value: f64, o: ParamMore = ParamMore {}) -> f64
param_word(name: str, value: str, o: WordMore = WordMore {}) -> str
param_flag(name: str, value: bool, o: FlagMore = FlagMore {}) -> bool
budget(o: BudgetMore)
detail(part: str, times: f64) -> Detail
far(triangles: u32, o: FarMore = FarMore {}) -> Far
finish(o: FinishMore)
setting<T: std.Json>(name: str, value: T) -> Setting
hinge<W: Where>(axis: [f64; 3], at: W, o: JointMore = JointMore {}) -> Joint
slider(axis: [f64; 3], o: JointMore = JointMore {}) -> Joint
spin(axis: [f64; 3], o: JointMore = JointMore {}) -> Joint
screw<W: Where>(axis: [f64; 3], at: W, pitch: f64, o: JointMore) -> Joint
ball<W: Where>(at: W, o: BallMore = BallMore {}) -> Joint
Joint.about<W: Where>(j: Joint, at: W) -> Joint
reach(start: Spot, end: Spot, o: ReachMore = ReachMore {}) -> Reaching
socket<W: Where>(name: str, at: W, o: SocketMore = SocketMore {}) -> Socket
lettering<W: Where>(text: str, at: W, height: f64, o: DecalMore = DecalMore {}) -> Decal
sign<W: Where>(sign: Sign, at: W, height: f64, o: DecalMore = DecalMore {}) -> Decal
picture<W: Where>(file: str, at: W, height: f64, o: DecalMore = DecalMore {}) -> Decal
toward(way: [f64; 3]) -> CoatWay
toward_at(at: [f64; 3], way: [f64; 3]) -> CoatWay
flow_along(points: Vec<[f64; 3]>) -> Vec<CoatWay>
patch(surface: str) -> CoatRegion
patch_inside<S: Solids>(shape: S) -> CoatRegion
coat(kind: CoatKind, o: CoatMore = CoatMore {}) -> Coat
coat_of<S: Solids>(piece: S, o: CoatMore = CoatMore {}) -> Coat
part<S: Solids>(name: str, shape: S, o: PartMore = PartMore {}) -> Part
Part.piece(p: Part, name: str) -> Part
piece<S: Solids>(name: str, shape: S, o: PartMore = PartMore {}) -> Piece
assembly<S: Solids>(base: S, pieces: Vec<Piece>, o: PartMore = PartMore {}) -> Shape
key(time: f64, value: f64, o: KeyMore = KeyMore {}) -> Key
pose(time: f64, o: PoseMore) -> Key
track(part: str, keys: Vec<Key>) -> Track
clip(name: str, tracks: Vec<Track>, o: ClipMore = ClipMore {})
bone(name: str, tail: [f64; 3], o: BoneMore) -> Bone
rig(bones: Vec<Bone>, o: RigMore = RigMore {})

struct ParamMore { min: f64 = UNSET, max: f64 = UNSET, vary: f64 = UNSET, step: f64 = UNSET, about: str = "" }

struct WordMore { options: Vec<str> = [], vary: bool = false, about: str = "" }

struct FlagMore { vary: bool = false, about: str = "" }

struct BudgetMore {
    triangles: u32 = 0
    materials: u32 = 0
    /// Metres that the whole model takes up.
    size: [f64; 3] = UNSET3
    /// It is held in the hand, so it may be as fine as something seen from close by.
    held: bool = false
}

struct FarMore {
    /// Metres that it may be off. Whichever is met first ends the version.
    error: f64 = UNSET
    /// Bake the finest version into pictures of its own, 512, 1024 or 2048 texels along a side.
    maps: u32 = 0
    /// A single skin around everything.
    shell: bool = false
}

struct FinishMore {
    /// Texels along a side of the pictures: 256, 512, 1024, 2048 or 4096.
    atlas: u32 = 0
    /// For every material that says none of its own.
    wear: f64 = UNSET
    dirt: f64 = UNSET
    /// Off, the materials stay without pictures.
    bake: bool = true
    /// Pictures that repeat over large flat surfaces, instead of one for each place.
    repeat: bool = false
    /// Pack edges, corners and hollows as pictures for the game's materials. The widths are metres.
    masks: bool = false
    edges: f64 = UNSET
    corners: f64 = UNSET
    cavities: f64 = UNSET
    detail: Vec<Detail> = []
    /// Cheaper versions, finest first. Without it the build chooses them.
    levels: Vec<Far> = []
}

struct JointMore {
    /// Least and most, with 0 between them: the pose that the part is modelled in.
    limits: [f64; 2] = UNSET2
    /// The part or piece whose joint this one moves with: as far as that one does,
    follows: str = ""
    /// so many times as far, -1 the other way round,
    times: f64 = UNSET
    /// by pairs of its value and this one's, `[[0.0, 0.0], [90.0, 45.0]]`,
    values: Vec<[f64; 2]> = []
    /// or so that a part with a reach does not get longer.
    keeps: str = ""
    physics: Vec<Setting> = []
}

struct BallMore { lean: f64 = UNSET, physics: Vec<Setting> = [] }

struct ReachMore {
    /// Grow with the distance. 0 draws a plain part longer, more repeats its pattern after so many
    /// metres.
    stretch: f64 = UNSET
}

struct SocketMore { accepts: Vec<str> = [] }

enum Collider {
    /// As the engine sees fit.
    Auto
    Box
    Sphere
    Capsule
    Hull
    Hulls
    /// It touches nothing.
    None
    /// A simpler shape.
    Is(Shape)
    /// A hull, box or other kind around a simpler shape.
    Around(ColliderKind, Shape)
    /// Several simpler shapes that do not overlap: `.Shapes([a, b])`.
    Shapes(Vec<Shape>)
    /// Several of any kind.
    Each(Vec<Collider>)
}

struct DecalMore {
    /// Metres. Without it, as wide as the height asks for.
    width: f64 = 0.0
    /// Right and up from the spot, as seen from outside.
    offset: [f64; 2] = [0.0, 0.0]
    /// Degrees, counterclockwise.
    angle: f64 = 0.0
    /// Metres that it is engraved. Below 0 it stands out.
    depth: f64 = UNSET
    color: str = ""
    glow: str = ""
    strength: f64 = UNSET
}

struct CoatMore {
    /// Metres.
    length: f64 = UNSET
    width: f64 = UNSET
    /// How many lie over one another.
    cover: f64 = UNSET
    /// Degrees that a piece stands up at its root, and that it turns down again on its way.
    lift: f64 = UNSET
    bend: f64 = UNSET
    /// The way the tips point: `flow: [toward(BACK)]`, `[toward_at([0.0, 1.0, 0.0], BACK), ...]`, or
    /// [[flow_along]] a line of points.
    flow: Vec<CoatWay> = []
    /// Along the limbs instead.
    along_limbs: bool = false
    /// Where it grows, and where it does not: `[patch("top"), patch_inside(shape)]`.
    on: Vec<CoatRegion> = []
    bare: Vec<CoatRegion> = []
    /// How much they differ, from 0 to 1.
    vary: f64 = UNSET
    /// Instead of the paint below, and what the tips fade to.
    color: str = ""
    tip: str = ""
    roughness: f64 = UNSET
    triangles: u64 = 0
    seed: u32 = 0
}

struct PartMore {
    /// Another part, by name. Without it: what it was placed on or hinged to. `NOTHING` for none.
    parent: str = ""
    joint: Joint = Joint {}
    reach: Reaching = Reaching {}
    material: Material = Material {}
    sockets: Vec<Socket> = []
    collider: Collider = .Auto
    /// Parts it may overlap. What it sinks into is one already.
    touches: Vec<str> = []
    decals: Vec<Decal> = []
    coats: Vec<Coat> = []
    /// The bone that carries it whole.
    bone: str = ""
    /// Kilograms, if it is not solid material.
    mass: f64 = UNSET
}

enum Ease { Linear, Smooth, Step }

struct PoseMore {
    /// Metres that it moves, degrees that it turns and factors that it grows.
    shift: [f64; 3] = UNSET3
    rotate: [f64; 3] = UNSET3
    scale: [f64; 3] = UNSET3
    /// For bones, in the place of rotate. The bone points at a place,
    aim: [f64; 3] = UNSET3
    /// or its front looks there,
    look: [f64; 3] = UNSET3
    /// or its tail goes there and the bone above bends along, with the joint toward `pole`.
    reach: [f64; 3] = UNSET3
    pole: [f64; 3] = UNSET3
    /// Degrees about its own length, with aim and reach.
    roll: f64 = UNSET
    ease: Ease = .Linear
}

struct KeyMore { ease: Ease = .Linear }

struct ClipMore {
    /// Without it, up to the last key.
    seconds: f64 = UNSET
    loops: bool = false
}

struct BoneMore {
    /// Without it, where the parent ends.
    head: [f64; 3] = UNSET3
    parent: str = ""
    /// How far it pulls the skin along.
    radius: f64 = UNSET
    /// Two of them, `name_right` as given and `name_left`. What hangs on a pair is one too.
    mirror: bool = false
}

struct RigMore { skin: Vec<str> = [] }
```

## materials

Paint a solid with a Material or set material on a part. A shared material resolves inside the current project. A layer changes the finish in regions selected by its masks.

```text
preset(name: str) -> Preset
material(name: str, preset: Preset, o: MaterialMore = MaterialMore {}) -> Material
shared_material(name: str, id: str) -> Material
surface(family: ShadingFamily, o: SurfaceMore = SurfaceMore {}) -> Surface
layer(name: str, o: LayerMore) -> Layer
on_edges(width: f64, o: MaskMore = MaskMore {}) -> Mask
on_corners(width: f64, o: MaskMore = MaskMore {}) -> Mask
on_cavities(width: f64, o: MaskMore = MaskMore {}) -> Mask
on_below(height: f64, o: MaskMore = MaskMore {}) -> Mask
on_above(height: f64, o: MaskMore = MaskMore {}) -> Mask
on_slope(way: [f64; 3], o: SlopeMore = SlopeMore {}) -> Mask
on_near(part: str, o: MaskMore = MaskMore {}) -> Mask

enum Preset {
    Plain, Steel, Stainless, Gunmetal, Iron, Aluminium, Titanium, Chrome, Silver, Brass, Bronze, Copper, Gold, Rust
    Paint, Plastic, Rubber, Carbon, Wood, Oak, Walnut, Leather, Fabric, Glass, Ceramic, Concrete, Stone, Brick, Skin
    Bone, Plaster, Rooftile, Foliage
}

enum Grain { Smooth, Cast, Sand, Hammered }

enum Gaze { Unset, Front, Out, At([f64; 3]) }

struct MaterialMore {
    /// Colors are `"#8a5a2b"`.
    color: str = ""
    roughness: f64 = UNSET
    metallic: f64 = UNSET
    /// 0 is new, 0.4 used and 0.8 derelict. Wear bares edges and dirt fills corners.
    wear: f64 = UNSET
    dirt: f64 = UNSET
    opacity: f64 = UNSET
    /// Off, it casts none.
    shadow: bool = true
    glow: str = ""
    /// How bright the glow is.
    strength: f64 = UNSET
    /// Size of the pattern.
    scale: f64 = UNSET
    seed: u32 = 0
    relief: Grain = .Smooth
    /// The color between bricks.
    mortar: str = ""
    /// For the family eye.
    iris: str = ""
    pupil: f64 = UNSET
    gaze: Gaze = .Unset
    layers: Vec<Layer> = []
    surface: Surface = Surface {}
    /// How much it shines along one way, from 0 to 1, and that way in radians.
    brushed: f64 = UNSET
    brushed_turn: f64 = UNSET
}

struct SurfaceMore {
    weight: f64 = UNSET
    roughness: f64 = UNSET
    ior: f64 = UNSET
    /// For eyes: how much of the ball the iris takes, and how deep it lies.
    iris: f64 = UNSET
    depth: f64 = UNSET
    /// For skin.
    skin_specular: f64 = UNSET
    coat: ClearCoat = ClearCoat {}
    sheen: Sheen = Sheen {}
    blend: Blend = Blend {}
    displacement_scale: f64 = UNSET
    displacement_frequency: f64 = UNSET
}

struct ClearCoat { weight: f64 = UNSET, roughness: f64 = UNSET, ior: f64 = UNSET, tint: [f64; 3] = UNSET3, normal_scale: f64 = UNSET }

struct Sheen { weight: f64 = UNSET, roughness: f64 = UNSET, color: [f64; 3] = UNSET3 }

struct Blend { mode: Option<BlendMode> = .None, contrast: f64 = UNSET, slope_bias: f64 = UNSET, slope_sharpness: f64 = UNSET, height_bias: f64 = UNSET }

struct LayerMore {
    preset: Preset = .Plain
    color: str = ""
    roughness: f64 = UNSET
    metallic: f64 = UNSET
    relief: Grain = .Smooth
    scale: f64 = UNSET
    seed: u32 = 0
    wear: f64 = UNSET
    /// Only there, and not there.
    on: Vec<Mask> = []
    except: Vec<Mask> = []
    /// How much of its place it covers, how soft its rim is and how uneven it lies.
    amount: f64 = UNSET
    soft: f64 = UNSET
    uneven: f64 = UNSET
    /// Metres, up to 0.01.
    thick: f64 = UNSET
}

struct MaskMore { strength: f64 = UNSET, width: f64 = UNSET }

struct SlopeMore { angle: f64 = UNSET, strength: f64 = UNSET }
```

## shape

Start with solids. Shape methods return new solids. Use .shift, .turn and .center_at for placement. Select edges with names or a typed EdgesMore record.

```text
box(width: f64, height: f64, depth: f64, o: BoxMore = BoxMore {}) -> Shape
box_between(a: [f64; 3], b: [f64; 3], o: BoxMore = BoxMore {}) -> Shape
wedge(width: f64, height: f64, depth: f64, o: WedgeMore = WedgeMore {}) -> Shape
cylinder(radius: f64, height: f64, o: CylinderMore = CylinderMore {}) -> Shape
tube(radius: f64, wall: f64, height: f64, o: TurnedMore = TurnedMore {}) -> Shape
sphere(radius: f64, o: RoundMore = RoundMore {}) -> Shape
capsule(radius: f64, height: f64, o: TurnedMore = TurnedMore {}) -> Shape
torus(radius: f64, thick: f64, o: TurnedMore = TurnedMore {}) -> Shape
mesh(points: Vec<[f64; 3]>, faces: Vec<Vec<u32>>, o: MeshMore = MeshMore {}) -> Shape
extrude(outline: Outline, height: f64, o: ExtrudeMore = ExtrudeMore {}) -> Shape
revolve(outline: Outline, o: RevolveMore = RevolveMore {}) -> Shape
sweep(outline: Outline, path: Route, o: SweepMore = SweepMore {}) -> Shape
section(outline: Outline, height: f64, o: SectionMore = SectionMore {}) -> Section
section_at(outline: Outline, at: [f64; 3], o: SectionMore = SectionMore {}) -> Section
loft(sections: Vec<Section>, o: LoftMore = LoftMore {}) -> Shape
union<S: Solids>(shapes: S) -> Shape
hull<S: Solids>(shapes: S) -> Shape
Shape.add<S: Solids>(s: Shape, others: S) -> Shape
Shape.cut<S: Solids>(s: Shape, tools: S, o: CutMore = CutMore {}) -> Shape
Shape.intersect<S: Solids>(s: Shape, others: S) -> Shape
Shape.slice(s: Shape, point: [f64; 3], normal: [f64; 3], o: CutMore = CutMore {}) -> Shape
edges(o: EdgesMore) -> EdgeQuery
either(list: Vec<EdgeQuery>) -> EdgeQuery
Shape.bevel<E: Edges>(s: Shape, edges: E, width: f64, o: BevelMore = BevelMore {}) -> Shape
Shape.shell(s: Shape, wall: f64, o: ShellMore = ShellMore {}) -> Shape
Shape.bend(s: Shape, axis: Axis, angle: f64, o: BendMore = BendMore {}) -> Shape
Shape.twist(s: Shape, axis: Axis, angle: f64) -> Shape
Shape.taper(s: Shape, axis: Axis, scale: f64) -> Shape
Shape.subdivide(s: Shape, levels: u32) -> Shape
Shape.subdivide_keep<E: Edges>(s: Shape, levels: u32, edges: E, o: KeepMore = KeepMore {}) -> Shape
Shape.reduce(s: Shape, triangles: u32) -> Shape
Shape.displace(s: Shape, by: f64, size: f64, o: DisplaceMore = DisplaceMore {}) -> Shape
Shape.mirror(s: Shape, axis: Axis, o: MirrorMore = MirrorMore {}) -> Shape
Shape.row(s: Shape, count: u32, step: [f64; 3]) -> Shape
Shape.ring(s: Shape, count: u32, o: RingMore = RingMore {}) -> Shape
Shape.grid(s: Shape, counts: [u32; 3], step: [f64; 3], o: GridMore = GridMore {}) -> Shape
Shape.paint(s: Shape, material: Material, o: PaintMore = PaintMore {}) -> Shape
Shape.paint_inside<S: Solids>(s: Shape, material: Material, space: S) -> Shape
Shape.name(s: Shape, name: str, o: NameMore = NameMore {}) -> Shape
Shape.mark(s: Shape, name: str, point: [f64; 3], normal: [f64; 3]) -> Shape
Shape.carve(s: Shape, points: Vec<[f64; 3]>, width: f64, depth: f64, o: TraceMore = TraceMore {}) -> Shape
Shape.raise(s: Shape, points: Vec<[f64; 3]>, width: f64, height: f64, o: TraceMore = TraceMore {}) -> Shape

struct BoxMore { round: f64 = 0.0, segments: u32 = 0 }

struct WedgeMore { lip: f64 = 0.0 }

struct TurnedMore { axis: Axis = .Y, segments: u32 = 0 }

struct CylinderMore {
    /// The radius of the far end, 0 for a cone.
    top: f64 = UNSET
    axis: Axis = .Y
    segments: u32 = 0
}

struct MeshMore {
    /// The surface of each face, or one name for all of them.
    names: Vec<str> = []
    /// Edges that turn by more degrees are hard.
    crease: f64 = UNSET
}

struct ExtrudeMore {
    axis: Axis = .Y
    /// Scale of the far end.
    taper: f64 = 1.0
    twist: f64 = 0.0
    segments: u32 = 0
}

struct RevolveMore { axis: Axis = .Y, angle: f64 = 360.0, segments: u32 = 0 }

struct SweepMore {
    /// Sizes at evenly spaced places along the path.
    scale: Vec<f64> = []
    twist: f64 = 0.0
    segments: u32 = 0
}

struct SectionMore { rotate: [f64; 3] = [0.0, 0.0, 0.0], scale: f64 = 1.0 }

struct LoftMore { smooth: bool = false, axis: Axis = .Y, segments: u32 = 0 }

struct CutMore { label: str = "" }

struct EdgesMore {
    /// The two surfaces that meet there. A side may name several: `["front", "left right"]`.
    between: [str; 2] = ["", ""]
    /// A surface on either side.
    of: str = ""
    convex: bool = false
    concave: bool = false
    axis: Option<Axis> = .None
    /// Least and most degrees that the surface turns. A box turns by 90.
    angle: [f64; 2] = UNSET2
    longer: f64 = UNSET
    /// Corners of a box that holds the edge.
    min: [f64; 3] = UNSET3
    max: [f64; 3] = UNSET3
    /// Words or surfaces to leave out.
    not: str = ""
}

struct BevelMore {
    segments: u32 = 0
    /// Outside: 0 flat, 1 round, -1 hollow. Inside: 1 a smooth fillet, -1 a raised bead.
    curve: f64 = UNSET
    /// The least share of `width` that it may shrink to where it does not fit, such as 0.25.
    fit: f64 = UNSET
}

struct ShellMore { open: str = "" }

struct BendMore {
    toward: [f64; 3] = UNSET3
    /// The place along the axis that stays: 0.5 the middle, 0 the low end.
    hold: f64 = 0.5
}

struct KeepMore {
    /// Levels for which the edges stay sharp, such as 1.5 for a tight round. Without it, for good.
    hold: f64 = UNSET
}

struct DisplaceMore {
    relief: Relief = .Soft
    seed: u32 = 0
    /// Layers, each half as large as the one before, from 1 to 6.
    detail: u32 = 0
    /// Draw the bumps out so many times along the limbs, from 1 to 12.
    along: f64 = UNSET
    /// Or by a factor for each axis.
    stretch: [f64; 3] = UNSET3
}

struct MirrorMore {
    /// Where on the axis the mirror stands.
    at: f64 = 0.0
    /// Keep the original too.
    both: bool = true
}

struct RingMore { axis: Axis = .Y, center: [f64; 3] = [0.0, 0.0, 0.0], angle: f64 = 360.0 }

struct GridMore { centered: bool = false }

struct PaintMore {
    /// A surface. Without it, everything.
    on: str = ""
    /// The way that wood runs. Without it, along the longest side.
    grain: Option<Axis> = .None
}

struct NameMore { of: str = "" }

struct TraceMore {
    /// How it looks when it is cut across.
    across: Across = .Round
    /// Each end runs out to a point over this share of the length. 0 leaves it blunt.
    fade: f64 = 0.12
    /// How far it strays to its sides, and how far apart its turns are. Without `step`, four widths.
    wander: f64 = 0.0
    step: f64 = UNSET
    seed: u32 = 0
    /// Lead it back to its first point.
    closed: bool = false
    /// Straight from point to point, not in a curve through them.
    straight: bool = false
    /// A name for the surface of the line, for `paint(..., on: "seam")`.
    name: str = ""
}
```

## soft forms

Blend a set of overlapping forms to make a continuous surface.

```text
blend<S: Solids>(shapes: S, radius: f64, o: BlendMore = BlendMore {}) -> Shape
Shape.inflate(s: Shape, by: f64, o: CellMore = CellMore {}) -> Shape
Shape.soften(s: Shape, radius: f64, o: SoftenMore = SoftenMore {}) -> Shape
Shape.lattice(s: Shape, kind: Lattice, size: f64, wall: f64, o: CellMore = CellMore {}) -> Shape
Shape.warp(s: Shape, by: f64, size: f64, o: WarpMore = WarpMore {}) -> Shape
ellipsoid(width: f64, height: f64, depth: f64, o: RoundMore = RoundMore {}) -> Shape
limb(points: Vec<[f64; 3]>, radii: Vec<f64>, o: LimbMore = LimbMore {}) -> Shape
rock(width: f64, height: f64, depth: f64, o: RockMore = RockMore {}) -> Shape

struct BlendMore {
    /// The smallest detail that is kept.
    cell: f64 = UNSET
    /// Shapes that melt away from it, and how far their rims do, if not by `radius`.
    minus: Vec<Shape> = []
    minus_radius: f64 = UNSET
    /// One radius for each shape. A seam takes the smaller of its two, so a small one keeps a nose or an
    /// eyelid crisp on a soft body.
    radii: Vec<f64> = []
}

struct CellMore {
    /// The smallest detail that is kept.
    cell: f64 = UNSET
}

struct SoftenMore {
    /// The radius of corners that go in, if not `radius`. 0 leaves them sharp.
    inner: f64 = UNSET
    /// Let `inner` close gaps and holes that are too narrow for it, as skin does between two muscles.
    fills: bool = false
    /// The smallest detail that is kept.
    cell: f64 = UNSET
}

struct WarpMore { seed: u32 = 0 }

struct LimbMore {
    /// Thickness across, as a share of the width.
    flat: f64 = 1.0
    segments: u32 = 0
}

struct RockMore {
    seed: u32 = 1
    /// How many flat faces are chopped off, up to 40.
    faces: u32 = 14
    /// From 0 for sharp edges to 1 for a river stone.
    worn: f64 = 0.5
    rough: f64 = 0.5
    triangles: u32 = 3000
}
```

## outlines

Sweep a profile, loft between sections or extrude a closed outline. A profile transform acts in the two coordinates of that outline.

```text
rect(width: f64, height: f64, o: RectMore = RectMore {}) -> Outline
circle(radius: f64, o: RoundMore = RoundMore {}) -> Outline
ellipse(x: f64, y: f64, o: RoundMore = RoundMore {}) -> Outline
ngon(sides: u32, radius: f64, o: RectMore = RectMore {}) -> Outline
star(points: u32, outer: f64, inner: f64) -> Outline
slot(length: f64, width: f64) -> Outline
gear(teeth: u32, radius: f64, depth: f64, o: GearMore = GearMore {}) -> Outline
polygon(points: Vec<[f64; 2]>, o: PolygonMore = PolygonMore {}) -> Outline
to(end: [f64; 2]) -> Segment2
arc(through: [f64; 2], end: [f64; 2]) -> Segment2
curve(controls: Vec<[f64; 2]>, end: [f64; 2]) -> Segment2
edge(name: str, step: Segment2) -> Segment2
outline(start: [f64; 2], steps: Vec<Segment2>) -> Outline
Outline.offset(p: Outline, by: f64, o: OffsetMore = OffsetMore {}) -> Outline
Outline.round(p: Outline, radius: f64) -> Outline
Outline.shift(p: Outline, by: [f64; 2]) -> Outline
Outline.turn(p: Outline, angle: f64) -> Outline
Outline.scale(p: Outline, by: f64) -> Outline
Outline.stretch(p: Outline, by: [f64; 2]) -> Outline
Outline.add(p: Outline, others: Vec<Outline>) -> Outline
Outline.cut(p: Outline, holes: Vec<Outline>) -> Outline
Outline.intersect(p: Outline, others: Vec<Outline>) -> Outline
line(points: Vec<[f64; 3]>, o: LineMore = LineMore {}) -> Route
spline(points: Vec<[f64; 3]>, o: SplineMore = SplineMore {}) -> Route
helix(radius: f64, pitch: f64, turns: f64, o: HelixMore = HelixMore {}) -> Route

struct RectMore { round: f64 = 0.0 }

struct RoundMore { segments: u32 = 0 }

struct GearMore { bore: f64 = 0.0 }

struct PolygonMore { holes: Vec<Vec<[f64; 2]>> = [] }

struct OffsetMore { round: bool = false }

struct LineMore { round: f64 = 0.0, closed: bool = false }

struct SplineMore { closed: bool = false }

struct HelixMore { axis: Axis = .Y }
```

## placing

A placement is relative to a point or another surface. Use .at to look up a spot, .center_at to move a shape and .on to place its base.

```text
spot(point: [f64; 3], normal: [f64; 3]) -> Spot
point(at: [f64; 3]) -> Spot
ground() -> Spot
Shape.shift(s: Shape, by: [f64; 3]) -> Shape
Shape.turn(s: Shape, axis: Axis, angle: f64, o: TurnMore = TurnMore {}) -> Shape
Shape.rotate(s: Shape, by: [f64; 3], o: TurnMore = TurnMore {}) -> Shape
Shape.stretch(s: Shape, by: [f64; 3], o: TurnMore = TurnMore {}) -> Shape
Shape.scale(s: Shape, by: f64, o: TurnMore = TurnMore {}) -> Shape
Shape.facing(s: Shape, direction: [f64; 3], o: FacingMore = FacingMore {}) -> Shape
Shape.center_at(s: Shape, at: [f64; 3]) -> Shape
Shape.at(s: Shape, name: str, o: AtMore = AtMore {}) -> Spot
Part.at(p: Part, name: str, o: AtMore = AtMore {}) -> Spot
Shape.on<T: Target>(s: Shape, target: T, o: PlaceMore = PlaceMore {}) -> Shape
Shape.under<T: Target>(s: Shape, target: T, o: PlaceMore = PlaceMore {}) -> Shape
Shape.against<T: Target>(s: Shape, target: T, side: str, o: PlaceMore = PlaceMore {}) -> Shape
Shape.beside<T: Target>(s: Shape, target: T, side: str, o: PlaceMore = PlaceMore {}) -> Shape
copy_at(at: [f64; 3], o: CopyMore = CopyMore {}) -> PlaceItem
scatter<S: Solids>(shapes: S, places: Vec<PlaceItem>, o: ScatterMore = ScatterMore {}) -> Shape
scatter_on<T: Target, S: Solids>(target: T, pieces: S, o: ScatterOnMore) -> Shape
scatter_along<T: Target, E: Edges, S: Solids>(target: T, edges: E, pieces: S, o: ScatterAlongMore) -> Shape
vine<T: Target>(target: T, roots: Vec<[f64; 3]>, o: VineMore = VineMore {}) -> Shape

enum Sought { Own(str), At(Spot) }

enum Aim { Whole(Shape), Of(Part), At(Spot) }

struct TurnMore { pivot: [f64; 3] = [0.0, 0.0, 0.0] }

struct FacingMore { side: str = "front" }

struct AtMore {
    /// An edge or a corner of the side: `"front"`, `"front left"`.
    edge: str = ""
    /// Or how far across it, from 0 to 1.
    u: f64 = UNSET
    v: f64 = UNSET
}

struct PlaceMore {
    /// Room between the two. Below 0 it sinks in.
    gap: f64 = 0.0
    /// Edges that line up: `"left"` or `"front left"`.
    align: str = ""
    /// How far in from those edges.
    inset: f64 = UNSET
    /// Right and up, as seen from outside.
    offset: [f64; 2] = [0.0, 0.0]
    /// Degrees about the way it is placed.
    spin: f64 = 0.0
    /// Its own spot that goes there, if not the side that looks at the target.
    by: str = ""
    /// Only slide it to a spot, without turning it to stand out from there.
    slide: bool = false
    /// Stop where the two boxes around them meet, instead of where the shapes touch.
    bounds: bool = false
    /// Lean it over to the slope below.
    tilt: bool = false
}

struct CopyMore { turn: [f64; 3] = [0.0, 0.0, 0.0], scale: [f64; 3] = [1.0, 1.0, 1.0] }

struct ScatterMore {
    seed: u32 = 1
    /// The most that each copy varies: degrees, metres and a share of its size.
    turn: [f64; 3] = [0.0, 0.0, 0.0]
    shift: [f64; 3] = [0.0, 0.0, 0.0]
    scale: f64 = 0.0
}

struct ScatterOnMore {
    /// No two are nearer to each other than this.
    every: f64 = UNSET
    /// So many, as evenly spread as they can be. With `every` at most so many.
    count: u32 = 0
    seed: u32 = 1
    /// Only there, and not there: `[patch("top"), patch_inside(shape)]`.
    on: Vec<CoatRegion> = []
    bare: Vec<CoatRegion> = []
    /// Only where the surface looks that way, give or take `angle` degrees. `facing: UP, angle: 40.0` keeps
    /// to level ground.
    facing: [f64; 3] = UNSET3
    angle: f64 = 45.0
    /// Only above and below these heights.
    above: f64 = UNSET
    below: f64 = UNSET
    /// In patches about so many metres apart, which cover this share of the rest.
    patches: f64 = UNSET
    cover: f64 = 0.5
    /// Only within `reach` metres of another shape.
    near: Shape = Shape { node: NO }
    reach: f64 = UNSET
    /// Metres that they go into the surface. Without it as deep as the underside needs to rest there all round.
    sink: f64 = UNSET
    /// The way their fronts look, as far as the surface lets them.
    front: [f64; 3] = UNSET3
    /// The most degrees that each turns either way about its own up. Without it any way round, unless there is a `front`.
    spin: f64 = UNSET
    /// The most degrees that each tips over.
    lean: f64 = 0.0
    /// From 0, away from the surface, to 1, straight up whatever the slope.
    upright: f64 = 0.0
    /// The most that sizes differ, as a share. 0.3 gives 0.7 to 1.3 times the size.
    vary: f64 = 0.0
}

struct ScatterAlongMore {
    /// About so far apart, evened out so that each edge has whole steps.
    every: f64 = UNSET
    /// So many on each edge instead.
    count: u32 = 0
    seed: u32 = 1
    /// The face to stand on. Without it they stand on the edge, away from both.
    face: str = ""
    /// How far in from the edge, on that face.
    inset: f64 = 0.0
    /// How far the first and the last stay from the ends of an edge. Without it half a step, so that steps go
    /// on evenly around a corner. With the same as `inset`, two rows share the piece in the corner.
    margin: f64 = UNSET
    /// The most that each one slides along the edge.
    slide: f64 = 0.0
    /// Metres that they go into the surface. Without it as deep as the underside needs to rest there all round.
    sink: f64 = UNSET
    /// The way their fronts look, as far as the surface lets them.
    front: [f64; 3] = UNSET3
    /// The most degrees that each turns either way about its own up. Without it their sides stay along the edge.
    spin: f64 = UNSET
    /// The most degrees that each tips over.
    lean: f64 = 0.0
    /// From 0, away from the surface, to 1, straight up whatever the slope.
    upright: f64 = 0.0
    /// The most that sizes differ, as a share. 0.3 gives 0.7 to 1.3 times the size.
    vary: f64 = 0.0
}

struct VineMore {
    /// How far its longest shoots get from their root, along the surface. Let a parameter be this, and the
    /// plant has an age.
    reach: f64 = 2.0
    /// About how far apart shoots end. Less makes it denser.
    every: f64 = 0.3
    /// The thickness at the root. Shoots thin out to their ends.
    width: f64 = 0.02
    seed: u32 = 1
    /// The way it grows, and how much it keeps to that, from 0 to 1. `DOWN` makes it hang or root.
    toward: [f64; 3] = UP
    pull: f64 = 0.5
    /// From 0 for straight shoots to 1 for crooked ones.
    wander: f64 = 0.5
    /// Only there, and not there: `[patch("front")]`, `[patch_inside(shape)]`.
    on: Vec<CoatRegion> = []
    bare: Vec<CoatRegion> = []
    /// Only above and below these heights.
    above: f64 = UNSET
    below: f64 = UNSET
    /// Laid along the shoots, one of them at each place. Each lies on the ground with its front as the tip.
    leaves: Vec<Shape> = []
    /// So many metres from one leaf to the next. Without it about half a leaf.
    leaf_every: f64 = UNSET
    /// About how many degrees their tips stand off the surface.
    lift: f64 = 30.0
    /// The most that leaves differ in size, as a share.
    vary: f64 = 0.25
}
```

## helpers

Use mm and cm for dimensions, and seeded random for repeatable variation. The same seed yields the same model on a later build.

```text
mm(v: f64) -> f64
cm(v: f64) -> f64
deg(radians: f64) -> f64
polar(radius: f64, angle: f64, o: PolarMore = PolarMore {}) -> [f64; 3]
plus(a: [f64; 3], b: [f64; 3]) -> [f64; 3]
minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3]
times(a: [f64; 3], by: f64) -> [f64; 3]
mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3]
dot(a: [f64; 3], b: [f64; 3]) -> f64
cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3]
length(a: [f64; 3]) -> f64
distance(a: [f64; 3], b: [f64; 3]) -> f64
unit(a: [f64; 3]) -> [f64; 3]
random(seed: str) -> Random
Random.next(mut r: Random) -> f64
Random.between(mut r: Random, least: f64, most: f64) -> f64
Random.whole(mut r: Random, least: i64, most: i64) -> i64
Random.pick<T: std.Copy>(mut r: Random, items: [T]) -> T
library_material(given: Material, library: str, name: str) -> Material
fitting(ok: bool, why: str) -> bool
spin_at<W: Where>(axis: [f64; 3], at: W, o: JointMore = JointMore {}) -> Joint
slider_at<W: Where>(axis: [f64; 3], at: W, o: JointMore = JointMore {}) -> Joint

struct PolarMore { y: f64 = 0.0 }
```
