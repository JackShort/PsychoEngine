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
#[ignore = "Phase 1 target: Soft-Step + substepped contact solver"]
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
#[ignore = "Phase 1 target: Soft-Step + substepped contact solver"]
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
#[ignore = "Phase 1 target: Soft-Step + substepped joint solver"]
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
#[ignore = "Phase 1 target: Soft-Step + island sleeping"]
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
