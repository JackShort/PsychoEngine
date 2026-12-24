//! Scenes shared by the solver benchmark and the portable digest check.
//! Layouts use only integer and f32 arithmetic fixed by the source, so a
//! scene is the same on every platform.
use world::physics::ragdoll::{Bone, Options, Ragdoll};
use world::physics::{Joint, JointKind, Spring};
use world::physics::{BodyAction, CharacterMove};
use world::{Body, BodyKind, Physics, PhysicsConfig, Shape};

pub const NAMES: [&str; 15] =
    ["boxes", "spheres", "chains", "ragdolls", "machines", "roller", "skittles", "walkers", "street", "hall", "wall", "net", "ridges", "tears", "snaps"];

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];

struct Random(u64);
impl Random {
    /// A fixed 64-bit LCG. Scene layouts must not depend on the platform.
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) / 16777216.
    }
}

/// The library's `cbrt` may round differently in WebAssembly. Division and
/// addition may not.
fn cube_root(x: f32) -> f32 {
    let mut root = x.max(1.);
    for _ in 0..60 {
        root = (2. * root + x / (root * root)) / 3.;
    }
    root
}

fn dynamic(shape: Shape) -> Body {
    Body { shape, ..Default::default() }
}
fn fixed(shape: Shape) -> Body {
    Body { kind: BodyKind::Static, shape, ..Default::default() }
}
fn world(joints: Vec<Joint>) -> Physics {
    Physics::new(PhysicsConfig { joints, ..Default::default() }).expect("valid config")
}

/// Four-high stacks of boxes on flat terrain, released just above rest.
fn boxes(n: usize) -> Physics {
    let mut w = world(vec![]);
    let side = (n as f32 / 4.).sqrt().ceil() as usize;
    for i in 0..n {
        let column = i / 4;
        let level = (i % 4) as f32;
        let x = (column % side) as f32 * 1.1;
        let z = (column / side) as f32 * 1.1;
        let shape = Shape::Box { half_extents: [0.25; 3] };
        w.insert(&format!("b{i:05}"), &dynamic(shape), [x, 0.26 + level * 0.52, z], IDENTITY).unwrap();
    }
    w
}

/// A brick wall, twice as wide as it is high in bricks, that a ball hits. All
/// bricks touch, so the solver has them in one large island.
fn wall(n: usize) -> Physics {
    let mut w = world(vec![]);
    let wide = ((n as f32 * 2.).sqrt() as usize).max(2);
    for i in 0..n {
        let (row, place) = (i / wide, i % wide);
        let at = [place as f32 * 0.5 + (row % 2) as f32 * 0.25, 0.126 + row as f32 * 0.251, 0.];
        w.insert(&format!("b{i:05}"), &dynamic(Shape::Box { half_extents: [0.249, 0.125, 0.2] }), at, IDENTITY).unwrap();
    }
    let ball = Body { velocity: [0., 0., 12.], mass: 20., ..dynamic(Shape::Sphere { radius: 0.4 }) };
    w.insert("ball", &ball, [wide as f32 * 0.25, 1.5, -6.], IDENTITY).unwrap();
    w
}

/// Boxes, spheres and capsules that tumble over one mesh of uneven ridges, so
/// that many contacts lie on edges between two triangles.
fn ridges(n: usize) -> Physics {
    let mut w = world(vec![]);
    let mut r = Random(11);
    let side = ((n as f32).sqrt().ceil() as usize).max(2) + 6;
    let (mut vertices, mut triangles) = (vec![], vec![]);
    for x in 0..=side {
        for z in 0..=side {
            vertices.push([x as f32, (x % 2) as f32 * 0.35 + r.unit() * 0.3, z as f32]);
        }
    }
    for x in 0..side {
        for z in 0..side {
            let k = (x * (side + 1) + z) as u16;
            let next = k + side as u16 + 1;
            triangles.extend([[k, k + 1, next], [next, k + 1, next + 1]]);
        }
    }
    w.insert("floor", &fixed(Shape::Mesh { vertices, triangles }), [0.; 3], IDENTITY).unwrap();
    for i in 0..n {
        let shape = match i % 3 {
            0 => Shape::Box { half_extents: [0.25, 0.2, 0.3] },
            1 => Shape::Sphere { radius: 0.25 },
            _ => Shape::Capsule { radius: 0.15, half_height: 0.2 },
        };
        let at = [3. + (i % (side - 6)) as f32 + r.unit() * 0.4, 1.2 + r.unit(), 3. + (i / (side - 6)) as f32 + r.unit() * 0.4];
        let body = Body { velocity: [r.unit() * 4. - 2., 0., r.unit() * 4. - 2.], ..dynamic(shape) };
        w.insert(&format!("b{i:05}"), &body, at, IDENTITY).unwrap();
    }
    w
}

