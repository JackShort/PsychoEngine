//! Box3D-style rigid-body stress fixtures, thread/checkpoint determinism
//! checks, and Phase 1–4 quality gates.
//!
//! All scene builders use pure deterministic integer/f32 arithmetic (no RNG
//! crates, no platform-dependent iteration order) so every fixture produces
//! identical initial state across platforms.
use super::*;
use crate::parallel::with_threads;
use std::f64::consts::FRAC_PI_2;

const WALL_X: f32 = 0.0;
const MESH_TILE_COUNT: usize = 16;
const MESH_TILE_LEN: f32 = 1.15;
const MESH_HALF_Z: f32 = 4.0;
const TOWER_BOX_HALF: f32 = 0.25;
const TOWER_CLEARANCE: f32 = 0.001;
const CHAIN_ANCHOR_Y: f32 = 16.0;
const CHAIN_HALF_SPAN: f32 = 0.15;

/// Pure 64-bit LCG matching `examples/support/physics_scenes.rs`.
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as f32) / 16_777_216.0
    }
}

fn q_arr(q: Q) -> [f32; 4] {
    q.normalize().to_array().map(|v| v as f32)
}

fn q_z(angle: f64) -> [f32; 4] {
    q_arr(Q::from_rotation_z(angle))
}

fn insert_ordered(
    config: PhysicsConfig,
    mut items: Vec<(String, Body, [f32; 3], [f32; 4])>,
    reverse: bool,
) -> Physics {
    let mut w = Physics::new(config).unwrap();
    if reverse {
        items.reverse();
    }
    for (id, b, p, q) in items {
        w.insert(&id, &b, p, q).unwrap();
    }
    w.validate().unwrap();
    w
}

// ---------------------------------------------------------------------------
// Reusable deterministic Box3D stress fixtures
// ---------------------------------------------------------------------------

/// `count` stacked 0.5 m cubes on flat terrain with 1 mm initial clearance.
fn tall_tower_ordered(count: usize, reverse: bool) -> Physics {
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let b = Body {
            shape: cube(TOWER_BOX_HALF, TOWER_BOX_HALF, TOWER_BOX_HALF),
            friction: 0.6,
            restitution: 0.0,
            ..Default::default()
        };
        let y = TOWER_BOX_HALF + TOWER_CLEARANCE + i as f32 * (2.0 * TOWER_BOX_HALF + TOWER_CLEARANCE);
        items.push((format!("box_{i:02}"), b, [0.0, y, 0.0], IDENTITY));
    }
    insert_ordered(PhysicsConfig::default(), items, reverse)
}

fn tall_tower(count: usize) -> Physics {
    tall_tower_ordered(count, false)
}

/// 100 kg 0.5 m cube resting directly on a 1 kg 0.5 m cube on flat terrain (100:1 mass ratio).
fn high_mass_ratio() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let light = Body {
        shape: cube(0.25, 0.25, 0.25),
        mass: 1.0,
        friction: 0.6,
        restitution: 0.0,
        ..Default::default()
    };
    let heavy = Body {
        shape: cube(0.25, 0.25, 0.25),
        mass: 100.0,
        friction: 0.6,
        restitution: 0.0,
        ..Default::default()
    };
    put(&mut w, "light", light, [0.0, 0.25, 0.0]);
    put(&mut w, "heavy", heavy, [0.0, 0.751, 0.0]);
    w.validate().unwrap();
    w
}

/// Horizontal pendulum chain of `links` capsules on `JointKind::Ball` joints
/// hanging from a static anchor, with a 10:1 heavy bob (10 kg vs 1 kg) at the tip.
fn heavy_chain(links: usize) -> Physics {
    assert!(links >= 1, "heavy_chain requires at least one link");
    let mut joints = Vec::with_capacity(links);
    for i in 0..links {
        let a = format!("link_{i:02}");
        let b = if i == 0 {
            "pin".to_owned()
        } else {
            format!("link_{:02}", i - 1)
        };
        joints.push(Joint {
            id: Some(format!("j_{i:02}")),
            a,
            b,
            anchor_a: [0.0, CHAIN_HALF_SPAN, 0.0],
            anchor_b: if i == 0 {
                [0.0; 3]
            } else {
                [0.0, -CHAIN_HALF_SPAN, 0.0]
            },
            kind: JointKind::Ball,
            contacts: false,
        });
    }
    let mut w = Physics::new(PhysicsConfig {
        joints,
        ..Default::default()
    })
    .unwrap();
    put(&mut w, "pin", solid(sphere(0.05)), [0.0, CHAIN_ANCHOR_Y, 0.0]);
    // Rotate +90 deg about Z so local +Y points along -X (toward parent) and
    // local -Y points along +X (toward child). Every joint starts with zero gap.
    let horiz = q_z(FRAC_PI_2);
    for i in 0..links {
        let mass = if i + 1 == links { 10.0 } else { 1.0 };
        let link = Body {
            shape: capsule(0.05, 0.1),
            mass,
            friction: 0.4,
            restitution: 0.0,
            ..Default::default()
        };
        let x = CHAIN_HALF_SPAN + i as f32 * (2.0 * CHAIN_HALF_SPAN);
        w.insert(&format!("link_{i:02}"), &link, [x, CHAIN_ANCHOR_Y, 0.0], horiz)
            .unwrap();
    }
    w.validate().unwrap();
    w
}

/// `count` dynamic spheres (`radius` in `0.25..0.30`) dropped into a 4-walled
/// static box pit on flat terrain.
fn sphere_pit_ordered(count: usize, reverse: bool) -> Physics {
    let per_layer = ((count as f32).cbrt().ceil() as usize).max(2);
    let pitch = 0.64_f32;
    let inner = per_layer as f32 * pitch * 0.5 + 0.15;
    let wall_t = 0.25_f32;
    let wall_h = 10.0_f32;
    let span = inner + wall_t * 2.0;

    let mut items = Vec::with_capacity(count + 4);
    for (k, (x, z, hx, hz)) in [
        (-(inner + wall_t), 0.0, wall_t, span),
        (inner + wall_t, 0.0, wall_t, span),
        (0.0, -(inner + wall_t), span, wall_t),
        (0.0, inner + wall_t, span, wall_t),
    ]
    .into_iter()
    .enumerate()
    {
        items.push((
            format!("wall_{k}"),
            solid(cube(hx, wall_h, hz)),
            [x, wall_h, z],
            IDENTITY,
        ));
    }

    let mut r = Lcg::new(0xB03D_5EED);
    let origin = -0.5 * (per_layer as f32 - 1.0) * pitch;
    let layer_cap = per_layer * per_layer;
    for i in 0..count {
        let layer = i / layer_cap;
        let cell = i % layer_cap;
        let cx = cell % per_layer;
        let cz = cell / per_layer;
        let jx = (r.unit() - 0.5) * 0.03;
        let jz = (r.unit() - 0.5) * 0.03;
        let radius = 0.25 + r.unit() * 0.05;
        let x = origin + cx as f32 * pitch + jx;
        let z = origin + cz as f32 * pitch + jz;
        let y = 0.35 + layer as f32 * 0.65;
        let b = Body {
            shape: sphere(radius),
            friction: 0.6,
            restitution: 0.0,
            ..Default::default()
        };
        items.push((format!("s_{i:03}"), b, [x, y, z], IDENTITY));
    }

    insert_ordered(PhysicsConfig::default(), items, reverse)
}

