//! Perspective projection shared by screen inspection, input and the UI pass.
//! Origin is the top-left in world metres. Right and down span the complete
//! authored logical rectangle, including its padding and border.
use super::{Result, Value, draw::Quad, json, tree::Box2};
use glam::{Affine2, Mat3, Mat4, Vec2, Vec3, Vec4};
use serde::Deserialize;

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
pub struct Panel {
    pub id: String,
    pub index: usize,
    size: Vec2,
    origin: Vec3,
    right: Vec3,
    down: Vec3,
    columns: [Vec4; 3],
    forward: Mat3,
    inverse: Mat3,
    outer: Box2,
    pub depth: Option<f32>,
    pub ignore: Option<String>,
    pub mask: u32,
    pub hidden: Option<&'static str>,
}
impl Panel {
    pub fn build(
        id: &str,
        index: usize,
        props: &Value,
        local: Box2,
        outer: Box2,
        viewport: [f32; 2],
        matrix: Option<[f32; 16]>,
    ) -> Result<Self> {
        if index >= 32 {
            return Err("a view supports up to 32 world surfaces".into());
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
        let size = local.size().max(Vec2::splat(0.0001));
        let vp = Mat4::from_cols_array(&matrix.unwrap_or([0.; 16]));
        let u = vp * (right / size.x).extend(0.);
        let v = vp * (down / size.y).extend(0.);
        let c = vp * origin.extend(1.);
        let [w, h] = viewport;
        let pixel = |a: Vec4| Vec3::new((a.w + a.x) * w * 0.5, (a.w - a.y) * h * 0.5, a.w);
        let forward = Mat3::from_cols(pixel(u), pixel(v), pixel(c));
        let corners = [
            c,
            c + u * size.x,
            c + v * size.y,
            c + u * size.x + v * size.y,
        ];
        let det = forward.determinant();
        let hidden = if matrix.is_none() {
            Some("no camera")
        } else if local.area() <= 0. {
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
        } else if !spec.two_sided && det < 0. {
            Some("back face")
        } else {
            None
        };
        let inverse = if hidden.is_none() {
            forward.inverse()
        } else {
            Mat3::ZERO
        };
        let mid = c + u * (size.x * 0.5) + v * (size.y * 0.5);
        Ok(Self {
            id: id.into(),
            index,
            size,
            origin,
            right,
            down,
            columns: [u, v, c],
            forward,
            inverse,
            outer,
            hidden,
            depth: (test && hidden.is_none()).then(|| mid.z / mid.w),
            ignore: spec.ignore,
            mask: spec.mask.unwrap_or(u32::MAX),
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
            "culled":self.hidden,"depth":if self.depth.is_some(){"scene"}else{"always"},
            "ignore":self.ignore,"mask":self.mask})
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
        packed[4][0] = if self.depth.is_some() { 1. } else { 0. };
        packed
    }
}
