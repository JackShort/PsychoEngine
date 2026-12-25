//! Integer tags and fragment counts must not pass through an RGB preview.
//! Keep the little-endian readback intact and expose typed, bounded queries.
use super::*;
use exr::prelude::f16;
use glam::{Mat4, Vec4};

pub(super) const MIME: &str = "application/vnd.psychoscript.view+zlib";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Sight,
    Cost,
    Float,
    /// Four full floats: places, texture coordinates and all that is traced.
    Exact,
    Stroke,
}
impl Kind {
    pub(super) fn of(key: &str) -> Result<Self> {
        match key {
            "sight" => Ok(Self::Sight),
            "cost" => Ok(Self::Cost),
            "wireframe" => Ok(Self::Stroke),
            _ if OVERLAYS.contains(&key) => Ok(Self::Stroke),
            "uv" | "position" => Ok(Self::Exact),
            _ if FLOATS.contains(&key) => Ok(Self::Float),
            _ => bail!("unknown diagnostic buffer {key}"),
        }
    }
    /// The kind of a retained buffer. Traced ones are never half floats.
    fn stored(m: &Value) -> Result<Self> {
        if m["pixelFormat"] == Self::Exact.format() {
            return Ok(Self::Exact);
        }
        Self::of(m.text("label")?)
    }
    /// Four numbers of a pixel that holds floats.
    #[inline]
    pub(super) fn float(self, b: &[u8]) -> [f32; 4] {
        if self == Self::Exact { std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())) } else { half(b) }
    }
    pub(super) fn stride(self) -> usize {
        match self {
            Self::Sight | Self::Cost | Self::Exact => 16,
            Self::Float => 8,
            Self::Stroke => 4,
        }
    }
    pub(super) fn format(self) -> &'static str {
        match self {
            Self::Sight => "u32,u32,f32,f32",
            Self::Cost => "4xu32",
            Self::Float => "4xf16",
            Self::Exact => "4xf32",
            Self::Stroke => "4xu8",
        }
    }
    pub(super) fn names(self, key: &str) -> [&'static str; 4] {
        match self {
            Self::Sight => ["tag", "kindPlusOne", "axialMetres", "deviceDepth"],
            Self::Cost => ["raster", "covered", "front", "mapped"],
            Self::Stroke => ["red", "green", "blue", "alpha"],
            Self::Float | Self::Exact => match key {
                "airVisibility" => ["shadow", "cloud", "clearAir", "coverage"],
                "cloud" => ["radiance", "transmittance", "depthKm", "opacity"],
                "skin" => ["thinness", "filterShare", "reach", "coverage"],
                "normals" | "geomNormals" | "tangents" | "bitangents" | "position" => ["x", "y", "z", "coverage"],
                "uv" => ["u", "v", "uvPerPixel", "coverage"],
                "backfaces" => ["front", "front2", "front3", "coverage"],
                "tangentSign" => ["sign", "uvSign", "stored", "coverage"],
                "material" => ["roughness", "metallic", "ao", "coverage"],
                "velocity" => ["xPixels", "yPixels", "reserved", "coverage"],
                _ => ["red", "green", "blue", "coverage"],
            },
        }
    }
    pub(super) fn read(self, b: &[u8]) -> [f64; 4] {
        match self {
            Self::Sight => {
                let [tag, kind, z, d] = counts(b);
                [
                    tag as f64,
                    kind as f64,
                    f32::from_bits(z) as f64,
                    f32::from_bits(d) as f64,
                ]
            }
            Self::Cost => counts(b).map(f64::from),
            Self::Stroke => std::array::from_fn(|i| f64::from(b[i])),
            Self::Float | Self::Exact => self.float(b).map(f64::from),
        }
    }
}
#[inline]
pub(super) fn counts(b: &[u8]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
}
#[inline]
pub(super) fn half(b: &[u8]) -> [f32; 4] {
    std::array::from_fn(|i| f16::from_bits(u16::from_le_bytes([b[i * 2], b[i * 2 + 1]])).to_f32())
}