/// A square net of ropes that is held at its edge and catches boxes. `n` counts
/// the knots. All joints are in one large island.
fn net(n: usize) -> Physics {
    let side = ((n as f32).sqrt() as usize).max(3);
    let id = |x: usize, z: usize| format!("k{x:03}.{z:03}");
    let rope = |a: String, b: String, length: f32| Joint {
        id: None,
        a,
        b,
        anchor_a: [0.; 3],
        anchor_b: [0.; 3],
        kind: JointKind::Rope { length },
        contacts: false,
        ..Joint::default()
    };
    let mut ropes = vec![];
    for x in 0..side {
        for z in 0..side {
            if x + 1 < side && z > 0 && z + 1 < side {
                ropes.push(rope(id(x, z), id(x + 1, z), 0.42));
            }
            if z + 1 < side && x > 0 && x + 1 < side {
                ropes.push(rope(id(x, z), id(x, z + 1), 0.42));
            }
        }
    }
    let mut w = world(ropes);
    for x in 0..side {
        for z in 0..side {
            let edge = x == 0 || z == 0 || x + 1 == side || z + 1 == side;
            let shape = Shape::Sphere { radius: 0.12 };
            let knot = if edge { fixed(shape) } else { dynamic(shape) };
            w.insert(&id(x, z), &knot, [x as f32 * 0.4, 8., z as f32 * 0.4], IDENTITY).unwrap();
        }
    }
    let boxes = (side / 4).max(1);
    for i in 0..boxes * boxes {
        let at = [(i % boxes) as f32 * 1.5 + 0.9, 8.6, (i / boxes) as f32 * 1.5 + 0.9];
        w.insert(&format!("b{i:04}"), &dynamic(Shape::Box { half_extents: [0.3; 3] }), at, IDENTITY).unwrap();
    }
    w
}

/// The stacks of `boxes`, and a ball that rolls past them without end. With no
/// boxes it is the ball alone.
fn roller(n: usize) -> Physics {
    let mut w = boxes(n);
    let ball = Body { velocity: [1., 0., 0.], can_sleep: false, ..dynamic(Shape::Sphere { radius: 0.3 }) };
    w.insert("ball", &ball, [0., 0.3, -1.5], IDENTITY).unwrap();
    w
}

/// Separate boxes and 32 balls that never stop, rolling between them, over them
/// and against them. Most boxes sleep, and a few wake in many ticks.
fn skittles(n: usize) -> Physics {
    let mut w = world(vec![]);
    let side = ((n as f32).sqrt().ceil() as usize).max(1);
    for i in 0..n {
        let at = [(i % side) as f32 * 1.2, 0.25, (i / side) as f32 * 1.2];
        w.insert(&format!("b{i:05}"), &dynamic(Shape::Box { half_extents: [0.24, 0.25, 0.24] }), at, IDENTITY).unwrap();
    }
    for k in 0..32 {
        let ball = Body { velocity: [3., 0., 0.4], can_sleep: false, ..dynamic(Shape::Sphere { radius: 0.2 }) };
        // Half of the IDs sort before the boxes and half after them.
        let id = format!("{}{k:02}", if k % 2 == 0 { "a" } else { "z" });
        w.insert(&id, &ball, [-0.6, 0.2, 0.6 + k as f32 * side as f32 * 0.03], IDENTITY).unwrap();
    }
    w
}