fn sphere_pit(count: usize) -> Physics {
    sphere_pit_ordered(count, false)
}

/// Fast `ccd: true` sphere (`radius: 0.1`, `150 m/s`) fired at a thin `2 cm`
/// static wall with a static sensor `0.2 m` behind the wall.
fn thin_wall_bullet() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    put(
        &mut w,
        "wall",
        solid(cube(0.01, 2.0, 2.0)),
        [WALL_X, 2.0, 0.0],
    );
    // Wall back face is at WALL_X + 0.01; sensor front face sits 0.20 m behind it.
    put(
        &mut w,
        "behind_sensor",
        Body {
            sensor: true,
            ..solid(cube(0.05, 2.0, 2.0))
        },
        [WALL_X + 0.26, 2.0, 0.0],
    );
    put(
        &mut w,
        "bullet",
        Body {
            shape: sphere(0.1),
            ccd: true,
            velocity: [150.0, 0.0, 0.0],
            restitution: 0.5,
            friction: 0.2,
            ..Default::default()
        },
        [WALL_X - 4.0, 2.0, 0.0],
    );
    w.validate().unwrap();
    w
}

/// Flat horizontal floor at `y = 0` built from 16 stitched quad tiles (32
/// triangles with shared vertices and alternating internal diagonal edges).
fn stitched_mesh_floor() -> Shape {
    let mut vertices = Vec::with_capacity((MESH_TILE_COUNT + 1) * 2);
    for i in 0..=MESH_TILE_COUNT {
        let x = i as f32 * MESH_TILE_LEN;
        vertices.push([x, 0.0, -MESH_HALF_Z]);
        vertices.push([x, 0.0, MESH_HALF_Z]);
    }
    let mut triangles = Vec::with_capacity(MESH_TILE_COUNT * 2);
    for i in 0..MESH_TILE_COUNT {
        let v00 = (2 * i) as u16;
        let v01 = (2 * i + 1) as u16;
        let v10 = (2 * i + 2) as u16;
        let v11 = (2 * i + 3) as u16;
        // All triangles are wound CCW from +Y so every face normal is +Y.
        if i % 2 == 0 {
            triangles.push([v00, v01, v10]);
            triangles.push([v10, v01, v11]);
        } else {
            triangles.push([v00, v01, v11]);
            triangles.push([v00, v11, v10]);
        }
    }
    Shape::Mesh {
        vertices,
        triangles,
    }
}

/// 0.4 m cube, sphere, and upright capsule sliding at 6.0 m/s with low friction
/// (0.02) in parallel lanes across all 16 stitched quad tiles of a flat mesh.
fn stitched_mesh_slide() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    put(
        &mut w,
        "floor",
        Body {
            friction: 0.02,
            restitution: 0.0,
            ..solid(stitched_mesh_floor())
        },
        [0.0, 0.0, 0.0],
    );
    let base = Body {
        velocity: [6.0, 0.0, 0.0],
        friction: 0.02,
        restitution: 0.0,
        terrain: false,
        ..Default::default()
    };
    put(
        &mut w,
        "cube",
        Body {
            shape: cube(0.2, 0.2, 0.2),
            ..base.clone()
        },
        [0.5, 0.2, -2.0],
    );
    put(
        &mut w,
        "sphere",
        Body {
            shape: sphere(0.2),
            ..base.clone()
        },
        [0.5, 0.2, 0.0],
    );
    put(
        &mut w,
        "capsule",
        Body {
            shape: capsule(0.15, 0.25),
            lock_rotation: true,
            ..base
        },
        [0.5, 0.4, 2.0],
    );
    w.validate().unwrap();
    w
}

/// Analytic translating + banking (~25 deg) + yawing kinematic deck pose at `tick`.
fn moving_frame_deck_pose(tick: u32) -> (V, Q) {
    let t = f64::from(tick) / f64::from(crate::HZ);
    let p = dvec3(12.0 * t, 10.0 + 0.35 * (t * 1.5).sin(), -6.0 * t);
    let bank = 25.0_f64.to_radians() + 4.0_f64.to_radians() * (t * 2.0).sin();
    let yaw = 0.45 * t;
    let q = (Q::from_rotation_y(yaw) * Q::from_rotation_x(bank)).normalize();
    (p, q)
}

fn drive_moving_frame_deck(w: &mut Physics, tick: u32) {
    let (p, q) = moving_frame_deck_pose(tick);
    w.apply(
        "deck",
        BodyAction::KinematicTarget {
            translation: arr(p),
            rotation: q_arr(q),
        },
    )
    .unwrap();
}

/// Dynamic 4-box stack riding a translating and banking (25 deg) kinematic deck
/// via `Body.frame`.
fn mixed_moving_frame_stack() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let (p0, q0) = moving_frame_deck_pose(0);
    let deck = Body {
        kind: BodyKind::Kinematic,
        shape: cube(6.0, 0.25, 6.0),
        friction: 0.7,
        restitution: 0.0,
        terrain: false,
        ..Default::default()
    };
    w.insert("deck", &deck, arr(p0), q_arr(q0)).unwrap();

    for i in 0..4usize {
        let local_y = 0.25 + TOWER_BOX_HALF + TOWER_CLEARANCE + i as f32 * (2.0 * TOWER_BOX_HALF + TOWER_CLEARANCE);
        let world_p = p0 + q0 * dvec3(0.0, f64::from(local_y), 0.0);
        let b = Body {
            shape: cube(TOWER_BOX_HALF, TOWER_BOX_HALF, TOWER_BOX_HALF),
            friction: 0.6,
            restitution: 0.0,
            terrain: false,
            frame: Some("deck".into()),
            ..Default::default()
        };
        w.insert(&format!("stack_{i}"), &b, arr(world_p), q_arr(q0))
            .unwrap();
    }
    w.validate().unwrap();
    w
}

// ---------------------------------------------------------------------------
// Harness & metric measurement helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Fixture {
    TallTower,
    HighMassRatio,
    HeavyChain,
    SpherePit,
    ThinWallBullet,
    StitchedMeshSlide,
    MixedMovingFrameStack,
}

const ALL_FIXTURES: [Fixture; 7] = [
    Fixture::TallTower,
    Fixture::HighMassRatio,
    Fixture::HeavyChain,
    Fixture::SpherePit,
    Fixture::ThinWallBullet,
    Fixture::StitchedMeshSlide,
    Fixture::MixedMovingFrameStack,
];