#[derive(Clone, Copy, Default)]
pub(super) struct Selection {
    pub lo: u32,
    pub hi: u32,
    pub cloth: bool,
}
impl Selection {
    pub(super) fn new(subject: &Value) -> Self {
        Self {
            lo: subject["low"].as_u64().unwrap_or(0) as u32,
            hi: subject["high"].as_u64().unwrap_or(0) as u32,
            cloth: subject.flag("cloth"),
        }
    }
    pub(super) fn matches(self, tag: u32, kind: u32) -> bool {
        kind != 0
            && self.lo != 0
            && (self.lo..=self.hi).contains(&tag)
            && (!self.cloth || matches!(kind, 10 | 26))
    }
}

pub(super) fn source(key: &str) -> &'static str {
    match key {
        "sight" => {
            "WebGPU nearest covered geometry at pixel centre. kindPlusOne=0 means no geometry. Axial distance in metres, WebGPU device depth in [0,1]."
        }
        "cost" => {
            "WebGPU atomics per geometric sample. Raster before alpha, covered after alpha, front within two depth ULPs, mapped covered material slots. Counts only, no GPU durations."
        }
        "wireframe" => "WebGPU hardware triangle edges, unpremultiplied RGBA8",
        "material" => {
            "WebGPU surface parameters after texture and weather evaluation. Roughness, metallic, ambient occlusion."
        }
        "geomNormals" => "World-space unit normal of the mesh, interpolated between its vertices, before normal mapping",
        "tangents" => "World-space unit direction of +U in the plane of the mesh's normal: the mesh's own tangent, or from its texture coordinates where it has none",
        "bitangents" => "World-space unit direction of −V, up the image: cross(normal, tangent) times the handedness",
        "tangentSign" => "sign: +1 or −1, the handedness that shading uses. uvSign: the one that the texture coordinates of the face ask for, 0 without area. stored: 1 where the mesh brings tangents.",
        "uv" => "Texture coordinates as the material reads them, V down the image, and how far they move across one pixel",
        "position" => "World-space metres of the surface",
        "backfaces" => "1 where the camera sees the front of the face by its winding, 0 at its back. A mirroring placement is taken out.",
        "matcap" => "Matte clay from the camera's upper left, linear",
        "normals" => "WebGPU shaded world-space unit normal after normal mapping",
        "velocity" => "WebGPU current minus prior projected pixel position, +X right, +Y down",
        "shadow" => "WebGPU scalar direct light visibility replicated in RGB",
        "cloud" => "WebGPU depth-aware volumetric clouds. Linear cloud luminance, transmittance (0..1), transmittance-weighted cloud depth in km, and opacity (1 - transmittance).",
        "skin" => {
            "WebGPU skin family surfaces, zero elsewhere. Thinness is 1 - log2(mm / 0.5) / 7 of the body under the surface, so 1 is 0.5 mm and 0 is 64 mm or unmeasured. Then the share of scattering the screen filter takes at this distance, and the mean red scattering radius in pixels over 8."
        }
        "color" => "WebGPU nearest shaded surface, scene-linear RGB before presentation effects",
        "albedo" => "WebGPU surface base color, linear RGB",
        _ if OVERLAYS.contains(&key) => {
            "WebGPU world-space observation strokes, unpremultiplied RGBA8"
        }
        _ => "WebGPU isolated lighting term, scene-linear RGB",
    }
}

fn load(db: &Db, item: &Value) -> Result<Vec<u8>> {
    ensure!(
        item["kind"] == MIME,
        "expected a view.diagnose buffer artifact"
    );
    let m = &item["metadata"];
    let w = m.int("width", 0)?;
    let h = m.int("height", 0)?;
    let stride = Kind::stored(m)?.stride();
    ensure!(
        (1..=MAX_DIM).contains(&w) && (1..=MAX_DIM).contains(&h),
        "bad readback dimensions"
    );
    let n = w as usize * h as usize * stride;
    let v = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bytes(db, item)?, n)
        .map_err(|_| anyhow::anyhow!("corrupt diagnostic zlib payload"))?;
    ensure!(v.len() == n, "truncated diagnostic payload");
    Ok(v)
}

