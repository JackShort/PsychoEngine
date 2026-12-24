//! Perspective projection shared by screen inspection, input and the UI pass.
//! Origin is the top-left in world metres. Right and down span the complete
//! authored logical rectangle, including its padding and border.
use super::{Result, Value, draw::Quad, json, tree::Box2};
use glam::{Affine2, Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::rc::Rc;

pub const DIEGETIC_ID: &str = "__diegetic";
pub const MAX_PANELS: usize = 256;
pub const MAX_CURVE_SEGMENTS: u8 = 64;

fn default_space() -> String {
    "world".into()
}
fn default_segments() -> u8 {
    8
}
fn default_diegetic_depth() -> String {
    "always".into()
}
fn default_true() -> bool {
    true
}

/// Configuration for projecting screen-space portable UI onto a diegetic 3D
/// curved or planar panel in stereo/WebXR sessions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Diegetic {
    /// Coordinate space of `center` and `orientation`: `"world"` (default) or `"xr"`.
    #[serde(default = "default_space")]
    pub space: String,
    /// Center of the panel in metres.
    pub center: [f32; 3],
    /// Unit quaternion `[x, y, z, w]` where +X is right, +Y is up, and +Z faces the viewer.
    pub orientation: [f32; 4],
    /// Physical panel width in metres.
    pub width: f32,
    /// Physical panel height in metres.
    pub height: f32,
    /// Concave cylinder curvature radius in metres (`0` = flat planar panel).
    #[serde(default)]
    pub curvature_radius: f32,
    /// Horizontal chord strips for curved projection (`1` = planar, `2..=64` = curved).
    #[serde(default = "default_segments")]
    pub segments: u8,
    /// `"always"` (default for VR pause/menu panels) or `"scene"`.
    #[serde(default = "default_diegetic_depth")]
    pub depth: String,
    /// Whether the panel is visible and interactive from behind.
    #[serde(default = "default_true")]
    pub two_sided: bool,
    /// Standing floor offset in metres when `space == "xr"` (`local-floor`).
    #[serde(default)]
    pub floor_offset: f32,
}

