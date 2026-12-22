use super::*;
use crate::plugins::simulation::providers::{Pick, Water};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Kind {
    Ocean = 1,
    Lake = 2,
    River = 3,
    Waterfall = 4,
}

/// One point on a free surface. Height is in world coordinates. Edge is a
/// distance inside a bounded footprint, in metres. Foam and wake are visual.
#[derive(Clone, Copy, Debug)]
pub struct Surface<'a> {
    pub id: &'a str,
    pub kind: Kind,
    pub height: f32,
    pub normal: Vec3,
    pub velocity: Vec3,
    pub edge: f32,
    pub foam: f32,
    pub wake: f32,
    pub density: f32,
    pub drag: f32,
    pub(crate) body: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub id: String,
    pub kind: Kind,
    pub height: f32,
    pub normal: [f32; 3],
    pub velocity: [f32; 3],
    pub edge: f32,
    /// Geometric depth of this point, zero above a sheet.
    pub depth: f32,
    /// Water column to the terrain. None denotes an unbounded floor.
    pub water_depth: Option<f32>,
    pub submerged: bool,
    pub foam: f32,
    pub wake: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Harmonic {
    pub k: Vec2,
    pub amplitude: f32,
    pub omega: f32,
    pub phase: f32,
}
impl From<&Wave> for Harmonic {
    fn from(w: &Wave) -> Self {
        let k = TAU / w.wavelength;
        Self {
            k: Vec2::from(w.direction).normalize() * k,
            amplitude: w.amplitude,
            omega: -k * w.speed.unwrap_or_else(|| (9.81 / k).sqrt()),
            phase: w.phase,
        }
    }
}

