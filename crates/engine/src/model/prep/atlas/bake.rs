//! Bake onto a two-times supersampled atlas. Responses retain coverage,
//! metallic and tangent-space normals. Dilation first fills each chart's own
//! reserved padding before filling the remaining unused area for lower mips.
use super::*;
use std::collections::VecDeque;

const SS: usize = 2;
const N: usize = EDGE * SS;

struct Image {
    color: Vec<u8>,
    response: Vec<u8>,
    alpha: bool,
}
impl Image {
    fn new() -> Self {
        Self {
            color: vec![0; N * N * 4],
            response: vec![0; N * N * 4],
            alpha: false,
        }
    }
    fn set(&mut self, i: usize, color: [u8; 4], response: [u8; 4]) {
        self.alpha |= color[3] != 255;
        self.color[i * 4..i * 4 + 4].copy_from_slice(&color);
        self.response[i * 4..i * 4 + 4].copy_from_slice(&response);
    }
    fn spread(&mut self, i: usize, j: usize) {
        self.color.copy_within(i * 4..i * 4 + 4, j * 4);
        self.response.copy_within(i * 4..i * 4 + 4, j * 4);
    }
    fn encode(mut self) -> Result<Vec<u8>> {
        let flags = material::MODEL | if self.alpha { material::ALPHA } else { 0 };
        let mut levels = vec![];
        let mut n = N;
        while n > material::EDGES[0] as usize {
            material::downsample(&mut self.color, n, true);
            material::downsample(&mut self.response, n, false);
            n /= 2;
            if !material::EDGES.contains(&(n as u32)) {
                continue;
            }
            let mut rgb = Vec::with_capacity(n * n * 3);
            let mut surface = Vec::with_capacity(n * n * 3);
            let mut extra = Vec::with_capacity(n * n * 2);
            for (a, b) in self
                .color
                .chunks_exact(4)
                .zip(self.response.chunks_exact(4))
            {
                rgb.extend_from_slice(&a[..3]);
                surface.extend_from_slice(&b[..3]);
                extra.extend([a[3], b[3]]);
            }
            levels.push(surfaces::encode(
                n as u32, 0, flags, &rgb, &surface, &extra,
            )?);
        }
        Ok(levels.into_iter().rev().flatten().collect())
    }
}

/// Turn a normal map's tangent-space XY from one texture layout of a
/// triangle to another. Each frame is the one a model draws with: the unit
/// tangent along +U in the plane of the triangle and the bitangent up the
/// image, toward -V, as art::visual::tangent makes them. Preserves the
/// perturbation under rotated, mirrored and nonuniform source UVs.
pub fn reorient(points: [Vec3; 3], from: [Vec2; 3], to: [Vec2; 3]) -> Option<glam::Mat2> {
    let [p, q, r] = points;
    let x = q - p;
    let y = r - p;
    let n = x.cross(y).normalize_or_zero();
    let frame = |uv: [Vec2; 3]| {
        let s = uv[1] - uv[0];
        let t = uv[2] - uv[0];
        let det = s.x * t.y - t.x * s.y;
        if det.abs() < 1e-20 || n == Vec3::ZERO {
            return None;
        }
        let along_u = (x * t.y - y * s.y) / det;
        let along_v = (y * s.x - x * t.x) / det;
        let tangent = (along_u - n * along_u.dot(n)).normalize_or_zero();
        let up = n.cross(tangent) * -n.cross(tangent).dot(along_v).signum();
        (tangent != Vec3::ZERO && up.is_finite()).then(|| glam::Mat3::from_cols(tangent, up, n))
    };
    let old = frame(from)?;
    let new = frame(to)?;
    if old.determinant().abs() < 1e-8 || new.determinant().abs() < 1e-8 {
        return None;
    }
    let change = new.inverse() * old;
    Some(glam::Mat2::from_cols(
        change.x_axis.truncate(),
        change.y_axis.truncate(),
    ))
}
fn byte(f: f32) -> u8 {
    (255. * f).round().clamp(0., 255.) as u8
}