impl Fixture {
    fn name(self) -> &'static str {
        match self {
            Self::TallTower => "tall_tower(12)",
            Self::HighMassRatio => "high_mass_ratio",
            Self::HeavyChain => "heavy_chain(32)",
            Self::SpherePit => "sphere_pit(256)",
            Self::ThinWallBullet => "thin_wall_bullet",
            Self::StitchedMeshSlide => "stitched_mesh_slide",
            Self::MixedMovingFrameStack => "mixed_moving_frame_stack",
        }
    }
    fn build(self) -> Physics {
        match self {
            Self::TallTower => tall_tower(12),
            Self::HighMassRatio => high_mass_ratio(),
            Self::HeavyChain => heavy_chain(32),
            Self::SpherePit => sphere_pit(256),
            Self::ThinWallBullet => thin_wall_bullet(),
            Self::StitchedMeshSlide => stitched_mesh_slide(),
            Self::MixedMovingFrameStack => mixed_moving_frame_stack(),
        }
    }
    fn terrain(self) -> Terrain {
        match self {
            Self::StitchedMeshSlide | Self::MixedMovingFrameStack => void(),
            _ => Terrain::default(),
        }
    }
    fn determinism_ticks(self) -> u32 {
        match self {
            Self::SpherePit => 120,
            Self::StitchedMeshSlide => 180,
            _ => 150,
        }
    }
    fn pre_step(self, w: &mut Physics, tick: u32) {
        if matches!(self, Self::MixedMovingFrameStack) {
            drive_moving_frame_deck(w, tick);
        }
    }
}

fn assert_finite_poses(w: &Physics, context: &str) {
    w.validate()
        .unwrap_or_else(|e| panic!("{context}: validate failed: {e}"));
    for (id, p) in w.poses() {
        let ok = p.translation.iter().all(|v| v.is_finite())
            && p.rotation.iter().all(|v| v.is_finite())
            && p.velocity.iter().all(|v| v.is_finite())
            && p.angular_velocity.iter().all(|v| v.is_finite());
        assert!(ok, "{context}: non-finite pose on {id}: {p:?}");
    }
}

fn max_joint_anchor_gap(w: &Physics) -> (f64, usize) {
    let mut worst = 0.0_f64;
    let mut worst_idx = 0usize;
    for (idx, joint) in w.config().joints.iter().enumerate() {
        let pa = w.pose(&joint.a).unwrap();
        let pb = w.pose(&joint.b).unwrap();
        let wa = vec(pa.translation) + quat(pa.rotation) * vec(joint.anchor_a);
        let wb = vec(pb.translation) + quat(pb.rotation) * vec(joint.anchor_b);
        let gap = wa.distance(wb);
        if gap > worst {
            worst = gap;
            worst_idx = idx;
        }
    }
    (worst, worst_idx)
}

struct TowerMetrics {
    top_y: f64,
    top_horiz_drift: f64,
    max_tilt_deg: f64,
    asleep: usize,
    count: usize,
}

fn measure_tall_tower(count: usize, ticks: u32) -> TowerMetrics {
    let mut w = tall_tower(count);
    let terrain = Terrain::default();
    for tick in 1..=ticks {
        w.step_at(&terrain, 0.0, tick).unwrap();
    }
    let top = w.pose(&format!("box_{:02}", count - 1)).unwrap();
    let top_y = f64::from(top.translation[1]);
    let top_horiz_drift = f64::from(top.translation[0]).hypot(f64::from(top.translation[2]));
    let mut max_tilt_deg = 0.0_f64;
    let mut asleep = 0usize;
    for i in 0..count {
        let p = w.pose(&format!("box_{i:02}")).unwrap();
        if p.sleeping {
            asleep += 1;
        }
        let up = quat(p.rotation) * V::Y;
        let tilt = up.y.clamp(-1.0, 1.0).acos().to_degrees();
        max_tilt_deg = max_tilt_deg.max(tilt);
    }
    TowerMetrics {
        top_y,
        top_horiz_drift,
        max_tilt_deg,
        asleep,
        count,
    }
}

struct MassRatioMetrics {
    light_y: f64,
    heavy_y: f64,
    bottom_compression_m: f64,
    total_compression_m: f64,
    max_horiz_drift_m: f64,
}

fn measure_high_mass_ratio(ticks: u32) -> MassRatioMetrics {
    let mut w = high_mass_ratio();
    let terrain = Terrain::default();
    for tick in 1..=ticks {
        w.step_at(&terrain, 0.0, tick).unwrap();
    }
    let light = w.pose("light").unwrap();
    let heavy = w.pose("heavy").unwrap();
    let light_y = f64::from(light.translation[1]);
    let heavy_y = f64::from(heavy.translation[1]);
    let bottom_compression_m = (0.25 - light_y).max(0.0);
    let total_compression_m = (0.75 - heavy_y).max(0.0);
    let light_drift = f64::from(light.translation[0]).hypot(f64::from(light.translation[2]));
    let heavy_drift = f64::from(heavy.translation[0]).hypot(f64::from(heavy.translation[2]));
    MassRatioMetrics {
        light_y,
        heavy_y,
        bottom_compression_m,
        total_compression_m,
        max_horiz_drift_m: light_drift.max(heavy_drift),
    }
}

struct ChainMetrics {
    max_joint_gap_m: f64,
    peak_tick: u32,
    worst_joint: usize,
}

fn measure_heavy_chain(links: usize, ticks: u32) -> ChainMetrics {
    let mut w = heavy_chain(links);
    let terrain = Terrain::default();
    let (init_gap, _) = max_joint_anchor_gap(&w);
    assert!(init_gap < 1e-4, "heavy_chain initial anchor gap {init_gap}");
    let mut max_joint_gap_m = 0.0_f64;
    let mut peak_tick = 0u32;
    let mut worst_joint = 0usize;
    for tick in 1..=ticks {
        w.step_at(&terrain, 0.0, tick).unwrap();
        let (gap, idx) = max_joint_anchor_gap(&w);
        if gap > max_joint_gap_m {
            max_joint_gap_m = gap;
            peak_tick = tick;
            worst_joint = idx;
        }
    }
    ChainMetrics {
        max_joint_gap_m,
        peak_tick,
        worst_joint,
    }
}

struct SpherePitMetrics {
    asleep: usize,
    total: usize,
    asleep_pct: f64,
}

fn measure_sphere_pit(count: usize, ticks: u32) -> SpherePitMetrics {
    let mut w = sphere_pit(count);
    let terrain = Terrain::default();
    for tick in 1..=ticks {
        w.step_at(&terrain, 0.0, tick).unwrap();
    }
    let asleep = (0..count)
        .filter(|i| w.pose(&format!("s_{i:03}")).unwrap().sleeping)
        .count();
    SpherePitMetrics {
        asleep,
        total: count,
        asleep_pct: 100.0 * asleep as f64 / count as f64,
    }
}