impl Diegetic {
    pub fn planar(center: [f32; 3], orientation: [f32; 4], width: f32, height: f32) -> Self {
        Self {
            space: default_space(),
            center,
            orientation,
            width,
            height,
            curvature_radius: 0.0,
            segments: 1,
            depth: default_diegetic_depth(),
            two_sided: true,
            floor_offset: 0.0,
        }
    }
    pub fn curved(
        center: [f32; 3],
        orientation: [f32; 4],
        width: f32,
        height: f32,
        curvature_radius: f32,
        segments: u8,
    ) -> Self {
        Self {
            curvature_radius,
            segments,
            ..Self::planar(center, orientation, width, height)
        }
    }
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.space.as_str(), "world" | "xr") {
            return Err("diegetic.space must be world or xr".into());
        }
        if !self.center.iter().all(|v| v.is_finite() && v.abs() <= 1e6) {
            return Err("diegetic.center must be finite within 1e6 m".into());
        }
        let q = Quat::from_array(self.orientation);
        if !self.orientation.iter().all(|v| v.is_finite()) || (q.length_squared() - 1.0).abs() > 0.05 {
            return Err("diegetic.orientation must be a unit quaternion".into());
        }
        if !self.width.is_finite()
            || !self.height.is_finite()
            || !(0.01..=500.0).contains(&self.width)
            || !(0.01..=500.0).contains(&self.height)
        {
            return Err("diegetic width and height must be in 0.01..=500 m".into());
        }
        if !self.curvature_radius.is_finite() || self.curvature_radius < 0.0 || self.curvature_radius > 1000.0 {
            return Err("diegetic.curvatureRadius must be in 0..=1000 m".into());
        }
        if self.segments > MAX_CURVE_SEGMENTS {
            return Err(format!("diegetic.segments must be at most {MAX_CURVE_SEGMENTS}"));
        }
        if !matches!(self.depth.as_str(), "always" | "scene") {
            return Err("diegetic.depth must be always or scene".into());
        }
        if !self.floor_offset.is_finite() || !(-100.0..=100.0).contains(&self.floor_offset) {
            return Err("diegetic.floorOffset must be finite within ±100 m".into());
        }
        Ok(())
    }
    pub fn build_surface(
        &self,
        size: Vec2,
        outer: Box2,
        viewport: [f32; 2],
        matrix: Option<[f32; 16]>,
    ) -> Result<DiegeticSurface> {
        self.validate()?;
        let size = size.max(Vec2::splat(0.0001));
        let q = Quat::from_array(self.orientation).normalize();
        let right_dir = q * Vec3::X;
        let up_dir = q * Vec3::Y;
        let back_dir = q * Vec3::Z;
        let center = Vec3::from_array(self.center);
        let depth_test = self.depth == "scene";

        let curved = self.curvature_radius > 0.0 && self.segments >= 2;
        if !curved {
            let origin = center - right_dir * (self.width * 0.5) + up_dir * (self.height * 0.5);
            let right = right_dir * self.width;
            let down = -up_dir * self.height;
            let panel = Rc::new(Panel::from_geometry(
                DIEGETIC_ID,
                0,
                origin,
                right,
                down,
                size,
                [0.0, size.x],
                outer,
                viewport,
                matrix,
                depth_test,
                self.two_sided,
                true,
                None,
                u32::MAX,
            ));
            return Ok(DiegeticSurface {
                spec: self.clone(),
                size,
                strips: vec![panel],
                bands: vec![[0.0, size.x]],
                radius: 0.0,
            });
        }

        let r = self.curvature_radius.max(self.width * 0.55);
        let cyl_center = center + back_dir * r;
        let n = self.segments.clamp(2, MAX_CURVE_SEGMENTS) as usize;
        let cyl_point = |u: f32, v: f32| -> Vec3 {
            let theta = (u - 0.5) * (self.width / r);
            cyl_center
                + right_dir * (r * theta.sin())
                - back_dir * (r * theta.cos())
                + up_dir * ((0.5 - v) * self.height)
        };
        let mut strips = Vec::with_capacity(n);
        let mut bands = Vec::with_capacity(n);
        for k in 0..n {
            let u0 = k as f32 / n as f32;
            let u1 = (k + 1) as f32 / n as f32;
            let x0 = u0 * size.x;
            let x1 = u1 * size.x;
            let a = cyl_point(u0, 0.0);
            let b = cyl_point(u1, 0.0);
            let c = cyl_point(u0, 1.0);
            let chord = b - a;
            let down = c - a;
            let scale = size.x / (x1 - x0).max(1e-5);
            let origin = a - chord * (x0 / (x1 - x0).max(1e-5));
            let right = chord * scale;
            strips.push(Rc::new(Panel::from_geometry(
                DIEGETIC_ID,
                k,
                origin,
                right,
                down,
                size,
                [x0, x1],
                outer,
                viewport,
                matrix,
                depth_test,
                self.two_sided,
                true,
                None,
                u32::MAX,
            )));
            bands.push([x0, x1]);
        }
        Ok(DiegeticSurface {
            spec: self.clone(),
            size,
            strips,
            bands,
            radius: r,
        })
    }
}

/// Active diegetic 3D headset panel (planar or curved cylindrical multi-strip).
#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub struct DiegeticSurface {
    pub spec: Diegetic,
    pub size: Vec2,
    pub strips: Vec<Rc<Panel>>,
    pub bands: Vec<[f32; 2]>,
    /// Effective cylinder radius in metres (`0.0` when planar).
    pub radius: f32,
}