pub(super) struct Baker {
    base: Image,
    emissive: Option<Image>,
    original: pixels::Maps,
    filled: Vec<bool>,
    active: VecDeque<usize>,
    tiny: usize,
    coverage: usize,
    fallback: usize,
    budget: u64,
}
impl Baker {
    pub fn new(source: &Source) -> Result<Self> {
        let emissive = source
            .pieces
            .iter()
            .any(|p| p.material.emissive_map.is_some())
            .then(Image::new);
        Ok(Self {
            base: Image::new(),
            emissive,
            original: pixels::Maps::read(&source.maps, EDGE as u32)?,
            filled: vec![false; N * N],
            active: VecDeque::new(),
            tiny: 0,
            coverage: 0,
            fallback: 0,
            budget: 256_000_000,
        })
    }
    fn sample(&mut self, i: usize, finish: &Finish, uv: Vec2, reorient: Option<glam::Mat2>) {
        let (mut color, mut response) = self.original.sample(finish.texture, uv);
        for (value, factor) in color.iter_mut().zip(finish.color).take(3) {
            *value = byte((*value as f32 / 255.) * factor.sqrt());
        }
        response[2] = byte((response[2] as f32 / 255.) * finish.roughness);
        response[3] = byte((response[3] as f32 / 255.) * finish.metallic);
        if let Some(change) = reorient {
            let old = ((Vec2::new(response[0] as f32, response[1] as f32) - Vec2::splat(128.))
                / 127.)
                .max(Vec2::NEG_ONE);
            let delta = change * old;
            let r = delta
                .extend((1. - old.length_squared()).max(0.035).sqrt())
                .normalize_or(Vec3::Z);
            response[0] = (r.x * 127. + 128.).round() as u8;
            response[1] = (r.y * 127. + 128.).round() as u8;
        } else {
            response[0] = 128;
            response[1] = 128;
        }
        self.base.set(i, color, response);
        if let Some(layer) = &mut self.emissive {
            let (mut glow, _) = self.original.sample(finish.emissive_map, uv);
            glow[3] = 255;
            layer.set(i, glow, [128, 128, 255, 0]);
        }
        self.active.push_back(i);
        self.filled[i] = true;
    }
    pub fn face(
        &mut self,
        finish: &Finish,
        points: [Vec3; 3],
        from: [Vec2; 3],
        to: [Vec2; 3],
    ) -> Result<()> {
        let target = to.map(|v| v * SS as f32);
        let [a, b, c] = target;
        let min = (a.min(b).min(c) - Vec2::splat(0.5))
            .ceil()
            .max(Vec2::ZERO)
            .as_uvec2();
        let max = (a.max(b).max(c) + Vec2::splat(0.5))
            .floor()
            .min(Vec2::splat(N as f32))
            .as_uvec2();
        self.budget=self.budget.checked_sub(max.x.saturating_sub(min.x)as u64*max.y.saturating_sub(min.y)as u64)
            .context("UV bake work exceeds capacity. Reduce thin triangles with a topology repair or lower triangle budget")?;
        let ab = b - a;
        let ac = c - a;
        let det = ab.perp_dot(ac);
        if det.abs() < 1e-10 {
            return Ok(());
        }
        let rotation = reorient(points, from, to);
        if rotation.is_none() && finish.texture.is_some() {
            self.fallback += 1;
        }
        for y in min.y..max.y {
            for x in min.x..max.x {
                let i = y as usize * N + x as usize;
                if self.filled[i] {
                    continue;
                }
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a;
                let u = p.perp_dot(ac) / det;
                let v = ab.perp_dot(p) / det;
                if u < -1e-6 || v < -1e-6 || u + v > 1.000001 {
                    continue;
                }
                self.sample(
                    i,
                    finish,
                    from[0] * (1. - u - v) + from[1] * u + from[2] * v,
                    rotation,
                );
            }
        }
        Ok(())
    }
    pub fn close(&mut self, region: pack::Rect, finish: &Finish, centroid: Vec2, source_uv: Vec2) {
        self.coverage += self.active.len();
        if self.active.is_empty() {
            let q = (centroid * SS as f32).floor().as_uvec2();
            self.sample(
                q.y as usize * N + q.x as usize,
                finish,
                source_uv,
                Some(glam::Mat2::IDENTITY),
            );
            self.tiny += 1;
        }
        self.dilate(
            region.x * SS,
            region.y * SS,
            (region.x + region.width) * SS,
            (region.y + region.height) * SS,
        );
    }
    fn dilate(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        while let Some(i) = self.active.pop_front() {
            let x = i % N;
            let y = i / N;
            for j in [
                if x > x0 { i - 1 } else { i },
                if x + 1 < x1 { i + 1 } else { i },
                if y > y0 { i - N } else { i },
                if y + 1 < y1 { i + N } else { i },
            ] {
                if self.filled[j] {
                    continue;
                }
                self.filled[j] = true;
                self.base.spread(i, j);
                if let Some(layer) = &mut self.emissive {
                    layer.spread(i, j);
                }
                self.active.push_back(j);
            }
        }
    }
    pub fn finish(mut self, source: &mut Source) -> Result<Value> {
        for (i, &valid) in self.filled.iter().enumerate() {
            if !valid {
                continue;
            }
            let x = i % N;
            let y = i / N;
            if x > 0 && !self.filled[i - 1]
                || x + 1 < N && !self.filled[i + 1]
                || y > 0 && !self.filled[i - N]
                || y + 1 < N && !self.filled[i + N]
            {
                self.active.push_back(i);
            }
        }
        self.dilate(0, 0, N, N);
        let layers = source.maps.len();
        source.maps = vec![self.base.encode()?];
        if let Some(layer) = self.emissive {
            source.maps.push(layer.encode()?);
        }
        for p in &mut source.pieces {
            let f = &mut p.material;
            for (average, c) in f.average.iter_mut().zip(&mut f.color) {
                *average *= *c;
                *c = 1.;
            }
            f.texture = Some(0);
            f.emissive_map = f.emissive_map.map(|_| 1);
            // The atlas holds colour, response and glow. Relief stays with
            // the source materials, so atlased pieces lie flat.
            f.relief_map = None;
            f.height = 0.;
            f.layer_map = None;
            f.layer_edge = [0.; 2];
            (f.stretched_map, f.compressed_map) = (None, None);
            f.roughness = 1.;
            f.metallic = 1.;
            f.repeat = 1.;
        }
        Ok(
            json!({"inputLayers":layers,"outputLayers":source.maps.len(),"samplesPerPixel":SS*SS,
            "coveredSamples":self.coverage,"subpixelCharts":self.tiny,"degenerateTangentFaces":self.fallback,
            "maps":["color","coverage","normal","roughness","metallic"],"emissiveMap":source.maps.len()>1}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_chart_keeps_where_the_map_tilts_the_normal() {
        // A triangle facing +Z, laid out as an image (V down world Y), then
        // turned a quarter so world +X runs down the atlas and +Y along U.
        let points = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let from = [Vec2::ZERO, Vec2::new(1., 0.), Vec2::new(0., -1.)];
        let to = [Vec2::ZERO, Vec2::new(0., 1.), Vec2::new(1., 0.)];
        let change = reorient(points, from, to).unwrap();
        // Red tilted toward world +X, which in the atlas lies down the image:
        // minus green. Green tilted up the image, toward world +Y: atlas red.
        assert!((change * Vec2::X - Vec2::NEG_Y).length() < 1e-6, "{}", change * Vec2::X);
        assert!((change * Vec2::Y - Vec2::X).length() < 1e-6, "{}", change * Vec2::Y);
        // Mirroring U turns red over and keeps green.
        let mirrored = [Vec2::ZERO, Vec2::new(-1., 0.), Vec2::new(0., -1.)];
        let flip = reorient(points, from, mirrored).unwrap();
        assert!((flip * Vec2::X - Vec2::NEG_X).length() < 1e-6 && (flip * Vec2::Y - Vec2::Y).length() < 1e-6);
    }
}