#[derive(Default, Clone, Copy)]
struct Statistics {
    count: u32,
    invalid: u32,
    min: f64,
    max: f64,
    mean: f64,
    m2: f64,
    sum: f64,
}
impl Statistics {
    fn add(&mut self, x: f64) {
        if !x.is_finite() {
            self.invalid += 1;
            return;
        }
        self.count += 1;
        if self.count == 1 {
            self.min = x;
            self.max = x;
        }
        self.min = self.min.min(x);
        self.max = self.max.max(x);
        let dx = x - self.mean;
        self.mean += dx / self.count as f64;
        self.m2 += dx * (x - self.mean);
        self.sum += x;
    }
    fn summary(self) -> Value {
        if self.count == 0 {
            return json!({"count":0,"invalid":self.invalid,"mean":null,"min":null,"max":null,"standardDeviation":null,"sum":null});
        }
        json!({"count":self.count,"invalid":self.invalid,"mean":self.mean,"min":self.min,"max":self.max,
            "standardDeviation":(self.m2/self.count as f64).max(0.).sqrt(),"sum":self.sum})
    }
}

fn coordinates(inverse: &Mat4, w: u32, h: u32, x: u32, y: u32, depth: f32) -> Option<[f32; 3]> {
    let v = *inverse
        * Vec4::new(
            (x as f32 + 0.5) * 2. / w as f32 - 1.,
            1. - (y as f32 + 0.5) * 2. / h as f32,
            depth,
            1.,
        );
    (v.w > 0. && v.is_finite()).then(|| (v.truncate() / v.w).to_array())
}

fn bounds(a: &Value, w: u32, h: u32) -> Result<[u32; 4]> {
    let r = if let Some(v) = a.get("region") {
        serde_json::from_value(v.clone())?
    } else {
        [0, 0, w, h]
    };
    let [x, y, rw, rh] = r;
    ensure!(
        x < w && y < h && rw > 0 && rh > 0 && rw <= w - x && rh <= h - y,
        "region [x,y,width,height] exceeds buffer"
    );
    Ok(r)
}