struct BodySlideMetrics {
    max_vy: f64,
    max_y_pop: f64,
    end_x: f64,
}

struct MeshSlideMetrics {
    cube: BodySlideMetrics,
    sphere: BodySlideMetrics,
    capsule: BodySlideMetrics,
    max_vy: f64,
    max_y_pop: f64,
}

fn measure_stitched_mesh_slide(ticks: u32) -> MeshSlideMetrics {
    let mut w = stitched_mesh_slide();
    let terrain = void();
    let rest_y = [("cube", 0.2_f64), ("sphere", 0.2_f64), ("capsule", 0.4_f64)];
    let mut max_vy = [0.0_f64; 3];
    let mut max_y_pop = [0.0_f64; 3];
    for tick in 1..=ticks {
        w.step_at(&terrain, 0.0, tick).unwrap();
        for (idx, &(id, ry)) in rest_y.iter().enumerate() {
            let p = w.pose(id).unwrap();
            max_vy[idx] = max_vy[idx].max(f64::from(p.velocity[1]));
            max_y_pop[idx] = max_y_pop[idx].max((f64::from(p.translation[1]) - ry).max(0.0));
        }
    }
    let make = |idx: usize, id: &str| BodySlideMetrics {
        max_vy: max_vy[idx],
        max_y_pop: max_y_pop[idx],
        end_x: f64::from(w.pose(id).unwrap().translation[0]),
    };
    let cube = make(0, "cube");
    let sphere = make(1, "sphere");
    let capsule = make(2, "capsule");
    MeshSlideMetrics {
        max_vy: cube.max_vy.max(sphere.max_vy).max(capsule.max_vy),
        max_y_pop: cube.max_y_pop.max(sphere.max_y_pop).max(capsule.max_y_pop),
        cube,
        sphere,
        capsule,
    }
}

struct MovingFrameMetrics {
    top_local_y: f64,
    max_local_horiz_drift: f64,
    asleep: usize,
}

fn measure_moving_frame_stack(ticks: u32) -> MovingFrameMetrics {
    let mut w = mixed_moving_frame_stack();
    let terrain = void();
    for tick in 1..=ticks {
        drive_moving_frame_deck(&mut w, tick);
        w.step_at(&terrain, 0.0, tick).unwrap();
    }
    let deck = w.pose("deck").unwrap();
    let fp = vec(deck.translation);
    let fq_inv = quat(deck.rotation).conjugate();
    let mut max_local_horiz_drift = 0.0_f64;
    let mut top_local_y = 0.0_f64;
    let mut asleep = 0usize;
    for i in 0..4usize {
        let p = w.pose(&format!("stack_{i}")).unwrap();
        let loc = fq_inv * (vec(p.translation) - fp);
        max_local_horiz_drift = max_local_horiz_drift.max(loc.x.hypot(loc.z));
        if i == 3 {
            top_local_y = loc.y;
        }
        if p.sleeping {
            asleep += 1;
        }
    }
    MovingFrameMetrics {
        top_local_y,
        max_local_horiz_drift,
        asleep,
    }
}

// ---------------------------------------------------------------------------
// Always-run tests (must pass on Phase 0 and every future phase)
// ---------------------------------------------------------------------------

#[test]
fn stress_scenes_are_thread_and_checkpoint_deterministic() {
    for fixture in ALL_FIXTURES {
        let ticks = fixture.determinism_ticks();
        let terrain = fixture.terrain();

        let run_with_threads = |threads: usize, checkpoint_every: Option<u32>| -> Vec<String> {
            with_threads(threads, || {
                let mut w = fixture.build();
                let mut digests = Vec::with_capacity(ticks as usize);
                for tick in 1..=ticks {
                    fixture.pre_step(&mut w, tick);
                    w.step_at(&terrain, 0.0, tick).unwrap_or_else(|e| {
                        panic!("{} (threads={threads}) tick {tick}: {e}", fixture.name())
                    });
                    assert_finite_poses(&w, &format!("{} tick {tick}", fixture.name()));
                    digests.push(crate::fingerprint(&w));
                    if checkpoint_every.is_some_and(|stride| tick % stride == 0) {
                        let json = serde_json::to_string(&w).unwrap();
                        w = serde_json::from_str::<Physics>(&json).unwrap_or_else(|e| {
                            panic!(
                                "{} checkpoint restore failed at tick {tick}: {e}",
                                fixture.name()
                            )
                        });
                        assert_eq!(
                            crate::fingerprint(&w),
                            *digests.last().unwrap(),
                            "{} checkpoint digest changed immediately after restore at tick {tick}",
                            fixture.name()
                        );
                    }
                }
                digests
            })
        };

        let reference = run_with_threads(1, None);

        for threads in [2usize, 4, 8] {
            let parallel = run_with_threads(threads, None);
            let first_diff = reference.iter().zip(&parallel).position(|(a, b)| a != b);
            assert_eq!(
                first_diff,
                None,
                "{}: 1 thread vs {threads} threads diverged at tick {}",
                fixture.name(),
                first_diff.unwrap_or(0) + 1
            );
        }

        let checkpointed = run_with_threads(1, Some(30));
        let first_diff = reference.iter().zip(&checkpointed).position(|(a, b)| a != b);
        assert_eq!(
            first_diff,
            None,
            "{}: uninterrupted vs periodic JSON checkpoint diverged at tick {}",
            fixture.name(),
            first_diff.unwrap_or(0) + 1
        );
    }
}

#[test]
fn stress_scenes_are_insertion_order_invariant() {
    let terrain = Terrain::default();
    let cases: [(&str, Physics, Physics); 2] = [
        ("tall_tower(8)", tall_tower_ordered(8, false), tall_tower_ordered(8, true)),
        ("sphere_pit(64)", sphere_pit_ordered(64, false), sphere_pit_ordered(64, true)),
    ];
    for (name, mut forward, mut reversed) in cases {
        assert_eq!(
            crate::fingerprint(&forward),
            crate::fingerprint(&reversed),
            "{name}: initial digest differed between forward and reversed insertion"
        );
        for tick in 1..=120u32 {
            forward.step_at(&terrain, 0.0, tick).unwrap();
            reversed.step_at(&terrain, 0.0, tick).unwrap();
            assert_eq!(
                crate::fingerprint(&forward),
                crate::fingerprint(&reversed),
                "{name}: forward vs reversed insertion diverged at tick {tick}"
            );
        }
    }
}

