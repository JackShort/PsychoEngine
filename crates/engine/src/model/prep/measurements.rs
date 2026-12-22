//! Reproducible CPU projections compare both shipped LODs with their input.
//! Results are image-space estimates for a specified pose and four views.
use super::*;
use pixels::Maps;

const N: usize = 96;
const VIEWS: usize = 4;

#[derive(Clone, Copy)]
struct Projection {
    center: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
}
impl Projection {
    fn new(center: Vec3, radius: f32, axis: Vec3) -> Self {
        let z = axis.normalize();
        let x = z.any_orthonormal_vector();
        let y = z.cross(x);
        let scale = (N as f32 - 3.) * 0.5 / radius.max(1e-6);
        Self {
            center,
            x: x * scale,
            y: y * scale,
            z,
        }
    }
    fn project(self, v: Vec3) -> Vec3 {
        let d = v - self.center;
        Vec3::new(
            self.x.dot(d) + N as f32 * 0.5,
            self.y.dot(d) + N as f32 * 0.5,
            self.z.dot(d),
        )
    }
}
#[derive(Clone, Copy)]
struct Hit {
    z: f32,
    albedo: Vec3,
}
struct View {
    basis: Projection,
    pixels: Vec<Hit>,
}
impl View {
    fn new(basis: Projection) -> Self {
        Self {
            basis,
            pixels: vec![
                Hit {
                    z: f32::NEG_INFINITY,
                    albedo: Vec3::ZERO
                };
                N * N
            ],
        }
    }
    fn triangle(&mut self, points: [Vec3; 3], v: [&ModelVertex; 3], mat: &Finish, maps: &Maps) {
        let [a, b, c] = points.map(|p| self.basis.project(p));
        let ab = (b - a).truncate();
        let ac = (c - a).truncate();
        let det = ab.perp_dot(ac);
        if det.abs() < 1e-8 {
            return;
        }
        let lo = a.min(b).min(c).truncate();
        let hi = a.max(b).max(c).truncate();
        let min = (lo - Vec2::splat(0.5)).ceil().max(Vec2::ZERO).as_uvec2();
        let max = (hi + Vec2::splat(0.5))
            .floor()
            .min(Vec2::splat(N as f32))
            .as_uvec2();
        if min.x >= max.x || min.y >= max.y {
            return;
        }
        let uv = v.map(|s| Vec2::from_array(s.uv) * mat.repeat);
        let colors = v.map(|s| {
            let [r, g, b, _] = s.color;
            let c = Vec3::new(r as f32, g as f32, b as f32) / 255.;
            c * c
        });
        let factor = Vec3::from_slice(&mat.color);
        for y in min.y..max.y {
            for x in min.x..max.x {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.truncate();
                let u = p.perp_dot(ac) / det;
                let w = ab.perp_dot(p) / det;
                if u < -1e-5 || w < -1e-5 || u + w > 1.00001 {
                    continue;
                }
                let z = a.z + (b.z - a.z) * u + (c.z - a.z) * w;
                let hit = &mut self.pixels[y as usize * N + x as usize];
                if z <= hit.z {
                    continue;
                }
                let t = uv[0] * (1. - u - w) + uv[1] * u + uv[2] * w;
                let ([r, g, b, alpha], _) = maps.sample(mat.texture, t);
                let tint = (v[0].color[3] as f32 * (1. - u - w)
                    + v[1].color[3] as f32 * u
                    + v[2].color[3] as f32 * w)
                    / 255.;
                let coverage = alpha as f32 / 255. * mat.color[3] * tint;
                if coverage < mat.cutoff || mat.blend && coverage < 0.05 {
                    continue;
                }
                let sampled = Vec3::new(r as f32, g as f32, b as f32) / 255.;
                let color = colors[0] * (1. - u - w) + colors[1] * u + colors[2] * w;
                *hit = Hit {
                    z,
                    albedo: factor * color * sampled * sampled,
                };
            }
        }
    }
}
struct Batch<'a> {
    vertices: &'a [ModelVertex],
    indices: &'a [u32],
    material: &'a Finish,
    node: Option<usize>,
    skin: Option<usize>,
}
impl Batch<'_> {
    fn draw(
        &self,
        views: &mut [View; VIEWS],
        xf: Mat4,
        pose: &Pose,
        maps: &Maps,
        point: impl Fn(u32) -> Vec3,
    ) {
        let p = Piece {
            node: self.node,
            skin: self.skin,
            ..Default::default()
        };
        for tri in self.indices.chunks_exact(3) {
            let v = [tri[0], tri[1], tri[2]].map(|i| &self.vertices[i as usize]);
            let points = [tri[0], tri[1], tri[2]]
                .map(|i| model_point(xf, &p, pose, &self.vertices[i as usize], point(i)));
            for view in &mut *views {
                view.triangle(points, v, self.material, maps);
            }
        }
    }
}
struct Sample {
    clip: Option<String>,
    time: f32,
    views: [View; VIEWS],
}
impl Sample {
    fn source(source: &Source, maps: &Maps, clip: Option<usize>, time: f32) -> Result<Self> {
        let mut pose = Pose::default();
        source
            .rig
            .sample(&source.keys, clip, time, false, &mut pose);
        let xf = source.basis.unwrap_or(Mat4::IDENTITY);
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        for part in &source.pieces {
            let p = Piece {
                node: part.node,
                skin: part.skin,
                ..Default::default()
            };
            for (i, v) in part.vertices.iter().enumerate() {
                let q = model_point(xf, &p, &pose, v, part.position(i, &pose));
                lo = lo.min(q);
                hi = hi.max(q);
            }
        }
        ensure!(
            lo.is_finite() && hi.is_finite(),
            "invalid prepared model bounds"
        );
        let center = (lo + hi) * 0.5;
        let radius = (hi - lo).length() * 0.5;
        let mut views = [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(-1., 0.7, -1.)]
            .map(|d| View::new(Projection::new(center, radius, d)));
        for p in &source.pieces {
            Batch {
                vertices: &p.vertices,
                indices: &p.indices,
                material: &p.material,
                node: p.node,
                skin: p.skin,
            }
            .draw(&mut views, xf, &pose, maps, |i| {
                p.position(i as usize, &pose)
            });
        }
        Ok(Self {
            clip: clip.map(|i| source.rig.clips[i].name.clone()),
            time,
            views,
        })
    }
    fn measure(&self, data: &Imported, maps: &Maps, fine: bool) -> Value {
        let rig = &data.model.rig;
        let mut pose = Pose::default();
        let clip = self.clip.as_ref().and_then(|s| rig.clip_index(s));
        if self.clip.is_some() && clip.is_none() {
            return json!({"available":false,"reason":"clip unavailable"});
        }
        rig.sample(&data.stream.keys, clip, self.time, false, &mut pose);
        let xf = correction(&data.model);
        let mut views = std::array::from_fn(|i| View::new(self.views[i].basis));
        for (i, p) in data.model.pieces.iter().enumerate() {
            let (g, indices) = geometry(data, fine, i);
            Batch {
                vertices: &g.vertices,
                indices,
                material: &p.material,
                node: p.node,
                skin: p.skin,
            }
            .draw(&mut views, xf, &pose, maps, |i| {
                p.deformed(g, fine, i, &pose).0
            });
        }
        let mut union = 0usize;
        let mut matched = 0usize;
        let mut squared = 0f64;
        let mut color = 0f64;
        for (old, new) in self.views.iter().zip(&views) {
            for (a, b) in old.pixels.iter().zip(&new.pixels) {
                if a.z.is_finite() || b.z.is_finite() {
                    union += 1;
                }
                if a.z.is_finite() && b.z.is_finite() {
                    matched += 1;
                    squared += ((a.z - b.z) as f64).powi(2);
                    color += (a.albedo - b.albedo).abs().element_sum() as f64 / 3.;
                }
            }
        }
        if union == 0 {
            return json!({"available":false,"reason":"no covered pixels in reference views"});
        }
        json!({"available":true,"clip":self.clip,"seconds":self.time,"unionPixels":union,"matchedPixels":matched,
            "silhouetteError":1.-matched as f64/union as f64,
            "materialContinuity":(matched>0).then(||1.-color/matched as f64),
            "depthRmsMetres":(matched>0).then(||(squared/matched as f64).sqrt())})
    }
}
pub(super) struct Baseline {
    rest: Sample,
    animated: Option<Sample>,
}
/// The rigid LOD planner never alters material maps or the detail mesh.
/// Decode each map and draw the reference once for all measured candidates.
pub(super) struct RigidViews {
    rest: Sample,
    maps: Maps,
}
impl RigidViews {
    pub(super) fn capture(source: &Source, textures: &[Vec<u8>]) -> Result<Self> {
        let maps = Maps::read(textures, 256)?;
        Ok(Self { rest: Sample::source(source, &maps, None, 0.)?, maps })
    }
    pub(super) fn compare(&self, data: &Imported, fine: bool) -> Value {
        self.rest.measure(data, &self.maps, fine)
    }
}
impl Baseline {
    pub(super) fn capture(source: &Source) -> Result<Self> {
        let maps = Maps::read(&source.maps, 256)?;
        let rest = Sample::source(source, &maps, None, 0.)?;
        let animated = source
            .rig
            .clips
            .iter()
            .enumerate()
            .find(|(_, c)| c.length > 0.)
            .map(|(i, c)| Sample::source(source, &maps, Some(i), c.length * 0.5))
            .transpose()?;
        Ok(Self { rest, animated })
    }
    pub(super) fn measure(&self, package: &Package) -> Result<Value> {
        let maps = Maps::read(&package.maps, 256)?;
        let data = &package.imported;
        let variant = |fine| {
            let stream = if fine && data.model.detail.is_some() {
                &data.detail
            } else {
                &data.stream
            };
            json!({"vertices":stream.vertices.len(),"triangles":stream.indices.len()/3,"streamBytes":stream.byte_len(),
                "bind":self.rest.measure(data,&maps,fine),
                "deformation":self.animated.as_ref().map_or_else(||json!({"available":false,"reason":"no nonzero-duration clip"}),|sample|sample.measure(data,&maps,fine))})
        };
        Ok(
            json!({"source":"CPU orthographic projections","views":VIEWS,"edge":N,"mapEdge":256,"fine":variant(true),"coarse":variant(false)}),
        )
    }
}