/// One ocean, elliptical basin, river span or waterfall. Projection and wave
/// coefficients are calculated once before either sampler consumes them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Patch<'a> {
    pub id: &'a str,
    pub body: usize,
    pub kind: Kind,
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
}
impl<'a> Patch<'a> {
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
        self.near_plane(xz, 0.)
    }
    /// Also evaluate the short, dry side of a shoreline when painting banks.
    fn near_plane(&self, xz: Vec2, margin: f32) -> Option<(f32, Vec2, f32)> {
        let m = Vec2::splat(margin);
        if xz.cmplt(self.lo - m).any() || xz.cmpgt(self.hi + m).any() {
            return None;
        }
        let v = xz - self.a;
        match self.kind {
            Kind::Ocean => Some((self.h, Vec2::ZERO, 1.0e6)),
            Kind::Lake => {
                let q = vec2(v.dot(self.aux), v.dot(self.aux.perp())) / self.d;
                let r = q.length();
                // A radial metric for the foam band on a rotated ellipse.
                let edge = if r > 1e-6 {
                    (1. - r) * v.length() / r
                } else {
                    self.d.min_element()
                };
                (edge >= -margin).then_some((self.h, Vec2::ZERO, edge))
            }
            Kind::River => {
                let u = v.dot(self.d) * self.aux.y;
                let t = u.clamp(0., 1.);
                let mut edge = self.aux.x - (v - self.d * t).length();
                if self.ends != 0 {
                    let len = self.d.length();
                    if self.ends & 1 != 0 {
                        edge = edge.min(u * len)
                    }
                    if self.ends & 2 != 0 {
                        edge = edge.min((1. - u) * len)
                    }
                }
                if edge < -margin {
                    return None;
                }
                let slope = if (0.0..=1.).contains(&u) {
                    self.d * (self.rise * self.aux.y)
                } else {
                    Vec2::ZERO
                };
                Some((self.h + self.rise * t, slope, edge))
            }
            Kind::Waterfall => None,
        }
    }
    fn evaluate(&self, xz: Vec2, seconds: f32, waves: &[Harmonic]) -> Option<Surface<'a>> {
        let (h, mut slope, edge) = self.plane(xz)?;
        let mut height = h;
        let mut vertical = 0.;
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
        let crest = smooth(0.55, 1., (height - h) / self.amplitude.max(0.001));
        let foam = ((1. - smooth(0., 0.85, edge)) * 0.7 + crest * 0.3).min(1.);
        Some(Surface {
            id: self.id,
            kind: self.kind,
            height,
            edge,
            foam,
            wake: 0.,
            body: self.body,
            velocity,
            normal: vec3(-slope.x, 1., -slope.y).normalize(),
            drag: self.drag,
            density: self.density,
        })
    }
}
pub(super) struct Exclusion<'a> {
    pub owner: Option<&'a str>,
    pub center: Vec3,
    pub half: Vec3,
    pub inverse: Quat,
}
impl Exclusion<'_> {
    fn contains(&self, p: Vec3) -> bool {
        (self.inverse * (p - self.center))
            .abs()
            .cmple(self.half)
            .all()
    }
}
#[derive(Clone, Copy)]
pub(super) struct Wake {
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
            return 0.;
        }
        let trail = along.max(0.);
        let edge = (cross - (self.radius * 0.65 + trail * 0.32)).abs();
        let arm = 1. - smooth(0., 0.14 + self.radius * 0.32 + trail * 0.055, edge);
        let froth = 1. - smooth(0., self.radius * 1.25 + trail * 0.13, cross);
        let fade = smooth(-self.radius, 0., along) * (1. - smooth(0., self.length, trail));
        (arm + froth * 0.48).min(1.) * fade * self.strength
    }
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub struct Field<'a> {
    pub(crate) terrain: &'a Terrain,
    pub(super) level: f32,
    pub(super) patches: Vec<Patch<'a>>,
    pub(super) waves: Vec<Harmonic>,
    pub(super) dry: Vec<Exclusion<'a>>,
    pub(super) wakes: Vec<Wake>,
}
impl<'a> Field<'a> {
    pub fn new(terrain: &'a Terrain, level: f32, physics: Option<&Physics>) -> Self {
        Self::with_poses(terrain, level, |id| {
            let pose = physics?.pose(id)?;
            pose.enabled.then_some((pose.translation, pose.rotation))
        })
    }
    pub(crate) fn with_poses(
        terrain: &'a Terrain,
        level: f32,
        pose: impl Fn(&str) -> Option<([f32; 3], [f32; 4])>,
    ) -> Self {
        let mut field = Self {
            terrain,
            level,
            patches: Vec::new(),
            waves: Vec::new(),
            dry: Vec::new(),
            wakes: Vec::new(),
        };
        if let Some(config) = &terrain.hydrology {
            for (i, b) in config.bodies.iter().enumerate() {
                field.add(i, b);
            }
        }
        field.update_decks(pose);
        field
    }
    pub(crate) fn update_decks(&mut self, pose: impl Fn(&str) -> Option<([f32; 3], [f32; 4])>) {
        self.dry.clear();
        if let Some(config) = &self.terrain.hydrology {
            for deck in &config.dry {
                let mut center = Vec3::from(deck.center);
                let mut orientation = Quat::from_rotation_y(deck.yaw);
                if let Some(id) = &deck.follow {
                    let Some((p, q)) = pose(id) else { continue };
                    let q = Quat::from_array(q);
                    center = Vec3::from(p) + q * center;
                    orientation = q * orientation;
                }
                self.dry.push(Exclusion {
                    owner: deck.follow.as_deref(),
                    center,
                    half: Vec3::from(deck.size) * 0.5,
                    inverse: orientation.conjugate(),
                });
            }
        }
    }
    fn add(&mut self, body: usize, b: &'a Body) {
        let first = self.waves.len();
        self.waves.extend(b.waves.iter().map(Harmonic::from));
        let amplitude = b.waves.iter().map(|w| w.amplitude).sum();
        let [x, z] = b.flow;
        let mut patch = Patch {
            id: &b.id,
            body,
            kind: Kind::Ocean,
            first,
            count: b.waves.len(),
            amplitude,
            a: Vec2::ZERO,
            d: Vec2::ZERO,
            aux: Vec2::ZERO,
            h: self.level,
            rise: 0.,
            ends: 0,
            velocity: vec3(x, 0., z),
            lo: Vec2::splat(-1.0e6),
            hi: Vec2::splat(1.0e6),
            density: b.density,
            drag: b.drag,
        };
        match &b.shape {
            Shape::Ocean { height } => patch.h = height.unwrap_or(self.level),
            Shape::Lake {
                height,
                center,
                radius,
                yaw,
            } => {
                patch.kind = Kind::Lake;
                patch.h = height.unwrap_or(self.level);
                patch.a = Vec2::from(*center);
                patch.d = Vec2::from(*radius);
                patch.aux = Vec2::from_angle(-yaw);
                let span = Vec2::splat(patch.d.max_element());
                patch.lo = patch.a - span;
                patch.hi = patch.a + span;
            }
            Shape::River {
                points,
                width,
                speed,
            } => {
                patch.kind = Kind::River;
                for (i, p) in points.windows(2).enumerate() {
                    let a = Vec3::from(p[0]);
                    let b = Vec3::from(p[1]);
                    let mut segment = patch.segment(a.xz(), b.xz(), a.y, b.y - a.y, *width);
                    segment.ends = u8::from(i == 0) | (u8::from(i + 2 == points.len()) << 1);
                    let v = segment.d.normalize_or_zero() * *speed;
                    segment.velocity += vec3(v.x, 0., v.y);
                    self.patches.push(segment);
                }
                return;
            }
            Shape::Waterfall {
                edge,
                top,
                bottom,
                thickness,
                speed,
            } => {
                patch.kind = Kind::Waterfall;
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
        self.patches.push(patch)
    }

    pub(crate) fn clipped(&self, p: Vec3, owner: Option<&str>) -> bool {
        self.dry
            .iter()
            .any(|d| (owner.is_none() || owner != d.owner) && d.contains(p))
    }
    pub fn surface(&self, xz: [f32; 2], seconds: f32) -> Option<Surface<'a>> {
        self.for_body(Vec2::from(xz), seconds, None)
    }
    pub(crate) fn for_body(
        &self,
        xz: Vec2,
        seconds: f32,
        owner: Option<&str>,
    ) -> Option<Surface<'a>> {
        if self.terrain.hydrology.is_none() {
            if !self.terrain.water_at(xz.x, xz.y) {
                return None;
            }
            let (id, kind) = if self.terrain.water == crate::Water::Sea {
                ("sea", Kind::Ocean)
            } else {
                ("river", Kind::River)
            };
            return Some(Surface {
                id,
                kind,
                body: 0,
                height: self.level,
                normal: Vec3::Y,
                velocity: Vec3::ZERO,
                density: 1.,
                drag: 2.5,
                edge: 1.0e6,
                foam: 0.,
                wake: 0.,
            });
        }
        let mut best = None;
        let mut high = f32::NEG_INFINITY;
        for tile in &self.patches {
            let Some(surface) = tile.evaluate(xz, seconds, &self.waves) else {
                continue;
            };
            if surface.height > high && !self.clipped(vec3(xz.x, surface.height, xz.y), owner) {
                high = surface.height;
                best = Some(surface)
            }
        }
        if let Some(s) = &mut best {
            for wake in &self.wakes {
                if wake.body == s.body {
                    s.wake = s.wake.max(wake.envelope(xz))
                }
            }
            s.foam = s.foam.max(s.wake)
        }
        best
    }
    /// Planning is deliberately time-independent. Use still water on the
    /// navigation lattice and the instantaneous free surface during play.
    pub fn rest_height(&self, x: f32, z: f32) -> Option<f32> {
        if self.terrain.hydrology.is_none() {
            return self.terrain.water_at(x, z).then_some(self.level);
        }
        let q = vec2(x, z);
        let mut best = None;
        for tile in &self.patches {
            if let Some((h, _, _)) = tile.plane(q)
                && best.is_none_or(|prev| h > prev)
                && !self.clipped(vec3(x, h, z), None)
            {
                best = Some(h)
            }
        }
        best
    }
    /// Dampness profile for shoreline vegetation, with negative values in
    /// water and small positive values on the bank. Use the still-water line
    /// so wind waves cannot continuously rebuild a static terrain mesh.
    pub fn bank(&self, x: f32, z: f32) -> f32 {
        if self.terrain.hydrology.is_none() {
            return match self.terrain.water {
                crate::Water::Dry => 1000.,
                crate::Water::River => crate::terrain::channel(x, z),
                crate::Water::Sea => (self.terrain.height(x, z) - self.level - 0.06) * 2.8,
            };
        }
        let mut best = 1000f32;
        let mut height = None;
        for tile in &self.patches {
            if let Some((h, _, edge)) = tile.near_plane(vec2(x, z), 1.5)
                && !self.clipped(vec3(x, h, z), None)
            {
                let floor = *height.get_or_insert_with(|| self.terrain.height(x, z));
                best = best.min(((floor - h - 0.06) * 2.8).max(-edge));
            }
        }
        best
    }
    /// The terrain mesh and the agent's terrain inspector use identical
    /// material weights, including the same metres-based shore mask.
    pub fn sand_fraction(&self, x: f32, z: f32, height: f32, noise: f32) -> f32 {
        let tint = |h: f32| 1. - smooth(h + 0.04, h + 0.55, height + (noise - 0.48) * 0.28);
        if self.terrain.hydrology.is_none() {
            return if self.terrain.water == crate::Water::Sea {
                tint(self.level)
            } else {
                0.
            };
        }
        let mut best = 0f32;
        for tile in &self.patches {
            if let Some((h, _, edge)) = tile.near_plane(vec2(x, z), 1.2)
                && !self.clipped(vec3(x, h, z), None)
            {
                best = best.max(tint(h) * smooth(-1.2, 0., edge));
            }
        }
        best
    }
    pub(crate) fn fall(&self, p: Vec3, owner: Option<&str>) -> Option<Surface<'a>> {
        for t in &self.patches {
            if t.kind != Kind::Waterfall || p.y > t.h || p.y < t.h + t.rise {
                continue;
            }
            let v = p.xz() - t.a;
            let f = t.d.dot(v) * t.aux.y;
            if !(0.0..=1.).contains(&f)
                || (v - f * t.d).length() > t.aux.x
                || self.clipped(p, owner)
            {
                continue;
            }
            let d = t.d.normalize_or_zero();
            let edge = f.min(1. - f) * t.d.length();
            let foam = 0.35 + 0.65 * (1. - smooth(0., 1., p.y - t.h - t.rise));
            return Some(Surface {
                id: t.id,
                kind: t.kind,
                body: t.body,
                height: t.h,
                normal: vec3(-d.y, 0., d.x),
                velocity: t.velocity,
                edge,
                foam,
                wake: 0.,
                density: t.density,
                drag: t.drag,
            });
        }
        None
    }
    pub(crate) fn liquid(&self, p: Vec3, seconds: f32, owner: Option<&str>) -> Option<Surface<'a>> {
        let pool = self.for_body(p.xz(), seconds, owner);
        // At the upper lip sample the falling sheet. Once the sheet enters
        // the lower pool the latter is the source of immersion and pressure.
        let Some(sheet) = self.fall(p, owner) else {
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
    pub(crate) fn resolve<'b>(
        &self,
        p: Vec3,
        seconds: f32,
        owner: Option<&str>,
        provider: Option<Water<'b>>,
        native: Option<&'b dyn crate::plugin::services::WaterField>,
    ) -> Result<Option<Surface<'b>>>
    where
        'a: 'b,
    {
        if let Some(field) = native
            && let Some(sample) = field.sample(p, seconds)
        {
            let n = sample.normal.normalize_or_zero();
            if !sample.height.is_finite()
                || sample.height.abs() > 10000.
                || !sample.velocity.is_finite()
                || sample.velocity.abs().max_element() > 10000.
                || !n.is_finite()
                || n.y <= 0.0
                || !sample.density.is_finite()
                || sample.density < 0.0
                || !sample.drag.is_finite()
                || sample.drag < 0.0
                || !sample.foam.is_finite()
                || !sample.wake.is_finite()
                || !sample.edge.is_finite()
            {
                return Err("native WaterField returned invalid surface sample".into());
            }
            if self.clipped(vec3(p.x, sample.height, p.z), owner) {
                return Ok(None);
            }
            return Ok(Some(Surface {
                id: "plugin.water",
                kind: Kind::Ocean,
                body: usize::MAX,
                height: sample.height,
                normal: n,
                velocity: sample.velocity,
                edge: sample.edge,
                foam: sample.foam.clamp(0.0, 1.0),
                wake: sample.wake.clamp(0.0, 1.0),
                density: sample.density,
                drag: sample.drag,
            }));
        }
        if let Some(water) = provider {
            match water.query(p.to_array())? {
                Pick::Builtin => {}
                Pick::Dry => return Ok(None),
                Pick::Surface(s) => {
                    return Ok((!self.clipped(vec3(p.x, s.height, p.z), owner)).then_some(s));
                }
            }
        }
        Ok(self.liquid(p, seconds, owner))
    }
    pub fn sample(&self, point: [f32; 3], seconds: f32) -> Option<Sample> {
        self.sample_with(point, seconds, None)
            .expect("builtin water evaluation has no guest")
    }
    pub fn sample_with(
        &self,
        point: [f32; 3],
        seconds: f32,
        provider: Option<Water<'_>>,
    ) -> Result<Option<Sample>> {
        self.sample_with_native(point, seconds, provider, None)
    }
    pub fn sample_with_native(
        &self,
        point: [f32; 3],
        seconds: f32,
        provider: Option<Water<'_>>,
        native: Option<&dyn crate::plugin::services::WaterField>,
    ) -> Result<Option<Sample>> {
        let p = Vec3::from(point);
        if !p.is_finite() || !seconds.is_finite() || self.clipped(p, None) {
            return Ok(None);
        }
        let floor =
            (self.terrain.form != crate::Landform::Void).then(|| self.terrain.height(p.x, p.z));
        if floor.is_some_and(|h| p.y < h) {
            return Ok(None);
        }
        let Some(s) = self
            .resolve(p, seconds, None, provider, native)?
            .filter(|s| floor.is_none_or(|h| h < s.height))
        else {
            return Ok(None);
        };
        let fall = s.kind == Kind::Waterfall;
        let water_depth = if fall {
            Some(0.)
        } else {
            floor.map(|v| (s.height - v).max(0.))
        };
        let depth = if fall { 0. } else { (s.height - p.y).max(0.) };
        Ok(Some(Sample {
            id: s.id.into(),
            kind: s.kind,
            height: s.height,
            normal: s.normal.to_array(),
            velocity: s.velocity.to_array(),
            edge: s.edge,
            depth,
            water_depth,
            submerged: depth > 0.,
            wake: s.wake,
            foam: s.foam,
        }))
    }

    /// Cosmetic wakes are regenerated from ordered body poses. They never
    /// change the displaced volume, velocity, or saved authoritative state.
    pub fn with_wakes(mut self, physics: Option<&Physics>, seconds: f32) -> Self {
        let Some(physics) = physics.filter(|_| self.terrain.hydrology.is_some()) else {
            return self;
        };
        for (id, p) in physics.poses() {
            if !p.enabled || p.sleeping {
                continue;
            }
            let Some(body) = physics.body(id) else {
                continue;
            };
            if body.sensor || body.buoyancy <= 0. || body.kind == crate::BodyKind::Static {
                continue;
            }
            let center = Vec3::from(p.translation);
            let Some(s) = self.for_body(center.xz(), seconds, Some(id)) else {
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
                    crate::Shape::Box { half_extents } => local.dot((*half_extents).into()),
                    crate::Shape::Capsule {
                        radius,
                        half_height,
                    } => radius + half_height * local.y,
                    crate::Shape::Sphere { radius } => *radius,
                    crate::Shape::Convex { .. } | crate::Shape::Compound {..} => {
                        let d=rot*axis;
                        body.shape.indexed_parts().flat_map(|(v,_)|v).map(|&v|Vec3::from(v).dot(d).abs()).fold(0.,f32::max)
                    }
                    crate::Shape::Cylinder { .. } | crate::Shape::Cone { .. } => body
                        .shape
                        .revolved_reach((rot * axis).to_array())
                        .unwrap_or(0.),
                    crate::Shape::Mesh { .. } => 0.,
                }
            };
            let half = span(Vec3::Y).max(0.001);
            let coverage = 1. - smooth(0.72, 1.15, (center.y - s.height).abs() / half);
            if coverage == 0.
                || self.terrain.form != crate::Landform::Void
                    && self.terrain.height(center.x, center.z) >= s.height
            {
                continue;
            }
            let radius = span(vec3(-dir.y, 0., dir.x)).clamp(0.05, 32.);
            self.wakes.push(Wake {
                center: center.xz(),
                dir,
                body: s.body,
                radius,
                length: (radius * 1.5 + speed * 1.8).min(80.),
                strength: coverage * smooth(0.2, 3.6, speed),
            });
            if self.wakes.len() == MAX_WAKES {
                break;
            }
        }
        self
    }
}