pub(super) fn read(db: &Db, a: &Value) -> Result<Value> {
    let item = descriptor(db, a.text("artifact")?)?;
    let raw = load(db, &item)?;
    let m = &item["metadata"];
    let w = m.int("width", 0)?;
    let h = m.int("height", 0)?;
    let [x, y, rw, rh] = bounds(a, w, h)?;
    let key = m.text("label")?;
    let kind = Kind::stored(m)?;
    let stride = kind.stride();
    let subject = Selection::new(&m["subject"]);
    let selection =
        a.opt("selection")
            .unwrap_or(if kind == Kind::Cost { "all" } else { "covered" });
    ensure!(
        matches!(selection, "all" | "subject" | "covered"),
        "choose all, subject or covered"
    );
    ensure!(
        selection != "subject" || subject.lo != 0,
        "this frame has no selected subject"
    );
    let tag = a.get("tag").map(|_| a.int("tag", 0)).transpose()?;
    let points: Option<Vec<[u32; 2]>> = a
        .get("points")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?;
    if let Some(points) = &points {
        ensure!(
            !points.is_empty() && points.len() <= 4096,
            "choose 1–4096 [x,y] points"
        );
        ensure!(
            points
                .iter()
                .all(|[u, v]| (x..x + rw).contains(u) && (y..y + rh).contains(v)),
            "point outside buffer region"
        );
    }
    let sample = points.is_some() || a.flag("samples");
    let channels = kind.names(key);
    let inverse = Mat4::from_cols_array(&serde_json::from_value(m["inverse"].clone())?);
    let sight = if kind != Kind::Sight
        && (sample
            || selection == "subject"
            || tag.is_some()
            || kind == Kind::Cost && selection == "covered")
    {
        let sibling = descriptor(db, m.text("sight")?)?;
        let sm = &sibling["metadata"];
        ensure!(
            sm["label"] == "sight"
                && ["width", "height", "conditions", "scope"]
                    .iter()
                    .all(|&k| sm[k] == m[k]),
            "mask and buffer are not matched"
        );
        Some(load(db, &sibling)?)
    } else {
        None
    };
    let sight = sight
        .as_deref()
        .or((kind == Kind::Sight).then_some(raw.as_slice()));
    let binding = world::fingerprint(&(
        item.text("id")?,
        x,
        y,
        rw,
        rh,
        &points,
        selection,
        tag,
        sample,
    ));
    let mut start = 0;
    if let Some(token) = a.opt("cursor") {
        let Some((owner, index)) = token.rsplit_once(':') else {
            bail!("invalid cursor")
        };
        if owner != binding {
            return error::fault(
                "cursor_expired",
                "Keep the same buffer, points, region and filters",
                json!({"current":binding}),
            );
        }
        start = index.parse::<usize>()?;
    }
    let limit = a.int("limit", 25)?.clamp(1, 96) as usize;
    let mut rows = Vec::new();
    let mut stats = [Statistics::default(); 4];
    let mut total = 0usize;
    let mut selected = 0u32;
    let mut inspect = |[u, v]: [u32; 2]| {
        let i = (v * w + u) as usize;
        let values = kind.read(&raw[i * stride..]);
        let [object, surface, z, depth] = sight.map_or([0; 4], |s| counts(&s[i * 16..]));
        let covered = match kind {
            Kind::Cost | Kind::Sight => surface > 0,
            Kind::Float | Kind::Exact | Kind::Stroke => values[3] > 0.,
        };
        let matched = tag.is_none_or(|t| object == t && surface > 0)
            && match selection {
                "subject" => subject.matches(object, surface),
                "covered" => covered,
                _ => true,
            };
        if matched {
            selected += 1;
            for (stat, x) in stats.iter_mut().zip(values) {
                stat.add(x)
            }
        }
        if !sample || (!matched && points.is_none()) {
            return;
        }
        if total >= start && rows.len() < limit {
            let mut data = json!({});
            for (name, x) in channels.iter().zip(values) {
                data[*name] = json!(x)
            }
            let world = (surface > 0)
                .then(|| coordinates(&inverse, w, h, u, v, f32::from_bits(depth)))
                .flatten();
            rows.push(
                json!({"pixel":[u,v],"values":data,"selected":matched,"covered":covered,
                "tag":(surface>0).then_some(object),"material":surface.checked_sub(1),"world":world,
                "axialMetres":(surface>0).then_some(f32::from_bits(z))}),
            );
        }
        total += 1;
    };
    if let Some(points) = &points {
        for &p in points {
            inspect(p)
        }
    } else {
        for j in y..y + rh {
            for i in x..x + rw {
                inspect([i, j])
            }
        }
    }
    ensure!(start <= total, "invalid cursor position");
    let next = start + rows.len();
    let mut summary = json!({});
    for (name, s) in channels.iter().zip(stats) {
        summary[*name] = s.summary()
    }
    Ok(
        json!({"artifact":item["id"],"frameStamp":m["frameStamp"],"scope":m["scope"],"buffer":key,"dimensions":[w,h],
        "measurement":source(key),"pixelFormat":kind.format(),"region":[x,y,rw,rh],"selection":selection,
        "channels":channels,"pixels":points.as_ref().map_or(rw*rh,|p|p.len()as u32),"selected":selected,"stats":summary,
        "rows":rows,"source":binding,"total":total,"cursor":(next<total).then(||format!("{binding}:{next}")),"truncated":next<total}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_ids_half_normals_and_device_coordinates() {
        let mut b = vec![];
        for n in [16_777_215, 192, 1.75f32.to_bits(), 0.97f32.to_bits()] {
            b.extend(n.to_le_bytes())
        }
        assert_eq!(
            Kind::Sight.read(&b),
            [16_777_215., 192., 1.75, 0.97f32 as f64]
        );
        let bytes = [-1., 0., 0.5, 1.]
            .into_iter()
            .flat_map(|x| f16::from_f32(x).to_bits().to_le_bytes())
            .collect::<Vec<_>>();
        assert_eq!(Kind::Float.read(&bytes), [-1., 0., 0.5, 1.]);
        assert_eq!(
            coordinates(&Mat4::IDENTITY, 4, 4, 3, 0, 0.9),
            Some([0.75, 0.75, 0.9])
        );
    }
    #[test]
    fn region_stats_distinguish_absent_and_zero() {
        let mut s = Statistics::default();
        assert_eq!(s.summary()["mean"], Value::Null);
        for n in [0., 1., 2., f64::NAN] {
            s.add(n)
        }
        let v = s.summary();
        assert_eq!(v["mean"], 1.);
        assert_eq!(v["invalid"], 1);
        assert!(bounds(&json!({"region":[0,1,8,4]}), 8, 4).is_err());
    }
    #[test]
    fn cloud_channel_is_typed_half_float_with_expected_components() {
        let kind = Kind::of("cloud").unwrap();
        assert_eq!(kind.stride(), 8);
        assert_eq!(kind.format(), "4xf16");
        assert_eq!(
            kind.names("cloud"),
            ["radiance", "transmittance", "depthKm", "opacity"]
        );
    }
}