/// Characters that walk to and fro in lanes: on bare ground, over 4,096 static
/// tiles, or between as many boxes that sleep. `n` counts the characters.
fn walkers(n: usize, around: Option<BodyKind>) -> Physics {
    const SIDE: usize = 64;
    let mut w = world(vec![]);
    for i in 0..around.map_or(0, |_| SIDE * SIDE) {
        let (x, z) = ((i % SIDE) as f32 * 1.2, (i / SIDE) as f32 * 1.2);
        let (body, y) = match around {
            Some(BodyKind::Static) => (fixed(Shape::Box { half_extents: [0.6, 0.05, 0.6] }), 0.05),
            _ => (dynamic(Shape::Box { half_extents: [0.24, 0.25, 0.24] }), 0.25),
        };
        w.insert(&format!("b{i:05}"), &body, [x, y, z], IDENTITY).unwrap();
    }
    let floor = if around == Some(BodyKind::Static) { 0.1 } else { 0. };
    for k in 0..n {
        let body = Body { kind: BodyKind::Kinematic, shape: Shape::Capsule { radius: 0.2, half_height: 0.6 }, ..Default::default() };
        let at = [3. + (k / 60) as f32 * 16., floor + 0.801, 0.6 + (k % 60) as f32 * 1.2];
        w.insert(&walker(k), &body, at, IDENTITY).unwrap();
    }
    w
}
fn walker(k: usize) -> String {
    // Half of the IDs sort before the boxes and half after them.
    format!("{}{k:04}", if k % 2 == 0 { "a" } else { "z" })
}

/// What a game does before a tick. Only the characters need orders.
pub fn drive(name: &str, n: usize, tick: usize, w: &mut Physics) {
    if !matches!(name, "walkers" | "street" | "hall") {
        return;
    }
    let step = if tick / 90 % 2 == 0 { 0.025 } else { -0.025 };
    for k in 0..n {
        let walk = CharacterMove { displacement: [step, 0., 0.], ..Default::default() };
        w.apply(&walker(k), BodyAction::MoveAndSlide(walk)).unwrap();
    }
}

/// Spheres poured into a walled pit. Dense, constantly changing contacts.
/// The four walls count toward n.
fn spheres(n: usize) -> Physics {
    let n = n.saturating_sub(4);
    let mut w = world(vec![]);
    let side = (cube_root(n as f32) * 0.45).max(2.);
    for (k, (x, z, hx, hz)) in [(-side, 0., 0.2, side), (side, 0., 0.2, side), (0., -side, side, 0.2), (0., side, side, 0.2)]
        .into_iter()
        .enumerate()
    {
        let shape = Shape::Box { half_extents: [hx + 0.2, 50., hz + 0.2] };
        w.insert(&format!("wall{k}"), &fixed(shape), [x, 50., z], IDENTITY).unwrap();
    }
    let mut r = Random(7);
    let per_layer = ((side - 0.5) * 2. / 0.62).floor().max(1.) as usize;
    for i in 0..n {
        let layer = i / (per_layer * per_layer);
        let cell = i % (per_layer * per_layer);
        let x = -side + 0.6 + (cell % per_layer) as f32 * 0.62 + r.unit() * 0.02;
        let z = -side + 0.6 + (cell / per_layer) as f32 * 0.62 + r.unit() * 0.02;
        let shape = Shape::Sphere { radius: 0.25 + r.unit() * 0.05 };
        w.insert(&format!("s{i:05}"), &dynamic(shape), [x, 0.5 + layer as f32 * 0.65, z], IDENTITY).unwrap();
    }
    w
}

/// Hanging chains of 16 capsules on ball joints, pushed sideways. Each
/// chain's static pin counts toward n.
fn chains(n: usize) -> Physics {
    const LINKS: usize = 16;
    let count = (n / (LINKS + 1)).max(1);
    let mut joints = vec![];
    for c in 0..count {
        for l in 0..LINKS {
            let a = format!("c{c:04}l{l:02}");
            let b = if l == 0 { format!("c{c:04}pin") } else { format!("c{c:04}l{:02}", l - 1) };
            joints.push(Joint {
                id: None,
                a,
                b,
                anchor_a: [0., 0.15, 0.],
                anchor_b: if l == 0 { [0.; 3] } else { [0., -0.15, 0.] },
                kind: JointKind::Ball,
                contacts: false,
                ..Joint::default()
            });
        }
    }
    let mut w = world(joints);
    let side = (count as f32).sqrt().ceil() as usize;
    for c in 0..count {
        let x = (c % side) as f32 * 0.8;
        let z = (c / side) as f32 * 0.8;
        let top = 8.;
        w.insert(&format!("c{c:04}pin"), &fixed(Shape::Sphere { radius: 0.05 }), [x, top, z], IDENTITY).unwrap();
        for l in 0..LINKS {
            let body = Body {
                velocity: [1.5, 0., 0.5],
                ..dynamic(Shape::Capsule { radius: 0.05, half_height: 0.1 })
            };
            w.insert(&format!("c{c:04}l{l:02}"), &body, [x, top - 0.15 - l as f32 * 0.3, z], IDENTITY).unwrap();
        }
    }
    w
}

