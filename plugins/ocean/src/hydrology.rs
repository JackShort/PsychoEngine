//! Bounded free surfaces (Ocean, Lake, River, Waterfall, DryDeck, and cosmetic wakes)
//! ported 1:1 from core `world::water` into `pe-ocean`.
//!
//! Position and dimensions are metres, flow is m/s, angles are radians.
//! Horizontal coordinates use XZ and Y points up.

use crate::schema::{
    DryDeck, HYDRO_GPU_WORDS, HarmonicWave, MAX_WAKES, WaterBody, WaterKind, WaterShape,
    valid_altitude,
};
use glam::{Quat, Vec2, Vec3, Vec3Swizzles, vec2, vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use world::{Physics, Result, Terrain, Water};

pub const PATCH_OFFSET: usize = 4;
const LEGACY_MAX_TILES: usize = 24;
const LEGACY_MAX_WAVES: usize = 32;
const LEGACY_MAX_DRY: usize = 12;
const LEGACY_MAX_WAKES: usize = 16;
pub const WAVE_OFFSET: usize = PATCH_OFFSET + LEGACY_MAX_TILES * 5;
pub const DRY_OFFSET: usize = WAVE_OFFSET + LEGACY_MAX_WAVES * 2;
pub const WAKE_OFFSET: usize = DRY_OFFSET + LEGACY_MAX_DRY * 3;
const _: () = assert!(WAKE_OFFSET + LEGACY_MAX_WAKES * 2 == HYDRO_GPU_WORDS);

pub fn validate_point(point: [f32; 3]) -> Result<()> {
    if point.into_iter().all(valid_altitude) {
        Ok(())
    } else {
        Err("water point must contain finite XYZ coordinates within ±100000 m".into())
    }
}

#[derive(Clone, Debug)]
pub struct BoundedSurface {
    pub id: String,
    pub kind: WaterKind,
    pub height: f32,
    pub normal: Vec3,
    pub velocity: Vec3,
    pub edge: f32,
    pub foam: f32,
    pub wake: f32,
    pub density: f32,
    pub drag: f32,
    pub body: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HydroSample {
    pub id: String,
    pub kind: WaterKind,
    pub height: f32,
    pub normal: [f32; 3],
    pub velocity: [f32; 3],
    pub edge: f32,
    /// Geometric depth of this point, zero above a sheet.
    pub depth: f32,
    /// Water column to the terrain. `None` denotes an unbounded floor.
    pub water_depth: Option<f32>,
    pub submerged: bool,
    pub foam: f32,
    pub wake: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Harmonic {
    pub k: Vec2,
    pub amplitude: f32,
    pub omega: f32,
    pub phase: f32,
}

impl From<&HarmonicWave> for Harmonic {
    fn from(w: &HarmonicWave) -> Self {
        let k = TAU / w.wavelength;
        Self {
            k: Vec2::from(w.direction).normalize() * k,
            amplitude: w.amplitude,
            omega: -k * w.speed.unwrap_or_else(|| libm::sqrtf(9.81 / k)),
            phase: w.phase,
        }
    }
}

/// One ocean, elliptical basin, river span, or waterfall.
#[derive(Clone, Debug)]
pub struct Patch {
    pub id: String,
    pub body: usize,
    pub kind: WaterKind,
    pub a: Vec2,
    pub d: Vec2,
    pub aux: Vec2,
    pub h: f32,
    pub rise: f32,
    /// Flat terminal edges prevent the channel from extending over a drop.
    /// Internal spans retain round joins. Bit 0 = start, bit 1 = end.
    pub ends: u8,
    pub velocity: Vec3,
    pub lo: Vec2,
    pub hi: Vec2,
    pub first: usize,
    pub count: usize,
    pub amplitude: f32,
    pub drag: f32,
    pub density: f32,
    pub shore_foam: f32,
}

impl Patch {
    /// The last word of the GPU record: body (low 5 bits in 0..5, high 9 bits in 15..24),
    /// flat ends (bits 5..7), and what the shoreline foam lacks from full in steps of 1/255 (bits 7..15).
    fn tag(&self) -> f32 {
        let lacking = ((1.0 - self.shore_foam) * 255.0).round() as usize;
        let body_lo = self.body & 31;
        let body_hi = (self.body >> 5) & 0x1ff;
        (body_lo | (usize::from(self.ends) << 5) | (lacking << 7) | (body_hi << 15)) as f32
    }

    fn segment(mut self, a: Vec2, b: Vec2, h: f32, rise: f32, width: f32) -> Self {
        self.a = a;
        self.d = b - a;
        self.h = h;
        self.rise = rise;
        self.aux = vec2(width * 0.5, self.d.length_squared().max(1e-8).recip());
        self.lo = a.min(b) - Vec2::splat(self.aux.x);
        self.hi = a.max(b) + Vec2::splat(self.aux.x);
        self
    }

    /// Height at rest, gradient in XZ, distance to the footprint edge.
    fn plane(&self, xz: Vec2) -> Option<(f32, Vec2, f32)> {
        self.near_plane(xz, 0.0)
    }

    /// Also evaluate the short, dry side of a shoreline when painting banks.
    fn near_plane(&self, xz: Vec2, margin: f32) -> Option<(f32, Vec2, f32)> {
        let m = Vec2::splat(margin);
        if xz.cmplt(self.lo - m).any() || xz.cmpgt(self.hi + m).any() {
            return None;
        }
        let v = xz - self.a;
        match self.kind {
            WaterKind::Ocean => Some((self.h, Vec2::ZERO, 1.0e6)),
            WaterKind::Lake => {
                let q = vec2(v.dot(self.aux), v.dot(self.aux.perp())) / self.d;
                let r = q.length();
                let edge = if r > 1e-6 {
                    (1.0 - r) * v.length() / r
                } else {
                    self.d.min_element()
                };
                (edge >= -margin).then_some((self.h, Vec2::ZERO, edge))
            }
            WaterKind::River => {
                let u = v.dot(self.d) * self.aux.y;
                let t = u.clamp(0.0, 1.0);
                let mut edge = self.aux.x - (v - self.d * t).length();
                if self.ends != 0 {
                    let len = self.d.length();
                    if self.ends & 1 != 0 {
                        edge = edge.min(u * len);
                    }
                    if self.ends & 2 != 0 {
                        edge = edge.min((1.0 - u) * len);
                    }
                }
                if edge < -margin {
                    return None;
                }
                let slope = if (0.0..=1.0).contains(&u) {
                    self.d * (self.rise * self.aux.y)
                } else {
                    Vec2::ZERO
                };
                Some((self.h + self.rise * t, slope, edge))
            }
            WaterKind::Waterfall => None,
        }
    }

    fn evaluate(&self, xz: Vec2, seconds: f32, waves: &[Harmonic]) -> Option<BoundedSurface> {
        let (h, mut slope, edge) = self.plane(xz)?;
        let mut height = h;
        let mut vertical = 0.0;
        for w in &waves[self.first..self.first + self.count] {
            let angle = w.k.dot(xz) + (w.omega * seconds + w.phase);
            let basis = Vec2::from_angle(angle);
            height += w.amplitude * basis.y;
            let term = w.amplitude * basis.x;
            slope += w.k * term;
            vertical += term * w.omega;
        }
        let mut velocity = self.velocity;
        velocity.y += vertical + velocity.xz().dot(slope);
        let crest = smooth(0.55, 1.0, (height - h) / self.amplitude.max(0.001));
        let foam = ((1.0 - smooth(0.0, 0.85, edge)) * 0.7 + crest * 0.3).min(1.0);
        Some(BoundedSurface {
            id: self.id.clone(),
            kind: self.kind,
            height,
            edge,
            foam,
            wake: 0.0,
            body: self.body,
            velocity,
            normal: vec3(-slope.x, 1.0, -slope.y).normalize(),
            drag: self.drag,
            density: self.density,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Exclusion {
    pub owner: Option<String>,
    pub center: Vec3,
    pub half: Vec3,
    pub inverse: Quat,
}

impl Exclusion {
    pub fn contains(&self, p: Vec3) -> bool {
        (self.inverse * (p - self.center))
            .abs()
            .cmple(self.half)
            .all()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Wake {
    pub center: Vec2,
    pub dir: Vec2,
    pub body: usize,
    pub radius: f32,
    pub length: f32,
    pub strength: f32,
}

impl Wake {
    fn envelope(&self, xz: Vec2) -> f32 {
        let rel = xz - self.center;
        let along = -rel.dot(self.dir);
        let cross = rel.dot(self.dir.perp()).abs();
        if along < -self.radius || along > self.length {
            return 0.0;
        }
        let trail = along.max(0.0);
        let edge = (cross - (self.radius * 0.65 + trail * 0.32)).abs();
        let arm = 1.0 - smooth(0.0, 0.14 + self.radius * 0.32 + trail * 0.055, edge);
        let froth = 1.0 - smooth(0.0, self.radius * 1.25 + trail * 0.13, cross);
        let fade = smooth(-self.radius, 0.0, along) * (1.0 - smooth(0.0, self.length, trail));
        (arm + froth * 0.48).min(1.0) * fade * self.strength
    }
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Debug, Default)]
pub struct CompiledHydrology {
    pub level: f32,
    pub configured: bool,
    pub patches: Vec<Patch>,
    pub waves: Vec<Harmonic>,
    pub dry: Vec<Exclusion>,
    pub dry_defs: Vec<DryDeck>,
    pub wakes: Vec<Wake>,
}

impl CompiledHydrology {
    pub fn compile(
        bodies: &[WaterBody],
        dry_defs: &[DryDeck],
        level: f32,
        pose: impl Fn(&str) -> Option<([f32; 3], [f32; 4])>,
    ) -> Self {
        let mut compiled = Self {
            level,
            configured: !bodies.is_empty(),
            patches: Vec::new(),
            waves: Vec::new(),
            dry: Vec::new(),
            dry_defs: dry_defs.to_vec(),
            wakes: Vec::new(),
        };
        for (i, b) in bodies.iter().enumerate() {
            compiled.add_body(i, b);
        }
        compiled.update_decks(pose);
        compiled
    }

    pub fn from_physics(
        bodies: &[WaterBody],
        dry_defs: &[DryDeck],
        level: f32,
        physics: Option<&Physics>,
    ) -> Self {
        Self::compile(bodies, dry_defs, level, |id| {
            let pose = physics?.pose(id)?;
            pose.enabled.then_some((pose.translation, pose.rotation))
        })
    }

    /// The same water after the origin has moved since the bodies and since the dry decks
    /// were given. Decks that follow a body are relative to it.
    pub fn moved(mut self, bodies: Vec3, dry: Vec3) -> Self {
        if bodies != Vec3::ZERO {
            for patch in &mut self.patches {
                patch.a += bodies.xz();
                patch.lo += bodies.xz();
                patch.hi += bodies.xz();
                patch.h += bodies.y;
            }
            for wave in &mut self.waves {
                wave.phase = (wave.phase - wave.k.dot(bodies.xz())) % TAU;
            }
        }
        for deck in self.dry_defs.iter_mut().filter(|d| d.follow.is_none()) {
            deck.center = (Vec3::from(deck.center) + dry).to_array();
        }
        for deck in self.dry.iter_mut().filter(|d| d.owner.is_none()) {
            deck.center += dry;
        }
        self
    }

    pub fn update_decks(&mut self, pose: impl Fn(&str) -> Option<([f32; 3], [f32; 4])>) {
        self.dry.clear();
        for deck in &self.dry_defs {
            let mut center = Vec3::from(deck.center);
            let mut orientation = Quat::from_rotation_y(deck.yaw);
            if let Some(id) = &deck.follow {
                let Some((p, q)) = pose(id) else {
                    continue;
                };
                let q = Quat::from_array(q);
                center = Vec3::from(p) + q * center;
                orientation = q * orientation;
            }
            self.dry.push(Exclusion {
                owner: deck.follow.clone(),
                center,
                half: Vec3::from(deck.size) * 0.5,
                inverse: orientation.conjugate(),
            });
        }
    }

    fn add_body(&mut self, body: usize, b: &WaterBody) {
        let first = self.waves.len();
        self.waves.extend(b.waves.iter().map(Harmonic::from));
        let amplitude = b.waves.iter().map(|w| w.amplitude).sum();
        let [x, z] = b.flow;
        let mut patch = Patch {
            id: b.id.clone(),
            body,
            kind: WaterKind::Ocean,
            first,
            count: b.waves.len(),
            amplitude,
            a: Vec2::ZERO,
            d: Vec2::ZERO,
            aux: Vec2::ZERO,
            h: self.level,
            rise: 0.0,
            ends: 0,
            velocity: vec3(x, 0.0, z),
            lo: Vec2::splat(-1.0e6),
            hi: Vec2::splat(1.0e6),
            density: b.density,
            drag: b.drag,
            shore_foam: b.shore_foam,
        };
        match &b.shape {
            WaterShape::Ocean { height } => patch.h = height.unwrap_or(self.level),
            WaterShape::Lake {
                height,
                center,
                radius,
                yaw,
            } => {
                patch.kind = WaterKind::Lake;
                patch.h = height.unwrap_or(self.level);
                patch.a = Vec2::from(*center);
                patch.d = Vec2::from(*radius);
                patch.aux = Vec2::from_angle(-yaw);
                let span = Vec2::splat(patch.d.max_element());
                patch.lo = patch.a - span;
                patch.hi = patch.a + span;
            }
            WaterShape::River {
                points,
                width,
                speed,
            } => {
                patch.kind = WaterKind::River;
                for (i, p) in points.windows(2).enumerate() {
                    let a = Vec3::from(p[0]);
                    let b_pt = Vec3::from(p[1]);
                    let mut segment =
                        patch.clone().segment(a.xz(), b_pt.xz(), a.y, b_pt.y - a.y, *width);
                    segment.ends = u8::from(i == 0) | (u8::from(i + 2 == points.len()) << 1);
                    let v = segment.d.normalize_or_zero() * *speed;
                    segment.velocity += vec3(v.x, 0.0, v.y);
                    self.patches.push(segment);
                }
                return;
            }
            WaterShape::Waterfall {
                edge,
                top,
                bottom,
                thickness,
                speed,
            } => {
                patch.kind = WaterKind::Waterfall;
                patch = patch.segment(
                    edge[0].into(),
                    edge[1].into(),
                    *top,
                    bottom - top,
                    *thickness,
                );
                patch.velocity.y = -*speed;
            }
        }
        self.patches.push(patch);
    }

    pub fn clipped_with_pose(
        &self,
        p: Vec3,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> bool {
        if let Some(lookup) = deck_pose {
            for deck in &self.dry_defs {
                if owner.is_some() && owner == deck.follow.as_deref() {
                    continue;
                }
                let mut center = Vec3::from(deck.center);
                let mut orientation = Quat::from_rotation_y(deck.yaw);
                if let Some(id) = &deck.follow {
                    let Some((dp, dq)) = lookup(id) else {
                        continue;
                    };
                    center = dp + dq * center;
                    orientation = dq * orientation;
                }
                let half = Vec3::from(deck.size) * 0.5;
                if (orientation.conjugate() * (p - center))
                    .abs()
                    .cmple(half)
                    .all()
                {
                    return true;
                }
            }
            return false;
        }
        self.dry
            .iter()
            .any(|d| (owner.is_none() || owner != d.owner.as_deref()) && d.contains(p))
    }

    pub fn clipped(&self, p: Vec3, owner: Option<&str>) -> bool {
        self.clipped_with_pose(p, owner, None)
    }

    /// Evaluate bounded patches only (no legacy terrain fallback).
    pub fn for_body_bounded(
        &self,
        xz: Vec2,
        seconds: f32,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<BoundedSurface> {
        if !self.configured {
            return None;
        }
        let mut best: Option<BoundedSurface> = None;
        let mut high = f32::NEG_INFINITY;
        for tile in &self.patches {
            let Some(surface) = tile.evaluate(xz, seconds, &self.waves) else {
                continue;
            };
            if surface.height > high
                && !self.clipped_with_pose(vec3(xz.x, surface.height, xz.y), owner, deck_pose)
            {
                high = surface.height;
                best = Some(surface);
            }
        }
        if let Some(s) = &mut best {
            for wake in &self.wakes {
                if wake.body == s.body {
                    s.wake = s.wake.max(wake.envelope(xz));
                }
            }
            s.foam = s.foam.max(s.wake);
        }
        best
    }

    /// Evaluate bounded patches or fall back to legacy `Terrain.water` (`Sea` / `River`).
    pub fn for_body(
        &self,
        terrain: &Terrain,
        xz: Vec2,
        seconds: f32,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<BoundedSurface> {
        if self.configured {
            return self.for_body_bounded(xz, seconds, owner, deck_pose);
        }
        if !legacy_water_at(terrain, xz.x, xz.y) {
            return None;
        }
        if self.clipped_with_pose(vec3(xz.x, self.level, xz.y), owner, deck_pose) {
            return None;
        }
        let (id, kind) = if terrain.water == Water::Sea {
            ("sea", WaterKind::Ocean)
        } else {
            ("river", WaterKind::River)
        };
        Some(BoundedSurface {
            id: id.into(),
            kind,
            body: 0,
            height: self.level,
            normal: Vec3::Y,
            velocity: Vec3::ZERO,
            density: 1.0,
            drag: 2.5,
            edge: 1.0e6,
            foam: 0.0,
            wake: 0.0,
        })
    }

    pub fn fall(
        &self,
        p: Vec3,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<BoundedSurface> {
        for t in &self.patches {
            if t.kind != WaterKind::Waterfall || p.y > t.h || p.y < t.h + t.rise {
                continue;
            }
            let v = p.xz() - t.a;
            let f = t.d.dot(v) * t.aux.y;
            if !(0.0..=1.0).contains(&f)
                || (v - f * t.d).length() > t.aux.x
                || self.clipped_with_pose(p, owner, deck_pose)
            {
                continue;
            }
            let d = t.d.normalize_or_zero();
            let edge = f.min(1.0 - f) * t.d.length();
            let foam = 0.35 + 0.65 * (1.0 - smooth(0.0, 1.0, p.y - t.h - t.rise));
            return Some(BoundedSurface {
                id: t.id.clone(),
                kind: t.kind,
                body: t.body,
                height: t.h,
                normal: vec3(-d.y, 0.0, d.x),
                velocity: t.velocity,
                edge,
                foam,
                wake: 0.0,
                density: t.density,
                drag: t.drag,
            });
        }
        None
    }

    pub fn liquid(
        &self,
        terrain: &Terrain,
        p: Vec3,
        seconds: f32,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<BoundedSurface> {
        let pool = self.for_body(terrain, p.xz(), seconds, owner, deck_pose);
        let Some(sheet) = self.fall(p, owner, deck_pose) else {
            return pool;
        };
        if let Some(pooled) = pool
            && p.y < pooled.height
            && pooled.height < sheet.height
        {
            Some(pooled)
        } else {
            Some(sheet)
        }
    }

    pub fn rest_height(&self, terrain: &Terrain, x: f32, z: f32) -> Option<f32> {
        if !self.configured {
            return (legacy_water_at(terrain, x, z) && !self.clipped(vec3(x, self.level, z), None))
                .then_some(self.level);
        }
        let q = vec2(x, z);
        let mut best = None;
        for tile in &self.patches {
            if let Some((h, _, _)) = tile.plane(q)
                && best.is_none_or(|prev| h > prev)
                && !self.clipped(vec3(x, h, z), None)
            {
                best = Some(h);
            }
        }
        best
    }

    pub fn bank(&self, terrain: &Terrain, x: f32, z: f32) -> f32 {
        if !self.configured {
            return match terrain.water {
                Water::Dry => 1000.0,
                Water::River => world::terrain::channel(x, z),
                Water::Sea => (terrain.height(x, z) - self.level - 0.06) * 2.8,
            };
        }
        let mut best = 1000.0f32;
        let mut height = None;
        for tile in &self.patches {
            if let Some((h, _, edge)) = tile.near_plane(vec2(x, z), 1.5)
                && !self.clipped(vec3(x, h, z), None)
            {
                let floor = *height.get_or_insert_with(|| terrain.height(x, z));
                best = best.min(((floor - h - 0.06) * 2.8).max(-edge));
            }
        }
        best
    }

    pub fn sand_fraction(&self, terrain: &Terrain, x: f32, z: f32, height: f32, noise: f32) -> f32 {
        let tint = |h: f32| 1.0 - smooth(h + 0.04, h + 0.55, height + (noise - 0.48) * 0.28);
        if !self.configured {
            return if terrain.water == Water::Sea {
                tint(self.level)
            } else {
                0.0
            };
        }
        let mut best = 0.0f32;
        for tile in &self.patches {
            if let Some((h, _, edge)) = tile.near_plane(vec2(x, z), 1.2)
                && !self.clipped(vec3(x, h, z), None)
            {
                best = best.max(tint(h) * smooth(-1.2, 0.0, edge));
            }
        }
        best
    }

    pub fn sample(&self, terrain: &Terrain, point: [f32; 3], seconds: f32) -> Option<HydroSample> {
        let p = Vec3::from(point);
        if !p.is_finite() || !seconds.is_finite() || self.clipped(p, None) {
            return None;
        }
        let floor = terrain.ground_at(p, 0.0);
        if floor.is_some_and(|h| p.y < h) {
            return None;
        }
        let s = self
            .liquid(terrain, p, seconds, None, None)
            .filter(|s| floor.is_none_or(|h| h < s.height))?;
        let fall = s.kind == WaterKind::Waterfall;
        let water_depth = if fall {
            Some(0.0)
        } else {
            floor.map(|v| (s.height - v).max(0.0))
        };
        let depth = if fall {
            0.0
        } else {
            (s.height - p.y).max(0.0)
        };
        Some(HydroSample {
            id: s.id,
            kind: s.kind,
            height: s.height,
            normal: s.normal.to_array(),
            velocity: s.velocity.to_array(),
            edge: s.edge,
            depth,
            water_depth,
            submerged: depth > 0.0,
            wake: s.wake,
            foam: s.foam,
        })
    }

    /// Regenerate cosmetic wakes from ordered body poses. Never modifies authoritative state.
    pub fn update_wakes(&mut self, terrain: &Terrain, physics: Option<&Physics>, seconds: f32) {
        self.wakes.clear();
        let Some(physics) = physics.filter(|_| self.configured) else {
            return;
        };
        for (id, p) in physics.poses() {
            if !p.enabled || p.sleeping {
                continue;
            }
            let Some(body) = physics.body(id) else {
                continue;
            };
            if body.sensor || body.buoyancy <= 0.0 || body.kind == world::BodyKind::Static {
                continue;
            }
            let center = Vec3::from(p.translation);
            let Some(s) = self.for_body_bounded(center.xz(), seconds, Some(id), None) else {
                continue;
            };
            let difference = Vec3::from(p.velocity) - s.velocity;
            let speed = difference.xz().length();
            if speed < 0.25 {
                continue;
            }
            let dir = difference.xz() / speed;
            let rot = Quat::from_array(p.rotation).conjugate();
            let span = |axis: Vec3| -> f32 {
                let local = (rot * axis).abs();
                match &body.shape {
                    world::Shape::Box { half_extents } => local.dot((*half_extents).into()),
                    world::Shape::Capsule {
                        radius,
                        half_height,
                    } => radius + half_height * local.y,
                    world::Shape::Sphere { radius } => *radius,
                    world::Shape::Convex { .. } | world::Shape::Compound { .. } => {
                        let d = rot * axis;
                        body.shape
                            .indexed_parts()
                            .flat_map(|(v, _)| v)
                            .map(|&v| Vec3::from(v).dot(d).abs())
                            .fold(0.0, f32::max)
                    }
                    world::Shape::Cylinder { .. } | world::Shape::Cone { .. } => body
                        .shape
                        .revolved_reach((rot * axis).to_array())
                        .unwrap_or(0.0),
                    world::Shape::Mesh { .. } => 0.0,
                }
            };
            let half = span(Vec3::Y).max(0.001);
            let coverage = 1.0 - smooth(0.72, 1.15, (center.y - s.height).abs() / half);
            if coverage == 0.0
                || terrain.ground_at(center, 0.5 * half).is_some_and(|h| h >= s.height)
            {
                continue;
            }
            let radius = span(vec3(-dir.y, 0.0, dir.x)).clamp(0.05, 32.0);
            self.wakes.push(Wake {
                center: center.xz(),
                dir,
                body: s.body,
                radius,
                length: (radius * 1.5 + speed * 1.8).min(80.0),
                strength: coverage * smooth(0.2, 3.6, speed),
            });
            if self.wakes.len() == MAX_WAKES {
                break;
            }
        }
    }

    /// Pack the dynamically sized GPU hydrology record buffer (`Vec<[f32; 4]>`).
    ///
    /// Uses the compact 256-word (4 KiB) legacy offset table `[4, 124, 188, 224]` whenever
    /// counts fit within the legacy slot counts, and dynamically computes tight offsets
    /// (stored in word 2) whenever any section exceeds legacy counts.
    pub fn pack_gpu(
        &self,
        terrain: &Terrain,
        seconds: f32,
        eye: [f32; 3],
    ) -> Vec<[f32; 4]> {
        if !self.configured {
            return vec![[0.0; 4]; HYDRO_GPU_WORDS];
        }
        let fits_legacy = self.patches.len() <= LEGACY_MAX_TILES
            && self.waves.len() <= LEGACY_MAX_WAVES
            && self.dry.len() <= LEGACY_MAX_DRY
            && self.wakes.len() <= LEGACY_MAX_WAKES;
        let (patch_off, wave_off, dry_off, wake_off, total_words) = if fits_legacy {
            (
                PATCH_OFFSET,
                WAVE_OFFSET,
                DRY_OFFSET,
                WAKE_OFFSET,
                HYDRO_GPU_WORDS,
            )
        } else {
            let patch_off = PATCH_OFFSET;
            let wave_off = patch_off + self.patches.len() * 5;
            let dry_off = wave_off + self.waves.len() * 2;
            let wake_off = dry_off + self.dry.len() * 3;
            let total_words = (wake_off + self.wakes.len() * 2).max(HYDRO_GPU_WORDS);
            (patch_off, wave_off, dry_off, wake_off, total_words)
        };
        let mut output = vec![[0.0; 4]; total_words];
        let depth = self.sample(terrain, eye, seconds).map_or(0.0, |v| v.depth);
        output[0] = [
            self.patches.len() as f32,
            self.waves.len() as f32,
            self.dry.len() as f32,
            self.wakes.len() as f32,
        ];
        output[1] = [1.0, depth, 0.0, 0.0];
        output[2] = [
            patch_off as f32,
            wave_off as f32,
            dry_off as f32,
            wake_off as f32,
        ];
        for (i, t) in self.patches.iter().enumerate() {
            let k = patch_off + i * 5;
            output[k] = [
                t.kind as u8 as f32,
                t.first as f32,
                t.count as f32,
                t.tag(),
            ];
            output[k + 1] = [t.a.x, t.a.y, t.d.x, t.d.y];
            output[k + 2] = [t.h, t.rise, t.aux.x, t.aux.y];
            output[k + 3] = t.velocity.extend(t.amplitude).to_array();
            output[k + 4] = [t.lo.x, t.lo.y, t.hi.x, t.hi.y];
        }
        for (i, w) in self.waves.iter().enumerate() {
            output[wave_off + i * 2] = [w.k.x, w.k.y, w.amplitude, w.omega];
            output[wave_off + i * 2 + 1] = [w.phase, 0.0, 0.0, 0.0];
        }
        for (i, d) in self.dry.iter().enumerate() {
            output[dry_off + i * 3] = d.center.extend(0.0).to_array();
            output[dry_off + i * 3 + 1] = d.half.extend(0.0).to_array();
            output[dry_off + i * 3 + 2] = d.inverse.to_array();
        }
        for (i, w) in self.wakes.iter().enumerate() {
            output[wake_off + i * 2] = [w.center.x, w.center.y, w.dir.x, w.dir.y];
            output[wake_off + i * 2 + 1] = [w.radius, w.length, w.strength, w.body as f32];
        }
        output
    }
}

pub fn legacy_water_at(terrain: &Terrain, x: f32, z: f32) -> bool {
    match terrain.water {
        Water::Dry => false,
        Water::Sea => true,
        Water::River => (x - world::terrain::stream(z)).abs() < 4.67 && z.abs() < 68.0,
    }
}