#[test]
fn thin_wall_bullet_does_not_tunnel_or_trigger_behind_sensor() {
    let mut w = thin_wall_bullet();
    let terrain = Terrain::default();
    let mut hit_wall = false;
    let mut rebounded = false;
    for tick in 1..=120u32 {
        w.step_at(&terrain, 0.0, tick).unwrap();
        assert_finite_poses(&w, &format!("thin_wall_bullet tick {tick}"));
        let bullet = w.pose("bullet").unwrap();
        assert!(
            bullet.translation[0] < WALL_X,
            "bullet tunneled past thin wall at tick {tick}: {bullet:?}"
        );
        if bullet.velocity[0] < 0.0 {
            rebounded = true;
        }
        for ev in w.events() {
            if ev.a == "behind_sensor" || ev.b == "behind_sensor" {
                panic!(
                    "behind_sensor triggered at tick {tick} (phase={:?}): {ev:?}",
                    ev.phase
                );
            }
            if ev.sensor && ev.phase == ContactPhase::Begin {
                panic!("unexpected sensor Begin event at tick {tick}: {ev:?}");
            }
            if ((ev.a == "bullet" && ev.b == "wall") || (ev.a == "wall" && ev.b == "bullet"))
                && ev.phase == ContactPhase::Begin
            {
                hit_wall = true;
            }
        }
    }
    assert!(hit_wall, "bullet never recorded a collision with wall");
    assert!(rebounded, "bullet did not bounce back off the thin wall");
}

// ---------------------------------------------------------------------------
// Baseline diagnostic report & strict Phase 1–4 Box3D quality gates
// ---------------------------------------------------------------------------

#[test]
#[ignore = "diagnostic metrics report"]
fn box3d_quality_report() {
    let tower = measure_tall_tower(12, 360);
    let mass = measure_high_mass_ratio(240);
    let chain = measure_heavy_chain(32, 240);
    let pit = measure_sphere_pit(256, 360);
    let slide = measure_stitched_mesh_slide(180);
    let frame = measure_moving_frame_stack(180);

    println!("=== Box3D Quality Metrics Report ===");
    println!("tower_top_y={:.6} (ideal=5.750000)", tower.top_y);
    println!("tower_top_horiz_drift_m={:.6}", tower.top_horiz_drift);
    println!("tower_max_tilt_deg={:.4}", tower.max_tilt_deg);
    println!("tower_asleep={}/{}", tower.asleep, tower.count);
    println!(
        "mass_ratio_compression_m={:.6} (bottom={:.6}, light_y={:.6}, heavy_y={:.6}, horiz_drift={:.6})",
        mass.total_compression_m,
        mass.bottom_compression_m,
        mass.light_y,
        mass.heavy_y,
        mass.max_horiz_drift_m
    );
    println!(
        "heavy_chain_max_joint_gap_m={:.6} (peak_tick={}, worst_joint={})",
        chain.max_joint_gap_m, chain.peak_tick, chain.worst_joint
    );
    println!(
        "sphere_pit_asleep_pct={:.2}% ({}/{})",
        pit.asleep_pct, pit.asleep, pit.total
    );
    println!(
        "mesh_slide_max_vy={:.6} (cube={:.6}, sphere={:.6}, capsule={:.6})",
        slide.max_vy, slide.cube.max_vy, slide.sphere.max_vy, slide.capsule.max_vy
    );
    println!(
        "mesh_slide_max_y_pop={:.6} (cube={:.6}, sphere={:.6}, capsule={:.6})",
        slide.max_y_pop, slide.cube.max_y_pop, slide.sphere.max_y_pop, slide.capsule.max_y_pop
    );
    println!(
        "mesh_slide_end_x=(cube={:.3}, sphere={:.3}, capsule={:.3}) / {:.1}",
        slide.cube.end_x,
        slide.sphere.end_x,
        slide.capsule.end_x,
        MESH_TILE_COUNT as f32 * MESH_TILE_LEN
    );
    println!(
        "moving_frame_top_local_y={:.6} (ideal=2.000000), max_local_horiz_drift_m={:.6}, asleep={}/4",
        frame.top_local_y, frame.max_local_horiz_drift, frame.asleep
    );
}

#[test]
fn quality_phase1_tall_tower_stands_and_sleeps() {
    let m = measure_tall_tower(12, 360);
    assert!(
        m.top_horiz_drift < 0.05,
        "12-box tower top drifted {:.4} m horizontally (limit 0.05 m); top_y={:.4}, max_tilt={:.2} deg",
        m.top_horiz_drift,
        m.top_y,
        m.max_tilt_deg
    );
    assert!(
        (m.top_y - 5.75).abs() < 0.05 && m.max_tilt_deg < 5.0,
        "12-box tower did not stay upright: top_y={:.4} (ideal 5.75), max_tilt={:.2} deg",
        m.top_y,
        m.max_tilt_deg
    );
    assert!(
        m.asleep >= 10,
        "12-box tower did not settle to sleep: {}/{} asleep",
        m.asleep,
        m.count
    );
}

#[test]
fn quality_phase1_hundred_to_one_mass_ratio_holds() {
    let m = measure_high_mass_ratio(240);
    assert!(
        m.heavy_y > m.light_y + 0.45,
        "100 kg cube collapsed or fell off 1 kg cube: light_y={:.4}, heavy_y={:.4}",
        m.light_y,
        m.heavy_y
    );
    assert!(
        m.bottom_compression_m < 0.02 && m.total_compression_m < 0.02,
        "100:1 stack compressed too deeply: bottom={:.4} m, total={:.4} m (limit 0.02 m)",
        m.bottom_compression_m,
        m.total_compression_m
    );
    assert!(
        m.max_horiz_drift_m < 0.05,
        "100:1 stack drifted {:.4} m horizontally (limit 0.05 m)",
        m.max_horiz_drift_m
    );
}

#[test]
fn quality_phase1_heavy_chain_stays_closed() {
    let m = measure_heavy_chain(32, 240);
    assert!(
        m.max_joint_gap_m < 0.03,
        "32-link 10:1 heavy chain stretched to {:.4} m at tick {} on joint {} (limit 0.03 m)",
        m.max_joint_gap_m,
        m.peak_tick,
        m.worst_joint
    );
}

#[test]
fn quality_phase1_sphere_pit_settles() {
    let m = measure_sphere_pit(256, 360);
    assert!(
        m.asleep_pct >= 50.0,
        "256-sphere pit only reached {:.1}% asleep ({}/{}) within 360 ticks (target >= 50%)",
        m.asleep_pct,
        m.asleep,
        m.total
    );
}