/// One of every limited or sprung joint per unit of five bodies: a motor
/// driving a slider between its stops on a static base, a bob on a distance
/// spring under the slider, a pendant on a cone-twist joint under the bob,
/// and a sprung door swinging into its hinge limits.
fn machines(n: usize) -> Physics {
    let count = (n / 5).max(1);
    let id = |u: usize, part: &str| format!("m{u:04}{part}");
    let mut joints = vec![];
    for u in 0..count {
        let joint = |a: &str, b: &str, anchor_a, anchor_b, kind| Joint {
            id: None,
            a: id(u, a),
            b: id(u, b),
            anchor_a,
            anchor_b,
            kind,
            contacts: false,
            ..Joint::default()
        };
        let drive = if u % 2 == 0 { 0.8 } else { -0.8 };
        joints.push(joint("slide", "base", [0.; 3], [0., 0.3, 0.], JointKind::Slider {
            axis_b: [1., 0., 0.],
            rotation: IDENTITY,
            limits: Some([-0.4, 0.4]),
            motor_speed: drive,
            max_force: 30.,
            spring: None,
        }));
        joints.push(joint("bob", "slide", [0.; 3], [0.; 3], JointKind::Distance {
            distance: 0.6,
            spring: Some(Spring { stiffness: 200., damping: 5., rest: 0., max_force: 0. }),
        }));
        joints.push(joint("pendant", "bob", [0., 0.14, 0.], [0., -0.08, 0.], JointKind::ConeTwist {
            axis_a: [0., 1., 0.],
            axis_b: [0., 1., 0.],
            swing: 0.5,
            twist: Some([-0.3, 0.3]),
            spring: None,
            target: None,
        }));
        joints.push(joint("door", "base", [-0.2, 0., 0.], [0., 0., 0.3], JointKind::Hinge {
            axis_a: [0., 1., 0.],
            axis_b: [0., 1., 0.],
            motor_speed: 0.,
            max_torque: 0.,
            limits: Some([-1., 1.]),
            spring: Some(Spring { stiffness: 4., damping: 0.4, rest: 0.5, max_force: 0. }),
        }));
    }
    let mut w = world(joints);
    let side = (count as f32).sqrt().ceil() as usize;
    for u in 0..count {
        let (x, y, z) = ((u % side) as f32 * 1.6, 1.6, (u / side) as f32 * 1.2);
        let mut put = |part: &str, body: Body, at: [f32; 3]| w.insert(&id(u, part), &body, at, IDENTITY).unwrap();
        put("base", fixed(Shape::Box { half_extents: [0.1; 3] }), [x, y, z]);
        put("slide", dynamic(Shape::Sphere { radius: 0.1 }), [x, y + 0.3, z]);
        put("bob", Body { mass: 0.5, ..dynamic(Shape::Sphere { radius: 0.08 }) }, [x, y - 0.3, z]);
        let pendant = Body {
            mass: 0.3,
            velocity: [0., 0., 1.5],
            angular_velocity: [0., 4., 0.],
            ..dynamic(Shape::Capsule { radius: 0.04, half_height: 0.1 })
        };
        put("pendant", pendant, [x, y - 0.52, z]);
        let door = Body { angular_velocity: [0., 3., 0.], ..dynamic(Shape::Box { half_extents: [0.2, 0.25, 0.02] }) };
        put("door", door, [x + 0.2, y, z + 0.3]);
    }
    w
}