impl DiegeticSurface {
    pub fn primary(&self) -> Rc<Panel> {
        self.strips[0].clone()
    }
    pub fn any_visible(&self) -> bool {
        self.strips.iter().any(|s| s.hidden.is_none())
    }
    /// Exact 3D ray intersection against the planar or curved cylindrical panel.
    pub fn ray_hit(&self, origin: Vec3, dir: Vec3) -> Option<RaySurfaceHit> {
        if self.radius <= 0.0 {
            return self.strips.first()?.ray_hit(origin, dir);
        }
        let q = Quat::from_array(self.spec.orientation).normalize();
        let right_dir = q * Vec3::X;
        let up_dir = q * Vec3::Y;
        let back_dir = q * Vec3::Z;
        let center = Vec3::from_array(self.spec.center);
        let r = self.radius;
        let w = self.spec.width;
        let h = self.spec.height;
        let half_angle = (w * 0.5) / r;
        let cyl_center = center + back_dir * r;

        let rel = origin - cyl_center;
        let o = Vec3::new(rel.dot(right_dir), rel.dot(up_dir), rel.dot(back_dir));
        let d = Vec3::new(dir.dot(right_dir), dir.dot(up_dir), dir.dot(back_dir));
        let a = d.x * d.x + d.z * d.z;
        if a <= 1e-10 {
            return None;
        }
        let b = o.x * d.x + o.z * d.z;
        let c = o.x * o.x + o.z * o.z - r * r;
        let disc = b * b - a * c;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        for t in [(-b - s) / a, (-b + s) / a] {
            if !t.is_finite() || t <= 1e-4 {
                continue;
            }
            let hx = o.x + d.x * t;
            let hy = o.y + d.y * t;
            let hz = o.z + d.z * t;
            let theta = hx.atan2(-hz);
            if theta.abs() > half_angle + 1e-5 || hy.abs() > h * 0.5 + 1e-5 {
                continue;
            }
            // Inward cylinder normal in local coordinates points toward the viewer.
            let inward_dot = d.x * (-theta.sin()) + d.z * theta.cos();
            if !self.spec.two_sided && inward_dot >= -1e-6 {
                continue;
            }
            let u = (0.5 + (theta * r) / w).clamp(0.0, 1.0);
            let v = (0.5 - hy / h).clamp(0.0, 1.0);
            let local = Vec2::new(u * self.size.x, v * self.size.y);
            let point = origin + dir * t;
            return Some(RaySurfaceHit {
                id: DIEGETIC_ID.into(),
                distance: t,
                point,
                uv: Vec2::new(u, v),
                local,
                depth_test: self.spec.depth == "scene",
                ignore: None,
                mask: u32::MAX,
            });
        }
        None
    }
}

/// Deterministic 3D ray intersection with a world-space or diegetic UI surface.
#[derive(Clone, Debug)]
pub struct RaySurfaceHit {
    pub id: String,
    pub distance: f32,
    pub point: Vec3,
    pub uv: Vec2,
    pub local: Vec2,
    pub depth_test: bool,
    pub ignore: Option<String>,
    pub mask: u32,
}