#[test]
#[ignore = "Phase 4 target: mesh internal-edge ghost-contact filtering"]
fn quality_phase4_stitched_mesh_slide_has_no_ghost_snag() {
    let m = measure_stitched_mesh_slide(180);
    let last_tile_start = f64::from((MESH_TILE_COUNT - 1) as f32 * MESH_TILE_LEN);
    let floor_end = f64::from(MESH_TILE_COUNT as f32 * MESH_TILE_LEN);
    // All 3 bodies must traverse across all 16 stitched tiles (entering tile 15
    // without falling off the far edge).
    for (name, body) in [
        ("cube", &m.cube),
        ("sphere", &m.sphere),
        ("capsule", &m.capsule),
    ] {
        assert!(
            body.end_x > last_tile_start && body.end_x < floor_end,
            "{name} did not traverse all 16 stitched tiles cleanly: end_x={:.3} m (tile 15 is {:.2}..{:.2})",
            body.end_x,
            last_tile_start,
            floor_end
        );
        assert!(
            body.max_vy < 0.02,
            "{name} snagged on mesh internal edge: max_vy={:.5} m/s (limit 0.02 m/s)",
            body.max_vy
        );
        assert!(
            body.max_y_pop < 0.002,
            "{name} bounced on mesh internal edge: max_y_pop={:.5} m (limit 0.002 m)",
            body.max_y_pop
        );
    }
}

// ---------------------------------------------------------------------------
// Phase 2: Speculative Contacts & Per-Island Bullet TOI Tests
// ---------------------------------------------------------------------------

/// 50 fast `ccd: true` bullets (150 m/s) in 50 isolated bays firing at 50 thin
/// 2 cm walls with behind-wall sensors in one world. All 50 impact on substep 0
/// of tick 1, exceeding the old global `MAX_IMPACTS = 32` budget in one substep.
fn fifty_bullet_gallery() -> Physics {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    for k in 0..50usize {
        let z = k as f32 * 8.0;
        // Stagger x slightly inside [-0.475, -0.25] so all 50 bullets hit their
        // 2 cm walls at distinct TOI fractions within substep 0 of tick 1
        // (150 m/s * 1/240 s = 0.625 m/substep).
        let start_x = WALL_X - 0.25 - (k % 10) as f32 * 0.025;
        put(
            &mut w,
            &format!("wall_{k:02}"),
            solid(cube(0.01, 2.0, 2.0)),
            [WALL_X, 2.0, z],
        );
        put(
            &mut w,
            &format!("behind_{k:02}"),
            Body {
                sensor: true,
                ..solid(cube(0.05, 2.0, 2.0))
            },
            [WALL_X + 0.26, 2.0, z],
        );
        put(
            &mut w,
            &format!("bullet_{k:02}"),
            Body {
                shape: sphere(0.1),
                ccd: true,
                velocity: [150.0, 0.0, 0.0],
                restitution: 0.6,
                friction: 0.2,
                ..Default::default()
            },
            [start_x, 2.0, z],
        );
    }
    w.validate().unwrap();
    w
}

#[test]
fn fifty_simultaneous_bullets_exceed_old_global_cap() {
    let terrain = Terrain::default();
    let ticks = 60u32;

    let run_gallery = |threads: usize, checkpoint_every: Option<u32>| -> Vec<String> {
        with_threads(threads, || {
            let mut w = fifty_bullet_gallery();
            let mut hit_wall = [false; 50];
            let mut rebounded = [false; 50];
            let mut digests = Vec::with_capacity(ticks as usize);

            for tick in 1..=ticks {
                w.step_at(&terrain, 0.0, tick).unwrap_or_else(|e| {
                    panic!("fifty_bullet_gallery (threads={threads}) failed at tick {tick}: {e}")
                });
                assert_finite_poses(&w, &format!("fifty_bullet_gallery tick {tick}"));

                for k in 0..50usize {
                    let b = w.pose(&format!("bullet_{k:02}")).unwrap();
                    assert!(
                        b.translation[0] < WALL_X,
                        "bullet_{k:02} tunneled past thin wall at tick {tick}: {b:?}"
                    );
                    if b.velocity[0] < 0.0 {
                        rebounded[k] = true;
                    }
                }

                for ev in w.events() {
                    assert!(
                        !ev.a.starts_with("behind_") && !ev.b.starts_with("behind_"),
                        "behind-wall sensor fired at tick {tick}: {ev:?}"
                    );
                    if ev.phase == ContactPhase::Begin {
                        if let Some(rest) = ev.a.strip_prefix("bullet_")
                            && ev.b == format!("wall_{rest}")
                        {
                            let k: usize = rest.parse().unwrap();
                            hit_wall[k] = true;
                        } else if let Some(rest) = ev.b.strip_prefix("bullet_")
                            && ev.a == format!("wall_{rest}")
                        {
                            let k: usize = rest.parse().unwrap();
                            hit_wall[k] = true;
                        }
                    }
                }

                digests.push(crate::fingerprint(&w));
                if checkpoint_every.is_some_and(|stride| tick % stride == 0) {
                    let json = serde_json::to_string(&w).unwrap();
                    w = serde_json::from_str::<Physics>(&json).unwrap();
                    assert_eq!(
                        crate::fingerprint(&w),
                        *digests.last().unwrap(),
                        "fifty_bullet_gallery checkpoint digest changed after restore at tick {tick}"
                    );
                }
            }

            for k in 0..50usize {
                assert!(hit_wall[k], "bullet_{k:02} never hit wall_{k:02}");
                assert!(rebounded[k], "bullet_{k:02} never rebounded off wall_{k:02}");
            }
            digests
        })
    };

    let reference = run_gallery(1, None);
    for threads in [2usize, 4, 8] {
        let parallel = run_gallery(threads, None);
        let first_diff = reference.iter().zip(&parallel).position(|(a, b)| a != b);
        assert_eq!(
            first_diff,
            None,
            "fifty_simultaneous_bullets: 1 thread vs {threads} threads diverged at tick {}",
            first_diff.unwrap_or(0) + 1
        );
    }

    let checkpointed = run_gallery(1, Some(15));
    let first_diff = reference.iter().zip(&checkpointed).position(|(a, b)| a != b);
    assert_eq!(
        first_diff,
        None,
        "fifty_simultaneous_bullets: uninterrupted vs JSON checkpoint diverged at tick {}",
        first_diff.unwrap_or(0) + 1
    );
}