/// A 1.78 m T-pose with the usual bone names.
fn skeleton() -> Vec<Bone> {
    let mut bones: Vec<Bone> = vec![];
    let mut add = |name: &str, parent: Option<&str>, translation: [f32; 3]| {
        let parent = parent.map(|p| bones.iter().position(|b| b.name == p).expect("parent first"));
        bones.push(Bone { name: name.into(), parent, translation, rotation: IDENTITY });
    };
    add("Hips", None, [0., 1., 0.]);
    add("Spine", Some("Hips"), [0., 1.1, 0.]);
    add("Spine2", Some("Spine"), [0., 1.34, 0.]);
    add("Neck", Some("Spine2"), [0., 1.5, 0.]);
    add("Head", Some("Neck"), [0., 1.58, 0.]);
    add("HeadTop_End", Some("Head"), [0., 1.78, 0.]);
    for (side, x) in [("Left", 1f32), ("Right", -1.)] {
        let name = |part: &str| format!("{side}{part}");
        add(&name("Arm"), Some("Spine2"), [0.18 * x, 1.46, 0.]);
        add(&name("ForeArm"), Some(&name("Arm")), [0.46 * x, 1.46, 0.]);
        add(&name("Hand"), Some(&name("ForeArm")), [0.72 * x, 1.46, 0.]);
        add(&name("HandMiddle1"), Some(&name("Hand")), [0.81 * x, 1.46, 0.]);
        add(&name("UpLeg"), Some("Hips"), [0.09 * x, 0.93, 0.]);
        add(&name("Leg"), Some(&name("UpLeg")), [0.09 * x, 0.5, 0.]);
        add(&name("Foot"), Some(&name("Leg")), [0.09 * x, 0.08, 0.]);
        add(&name("ToeBase"), Some(&name("Foot")), [0.09 * x, 0., 0.14]);
    }
    bones
}

/// Ragdolls of sixteen bodies and fifteen limited joints dropped lying into
/// a walled pit in three staggered layers. The four walls count toward n.
fn ragdolls(n: usize) -> Physics {
    let count = (n.saturating_sub(4) / 16).max(1);
    let bones = skeleton();
    let per_row = ((count as f32 / 3.).sqrt().ceil() as usize).max(1);
    // A lying doll covers 1.8 m by 1.8 m: arms out along X, head toward −Z.
    let (dx, dz) = (1.9f32, 2.0f32);
    let (half_x, half_z) = (per_row as f32 * dx / 2. + 0.5, per_row as f32 * dz / 2. + 0.5);
    let mut w = world(vec![]);
    for (k, (x, z, hx, hz)) in
        [(-half_x, 0., 0.2, half_z), (half_x, 0., 0.2, half_z), (0., -half_z, half_x, 0.2), (0., half_z, half_x, 0.2)]
            .into_iter()
            .enumerate()
    {
        let shape = Shape::Box { half_extents: [hx + 0.2, 50., hz + 0.2] };
        w.insert(&format!("wall{k}"), &fixed(shape), [x + x.signum() * 0.4, 50., z + z.signum() * 0.4], IDENTITY).unwrap();
    }
    let mut r = Random(11);
    // Lying face up: model +Y along world −Z.
    let lying = [-std::f32::consts::FRAC_1_SQRT_2, 0., 0., std::f32::consts::FRAC_1_SQRT_2];
    for i in 0..count {
        let options = Options { prefix: format!("r{i:04}"), group: i as u32 + 1, ..Default::default() };
        let doll = Ragdoll::assemble(&bones, &options).expect("a humanoid skeleton");
        let (layer, cell) = (i / (per_row * per_row), i % (per_row * per_row));
        // Upper layers are offset so limbs land across the dolls below.
        let shift = layer as f32 * 0.35;
        let x = -half_x + 1.45 + (cell % per_row) as f32 * dx - shift + r.unit() * 0.05;
        let z = -half_z + 2.35 + (cell / per_row) as f32 * dz - shift + r.unit() * 0.05;
        doll.install(&mut w, [x, 0.2 + layer as f32 * 0.5, z], lying, true).unwrap();
    }
    w
}

/// The same scene with joints that break above a force in newtons.
fn fragile(mut w: Physics, force: f32) -> Physics {
    for joint in 0..w.config().joints.len() {
        w.set_joint_break(joint, Some(force), None).unwrap();
    }
    w
}

pub fn scene(name: &str, n: usize) -> Physics {
    match name {
        "boxes" => boxes(n),
        "spheres" => spheres(n),
        "chains" => chains(n),
        "ragdolls" => ragdolls(n),
        "machines" => machines(n),
        "roller" => roller(n),
        "skittles" => skittles(n),
        "walkers" => walkers(n, None),
        "street" => walkers(n, Some(BodyKind::Static)),
        "hall" => walkers(n, Some(BodyKind::Dynamic)),
        "wall" => wall(n),
        "net" => net(n),
        "ridges" => ridges(n),
        "tears" => fragile(net(n), 400.),
        "snaps" => fragile(ragdolls(n), 2000.),
        other => panic!("unknown scene {other}. Expected one of {NAMES:?}"),
    }
}