impl RaySurfaceHit {
    pub fn detail(&self) -> Value {
        json!({
            "id": self.id,
            "uv": self.uv.to_array(),
            "local": self.local.to_array(),
            "point": self.point.to_array(),
            "distance": self.distance,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SurfaceSpec {
    origin: [f32; 3],
    right: [f32; 3],
    down: [f32; 3],
    #[serde(default)]
    two_sided: bool,
    #[serde(default)]
    ignore: Option<String>,
    #[serde(default)]
    mask: Option<u32>,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub struct Panel {
    pub id: String,
    pub index: usize,
    pub size: Vec2,
    pub origin: Vec3,
    pub right: Vec3,
    pub down: Vec3,
    x_range: [f32; 2],
    columns: [Vec4; 3],
    forward: Mat3,
    inverse: Mat3,
    outer: Box2,
    pub depth: Option<f32>,
    pub depth_test: bool,
    pub two_sided: bool,
    pub diegetic: bool,
    pub ignore: Option<String>,
    pub mask: u32,
    pub hidden: Option<&'static str>,
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    fn from_geometry(
        id: &str,
        index: usize,
        origin: Vec3,
        right: Vec3,
        down: Vec3,
        size: Vec2,
        x_range: [f32; 2],
        outer: Box2,
        viewport: [f32; 2],
        matrix: Option<[f32; 16]>,
        depth_test: bool,
        two_sided: bool,
        diegetic: bool,
        ignore: Option<String>,
        mask: u32,
    ) -> Self {
        let size = size.max(Vec2::splat(0.0001));
        let vp = Mat4::from_cols_array(&matrix.unwrap_or([0.; 16]));
        let u = vp * (right / size.x).extend(0.);
        let v = vp * (down / size.y).extend(0.);
        let c = vp * origin.extend(1.);
        let [w, h] = viewport;
        let pixel = |a: Vec4| Vec3::new((a.w + a.x) * w * 0.5, (a.w - a.y) * h * 0.5, a.w);
        let forward = Mat3::from_cols(pixel(u), pixel(v), pixel(c));
        let corners = [
            c + u * x_range[0],
            c + u * x_range[1],
            c + u * x_range[0] + v * size.y,
            c + u * x_range[1] + v * size.y,
        ];
        let det = forward.determinant();
        let hidden = if matrix.is_none() {
            Some("no camera")
        } else if size.x * size.y <= 1e-6 {
            Some("empty layout")
        } else if corners
            .iter()
            .any(|p| !p.is_finite() || p.w <= 1e-5 || p.z < 0.)
        {
            Some("near plane")
        } else if corners.iter().all(|p| p.z > p.w) {
            Some("far plane")
        } else if !det.is_finite() || det.abs() < 1e-8 {
            Some("edge on")
        } else if !two_sided && det < 0. {
            Some("back face")
        } else {
            None
        };
        let inverse = if hidden.is_none() {
            forward.inverse()
        } else {
            Mat3::ZERO
        };
        let mid = c + u * ((x_range[0] + x_range[1]) * 0.5) + v * (size.y * 0.5);
        Self {
            id: id.into(),
            index,
            size,
            origin,
            right,
            down,
            x_range,
            columns: [u, v, c],
            forward,
            inverse,
            outer,
            hidden,
            depth: (depth_test && hidden.is_none()).then(|| mid.z / mid.w),
            depth_test,
            two_sided,
            diegetic,
            ignore,
            mask,
        }
    }
    pub fn build(
        id: &str,
        index: usize,
        props: &Value,
        local: Box2,
        outer: Box2,
        viewport: [f32; 2],
        matrix: Option<[f32; 16]>,
    ) -> Result<Self> {
        if index >= MAX_PANELS {
            return Err(format!("a view supports up to {MAX_PANELS} world surfaces"));
        }
        let spec: SurfaceSpec = serde_json::from_value(props["surface"].clone())
            .map_err(|e| format!("surface expects origin, right and down vectors: {e}"))?;
        let origin = Vec3::from_array(spec.origin);
        if spec.ignore.as_deref().is_some_and(|v| !world::valid_id(v)) {
            return Err("surface.ignore must name one body".into());
        }
        let right = Vec3::from_array(spec.right);
        let down = Vec3::from_array(spec.down);
        if ![origin, right, down]
            .iter()
            .all(|p| p.is_finite() && p.abs().max_element() <= 1e6)
            || right.length() < 1e-5
            || down.length() < 1e-5
            || right.normalize().cross(down.normalize()).length() < 1e-4
        {
            return Err("surface needs two independent, finite nonzero spans".into());
        }
        let test = match props.get("depth").and_then(Value::as_str) {
            None | Some("scene") => true,
            Some("always") => false,
            _ => return Err("depth accepts scene or always".into()),
        };
        let mut panel = Self::from_geometry(
            id,
            index,
            origin,
            right,
            down,
            local.size(),
            [0.0, local.width.max(0.0001)],
            outer,
            viewport,
            matrix,
            test,
            spec.two_sided,
            false,
            spec.ignore,
            spec.mask.unwrap_or(u32::MAX),
        );
        if local.area() <= 0. && matrix.is_some() {
            panel.hidden = Some("empty layout");
            panel.inverse = Mat3::ZERO;
            panel.depth = None;
        }
        Ok(panel)
    }
    /// Reproject this surface using another view/eye camera matrix without
    /// re-running layout.
    pub fn reproject(&self, viewport: [f32; 2], outer: Box2, matrix: Option<[f32; 16]>) -> Self {
        let mut panel = Self::from_geometry(
            &self.id,
            self.index,
            self.origin,
            self.right,
            self.down,
            self.size,
            self.x_range,
            outer,
            viewport,
            matrix,
            self.depth_test,
            self.two_sided,
            self.diegetic,
            self.ignore.clone(),
            self.mask,
        );
        if self.hidden == Some("empty layout") {
            panel.hidden = Some("empty layout");
            panel.inverse = Mat3::ZERO;
            panel.depth = None;
        }
        panel
    }
    /// Exact 3D ray-vs-quad intersection in world space.
    pub fn ray_hit(&self, origin: Vec3, dir: Vec3) -> Option<RaySurfaceHit> {
        if self.hidden == Some("empty layout") {
            return None;
        }
        let normal = self.down.cross(self.right);
        let len_sq = normal.length_squared();
        if !len_sq.is_finite() || len_sq < 1e-12 {
            return None;
        }
        let normal = normal / len_sq.sqrt();
        let denom = dir.dot(normal);
        if !self.two_sided && denom >= -1e-6 {
            return None;
        }
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = (self.origin - origin).dot(normal) / denom;
        if !t.is_finite() || t <= 1e-4 {
            return None;
        }
        let point = origin + dir * t;
        let rel = point - self.origin;
        let rr = self.right.dot(self.right);
        let rd = self.right.dot(self.down);
        let dd = self.down.dot(self.down);
        let det = rr * dd - rd * rd;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let br = rel.dot(self.right);
        let bd = rel.dot(self.down);
        let u = (dd * br - rd * bd) / det;
        let v = (rr * bd - rd * br) / det;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let local = Vec2::new(
            (u * self.size.x).min((self.size.x - 1e-4).max(0.0)),
            (v * self.size.y).min((self.size.y - 1e-4).max(0.0)),
        );
        Some(RaySurfaceHit {
            id: self.id.clone(),
            distance: t,
            point,
            uv: Vec2::new(u, v),
            local,
            depth_test: self.depth_test,
            ignore: self.ignore.clone(),
            mask: self.mask,
        })
    }
    fn map(m: Mat3, p: Vec2) -> Option<Vec2> {
        let q = m * p.extend(1.);
        if !q.is_finite() || q.z <= 1e-8 {
            return None;
        }
        let point = q.truncate() / q.z;
        (point.is_finite() && point.abs().max_element() < 1e8).then_some(point)
    }
    fn project(&self, p: Vec2) -> Option<Vec2> {
        self.hidden
            .is_none()
            .then(|| Self::map(self.forward, p))
            .flatten()
    }
    pub fn unproject(&self, p: Vec2) -> Option<Vec2> {
        if !self.outer.contains(p) {
            return None;
        }
        let local = Self::map(self.inverse, p)?;
        (local.cmpge(Vec2::ZERO).all() && local.cmplt(self.size).all()).then_some(local)
    }
    /// The whole authored rectangle in surface coordinates.
    pub fn extent(&self) -> Box2 {
        Box2::from_min(Vec2::ZERO, self.size)
    }
    pub fn corners(&self, b: Box2, transform: Affine2) -> Option<[[f32; 2]; 4]> {
        let lo = b.lo();
        let hi = b.hi();
        let mut screen = [[0.; 2]; 4];
        for (i, p) in [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]
            .into_iter()
            .enumerate()
        {
            screen[i] = self.project(transform.transform_point2(p))?.to_array();
        }
        Some(screen)
    }
    pub fn bounds(&self, b: Box2, transform: Affine2) -> Box2 {
        let Some(corners) = self.corners(b, transform) else {
            return Box2::default();
        };
        let mut lo = Vec2::splat(f32::INFINITY);
        let mut hi = -lo;
        for point in corners {
            let p = Vec2::from_array(point);
            lo = lo.min(p);
            hi = hi.max(p);
        }
        Box2::from_min(lo, hi)
    }
    pub fn inspect(&self, b: Box2, transform: Affine2) -> Value {
        json!({"id":self.id,"corners":self.corners(b,transform),"size":self.size.to_array(),
            "origin":self.origin.to_array(),"right":self.right.to_array(),"down":self.down.to_array(),
            "culled":self.hidden,"depth":if self.depth_test{"scene"}else{"always"},
            "diegetic":self.diegetic,"ignore":self.ignore,"mask":self.mask})
    }
    pub fn pick(&self, p: Vec2) -> Option<(Value, Vec3)> {
        let local = self.unproject(p)?;
        let uv = local / self.size;
        let point = self.origin + self.right * uv.x + self.down * uv.y;
        Some((
            json!({"id":self.id,"uv":uv.to_array(),"local":local.to_array(),"point":point.to_array()}),
            point,
        ))
    }
    pub fn uniform(&self) -> Quad {
        // The unused tail of the existing instance buffer holds one camera
        // matrix and outer clip per surface. No change to flat quad storage.
        let mut packed = [[0.; 4]; 8];
        for (i, c) in self.columns.iter().enumerate() {
            packed[i] = c.to_array()
        }
        packed[3] = self.outer.coords();
        packed[4][0] = if self.depth_test { 1. } else { 0. };
        packed
    }
}