#[test]
fn fast_bullet_does_not_disturb_unrelated_resting_stack() {
    let terrain = Terrain::default();
    let mut settled = tall_tower(6);
    let mut settle_tick = 0u32;
    for tick in 1..=300u32 {
        settled.step_at(&terrain, 0.0, tick).unwrap();
        settle_tick = tick;
        if (0..6).all(|i| settled.pose(&format!("box_{i:02}")).unwrap().sleeping) {
            break;
        }
    }
    assert!(
        (0..6).all(|i| settled.pose(&format!("box_{i:02}")).unwrap().sleeping),
        "6-box tower did not settle to sleep within 300 ticks"
    );

    let add_bullet_bay = |w: &mut Physics| {
        put(
            w,
            "wall",
            solid(cube(0.01, 2.0, 2.0)),
            [WALL_X, 2.0, 20.0],
        );
        put(
            w,
            "behind_sensor",
            Body {
                sensor: true,
                ..solid(cube(0.05, 2.0, 2.0))
            },
            [WALL_X + 0.26, 2.0, 20.0],
        );
        put(
            w,
            "bullet",
            Body {
                shape: sphere(0.1),
                ccd: true,
                velocity: [180.0, 0.0, 0.0],
                restitution: 0.6,
                friction: 0.2,
                ..Default::default()
            },
            [WALL_X - 4.0, 2.0, 20.0],
        );
        w.validate().unwrap();
    };

    let run_with = |threads: usize| -> (Vec<String>, bool) {
        with_threads(threads, || {
            let mut alone = settled.clone();
            let mut with_bullet = settled.clone();
            add_bullet_bay(&mut with_bullet);
            let mut digests = Vec::with_capacity(60);
            let mut bullet_rebounded = false;

            for step in 1..=60u32 {
                let tick = settle_tick + step;
                alone.step_at(&terrain, 0.0, tick).unwrap();
                with_bullet.step_at(&terrain, 0.0, tick).unwrap();

                let b = with_bullet.pose("bullet").unwrap();
                assert!(
                    b.translation[0] < WALL_X,
                    "bullet tunneled past wall at tick {tick}: {b:?}"
                );
                if b.velocity[0] < 0.0 {
                    bullet_rebounded = true;
                }
                for ev in with_bullet.events() {
                    assert!(
                        ev.a != "behind_sensor" && ev.b != "behind_sensor",
                        "behind_sensor fired at tick {tick}: {ev:?}"
                    );
                }

                // Every box in the resting 6-box tower must stay asleep and
                // bit-identical to stepping the tower alone.
                for i in 0..6usize {
                    let id = format!("box_{i:02}");
                    let p_alone = alone.pose(&id).unwrap();
                    let p_bullet = with_bullet.pose(&id).unwrap();
                    assert!(
                        p_bullet.sleeping,
                        "{id} woke up at step {step} while bullet fired 20 m away: {p_bullet:?}"
                    );
                    assert_eq!(
                        p_bullet, p_alone,
                        "{id} pose diverged from tower_alone at step {step}"
                    );
                }
                digests.push(crate::fingerprint(&with_bullet));
            }
            (digests, bullet_rebounded)
        })
    };

    let (reference, rebounded) = run_with(1);
    assert!(rebounded, "bullet did not rebound off the wall 20 m away");
    for threads in [4usize, 8] {
        let (parallel, par_rebounded) = run_with(threads);
        assert!(par_rebounded);
        let first_diff = reference.iter().zip(&parallel).position(|(a, b)| a != b);
        assert_eq!(
            first_diff,
            None,
            "fast_bullet_does_not_disturb_unrelated_resting_stack: 1 vs {threads} threads diverged at step {}",
            first_diff.unwrap_or(0) + 1
        );
    }
}

fn convex_cube(h: f32) -> Shape {
    Shape::Convex {
        vertices: vec![
            [-h, -h, -h],
            [h, -h, -h],
            [h, h, -h],
            [-h, h, -h],
            [-h, -h, h],
            [h, -h, h],
            [h, h, h],
            [-h, h, h],
        ],
        triangles: vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [3, 7, 6],
            [3, 6, 2],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ],
    }
}

#[test]
fn speculative_contacts_stop_fast_non_ccd_body_without_false_events() {
    // Zero gravity so gap arithmetic on ticks 1 and 2 is exact:
    // - Thin 2 cm static floor spans y in [-0.02, 0.0], with a sensor just beneath.
    // - Non-CCD box, sphere, and convex cube (half-height 0.15 m) start at y = 0.26
    //   (gap = 0.11 m) moving down at -6.0 m/s (-0.10 m/tick, 5x floor thickness!).
    // - Tick 1: `patch_tick` generates an extended speculative manifold (ext = 0.12 m
    //   >= 0.11 m), yet bodies end at gap = 0.01 m > MARGIN -> ZERO ContactEvents!
    // - Tick 2: bodies impact the 2 cm floor -> stopped cleanly on y ≈ 0.15 m with
    //   zero tunneling, zero under-floor sensor triggers, and ContactEvent::Begin!
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.0, 0.0, 0.0],
        ..Default::default()
    })
    .unwrap();
    put(
        &mut w,
        "floor",
        solid(cube(10.0, 0.01, 10.0)),
        [0.0, -0.01, 0.0],
    );
    put(
        &mut w,
        "under_sensor",
        Body {
            sensor: true,
            ..solid(cube(10.0, 0.01, 10.0))
        },
        [0.0, -0.05, 0.0],
    );

    let cases = [
        ("box_drop", cube(0.15, 0.15, 0.15), -3.0_f32),
        ("sphere_drop", sphere(0.15), 0.0_f32),
        ("convex_drop", convex_cube(0.15), 3.0_f32),
    ];
    let ids = ["box_drop", "sphere_drop", "convex_drop"];
    for (id, shape, x) in cases {
        put(
            &mut w,
            id,
            Body {
                shape,
                ccd: false,
                velocity: [0.0, -6.0, 0.0],
                restitution: 0.0,
                friction: 0.5,
                terrain: false,
                ..Default::default()
            },
            [x, 0.26, 0.0],
        );
    }
    w.validate().unwrap();
    let terrain = void();

    // Tick 1: inside extended speculative envelope, but still 1 cm above the floor.
    w.step_at(&terrain, 0.0, 1).unwrap();
    assert!(
        w.events().is_empty(),
        "speculative contact emitted premature ContactEvent before actual touch: {:?}",
        w.events()
    );
    for id in ids {
        let p = w.pose(id).unwrap();
        assert!(
            (p.translation[1] - 0.16).abs() < 0.002,
            "{id} should still be ~0.01 m above floor after tick 1: {p:?}"
        );
    }

    // Tick 2: fast approach (-0.10 m against 0.02 m floor) must be stopped without tunneling.
    w.step_at(&terrain, 0.0, 2).unwrap();
    let mut began = [false; 3];
    for ev in w.events() {
        assert!(
            ev.a != "under_sensor" && ev.b != "under_sensor",
            "under_sensor triggered on tick 2: {ev:?}"
        );
        for (idx, &id) in ids.iter().enumerate() {
            if ((ev.a == id && ev.b == "floor") || (ev.a == "floor" && ev.b == id))
                && ev.phase == ContactPhase::Begin
            {
                began[idx] = true;
                assert!(
                    ev.impulse > 0.0,
                    "{id} Begin event should have positive impact impulse: {ev:?}"
                );
            }
        }
    }
    for (idx, &id) in ids.iter().enumerate() {
        assert!(began[idx], "{id} did not emit ContactEvent::Begin on touch tick 2");
        let p = w.pose(id).unwrap();
        assert!(
            p.translation[1] >= 0.145 && p.translation[1] <= 0.155,
            "{id} tunneled or bounced erroneously at tick 2: {p:?}"
        );
    }

    // Keep stepping: bodies remain cleanly on the top side of the thin floor.
    for tick in 3..=30u32 {
        w.step_at(&terrain, 0.0, tick).unwrap();
        for ev in w.events() {
            assert!(
                ev.a != "under_sensor" && ev.b != "under_sensor",
                "under_sensor triggered on tick {tick}: {ev:?}"
            );
        }
        for id in ids {
            let p = w.pose(id).unwrap();
            assert!(
                p.translation[1] >= 0.145,
                "{id} tunneled through thin floor at tick {tick}: {p:?}"
            );
        }
    }
}

#[test]
fn jointed_ccd_sub_island_respects_joints_and_slow_ccd_stays_clean() {
    // 1. A fast `ccd: true` bullet (0.1 kg at 120 m/s) strikes one bob of a
    //    dynamic 2 kg ball-jointed pair; the local CCD sub-island must pull in
    //    the jointed partner, transmit the impact instantaneously across the
    //    joint, and keep the joint closed.
    let mut w = Physics::new(PhysicsConfig {
        gravity: [0.0, 0.0, 0.0],
        joints: vec![Joint {
            id: Some("bar".into()),
            a: "target_a".into(),
            b: "target_b".into(),
            anchor_a: [0.0, 0.5, 0.0],
            anchor_b: [0.0, -0.5, 0.0],
            kind: JointKind::Ball,
            contacts: false,
        }],
        ..Default::default()
    })
    .unwrap();
    put(
        &mut w,
        "target_a",
        Body {
            shape: sphere(0.2),
            mass: 2.0,
            restitution: 0.5,
            terrain: false,
            ..Default::default()
        },
        [0.0, -0.5, 0.0],
    );
    put(
        &mut w,
        "target_b",
        Body {
            shape: sphere(0.2),
            mass: 2.0,
            restitution: 0.5,
            terrain: false,
            ..Default::default()
        },
        [0.0, 0.5, 0.0],
    );
    put(
        &mut w,
        "bullet",
        Body {
            shape: sphere(0.1),
            ccd: true,
            mass: 0.1,
            velocity: [120.0, 0.0, 0.0],
            restitution: 0.5,
            terrain: false,
            ..Default::default()
        },
        [-1.0, -0.5, 0.0],
    );
    w.validate().unwrap();
    let terrain = void();
    for tick in 1..=20u32 {
        w.step_at(&terrain, 0.0, tick).unwrap();
        let (gap, _) = max_joint_anchor_gap(&w);
        assert!(
            gap < 0.02,
            "jointed CCD sub-island separated at tick {tick}: gap={gap:.5} m"
        );
        if tick == 1 {
            let pa = w.pose("target_a").unwrap();
            let pb = w.pose("target_b").unwrap();
            assert!(
                pa.velocity[0] > 2.0,
                "target_a did not receive bullet impulse on tick 1: {pa:?}"
            );
            assert!(
                pb.velocity[0] > 0.1,
                "jointed partner target_b did not receive impulse on tick 1: {pb:?}"
            );
        }
    }

    // 2. A resting/slow `ccd: true` body stays cleanly supported on the fast
    //    once-per-tick speculative path and settles to sleep deterministically.
    let mut slow = Physics::new(PhysicsConfig::default()).unwrap();
    put(
        &mut slow,
        "slow_ccd",
        Body {
            shape: cube(0.25, 0.25, 0.25),
            ccd: true,
            velocity: [0.1, 0.0, 0.0],
            friction: 0.8,
            ..Default::default()
        },
        [0.0, 0.25, 0.0],
    );
    slow.validate().unwrap();
    let flat = Terrain::default();
    for tick in 1..=120u32 {
        slow.step_at(&flat, 0.0, tick).unwrap();
    }
    let ps = slow.pose("slow_ccd").unwrap();
    assert!(
        ps.sleeping && ps.grounded && (ps.translation[1] - 0.25).abs() < 0.005,
        "slow ccd body failed to rest and sleep cleanly: {ps:?}"
    );
}

// ---------------------------------------------------------------------------
// Phase 3: Large-Island Graph-Colored Wide-SoA Solver Determinism & Stress
// ---------------------------------------------------------------------------

fn graph_splits() -> usize {
    unsafe extern "C" {
        fn __pe_world_test_graph_splits() -> usize;
    }
    // SAFETY: Exported by `physics/constraints.rs` under `#[cfg(test)]` in this crate.
    unsafe { __pe_world_test_graph_splits() }
}

#[test]
fn large_single_island_graph_coloring_is_bit_exact_across_threads() {
    let terrain = Terrain::default();
    let ticks = 120u32;

    let run = |threads: usize, checkpoint_every: Option<u32>| -> (Vec<String>, usize) {
        with_threads(threads, || {
            let mut w = sphere_pit(256);
            let before = graph_splits();
            let mut digests = Vec::with_capacity(ticks as usize);
            for tick in 1..=ticks {
                w.step_at(&terrain, 0.0, tick).unwrap_or_else(|e| {
                    panic!("sphere_pit(256) (threads={threads}) failed at tick {tick}: {e}")
                });
                assert_finite_poses(&w, &format!("sphere_pit(256) threads={threads} tick {tick}"));
                digests.push(crate::fingerprint(&w));
                if checkpoint_every.is_some_and(|stride| tick % stride == 0) {
                    let json = serde_json::to_string(&w).unwrap();
                    w = serde_json::from_str::<Physics>(&json).unwrap_or_else(|e| {
                        panic!("sphere_pit(256) checkpoint restore failed at tick {tick}: {e}")
                    });
                    assert_eq!(
                        crate::fingerprint(&w),
                        *digests.last().unwrap(),
                        "sphere_pit(256) checkpoint digest changed immediately after restore at tick {tick}"
                    );
                }
            }
            (digests, graph_splits() - before)
        })
    };

    let (reference, splits_1) = run(1, None);
    assert_eq!(
        splits_1, 0,
        "1 thread must not dispatch parallel graph-colored passes"
    );

    for threads in [2usize, 4, 8] {
        let (parallel, splits) = run(threads, None);
        assert!(
            splits > 0,
            "sphere_pit(256) at {threads} threads never entered parallel graph-colored wide solve (GRAPH_SPLITS == 0)"
        );
        let first_diff = reference.iter().zip(&parallel).position(|(a, b)| a != b);
        assert_eq!(
            first_diff,
            None,
            "sphere_pit(256): 1 thread vs {threads} threads diverged at tick {}",
            first_diff.unwrap_or(0) + 1
        );
    }

    let (checkpointed, _) = run(1, Some(30));
    let first_diff = reference.iter().zip(&checkpointed).position(|(a, b)| a != b);
    assert_eq!(
        first_diff,
        None,
        "sphere_pit(256): uninterrupted vs periodic JSON checkpoint diverged at tick {}",
        first_diff.unwrap_or(0) + 1
    );
}
